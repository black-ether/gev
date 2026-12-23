use super::*;
use crate::gevcard::winacl::RecordingAcl;
use std::ffi::OsStr;
use std::os::windows::{
    ffi::OsStrExt,
    io::{AsRawHandle, FromRawHandle, IntoRawHandle},
};
use std::path::Prefix;
use std::ptr::{null, null_mut};
use windows_sys::{
    Wdk::{Foundation::OBJECT_ATTRIBUTES, Storage::FileSystem as nt},
    Win32::{Foundation::*, Storage::FileSystem::*},
};

pub(super) struct Root {
    acl: RecordingAcl,
    parents: Vec<File>,
    volume: u32,
}

fn valid(name: &OsStr) -> bool {
    let Some(s) = name.to_str() else { return false };
    if s.is_empty()
        || s.ends_with([' ', '.'])
        || s.contains(['~', ':', '*', '?', '"', '<', '>', '|', '/', '\\'])
        || s.chars().any(char::is_control)
        || s.encode_utf16().count() > 255
    {
        return false;
    }
    let stem = s.split('.').next().unwrap().trim_end().to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) {
        return false;
    }
    !((stem.starts_with("LPT") || stem.starts_with("COM"))
        && stem.chars().count() == 4
        && stem.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c)))
}

impl Root {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let Some(Component::Prefix(p)) = path.components().next() else {
            return Err(DENIED.into());
        };
        let Prefix::Disk(letter) = p.kind() else {
            return Err(DENIED.into());
        };
        let root = [letter as u16, 58, 92, 0];
        let acl = RecordingAcl::new()?;
        unsafe {
            let raw = CreateFileW(
                root.as_ptr(),
                FILE_GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            );
            if raw == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let file = File::from_raw_handle(raw);
            let mut fs = [0u16; 16];
            let mut volume = 0;
            let mut guid = [0u16; 64];
            // Reject redirected drives, SUBST subtrees and unsupported volumes.
            if GetDriveTypeW(root.as_ptr()) != 3
                || GetFinalPathNameByHandleW(raw, guid.as_mut_ptr(), 64, VOLUME_NAME_GUID) != 49
                || guid[48] != 92
                || GetVolumeInformationByHandleW(
                    raw,
                    null_mut(),
                    0,
                    &mut volume,
                    null_mut(),
                    null_mut(),
                    fs.as_mut_ptr(),
                    16,
                ) == 0
                || !fs[..5].iter().copied().eq("NTFS\0".encode_utf16())
            {
                return Err(DENIED.into());
            }
            let this = Self {
                acl,
                parents: vec![file],
                volume,
            };
            this.verify(this.parent(), true, false, true)?;
            Ok(this)
        }
    }
    pub(super) fn parent(&self) -> &File {
        self.parents.last().unwrap()
    }
    pub(super) fn descend(&mut self, name: &OsStr, fresh: bool) -> io::Result<()> {
        let child = self.child(self.parent(), name, true, fresh)?;
        self.parents.push(child);
        Ok(())
    }
    pub(super) fn create(&self, parent: &File, name: &str, dir: bool) -> io::Result<File> {
        self.child(parent, name.as_ref(), dir, true)
    }
    fn child(&self, parent: &File, name: &OsStr, dir: bool, fresh: bool) -> io::Result<File> {
        if !valid(name) {
            return Err(DENIED.into());
        }
        let mut wide: Vec<_> = name.encode_wide().collect();
        let n = (wide.len() * 2) as u16;
        let mut component = UNICODE_STRING {
            Length: n,
            MaximumLength: n,
            Buffer: wide.as_mut_ptr(),
        };
        // RootDirectory stays open without delete sharing. The component,
        // descriptor and IO_STATUS_BLOCK live through this synchronous call.
        let attr = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent.as_raw_handle(),
            ObjectName: &mut component,
            Attributes: 64, // OBJ_CASE_INSENSITIVE, no inheritance
            SecurityDescriptor: self.acl.descriptor().cast(),
            ..Default::default()
        };
        let mut raw = null_mut();
        let mut status = Default::default();
        let options = nt::FILE_OPEN_REPARSE_POINT
            | nt::FILE_SYNCHRONOUS_IO_NONALERT
            | if dir {
                nt::FILE_DIRECTORY_FILE
            } else {
                nt::FILE_NON_DIRECTORY_FILE
            };
        let access = FILE_GENERIC_READ | if dir { 0 } else { FILE_GENERIC_WRITE };
        let share = FILE_SHARE_READ | if dir { FILE_SHARE_WRITE } else { 0 };
        let disposition = if fresh {
            nt::FILE_CREATE
        } else {
            nt::FILE_OPEN_IF
        };
        unsafe {
            if nt::NtCreateFile(
                &mut raw,
                access,
                &attr,
                &mut status,
                null(),
                0,
                share,
                disposition,
                options,
                null(),
                0,
            ) != 0
            {
                return Err(DENIED.into());
            }
            let file = File::from_raw_handle(raw);
            self.verify(&file, dir, fresh || status.Information == 2, false)?;
            Ok(file)
        }
    }
    fn verify(&self, file: &File, dir: bool, fresh: bool, anchor: bool) -> io::Result<()> {
        let h = file.as_raw_handle();
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        let mut flags = 0;
        unsafe {
            if GetHandleInformation(h, &mut flags) == 0
                || flags & HANDLE_FLAG_INHERIT != 0
                || GetFileType(h) != FILE_TYPE_DISK
                || GetFileInformationByHandle(h, &mut info) == 0
                || info.dwVolumeSerialNumber != self.volume
                || info.nFileIndexHigh | info.nFileIndexLow == 0
                || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
                || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != dir
                || (!dir && info.nNumberOfLinks != 1)
                || !self.acl.verifies(h, fresh, anchor)
            {
                return Err(DENIED.into());
            }
        }
        Ok(())
    }
}

pub(super) fn close(file: File) -> io::Result<()> {
    if unsafe { CloseHandle(file.into_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
