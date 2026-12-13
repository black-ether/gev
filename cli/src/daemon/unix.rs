use std::fs::{self, DirBuilder, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gev_ai::persist::{acquire_open_lock_guard, LockGuard, PersistError};

pub(super) type Stream = UnixStream;

fn private_dir(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() && meta.uid() == uid() && meta.mode() & 0o777 == 0o700 {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unsafe AI daemon runtime directory",
        ))
    }
}

fn uid() -> u32 {
    // SAFETY: geteuid has no arguments or preconditions.
    unsafe { libc::geteuid() }
}

fn endpoint(key: &str, create: bool) -> io::Result<PathBuf> {
    let subdir = format!("gev-ai-{}", uid());
    let socket = format!("{key}.sock");
    let root = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| {
            path.is_absolute()
                && private_dir(path).is_ok()
                && path.join(&subdir).join(&socket).as_os_str().len() < 104
        })
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let dir = root.join(subdir);
    if create {
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    private_dir(&dir)?;
    Ok(dir.join(socket))
}

fn check_peer(stream: &UnixStream) -> io::Result<()> {
    let fd = stream.as_raw_fd();
    #[cfg(target_os = "linux")]
    let (result, peer_uid) = {
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of_val(&cred) as libc::socklen_t;
        // SAFETY: both output pointers refer to initialized, correctly sized storage.
        let result = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        (result, cred.uid)
    };
    #[cfg(target_os = "macos")]
    let (result, peer_uid) = {
        let (mut peer_uid, mut peer_gid) = (0, 0);
        // SAFETY: fd is a connected Unix socket and both outputs are valid.
        let result = unsafe { libc::getpeereid(fd, &mut peer_uid, &mut peer_gid) };
        (result, peer_uid)
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if peer_uid != uid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "AI daemon peer belongs to another user",
        ));
    }
    Ok(())
}

pub(super) fn connect(key: &str) -> io::Result<Stream> {
    let stream = UnixStream::connect(endpoint(key, false)?)?;
    check_peer(&stream)?;
    Ok(stream)
}

pub(super) struct Listener {
    listener: UnixListener,
    path: PathBuf,
    _lock: LockGuard,
}

impl Listener {
    pub(super) fn bind(key: &str) -> io::Result<Self> {
        let path = endpoint(key, true)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        let meta = lock.metadata()?;
        if !meta.is_file() || meta.uid() != uid() || meta.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unsafe AI daemon lock",
            ));
        }
        let lock = acquire_open_lock_guard(lock, Duration::ZERO).map_err(|error| {
            // Contention means another daemon holds this
            // config root's endpoint: name that, not the
            // generic file-lock text (PG3 G7 S7). Other
            // lock failures keep their own text.
            if matches!(error, PersistError::LockContended) {
                io::Error::new(io::ErrorKind::AddrInUse, super::ALREADY_RUNNING)
            } else {
                io::Error::new(io::ErrorKind::AddrInUse, error.to_string())
            }
        })?;
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_socket() && meta.uid() == uid() => {
                fs::remove_file(&path)?;
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "AI daemon endpoint is not an owned socket",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(&path)?;
        Ok(Self {
            listener,
            path,
            _lock: lock,
        })
    }

    pub(super) fn accept(&mut self) -> io::Result<Stream> {
        loop {
            let (stream, _) = self.listener.accept()?;
            if check_peer(&stream).is_ok() {
                return Ok(stream);
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
