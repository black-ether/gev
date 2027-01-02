//! Resolve the target and replace its contents through an owned staging file.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use super::diagnostic::{file_refusal, refusal};

mod create;
pub(super) use create::CreateTarget;

pub(super) struct Snapshot {
    requested: PathBuf,
    pub(super) path: PathBuf,
    pub(super) bytes: Vec<u8>,
    permissions: Permissions,
    identity: FileIdentity,
    original: File,
    writable: bool,
}

pub(super) enum CommitGuard<'a> {
    Alias(&'a Path),
    CopySource(&'a Snapshot),
}

#[derive(Debug)]
pub(super) enum CommitError {
    Io(String),
    Permission(String),
    Budget(String),
    Changed(String),
}

pub(super) struct CommitFailure {
    pub(super) phase: super::Phase,
    pub(super) error: CommitError,
    pub(super) cleanup_failed: bool,
}

impl From<CommitError> for String {
    fn from(error: CommitError) -> Self {
        match error {
            CommitError::Io(message)
            | CommitError::Permission(message)
            | CommitError::Budget(message)
            | CommitError::Changed(message) => message,
        }
    }
}

impl Snapshot {
    pub(super) fn read(path: &str, base: Option<&Path>) -> Result<Self, String> {
        Self::read_checked(path, base).map_err(Into::into)
    }

    pub(super) fn read_checked(path: &str, base: Option<&Path>) -> Result<Self, CommitError> {
        Self::read_with_access(path, base, true, None)
    }

    pub(super) fn read_only(path: &str, base: Option<&Path>) -> Result<Self, String> {
        Self::read_with_access(path, base, false, None).map_err(Into::into)
    }

    pub(super) fn read_bounded(
        path: &str,
        base: Option<&Path>,
        limit: usize,
    ) -> Result<Self, CommitError> {
        Self::read_with_access(path, base, true, Some(limit))
    }

    fn read_with_access(
        path: &str,
        base: Option<&Path>,
        writable: bool,
        limit: Option<usize>,
    ) -> Result<Self, CommitError> {
        let requested = resolve(Path::new(path), base).map_err(CommitError::Io)?;
        let path = fs::canonicalize(&requested)
            .map_err(|error| target_io(&requested, "resolve target", error))?;
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| target_io(&requested, "inspect target", error))?;
        if metadata.is_dir() {
            return Err(CommitError::Io(file_refusal(
                &requested,
                "The target is a directory. Name an existing regular file.",
            )));
        }
        if !metadata.is_file() {
            return Err(CommitError::Io(file_refusal(
                &requested,
                "The target must be a regular file.",
            )));
        }
        if writable && metadata.permissions().readonly() {
            return Err(CommitError::Permission(file_refusal(
                &requested,
                "The target is read-only.",
            )));
        }
        let file = open_target(&path, writable).map_err(|error| {
            let action = if writable { "open target for editing" } else { "open target for reading" };
            target_io(&requested, action, error)
        })?;
        let (identity, permissions) = attributes(&file)
            .map_err(|error| target_io(&requested, "inspect open target", error))?;
        if writable && permissions.readonly() {
            return Err(CommitError::Permission(file_refusal(
                &requested,
                "The target is read-only.",
            )));
        }
        Self::read_open_file(
            requested,
            path,
            file,
            (identity, permissions),
            writable,
            limit,
        )
    }

    fn read_open_file(
        requested: PathBuf,
        path: PathBuf,
        mut file: File,
        (identity, permissions): (FileIdentity, Permissions),
        writable: bool,
        limit: Option<usize>,
    ) -> Result<Self, CommitError> {
        let read_error = |error| target_io(&requested, "read target", error);
        let bytes = if let Some(limit) = limit {
            let len = file
                .metadata()
                .map_err(|error| target_io(&requested, "inspect target length", error))?
                .len();
            if len > limit as u64 {
                return Err(CommitError::Budget(super::BUDGET_MESSAGE.into()));
            }
            // The open handle's length bounds the allocation and the read.
            // Refuse a concurrent length change instead of growing the buffer.
            let mut bytes = vec![0; len as usize];
            if let Err(error) = file.read_exact(&mut bytes) {
                if error.kind() == io::ErrorKind::UnexpectedEof {
                    return Err(changed(&requested));
                }
                return Err(read_error(error));
            }
            if file.read(&mut [0]).map_err(read_error)? != 0 {
                return Err(changed(&requested));
            }
            bytes
        } else {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(read_error)?;
            bytes
        };
        Ok(Self {
            requested,
            path,
            bytes,
            permissions,
            identity,
            original: file,
            writable,
        })
    }

    pub(super) fn same_destination(&self, other: &Self) -> bool {
        self.path == other.path || self.identity == other.identity
    }

    pub(super) fn supports_batch_publication(&self) -> bool {
        local_rename_volume(&self.original)
    }

    pub(super) fn supports_batch_stage(&self, stage: &Stage) -> bool {
        local_rename_volume(&stage.file)
            && attributes(&stage.file).is_ok_and(|(identity, _)| identity.0 == self.identity.0)
    }

    pub(super) fn destination(
        &self,
        path: &str,
        base: Option<&Path>,
    ) -> Result<DestinationTarget, String> {
        let requested = resolve(Path::new(path), base)?;
        let path = fs::canonicalize(&requested)
            .map_err(|error| io_refusal(&requested, "resolve destination", error))?;
        if path == self.path {
            return Ok(DestinationTarget::Same(requested));
        }
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| io_refusal(&requested, "inspect destination", error))?;
        if !metadata.is_file() {
            return Err(file_refusal(&requested, "The destination must be a regular file."));
        }
        let file = open_target(&path, false)
            .map_err(|error| io_refusal(&requested, "open destination for reading", error))?;
        let attributes = attributes(&file)
            .map_err(|error| io_refusal(&requested, "inspect open destination", error))?;
        Ok(if attributes.0 == self.identity {
            DestinationTarget::Hardlink
        } else {
            DestinationTarget::Distinct(OpenDestination { requested, path, file, attributes })
        })
    }

    pub(super) fn commit(
        self,
        bytes: &[u8],
        guard: Option<CommitGuard<'_>>,
        write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
        before_recheck: impl FnOnce(),
    ) -> Result<(PathBuf, Vec<u8>), CommitError> {
        self.commit_phased(bytes, guard, write, before_recheck)
            .map_err(|failure| failure.error)
    }

    pub(super) fn commit_phased(
        mut self,
        bytes: &[u8],
        guard: Option<CommitGuard<'_>>,
        write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
        before_recheck: impl FnOnce(),
    ) -> Result<(PathBuf, Vec<u8>), CommitFailure> {
        use super::Phase;
        let stage_error = |error| CommitFailure {
            phase: Phase::Stage,
            error,
            cleanup_failed: false,
        };
        let mut stage = self.stage().map_err(stage_error)?;
        let result = (|| {
            self.finalize_stage(&mut stage, bytes, write)
                .map_err(|error| (Phase::Stage, error))?;
            before_recheck();
            if let Some(CommitGuard::CopySource(source)) = guard {
                source.recheck().map_err(|error| (Phase::Recheck, error))?;
            }
            self.recheck().map_err(|error| (Phase::Recheck, error))?;
            if let Some(CommitGuard::Alias(alias)) = guard {
                if alias != self.requested {
                    drop(
                        self.open_same_target(alias, true)
                            .map_err(|error| (Phase::Recheck, error))?,
                    );
                }
            }
            self.publish(&mut stage)
                .map_err(|error| (Phase::Publish, error))
        })();
        result.map_err(|(phase, error)| CommitFailure {
            phase,
            error,
            cleanup_failed: stage.cleanup().is_err(),
        })
    }

    pub(super) fn stage(&mut self) -> Result<Stage, CommitError> {
        if !self.writable {
            if self.permissions.readonly() {
                return Err(CommitError::Permission(file_refusal(
                    &self.requested,
                    "The target is read-only.",
                )));
            }
            self.original = self.open_same_target(&self.requested, true)?;
            self.writable = true;
        }
        let parent = self.path.parent().expect("a regular file has a parent");
        Stage::create(parent).map_err(|error| self.commit_io("create staging file", error))
    }

    pub(super) fn finalize_stage(
        &self,
        stage: &mut Stage,
        bytes: &[u8],
        write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> Result<(), CommitError> {
        stage.finalize(bytes, Some(self.permissions.clone()), write)
            .map_err(|error| self.commit_io("write staging file", error))
    }

    pub(super) fn publish(self, stage: &mut Stage) -> Result<(PathBuf, Vec<u8>), CommitError> {
        let Self {
            original,
            requested,
            path,
            bytes,
            ..
        } = self;
        // Retain the original handle through the final destination check.
        drop(original);
        stage.replace(&path).map_err(|error| {
            #[cfg(windows)]
            let error = classify_replace_error(&path, error);
            target_io(&requested, "replace target", error)
        })?;
        Ok((path, bytes))
    }

    pub(super) fn recheck(&self) -> Result<(), CommitError> {
        let mut file = self.open_same_target(&self.requested, self.writable)?;
        let mut buffer = [0; 16 * 1024];
        for expected in self.bytes.chunks(buffer.len()) {
            let actual = &mut buffer[..expected.len()];
            match file.read_exact(actual) {
                Ok(()) if actual == expected => {}
                Ok(()) => return Err(self.stale()),
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                    return Err(self.stale());
                }
                Err(error) => return Err(self.commit_io("recheck target bytes", error)),
            }
        }
        if file
            .read(&mut buffer[..1])
            .map_err(|error| self.commit_io("recheck target length", error))?
            != 0
        {
            return Err(self.stale());
        }
        // The open handle could still be readable if the name was replaced
        // during the byte comparison. Check the name again before closing.
        drop(self.open_same_target(&self.requested, self.writable)?);
        Ok(())
    }

    fn open_same_target(&self, requested: &Path, writable: bool) -> Result<File, CommitError> {
        let path = fs::canonicalize(requested)
            .map_err(|error| self.recheck_error("resolve target again", error))?;
        if path != self.path {
            return Err(self.stale());
        }
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| self.recheck_error("inspect target again", error))?;
        if !metadata.is_file() || metadata.permissions() != self.permissions {
            return Err(self.stale());
        }
        let file = open_target(&path, writable)
            .map_err(|error| self.recheck_error("open target again", error))?;
        let (identity, permissions) = attributes(&file)
            .map_err(|error| self.recheck_error("verify target binding", error))?;
        if identity != self.identity || permissions != self.permissions {
            return Err(self.stale());
        }
        Ok(file)
    }

    fn recheck_error(&self, action: &str, error: io::Error) -> CommitError {
        #[cfg(unix)]
        if error.raw_os_error() == Some(libc::ELOOP) {
            return self.stale();
        }
        match error.kind() {
            io::ErrorKind::NotFound
            | io::ErrorKind::NotADirectory
            | io::ErrorKind::IsADirectory
            | io::ErrorKind::InvalidInput => self.stale(),
            _ => self.commit_io(action, error),
        }
    }

    fn stale(&self) -> CommitError {
        changed(&self.requested)
    }

    fn commit_io(&self, action: &str, error: io::Error) -> CommitError {
        target_io(&self.requested, action, error)
    }
}

pub(super) enum DestinationTarget {
    Same(PathBuf),
    Distinct(OpenDestination),
    Hardlink,
}

pub(super) struct OpenDestination {
    requested: PathBuf,
    path: PathBuf,
    file: File,
    attributes: (FileIdentity, Permissions),
}

impl OpenDestination {
    pub(super) fn snapshot(self) -> Result<Snapshot, String> {
        // Read through the handle used for the hardlink check. The writer
        // checks that the destination still resolves to this same identity.
        Snapshot::read_open_file(
            self.requested,
            self.path,
            self.file,
            self.attributes,
            false,
            None,
        )
        .map_err(Into::into)
    }
}

fn resolve(path: &Path, base: Option<&Path>) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err(refusal("\"path\" must name one existing file."));
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !path.is_absolute()
            && matches!(
                path.components().next(),
                Some(Component::RootDir | Component::Prefix(_))
            )
        {
            return Err(file_refusal(
                path,
                "Use a fully qualified Windows path or a path relative to the pinned directory.",
            ));
        }
        if matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::DeviceNS(_) | Prefix::Verbatim(_))
        ) || path.components().any(|part| {
            matches!(part, Component::Normal(name) if name.as_encoded_bytes().contains(&b':'))
        }) {
            return Err(file_refusal(path, "Use a regular Windows file path without a device or stream name."));
        }
    }
    if path.is_absolute() {
        return Ok(path.to_owned());
    }
    let base = base
        .filter(|base| base.is_absolute() && base.is_dir())
        .ok_or_else(|| {
            file_refusal(
                path,
                "No valid pinned directory is available. Use an absolute path.",
            )
        })?;
    Ok(base.join(path))
}

fn open_target(path: &Path, writable: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(writable);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // The canonical path can change after inspection. Avoid following a
        // newly planted final symlink or blocking on a newly planted FIFO.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path)
}

fn attributes(file: &File) -> io::Result<(FileIdentity, Permissions)> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the open target is not a regular file",
        ));
    }
    Ok((file_identity(file, &metadata)?, metadata.permissions()))
}

type FileIdentity = (u64, u128);

#[cfg(unix)]
fn file_identity(_file: &File, metadata: &fs::Metadata) -> io::Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt as _;
    Ok((metadata.dev(), u128::from(metadata.ino())))
}

#[cfg(windows)]
fn file_identity(file: &File, _metadata: &fs::Metadata) -> io::Result<FileIdentity> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandleEx, FILE_ID_INFO,
    };
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the file keeps the handle live and info is writable for the call.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok((
        info.VolumeSerialNumber,
        u128::from_le_bytes(info.FileId.Identifier),
    ))
}

#[cfg(not(any(unix, windows)))]
fn file_identity(_file: &File, _metadata: &fs::Metadata) -> io::Result<FileIdentity> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "target identity is unavailable",
    ))
}

fn changed(path: &Path) -> CommitError {
    CommitError::Changed(file_refusal(
        path,
        "The target changed during the edit. Reread the relevant part before retrying.",
    ))
}

fn target_io(path: &Path, action: &str, error: io::Error) -> CommitError {
    let denied = error.kind() == io::ErrorKind::PermissionDenied;
    let message = io_refusal(path, action, error);
    if denied {
        CommitError::Permission(message)
    } else {
        CommitError::Io(message)
    }
}

fn io_refusal(path: &Path, action: &str, error: io::Error) -> String {
    #[cfg(windows)]
    {
        if sharing_error(&error) {
            return file_refusal(path, &format!("Target is locked. Close handles blocking the edit and retry. Could not {action}."));
        }
    }
    let reason = match error.kind() {
        io::ErrorKind::NotFound => "Missing file or directory. ",
        io::ErrorKind::PermissionDenied => "Permission denied. ",
        _ => "",
    };
    file_refusal(path, &format!("{reason}Could not {action} ({error})."))
}

#[cfg(windows)]
fn sharing_error(error: &io::Error) -> bool {
    use windows_sys::Win32::Foundation::{
        ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE,
    };
    error.raw_os_error().is_some_and(|code| {
        matches!(
            code as u32,
            ERROR_LOCK_VIOLATION | ERROR_SHARING_VIOLATION | ERROR_USER_MAPPED_FILE
        )
    })
}

#[cfg(windows)]
fn classify_replace_error(path: &Path, error: io::Error) -> io::Error {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_OPEN_REPARSE_POINT};
    // Windows can report ACCESS_DENIED from rename when another handle
    // withholds share-delete. A DELETE-access open distinguishes that case
    // from a permission refusal. It does not modify the target.
    if error.kind() == io::ErrorKind::PermissionDenied {
        if let Err(probe) = OpenOptions::new()
            .access_mode(DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            if sharing_error(&probe) {
                return probe;
            }
        }
    }
    error
}

pub(super) struct Stage {
    path: PathBuf,
    file: File,
    owned_name: bool,
    #[cfg(unix)]
    directory: Option<File>,
}

impl Stage {
    fn create(parent: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        crate::temp::private_file_mode(&mut options);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE;
            // Keep the identity live through rename while denying data
            // opens by other handles.
            options.share_mode(FILE_SHARE_DELETE);
        }
        Self::create_with(parent, |path| options.open(path))
    }

    fn create_with(
        parent: &Path,
        mut open: impl FnMut(&Path) -> io::Result<File>,
    ) -> io::Result<Self> {
        loop {
            let path = parent.join(format!(".gev-edit-{}.tmp", crate::temp::unique_suffix()));
            match open(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file,
                        owned_name: true,
                        #[cfg(unix)]
                        directory: None,
                    })
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn finalize(
        &mut self,
        bytes: &[u8],
        permissions: Option<Permissions>,
        write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        write(&mut self.file, bytes)?;
        if let Some(permissions) = permissions {
            self.file.set_permissions(permissions)?;
        }
        self.file.flush()
    }

    fn check_binding(&self) -> io::Result<()> {
        #[cfg(unix)]
        let named_identity = if let Some(dir) = &self.directory {
            let name = self.path.file_name().expect("a stage has a leaf name");
            let stat = stat_at(dir, name)?;
            if stat.st_mode & libc::S_IFMT != libc::S_IFREG {
                return Err(io::Error::other(
                    "the staging name is no longer a regular file",
                ));
            }
            (stat.st_dev as u64, stat.st_ino as u128)
        } else {
            let metadata = fs::symlink_metadata(&self.path)?;
            if !metadata.is_file() {
                return Err(io::Error::other(
                    "the staging name is no longer a regular file",
                ));
            }
            file_identity(&self.file, &metadata)?
        };
        #[cfg(windows)]
        let named_identity = {
            use std::os::windows::fs::OpenOptionsExt as _;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            };
            let file = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&self.path)?;
            attributes(&file)?.0
        };
        #[cfg(not(any(unix, windows)))]
        let named_identity = attributes(&open_target(&self.path, false)?)?.0;
        if named_identity != attributes(&self.file)?.0 {
            return Err(io::Error::other(
                "the staging name no longer refers to the staged file",
            ));
        }
        Ok(())
    }

    fn replace(&mut self, target: &Path) -> io::Result<()> {
        self.check_binding()?;
        fs::rename(&self.path, target)?;
        self.owned_name = false;
        Ok(())
    }

    pub(super) fn cleanup(&mut self) -> io::Result<()> {
        if !std::mem::take(&mut self.owned_name) {
            return Ok(());
        }
        match self.check_binding().and_then(|()| self.unlink_owned_name()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn unlink_owned_name(&self) -> io::Result<()> {
        #[cfg(unix)]
        if let Some(dir) = &self.directory {
            use std::os::fd::AsRawFd as _;
            let name = unix_name(self.path.file_name().expect("a stage has a leaf name"))?;
            // SAFETY: the directory and NUL-terminated leaf are live.
            return unix_result(unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) });
        }
        fs::remove_file(&self.path)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

#[cfg(unix)]
fn unix_name(name: &std::ffi::OsStr) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt as _;
    std::ffi::CString::new(name.as_bytes()).map_err(Into::into)
}

#[cfg(unix)]
fn unix_result(result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn stat_at(dir: &File, name: &std::ffi::OsStr) -> io::Result<libc::stat> {
    use std::os::fd::AsRawFd as _;
    let name = unix_name(name)?;
    let mut stat = std::mem::MaybeUninit::uninit();
    // SAFETY: the directory, leaf and output buffer are valid for fstatat.
    unsafe {
        unix_result(libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        ))?;
        Ok(stat.assume_init())
    }
}

#[cfg(windows)]
fn local_rename_volume(file: &File) -> bool {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, VOLUME_NAME_GUID,
    };
    let handle = file.as_raw_handle();
    let mut filesystem = [0u16; 16];
    // SAFETY: the handle is live and the filesystem buffer is writable.
    // A volume GUID must be available for the actual handle, which also
    // checks paths redirected to a remote volume through a mount or alias.
    unsafe {
        GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, VOLUME_NAME_GUID) != 0
            && GetVolumeInformationByHandleW(
                handle,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                filesystem.as_mut_ptr(),
                filesystem.len() as u32,
            ) != 0
            && filesystem[..5].iter().copied().eq("NTFS\0".encode_utf16())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn local_rename_volume(file: &File) -> bool {
    use std::os::fd::AsRawFd as _;
    // SAFETY: the handle is live and the output buffer is writable.
    let mut stats: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatfs(file.as_raw_fd(), &mut stats) } != 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        // ext, tmpfs, btrfs, XFS. Exclude stacked/remote filesystems whose
        // backing store can make a failed rename result ambiguous.
        matches!(
            stats.f_type as u32,
            0xef53 | 0x01021994 | 0x9123683e | 0x58465342
        )
    }
    #[cfg(target_os = "macos")]
    {
        stats.f_flags as libc::c_int & libc::MNT_LOCAL != 0
            && stats
                .f_fstypename
                .iter()
                .copied()
                .take(5)
                .eq([97, 112, 102, 115, 0])
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn local_rename_volume(_file: &File) -> bool {
    false
}
