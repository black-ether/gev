//! Resolve the target and replace its contents through an owned staging file.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use super::diagnostic::{file_refusal, refusal};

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
    Changed(String),
}

impl From<CommitError> for String {
    fn from(error: CommitError) -> Self {
        match error {
            CommitError::Io(message) | CommitError::Changed(message) => message,
        }
    }
}

impl Snapshot {
    pub(super) fn read(path: &str, base: Option<&Path>) -> Result<Self, String> {
        Self::read_with_access(path, base, true)
    }

    pub(super) fn read_only(path: &str, base: Option<&Path>) -> Result<Self, String> {
        Self::read_with_access(path, base, false)
    }

    fn read_with_access(path: &str, base: Option<&Path>, writable: bool) -> Result<Self, String> {
        let requested = resolve(Path::new(path), base)?;
        let path = fs::canonicalize(&requested)
            .map_err(|error| io_refusal(&requested, "resolve target", error))?;
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| io_refusal(&requested, "inspect target", error))?;
        if metadata.is_dir() {
            return Err(file_refusal(
                &requested,
                "The target is a directory. Name an existing regular file.",
            ));
        }
        if !metadata.is_file() {
            return Err(file_refusal(
                &requested,
                "The target must be a regular file.",
            ));
        }
        if writable && metadata.permissions().readonly() {
            return Err(file_refusal(&requested, "The target is read-only."));
        }
        let file = open_target(&path, writable).map_err(|error| {
            let action = if writable { "open target for editing" } else { "open target for reading" };
            io_refusal(&requested, action, error)
        })?;
        let (identity, permissions) = attributes(&file)
            .map_err(|error| io_refusal(&requested, "inspect open target", error))?;
        if writable && permissions.readonly() {
            return Err(file_refusal(&requested, "The target is read-only."));
        }
        Self::read_open_file(requested, path, file, (identity, permissions), writable)
    }

    fn read_open_file(
        requested: PathBuf,
        path: PathBuf,
        mut file: File,
        (identity, permissions): (FileIdentity, Permissions),
        writable: bool,
    ) -> Result<Self, String> {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|error| io_refusal(&requested, "read target", error))?;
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
        mut self,
        bytes: &[u8],
        guard: Option<CommitGuard<'_>>,
        write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
        before_recheck: impl FnOnce(),
    ) -> Result<(PathBuf, Vec<u8>), CommitError> {
        if !self.writable {
            if self.permissions.readonly() {
                return Err(CommitError::Io(file_refusal(&self.requested, "The target is read-only.")));
            }
            self.original = self.open_same_target(&self.requested, true)?;
            self.writable = true;
        }
        let parent = self.path.parent().expect("a regular file has a parent");
        let (stage, mut file) =
            Stage::create(parent).map_err(|error| self.commit_io("create staging file", error))?;
        write(&mut file, bytes)
            .and_then(|()| file.set_permissions(self.permissions.clone()))
            .and_then(|()| file.flush())
            .map_err(|error| self.commit_io("write staging file", error))?;
        drop(file);

        before_recheck();
        if let Some(CommitGuard::CopySource(source)) = guard {
            source.recheck()?;
        }
        self.recheck()?;
        if let Some(CommitGuard::Alias(alias)) = guard {
            if alias != self.requested {
                drop(self.open_same_target(alias, true)?);
            }
        }
        let Self {
            original,
            requested,
            path,
            bytes,
            ..
        } = self;
        // Keep the original identity alive through the check, even if a
        // writer unlinks it. Close our final handle before replacing on Windows.
        drop(original);
        stage.replace(&path).map_err(|error| {
            #[cfg(windows)]
            let error = classify_replace_error(&path, error);
            CommitError::Io(io_refusal(&requested, "replace target", error))
        })?;
        Ok((path, bytes))
    }

    fn recheck(&self) -> Result<(), CommitError> {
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
        CommitError::Changed(file_refusal(
            &self.requested,
            "The target changed during the edit. Reread the relevant part before retrying.",
        ))
    }

    fn commit_io(&self, action: &str, error: io::Error) -> CommitError {
        CommitError::Io(io_refusal(&self.requested, action, error))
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
        Snapshot::read_open_file(self.requested, self.path, self.file, self.attributes, false)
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

struct Stage {
    path: PathBuf,
    committed: bool,
}

impl Stage {
    fn create(parent: &Path) -> io::Result<(Self, File)> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        crate::temp::private_file_mode(&mut options);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            options.share_mode(0);
        }
        loop {
            let path = parent.join(format!(".gev-edit-{}.tmp", crate::temp::unique_suffix()));
            match options.open(&path) {
                Ok(file) => {
                    return Ok((
                        Self {
                            path,
                            committed: false,
                        },
                        file,
                    ))
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn replace(mut self, target: &Path) -> io::Result<()> {
        fs::rename(&self.path, target)?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.path);
        }
    }
}
