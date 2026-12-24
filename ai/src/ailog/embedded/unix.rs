use super::*;
use std::ffi::{CString, OsStr};
use std::os::unix::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
    io::{AsRawFd, FromRawFd, IntoRawFd},
};

pub(super) struct Root(File);
const DIR: i32 = libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC;

fn verify(file: &File, fresh: bool, dir: bool) -> io::Result<()> {
    let m = file.metadata()?;
    let user = unsafe { libc::geteuid() };
    if m.is_dir() != dir
        || (!dir && (!m.is_file() || m.nlink() != 1))
        || (m.uid() != user && (fresh || m.uid() != 0))
        || (fresh && m.mode() & 0o7777 != if dir { 0o700 } else { 0o600 })
        || (!fresh && m.mode() & 0o022 != 0 && m.mode() & 0o1000 == 0)
    {
        return Err(DENIED.into());
    }
    // Require known local permission and exclusive-create semantics.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    return Err(DENIED.into());
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    unsafe {
        let mut fs = std::mem::zeroed();
        if libc::fstatfs(file.as_raw_fd(), &mut fs) != 0 {
            return Err(io::Error::last_os_error());
        }
        #[cfg(target_os = "linux")]
        if !matches!(
            fs.f_type as u32,
            0xef53 | 0x01021994 | 0x9123683e | 0x58465342 | 0x794c7630
        ) {
            return Err(DENIED.into());
        }
        #[cfg(target_os = "macos")]
        if fs.f_flags as libc::c_int & libc::MNT_LOCAL == 0
            || fs.f_flags as libc::c_int & libc::MNT_IGNORE_OWNERSHIP != 0
        {
            return Err(DENIED.into());
        }
    }
    Ok(())
}

impl Root {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        if path.as_os_str().as_bytes().starts_with(b"//") {
            return Err(DENIED.into());
        }
        let root = File::options().read(true).custom_flags(DIR).open("/")?;
        verify(&root, false, true)?;
        Ok(Self(root))
    }
    pub(super) fn parent(&self) -> &File {
        &self.0
    }
    pub(super) fn descend(&mut self, name: &OsStr, fresh: bool) -> io::Result<()> {
        self.0 = child(&self.0, name, true, fresh)?;
        Ok(())
    }
    pub(super) fn create(&self, parent: &File, name: &str, dir: bool) -> io::Result<File> {
        child(parent, name.as_ref(), dir, true)
    }
}

fn child(parent: &File, name: &OsStr, dir: bool, exclusive: bool) -> io::Result<File> {
    let name = CString::new(name.as_bytes())?;
    let fd = parent.as_raw_fd();
    // Every lookup is one component beneath a verified, pinned directory.
    unsafe {
        let mut fresh = true;
        if dir && libc::mkdirat(fd, name.as_ptr(), 0o700) != 0 {
            let e = io::Error::last_os_error();
            if exclusive || e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e);
            }
            fresh = false;
        }
        let flags = if dir {
            DIR
        } else {
            libc::O_WRONLY | libc::O_EXCL | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC
        };
        let raw = libc::openat(fd, name.as_ptr(), flags, 0o600 as libc::c_uint);
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = File::from_raw_fd(raw);
        verify(&file, fresh, dir)?;
        let mut info = std::mem::zeroed();
        if libc::fstatat(fd, name.as_ptr(), &mut info, libc::AT_SYMLINK_NOFOLLOW) != 0 {
            return Err(io::Error::last_os_error());
        }
        let m = file.metadata()?;
        if (m.dev(), m.ino()) != (info.st_dev as u64, info.st_ino as u64) {
            return Err(DENIED.into());
        }
        Ok(file)
    }
}

pub(super) fn close(file: File) -> io::Result<()> {
    if unsafe { libc::close(file.into_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
