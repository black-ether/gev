//! Ordinary host launches own disposable handles, independently of executor custody.
use super::{encode_command_line, encode_environment, Child, ChildStderr, ChildStdout, LaunchSpec};
use crate::launch::{Console, Stdio};
use std::fs::OpenOptions;
use std::io;
use std::mem::{size_of, size_of_val};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use windows_sys::Win32::Foundation::{
    DuplicateHandle, DUPLICATE_SAME_ACCESS, ERROR_INSUFFICIENT_BUFFER, HANDLE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess,
    InitializeProcThreadAttributeList, UpdateProcThreadAttribute, CREATE_NO_WINDOW,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
};

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// The list borrows the value array until deletion. Neither heap allocation
// moves when this owner is returned. Only successful initialization arms Drop.
struct Attributes {
    storage: Vec<u128>,
    handles: Vec<HANDLE>,
}

impl Attributes {
    fn new(handles: Vec<HANDLE>) -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: null sizing probe, followed by an allocation rounded up
        // to whole 16-byte words for Win32 heap alignment.
        let sized = unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut bytes) };
        let error = io::Error::last_os_error();
        if sized != 0
            || bytes == 0
            || error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32)
        {
            return Err(error);
        }
        let mut storage = vec![0u128; bytes.div_ceil(size_of::<u128>())];
        let list = storage.as_mut_ptr().cast();
        // SAFETY: list has the required size and alignment and is never resized.
        check(unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut bytes) })?;
        let owner = Self { storage, handles };
        // SAFETY: one initialized slot and a nonempty, stable array of real
        // inheritable duplicates, kept alive by the caller until deletion.
        check(unsafe {
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                owner.handles.as_ptr().cast(),
                size_of_val(owner.handles.as_slice()),
                ptr::null_mut(),
                ptr::null(),
            )
        })?;
        Ok(owner)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: both allocations are live until this destructor returns.
        unsafe { DeleteProcThreadAttributeList(self.storage.as_mut_ptr().cast()) }
    }
}

// Prepare every ordinary endpoint before opening the inheritance window.
fn prepare(
    policy: Stdio,
    input: bool,
) -> io::Result<(Option<OwnedHandle>, Option<io::PipeReader>)> {
    let endpoint = match policy {
        Stdio::Inherit => return Ok((None, None)),
        Stdio::Null => OpenOptions::new()
            .read(input)
            .write(!input)
            .open(r"\\.\NUL")?
            .into(),
        Stdio::Pipe => {
            let (read, write) = io::pipe()?;
            if !input {
                return Ok((Some(write.into()), Some(read)));
            }
            // No stdin writer in LaunchSpec's child API. Supply a real
            // pipe with its writer already closed, so reads observe EOF.
            drop(write);
            read.into()
        }
    };
    Ok((Some(endpoint), None))
}

fn duplicate(
    source: Option<OwnedHandle>,
    inherited: impl FnOnce() -> HANDLE,
) -> io::Result<Option<OwnedHandle>> {
    let raw = source
        .as_ref()
        .map_or_else(inherited, AsRawHandle::as_raw_handle);
    // AsRawHandle gives null for unavailable parent stdio (e.g. GUI hosts).
    if raw.is_null() {
        return Ok(None);
    }
    let mut copy = ptr::null_mut();
    // SAFETY: borrow the parent's stream or our still-owned endpoint. No
    // source is closed by DuplicateHandle, and only the new copy inherits.
    unsafe {
        let process = GetCurrentProcess();
        check(DuplicateHandle(
            process,
            raw,
            process,
            &mut copy,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        ))?;
        Ok(Some(OwnedHandle::from_raw_handle(copy)))
    }
}

// Command removes a verbatim cwd prefix only when Windows resolves the
// shorter spelling unchanged. Never apply this to the selected application.
fn working_directory(path: std::path::PathBuf) -> io::Result<Vec<u16>> {
    use windows_sys::Win32::Storage::FileSystem::GetFullPathNameW;
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(invalid("launch working directory contains NUL".into()));
    }
    wide.push(0);
    let candidate = if path
        .as_os_str()
        .as_encoded_bytes()
        .starts_with(br"\\?\UNC\")
    {
        let mut unc = wide[6..].to_vec();
        unc[0] = b'\\' as u16;
        unc
    } else if path.as_os_str().as_encoded_bytes().starts_with(br"\\?\") {
        wide[4..].to_vec()
    } else {
        return Ok(wide);
    };
    let mut full = vec![0; candidate.len()];
    // SAFETY: NUL-terminated input, exact writable capacity including NUL.
    let len = unsafe {
        GetFullPathNameW(
            candidate.as_ptr(),
            full.len() as u32,
            full.as_mut_ptr(),
            ptr::null_mut(),
        )
    };
    if len > 0 && len as usize + 1 == candidate.len() && full == candidate {
        return Ok(candidate);
    }
    Ok(wide)
}

/// Start the already-selected application without shell or path resolution.
pub fn launch(spec: LaunchSpec) -> io::Result<Child> {
    launch_observed(
        spec,
        #[cfg(test)]
        |_| Ok(()),
    )
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

pub(crate) fn launch_observed(
    spec: LaunchSpec,
    #[cfg(test)] before_create: impl FnOnce(&[HANDLE]) -> io::Result<()>,
) -> io::Result<Child> {
    let mut line = encode_command_line(&spec.program, &spec.args).map_err(invalid)?;
    let app: Vec<u16> = spec.program.as_os_str().encode_wide().chain([0]).collect();
    let env = encode_environment(&spec.env).map_err(invalid)?;
    let cwd = spec.cwd.map(working_directory).transpose()?;

    let (input, _) = prepare(spec.stdin, true)?;
    let (output, stdout) = prepare(spec.stdout, false)?;
    let (error, stderr) = prepare(spec.stderr, false)?;
    let copies = [
        duplicate(input, || io::stdin().as_raw_handle())?,
        duplicate(output, || io::stdout().as_raw_handle())?,
        duplicate(error, || io::stderr().as_raw_handle())?,
    ];
    let [stdin_raw, stdout_raw, stderr_raw] = copies.each_ref().map(|h| {
        h.as_ref()
            .map_or(ptr::null_mut(), AsRawHandle::as_raw_handle)
    });
    let handles: Vec<_> = copies
        .iter()
        .flatten()
        .map(AsRawHandle::as_raw_handle)
        .collect();
    let mut attributes = if handles.is_empty() {
        None
    } else {
        Some(Attributes::new(handles)?)
    };
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = stdin_raw;
    startup.StartupInfo.hStdOutput = stdout_raw;
    startup.StartupInfo.hStdError = stderr_raw;
    if let Some(list) = &mut attributes {
        startup.lpAttributeList = list.storage.as_mut_ptr().cast();
    }
    let mut flags = CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
    if spec.console == Console::Hidden {
        flags |= CREATE_NO_WINDOW;
    }
    let mut info = PROCESS_INFORMATION::default();
    #[cfg(test)]
    before_create(attributes.as_ref().map_or(&[], |a| a.handles.as_slice()))?;
    // SAFETY: app and cwd are terminated, line is mutable, and the Unicode
    // block, list, and all listed handles remain live throughout the call.
    // On failure capture GetLastError before RAII cleanup, ignoring outputs.
    check(unsafe {
        CreateProcessW(
            app.as_ptr(),
            line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            i32::from(attributes.is_some()),
            flags,
            env.as_ref().map_or(ptr::null(), |v| v.as_ptr().cast()),
            cwd.as_ref().map_or(ptr::null(), |v| v.as_ptr()),
            ptr::from_ref(&startup).cast::<STARTUPINFOW>(),
            &mut info,
        )
    })?;
    // SAFETY: success transfers two unique handles. No fallible work follows.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
    drop(attributes);
    drop(copies);
    drop(thread);
    Ok(Child {
        process,
        id: info.dwProcessId,
        stdout: stdout.map(ChildStdout),
        stderr: stderr.map(ChildStderr),
    })
}
