//! Prepare and publish a new file beside a verified existing directory.

use std::ffi::OsStr;
use std::path::Component;

use super::*;
use crate::edit::{Phase, WriteFailure};

pub(in crate::edit) struct CreateTarget {
    requested_parent: PathBuf,
    path: PathBuf,
    parent: File,
    identity: FileIdentity,
}

impl CreateTarget {
    pub(in crate::edit) fn open(supplied: &str, base: Option<&Path>) -> Result<Self, WriteFailure> {
        let raw = Path::new(supplied);
        let leaf = regular_leaf(supplied).ok_or_else(|| {
            WriteFailure::new(Phase::Validate, "invalid_path", file_refusal(
                raw, "Use a new regular filename without a trailing separator, device or stream name.",
            ))
        })?;
        let requested = resolve(raw, base)
            .map_err(|message| WriteFailure::new(Phase::Validate, "invalid_path", message))?;
        let requested_parent = requested
            .parent()
            .expect("the resolved filename has a parent")
            .to_owned();
        let (parent_path, parent, identity) = open_parent(&requested_parent).map_err(|error| {
            create_io(
                Phase::Validate,
                &requested_parent,
                "open parent directory (it must already exist)",
                error,
            )
        })?;
        let target = Self {
            requested_parent,
            path: parent_path.join(leaf),
            parent,
            identity,
        };
        match target.destination_exists() {
            Ok(true) => return Err(target.conflict(Phase::Validate)),
            Ok(false) => {}
            Err(error) => {
                return Err(target.io(Phase::Validate, "inspect destination entry", error))
            }
        }
        if !local_rename_volume(&target.parent) {
            return Err(target.unsupported(Phase::Validate));
        }
        Ok(target)
    }

    pub(in crate::edit) fn commit(self, bytes: &[u8]) -> Result<PathBuf, WriteFailure> {
        self.commit_with(
            bytes,
            |stage, bytes, permissions| {
                stage.finalize(bytes, permissions, |file, bytes| file.write_all(bytes))
            },
            |_| {},
        )
    }

    fn commit_with(
        self,
        bytes: &[u8],
        finalize: impl FnOnce(&mut Stage, &[u8], Option<Permissions>) -> io::Result<()>,
        before_publication: impl FnOnce(&Path),
    ) -> Result<PathBuf, WriteFailure> {
        let mut stage = self
            .stage()
            .map_err(|error| self.io(Phase::Stage, "create staging file", error))?;
        let result = (|| {
            let stage_identity = attributes(&stage.file)
                .map_err(|error| self.io(Phase::Stage, "verify staging file", error))?
                .0;
            if stage_identity.0 != self.identity.0 || !local_rename_volume(&stage.file) {
                return Err(self.unsupported(Phase::Stage));
            }
            let permissions = create_permissions(&stage.file)
                .map_err(|error| self.io(Phase::Stage, "determine final permissions", error))?;
            finalize(&mut stage, bytes, permissions).map_err(|error| {
                self.io(
                    Phase::Stage,
                    "write staging file and apply final permissions",
                    error,
                )
            })?;
            before_publication(&stage.path);
            let parent_is_current =
                open_parent(&self.requested_parent).is_ok_and(|(path, _, identity)| {
                    self.path.parent() == Some(path.as_path()) && identity == self.identity
                });
            if !parent_is_current {
                return Err(WriteFailure::new(
                    Phase::Recheck,
                    "snapshot_changed",
                    file_refusal(
                        &self.path,
                        "The parent directory changed. Check the intended path and retry.",
                    ),
                ));
            }
            stage
                .check_binding()
                .map_err(|error| self.io(Phase::Recheck, "verify staging name", error))?;
            if let Err(error) = self.rename_no_replace(&stage) {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    return Err(self.conflict(Phase::Publish));
                }
                if unsupported_rename(&error) {
                    return Err(self.unsupported(Phase::Publish));
                }
                // Some filesystems report a type or access error for an
                // existing directory or reparse point. The rename did not
                // replace the name. Report the collision if it is observable.
                if self.destination_exists().is_ok_and(|exists| exists) {
                    return Err(self.conflict(Phase::Publish));
                }
                return Err(self.io(Phase::Publish, "publish new file", error));
            }
            stage.owned_name = false;
            Ok(())
        })();
        result.map_err(|mut failure| {
            failure.cleanup_failed = stage.cleanup().is_err();
            failure
        })?;
        Ok(self.path)
    }

    #[cfg(unix)]
    fn leaf(&self) -> &OsStr {
        self.path
            .file_name()
            .expect("the destination has a leaf name")
    }

    fn destination_exists(&self) -> io::Result<bool> {
        #[cfg(unix)]
        let entry = stat_at(&self.parent, self.leaf());
        #[cfg(not(unix))]
        let entry = fs::symlink_metadata(&self.path);
        match entry {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn stage(&self) -> io::Result<Stage> {
        let parent = self.path.parent().expect("the destination has a parent");
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd as _, FromRawFd as _};

            let pinned = self.parent.try_clone()?;
            let mut stage = Stage::create_with(parent, |path| {
                let name = unix_name(path.file_name().expect("a stage has a leaf name"))?;
                // On macOS the kernel applies the umask when creating the
                // empty stage. Its mode is observed before it receives data.
                let mode: libc::mode_t = if cfg!(target_os = "macos") {
                    0o666
                } else {
                    0o600
                };
                let flags = libc::O_WRONLY | libc::O_EXCL | libc::O_CREAT | libc::O_CLOEXEC;
                // SAFETY: the pinned fd and the single NUL-terminated leaf are live.
                let fd = unsafe {
                    libc::openat(
                        pinned.as_raw_fd(),
                        name.as_ptr(),
                        flags,
                        mode as libc::c_uint,
                    )
                };
                if fd < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    // SAFETY: openat returned a new, uniquely owned descriptor.
                    Ok(unsafe { File::from_raw_fd(fd) })
                }
            })?;
            stage.directory = Some(pinned);
            Ok(stage)
        }
        #[cfg(not(unix))]
        Stage::create(parent)
    }

    fn rename_no_replace(&self, stage: &Stage) -> io::Result<()> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use std::os::fd::AsRawFd as _;
            let dir = self.parent.as_raw_fd();
            let from = unix_name(stage.path.file_name().expect("a stage has a leaf name"))?;
            let to = unix_name(self.leaf())?;
            // SAFETY: both leaves and their common directory fd are live.
            #[cfg(target_os = "linux")]
            let result = unsafe {
                libc::renameat2(dir, from.as_ptr(), dir, to.as_ptr(), libc::RENAME_NOREPLACE)
            };
            #[cfg(target_os = "macos")]
            let result = unsafe {
                libc::renameatx_np(dir, from.as_ptr(), dir, to.as_ptr(), libc::RENAME_EXCL)
            };
            unix_result(result)
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt as _;
            use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
            let wide_path = |path: &Path| {
                path.as_os_str()
                    .encode_wide()
                    .chain([0])
                    .collect::<Vec<_>>()
            };
            let from = wide_path(&stage.path);
            let to = wide_path(&self.path);
            // SAFETY: both buffers contain NUL-terminated, canonical-parent paths.
            // Zero flags enable neither replacement nor a copy across volumes.
            if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = stage;
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    fn conflict(&self, phase: Phase) -> WriteFailure {
        WriteFailure::new(phase, "destination_exists", file_refusal(
            &self.path,
            "Destination already exists. Choose a different path, or read the existing file and use exact replace if you intend to modify it.",
        ))
    }

    fn unsupported(&self, phase: Phase) -> WriteFailure {
        WriteFailure::new(phase, "unsupported_publication", file_refusal(
            &self.path,
            "Gev could not publish safely without replacing an existing name here. Choose a supported local directory.",
        ))
    }

    fn io(&self, phase: Phase, action: &str, error: io::Error) -> WriteFailure {
        create_io(phase, &self.path, action, error)
    }
}

fn create_io(phase: Phase, path: &Path, action: &str, error: io::Error) -> WriteFailure {
    let reason = match error.kind() {
        io::ErrorKind::NotFound if phase == Phase::Validate => "missing_parent",
        io::ErrorKind::NotADirectory => "invalid_parent",
        io::ErrorKind::PermissionDenied => "permission_denied",
        _ => "io",
    };
    #[cfg(windows)]
    let reason = if sharing_error(&error) {
        "target_locked"
    } else {
        reason
    };
    WriteFailure::new(phase, reason, io_refusal(path, action, error))
}

fn regular_leaf(path: &str) -> Option<&OsStr> {
    let last = path.rsplit(std::path::is_separator).next()?;
    if matches!(last, "" | "." | "..") || path.contains('\0') {
        return None;
    }
    #[cfg(windows)]
    {
        if last.ends_with([' ', '.'])
            || last.contains([':', '<', '>', '"', '|', '?', '*'])
            || last.chars().any(char::is_control)
        {
            return None;
        }
        let stem = last
            .split('.')
            .next()?
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
            matches!(
                stem.strip_prefix(prefix),
                Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            )
        });
        if numbered_device
            || matches!(
                stem.as_str(),
                "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$" | "CLOCK$"
            )
        {
            return None;
        }
    }
    match Path::new(path).components().next_back() {
        Some(Component::Normal(leaf)) => Some(leaf),
        _ => None,
    }
}

fn open_parent(requested: &Path) -> io::Result<(PathBuf, File, FileIdentity)> {
    let path = fs::canonicalize(requested)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW);
        #[cfg(target_os = "linux")]
        options.custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        };
        options
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(&path)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::ErrorKind::NotADirectory.into());
        }
    }
    let identity = file_identity(&file, &metadata)?;
    Ok((path, file, identity))
}

#[cfg(target_os = "linux")]
fn create_permissions(stage: &File) -> io::Result<Option<Permissions>> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut status = String::new();
    File::open("/proc/self/status")?
        .take(64 * 1024)
        .read_to_string(&mut status)?;
    let umask = status
        .lines()
        .find_map(|line| line.strip_prefix("Umask:"))
        .and_then(|text| u32::from_str_radix(text.trim(), 8).ok())
        .filter(|&mode| mode <= 0o777)
        .ok_or_else(|| io::Error::other("the process umask is unavailable"))?;
    // The explicit final mode also covers directories with a default ACL,
    // where an open alone can ignore the process umask.
    stage.set_permissions(Permissions::from_mode(0o600))?;
    Ok(Some(Permissions::from_mode(0o666 & !umask)))
}

#[cfg(target_os = "macos")]
fn create_permissions(stage: &File) -> io::Result<Option<Permissions>> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = stage.metadata()?.permissions().mode() & 0o666;
    stage.set_permissions(Permissions::from_mode(0o600))?;
    Ok(Some(Permissions::from_mode(mode)))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn create_permissions(_stage: &File) -> io::Result<Option<Permissions>> {
    Ok(None)
}

fn unsupported_rename(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::CrossesDevices
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(
        error.raw_os_error(),
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
    ) {
        return true;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED};
        if matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED)
        ) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests;
