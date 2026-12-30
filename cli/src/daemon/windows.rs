use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    LocalFree, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, ERROR_SEM_TIMEOUT, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenLogonSid, SECURITY_ATTRIBUTES, TOKEN_GROUPS, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    FILE_READ_DATA, FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT, SYNCHRONIZE,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, WaitNamedPipeW,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};

fn take_handle(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: callers pass an owned, newly opened Win32 handle.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}

struct Local(*mut std::ffi::c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: the security conversion functions return LocalAlloc storage.
        unsafe { LocalFree(self.0) };
    }
}

fn logon_sid(process: HANDLE) -> io::Result<String> {
    let mut token = null_mut();
    let mut size = 0;
    // SAFETY: process is a live process handle or the current-process pseudo-handle.
    let token = unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        take_handle(token)?
    };
    let token = token.as_raw_handle();
    // SAFETY: the first query asks for length. The second uses aligned writable
    // storage for the TOKEN_GROUPS header and the returned SID.
    unsafe { GetTokenInformation(token, TokenLogonSid, null_mut(), 0, &mut size) };
    if (size as usize) < std::mem::size_of::<TOKEN_GROUPS>() {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
    let mut wide = null_mut();
    unsafe {
        if GetTokenInformation(
            token,
            TokenLogonSid,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let groups = &*buffer.as_ptr().cast::<TOKEN_GROUPS>();
        if groups.GroupCount != 1 || ConvertSidToStringSidW(groups.Groups[0].Sid, &mut wide) == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cannot resolve process logon SID",
            ));
        }
        let _wide_guard = Local(wide.cast());
        let len = (0..).take_while(|index| *wide.add(*index) != 0).count();
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            wide, len,
        )))
    }
}

fn endpoint(key: &str) -> io::Result<(Vec<u16>, String)> {
    // SAFETY: the pseudo-handle does not require closing.
    let sid = logon_sid(unsafe { GetCurrentProcess() })?;
    let name = wide(&format!(r"\\.\pipe\gev-ai-{sid}-{key}"));
    Ok((name, sid))
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

pub(super) fn connect(key: &str) -> io::Result<Stream> {
    let (name, sid) = endpoint(key)?;
    let open = || {
        // SAFETY: the path is terminated. Identification-level SQOS prevents
        // the server from using the client's token to perform actions.
        take_handle(unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_READ_DATA | FILE_WRITE_DATA | SYNCHRONIZE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            )
        })
    };
    let pipe = match open() {
        Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
            // SAFETY: the name is terminated and retained for the call.
            if unsafe { WaitNamedPipeW(name.as_ptr(), 1000) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                open()
            }
        }
        other => other,
    }
    .map_err(|error| match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_PIPE_BUSY | ERROR_SEM_TIMEOUT) => {
            io::Error::new(io::ErrorKind::WouldBlock, "AI daemon is busy")
        }
        _ => error,
    })?;
    // Post-connect failures must not look like a missing pipe.
    let peer_error = |error: io::Error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(io::ErrorKind::ConnectionAborted, error)
        } else {
            error
        }
    };
    let mut pid = 0;
    // SAFETY: pipe is connected and pid points to writable storage.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        return Err(peer_error(io::Error::last_os_error()));
    }
    // SAFETY: this is a read-only process query, with an owned result.
    let server = take_handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })
        .map_err(peer_error)?;
    if logon_sid(server.as_raw_handle()).map_err(peer_error)? != sid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "AI daemon belongs to another logon",
        ));
    }
    Ok(Stream::new(pipe))
}

pub(super) struct Listener {
    name: Vec<u16>,
    descriptor: Local,
    pending: OwnedHandle,
}

impl Listener {
    pub(super) fn bind(key: &str) -> io::Result<Self> {
        let (name, sid) = endpoint(key)?;
        let acl = wide(&format!("D:P(A;;GA;;;{sid})"));
        let mut raw = null_mut();
        // SAFETY: acl is terminated and raw is a writable pointer slot.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                acl.as_ptr(),
                SDDL_REVISION_1,
                &mut raw,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let descriptor = Local(raw);
        let pending = Self::instance(&name, &descriptor, true).map_err(|error| {
            // First-instance creation failing with
            // access denied means another daemon holds
            // this pipe name: name that, matching the
            // Unix message (PG3 G7 S7).
            if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                io::Error::new(io::ErrorKind::AddrInUse, super::ALREADY_RUNNING)
            } else {
                error
            }
        })?;
        Ok(Self {
            name,
            descriptor,
            pending,
        })
    }

    fn instance(name: &[u16], descriptor: &Local, first: bool) -> io::Result<OwnedHandle> {
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        let first = if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
        // SAFETY: name is terminated and attributes borrows a live security descriptor.
        take_handle(unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
                PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                1000,
                &attributes,
            )
        })
    }

    pub(super) fn accept(&mut self) -> io::Result<Stream> {
        loop {
            let handle = self.pending.as_raw_handle();
            // SAFETY: an exclusively owned listening handle and live OVERLAPPED state.
            let result = overlapped(handle, u32::MAX, |operation, _| unsafe {
                ConnectNamedPipe(handle, operation)
            });
            let next = Self::instance(&self.name, &self.descriptor, false)?;
            let connected = std::mem::replace(&mut self.pending, next);
            match result {
                Ok(_) => return Ok(Stream::new(connected)),
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => {
                    return Ok(Stream::new(connected));
                }
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_NOT_CONNECTED as i32) => {}
                Err(error) => return Err(error),
            }
        }
    }
}

fn overlapped(
    handle: HANDLE,
    timeout: u32,
    start: impl FnOnce(*mut OVERLAPPED, *mut u32) -> i32,
) -> io::Result<usize> {
    // SAFETY: an unnamed, initially unsignaled manual-reset event.
    let event = take_handle(unsafe { CreateEventW(null(), 1, 0, null()) })?;
    let mut operation = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..OVERLAPPED::default()
    };
    let mut count = 0;
    if start(&mut operation, &mut count) != 0 {
        return Ok(count as usize);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
        return Err(error);
    }
    // SAFETY: keep the event, operation and caller's buffer alive until the
    // kernel completes the I/O, including after requesting cancellation.
    unsafe {
        if GetOverlappedResultEx(handle, &operation, &mut count, timeout, 0) != 0 {
            return Ok(count as usize);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(WAIT_TIMEOUT as i32) {
            CancelIoEx(handle, &operation);
            if GetOverlappedResult(handle, &operation, &mut count, 1) != 0 {
                return Ok(count as usize);
            }
            return Err(io::ErrorKind::TimedOut.into());
        }
        Err(error)
    }
}

pub(super) struct Stream {
    pipe: OwnedHandle,
    read_ms: u32,
    write_ms: u32,
}

impl Stream {
    fn new(pipe: OwnedHandle) -> Self {
        Self {
            pipe,
            read_ms: u32::MAX,
            write_ms: u32::MAX,
        }
    }

    pub(super) fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            pipe: self.pipe.try_clone()?,
            read_ms: self.read_ms,
            write_ms: self.write_ms,
        })
    }

    pub(super) fn set_read_timeout(&mut self, value: Option<Duration>) -> io::Result<()> {
        self.read_ms = timeout_ms(value);
        Ok(())
    }

    pub(super) fn set_write_timeout(&mut self, value: Option<Duration>) -> io::Result<()> {
        self.write_ms = timeout_ms(value);
        Ok(())
    }
}

fn timeout_ms(value: Option<Duration>) -> u32 {
    value.map_or(u32::MAX, |time| {
        time.as_millis().clamp(1, u128::from(u32::MAX - 1)) as u32
    })
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let handle = self.pipe.as_raw_handle();
        // SAFETY: overlapped waits for completion before the borrowed buffer is released.
        let result = overlapped(handle, self.read_ms, |operation, count| unsafe {
            ReadFile(
                handle,
                buffer.as_mut_ptr(),
                buffer.len().min(u32::MAX as usize) as u32,
                count,
                operation,
            )
        });
        match result {
            Err(error) if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
            other => other,
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let handle = self.pipe.as_raw_handle();
        // SAFETY: overlapped waits for completion before the borrowed buffer is released.
        overlapped(handle, self.write_ms, |operation, count| unsafe {
            WriteFile(
                handle,
                buffer.as_ptr(),
                buffer.len().min(u32::MAX as usize) as u32,
                count,
                operation,
            )
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
