//! Transactional updates to the local extension registry.

use super::{check_file_type, check_native_executable, checked_metadata, config_root, Manifest};
use super::{registration_path, resolve_registry, INHERIT_ENV, MANIFEST};
use gev_ai::persist::{acquire_open_lock_guard, LockGuard};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const REGISTRY_LOCK: &str = ".registry.lock";
const UPDATE_CLAIM: &str = ".gev-managed-update";

pub(super) fn run(source: &Path, inherit: bool) -> Result<i32, String> {
    let source = std::path::absolute(source).map_err(|e| format!("package source: {e}"))?;
    for ancestor in source.ancestors() {
        checked_metadata(ancestor, true).map_err(|e| format!("package source: {e}"))?;
    }
    let source = platform::Source::open(source).map_err(|e| format!("package source: {e}"))?;
    let mut text = String::new();
    source
        .file(MANIFEST)
        .and_then(|mut file| file.read_to_string(&mut text))
        .map_err(|e| format!("package manifest: {e}"))?;
    let table = text.parse().map_err(|e| format!("package manifest: {e}"))?;
    let manifest = Manifest::parse(table).map_err(|e| format!("package manifest: {e}"))?;
    let target = env!("GEV_BUILD_TARGET");
    let executable = manifest.executables.get(target).ok_or_else(|| {
        format!(
            "extension '{}' does not support target '{target}'",
            manifest.id
        )
    })?;
    let root = config_root().ok_or("extensions require an absolute gev configuration directory")?;
    let registry = registry_path(&root, true).map_err(|e| format!("extension registry: {e}"))?;
    let _lock = registry_lock(&registry)?;
    let destination = registry.join(&manifest.id);
    let already_installed = || format!("extension '{}' is already installed", manifest.id);
    match fs::symlink_metadata(&destination) {
        Ok(_) => return Err(already_installed()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot check extension '{}': {e}", manifest.id)),
    }

    let stage = Staging::new(&registry, "install")
        .map_err(|e| format!("cannot create private staging directory: {e}"))?;
    let package = stage.path().join("package");
    fs::create_dir(&package).map_err(|e| format!("cannot stage package: {e}"))?;
    write_new(&package.join(MANIFEST), text.as_bytes())
        .map_err(|e| format!("cannot stage package manifest: {e}"))?;
    let executables: BTreeSet<_> = manifest.executables.values().collect();
    for path in executables.into_iter().chain(&manifest.resources) {
        copy_new(&source, &package, path)
            .map_err(|e| format!("cannot stage package file '{path}': {e}"))?;
    }
    check_native_executable(&package.join(executable))
        .map_err(|e| format!("extension '{}' executable is invalid: {e}", manifest.id))?;
    if inherit {
        write_new(&stage.path().join(INHERIT_ENV), b"inherit\n")
            .map_err(|e| format!("cannot stage environment approval: {e}"))?;
    }
    stage.publish(&destination).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            already_installed()
        } else {
            format!("cannot publish extension '{}': {e}", manifest.id)
        }
    })?;
    eprintln!("gev: installed extension '{}'", manifest.id);
    Ok(0)
}

pub(super) fn remove(id: &str) -> Result<i32, String> {
    let staged = (|| {
        let root =
            config_root().ok_or("extensions require an absolute gev configuration directory")?;
        let registry = resolve_registry(&root, id)?;
        unregister(&registry, id)
    })()
    .map_err(|e| format!("extension '{id}' could not be unregistered: {e}"))?;
    cleanup_removed(id, &staged)?;
    eprintln!("gev: removed extension '{id}'");
    Ok(0)
}

fn unregister(registry: &Path, id: &str) -> Result<PathBuf, String> {
    let _lock = registry_lock(registry)?;
    #[cfg(target_os = "macos")]
    super::require_exact_registration(registry, id)?;
    let registration = registration_path(registry, id)?;
    let mut stage = Staging::new(registry, "remove")
        .map_err(|e| format!("cannot create removal staging directory: {e}"))?;
    platform::publish(&registration, &stage.path().join("installation"))
        .map_err(|e| format!("cannot move the registration: {e}"))?;
    Ok(stage.0.take().expect("registration moved into staging"))
}

fn cleanup_removed(id: &str, staged: &Path) -> Result<(), String> {
    fs::remove_dir_all(staged).map_err(|e| {
        format!(
            "extension '{id}' was unregistered. Cleanup failed at {}: {e}",
            staged.display()
        )
    })
}

pub(crate) fn registry_path(root: &Path, create: bool) -> io::Result<PathBuf> {
    let registry = root.join("extensions");
    let ancestors: Vec<_> = registry.ancestors().collect();
    for dir in ancestors.into_iter().rev() {
        if create {
            ensure_registry_dir(dir)?;
        } else {
            checked_metadata(dir, true)?;
        }
    }
    registry.canonicalize()
}

/// All registry operations lock this stable sidecar. Leave the file in place
/// when releasing the guard so a waiter and a new opener lock the same inode.
pub(super) fn registry_lock(registry: &Path) -> Result<LockGuard, String> {
    let lock = raw_registry_lock(registry)?;
    if let Some(owner) = RegistryClaim::read(registry)? {
        return Err(format!(
            "extension registry has an interrupted managed update; run the recovery executable in {:?} with --recover",
            owner.install_root
        ));
    }
    Ok(lock)
}

fn raw_registry_lock(registry: &Path) -> Result<LockGuard, String> {
    sidecar_lock(&registry.join(REGISTRY_LOCK), Duration::from_secs(2))
        .map_err(|e| format!("extension registry lock: {e}"))
}

/// The persistent interlock survives the loss of the process and its OS lock.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RegistryClaim {
    pub(crate) id: String,
    pub(crate) install_root: PathBuf,
}

impl RegistryClaim {
    fn read(registry: &Path) -> Result<Option<Self>, String> {
        let file = match open_managed_file(registry, UPDATE_CLAIM) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("cannot read managed registry interlock: {e}")),
        };
        let mut text = String::new();
        file.take(65537).read_to_string(&mut text)
            .map_err(|e| format!("cannot read managed registry interlock: {e}"))?;
        if text.len() > 65536 {
            return Err("managed registry interlock exceeds its size limit".into());
        }
        let claim: Self = toml::from_str(&text).map_err(|_| "invalid managed registry interlock")?;
        if !claim.install_root.is_absolute()
            || claim.id.len() != 32
            || !claim.id.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("invalid managed registry interlock identity".into());
        }
        Ok(Some(claim))
    }
}

pub(crate) struct UpdateRegistryLock {
    registry: PathBuf,
    owner: RegistryClaim,
    _lock: LockGuard,
}

pub(crate) fn update_registry_lock(
    registry: &Path,
    owner: RegistryClaim,
) -> Result<UpdateRegistryLock, String> {
    let lock = raw_registry_lock(registry)?;
    if let Some(claim) = RegistryClaim::read(registry)? {
        if claim != owner {
            return Err(format!(
                "extension registry belongs to another interrupted update in {:?}",
                claim.install_root
            ));
        }
    }
    Ok(UpdateRegistryLock { registry: registry.to_owned(), owner, _lock: lock })
}

impl UpdateRegistryLock {
    pub(crate) fn path(&self) -> &Path {
        &self.registry
    }

    pub(crate) fn require_claim(&self) -> Result<(), String> {
        if RegistryClaim::read(&self.registry)?.as_ref() != Some(&self.owner) {
            return Err("applying update has no matching durable registry claim".into());
        }
        Ok(())
    }

    /// Publish a complete claim while holding the same OS lock as ext install.
    pub(crate) fn claim(&self) -> Result<(), String> {
        if RegistryClaim::read(&self.registry)?.is_some() {
            return Ok(());
        }
        let stage = Staging::new(&self.registry, "registry-claim")
            .map_err(|e| format!("cannot stage managed registry interlock: {e}"))?;
        let temp = stage.path().join("claim");
        let text = toml::to_string(&self.owner).map_err(|e| e.to_string())?;
        write_new(&temp, text.as_bytes())
            .and_then(|()| platform::publish(&temp, &self.registry.join(UPDATE_CLAIM)))
            .and_then(|()| sync_managed_directory(&self.registry))
            .map_err(|e| format!("cannot publish managed registry interlock: {e}"))
    }

    pub(crate) fn release(&self) -> Result<(), String> {
        if let Some(owner) = RegistryClaim::read(&self.registry)? {
            if owner != self.owner {
                return Err("managed registry interlock ownership changed".into());
            }
            fs::remove_file(self.registry.join(UPDATE_CLAIM))
                .and_then(|()| sync_managed_directory(&self.registry))
                .map_err(|e| format!("cannot release managed registry interlock: {e}"))?;
        }
        Ok(())
    }
}

pub(crate) fn sync_managed_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return File::open(path)?.sync_all();
    #[cfg(windows)]
    {
        // Windows std handles do not offer a supported directory fsync.
        let _ = path;
        Ok(())
    }
}

pub(crate) fn sidecar_lock(path: &Path, timeout: Duration) -> io::Result<LockGuard> {
    let file = validate_open_file(platform::open_lock(path)?, path)?;
    acquire_open_lock_guard(file, timeout).map_err(io::Error::other)
}

/// Open a caller-selected, validated relative name without following links.
pub(crate) fn open_managed_file(root: &Path, name: &str) -> io::Result<File> {
    platform::Source::open(root.to_owned())?.file(name)
}

fn ensure_registry_dir(path: &Path) -> io::Result<()> {
    match checked_metadata(path, true) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => match platform::private_dir(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                checked_metadata(path, true).map(|_| ())
            }
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    }
}

fn validate_open_file(file: File, path: &Path) -> io::Result<File> {
    check_file_type(path, &file.metadata()?, false)?;
    if platform::link_count(&file)? != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "hard-linked file",
        ));
    }
    Ok(file)
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

pub(crate) fn publish_managed(from: &Path, to: &Path) -> io::Result<()> {
    platform::publish(from, to)?;
    let from_parent = from.parent().expect("managed path has a parent");
    let to_parent = to.parent().expect("managed path has a parent");
    sync_managed_directory(to_parent)?;
    if from_parent != to_parent {
        sync_managed_directory(from_parent)?;
    }
    Ok(())
}

fn copy_new(source: &platform::Source, package: &Path, relative: &str) -> io::Result<()> {
    let mut input = source.file(relative)?;
    let path = package.join(relative);
    fs::create_dir_all(path.parent().expect("package path has a parent"))?;
    let mut output = OpenOptions::new().write(true).create_new(true).open(path)?;
    io::copy(&mut input, &mut output)?;
    #[cfg(target_os = "macos")]
    platform::copy_attributes(&input, &output)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = input.metadata()?.permissions().mode() & 0o777;
        output.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    output.sync_all()
}

pub(crate) fn copy_managed_file(source: &Path, package: &Path, relative: &str) -> io::Result<()> {
    copy_new(&platform::Source::open(source.to_owned())?, package, relative)
}

pub(crate) struct Staging(Option<PathBuf>);

impl Staging {
    pub(crate) fn new(root: &Path, operation: &str) -> io::Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = root.join(format!(".{operation}-{}-{nonce}", std::process::id()));
        platform::private_dir(&path)?;
        Ok(Self(Some(path)))
    }

    pub(crate) fn path(&self) -> &Path {
        self.0.as_deref().expect("stage is still private")
    }

    pub(crate) fn publish(mut self, destination: &Path) -> io::Result<()> {
        publish_managed(self.path(), destination)?;
        self.0 = None;
        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            if let Err(e) = fs::remove_dir_all(path) {
                eprintln!(
                    "gev: could not clean up private staging at {}: {e}",
                    path.display()
                );
            }
        }
    }
}

#[cfg(all(test, windows))]
#[test]
fn extension_remove_reports_cleanup_failure_after_unregistration() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let registry =
        std::env::temp_dir().join(format!("gev-remove-cleanup-{}-{nonce}", std::process::id()));
    fs::create_dir(&registry).unwrap();
    let registered = registry.join("example");
    fs::create_dir(&registered).unwrap();
    fs::write(registered.join("held"), b"package bytes").unwrap();

    let staged = unregister(&registry, "example").unwrap();
    let held = staged.join("installation/held");
    // Deny deletion after the rename so only cleanup can fail.
    let guard = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&held)
        .unwrap();
    let error = cleanup_removed("example", &staged).unwrap_err();
    assert!(
        error.contains("was unregistered. Cleanup failed"),
        "{error}"
    );
    assert!(error.contains(&staged.display().to_string()), "{error}");
    assert!(!registered.exists());
    assert_eq!(fs::read(held).unwrap(), b"package bytes");
    drop(guard);
    cleanup_removed("example", &staged).unwrap();
    fs::remove_dir_all(registry).unwrap();
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod platform {
    use super::*;
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    };

    pub(super) struct Source(File);

    impl Source {
        pub(super) fn open(path: PathBuf) -> io::Result<Self> {
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(path)
                .map(Self)
        }

        pub(super) fn file(&self, relative: &str) -> io::Result<File> {
            let mut parent = self.0.try_clone()?;
            let mut parts = relative.split('/').peekable();
            while let Some(name) = parts.next() {
                let name = CString::new(name)?;
                let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
                let flags = if parts.peek().is_some() {
                    flags | libc::O_DIRECTORY
                } else {
                    flags
                };
                // parent and name are valid during the call. The returned descriptor is owned.
                let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                parent = unsafe { File::from_raw_fd(fd) };
            }
            validate_open_file(parent, Path::new(relative))
        }
    }

    pub(super) fn link_count(file: &File) -> io::Result<u64> {
        Ok(file.metadata()?.nlink())
    }

    pub(super) fn open_lock(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
    }

    pub(super) fn private_dir(path: &Path) -> io::Result<()> {
        fs::DirBuilder::new().mode(0o700).create(path)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn copy_attributes(input: &File, output: &File) -> io::Result<()> {
        // Keep quarantine and other xattrs on the staged file. Copy through
        // the open descriptors without importing source ACLs or file modes.
        let result = unsafe {
            libc::fcopyfile(
                input.as_raw_fd(),
                output.as_raw_fd(),
                std::ptr::null_mut(),
                libc::COPYFILE_XATTR,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub(super) fn publish(from: &Path, to: &Path) -> io::Result<()> {
        let from = CString::new(from.as_os_str().as_bytes())?;
        let to = CString::new(to.as_os_str().as_bytes())?;
        // Both absolute paths are NUL-terminated. The exclusive rename makes the
        // vacancy check atomic even against a caller outside the advisory lock.
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        #[cfg(target_os = "macos")]
        let result = unsafe {
            libc::renameatx_np(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateDirectoryW, GetFileInformationByHandle, MoveFileExW, BY_HANDLE_FILE_INFORMATION,
        MOVEFILE_WRITE_THROUGH,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };

    pub(super) struct Source {
        path: PathBuf,
        _root: File,
    }

    impl Source {
        pub(super) fn open(path: PathBuf) -> io::Result<Self> {
            let root = open_directory(&path)?;
            Ok(Self { path, _root: root })
        }

        pub(super) fn file(&self, relative: &str) -> io::Result<File> {
            let mut path = self.path.clone();
            let mut parents = Vec::new();
            let mut parts = relative.split('/').peekable();
            while let Some(part) = parts.next() {
                path.push(part);
                if parts.peek().is_some() {
                    parents.push(open_directory(&path)?);
                }
            }
            let file = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&path)?;
            validate_open_file(file, &path)
        }
    }

    fn open_directory(path: &Path) -> io::Result<File> {
        // Hold each directory open without write/delete sharing while its child is opened.
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        check_file_type(path, &file.metadata()?, true)?;
        Ok(file)
    }

    pub(super) fn link_count(file: &File) -> io::Result<u64> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // The file handle is live and info is writable for the duration of the call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.nNumberOfLinks.into())
    }

    pub(super) fn open_lock(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    pub(super) fn private_dir(path: &Path) -> io::Result<()> {
        let parent = path
            .parent()
            .expect("created directory has a parent")
            .canonicalize()?;
        let path = wide(&parent.join(path.file_name().expect("created directory has a name")));
        // Protected, inheritable DACL for the owner, System, and Administrators.
        let sddl: Vec<u16> = "D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = std::ptr::null_mut();
        // The input is NUL-terminated and descriptor receives a LocalFree-owned buffer.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // The attribute descriptor and NUL-terminated path are live until creation returns.
        let result = if unsafe { CreateDirectoryW(path.as_ptr(), &attributes) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        unsafe { LocalFree(descriptor) };
        result
    }

    pub(super) fn publish(from: &Path, to: &Path) -> io::Result<()> {
        let from = wide(from);
        let to = wide(to);
        // Flush the move without enabling overwrite or cross-volume copying.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}
