//! A separately testable reader lease. The caller installs this owner before
//! setup and borrows it through every fallible boundary, including disposal.
//! 1d must keep it alongside the process lease across unwind and handoff.
//! 1e must keep residuals reachable by dispatch through failed transfers,
//! quarantine and terminal retention. No job proof authorizes reader release.

use super::{HandleCloseOutcome, HandleFailureSentinel, OwnedHandle};
use std::cell::UnsafeCell;
use std::marker::PhantomPinned;
use std::mem::{size_of, size_of_val};
use std::pin::Pin;
use std::ptr;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_INVALID_HANDLE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Cryptography::{
    BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
};
use windows_sys::Win32::Security::{
    AddAccessAllowedAce, GetTokenInformation, InitializeAcl, InitializeSecurityDescriptor,
    SetSecurityDescriptorDacl, TokenLogonSid, ACL_REVISION, SECURITY_ATTRIBUTES,
    SECURITY_DESCRIPTOR, TOKEN_GROUPS,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES,
    FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_INBOUND, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT, SYNCHRONIZE,
};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcessId};
use windows_sys::Win32::System::IO::OVERLAPPED;

const CHUNK: usize = 8192;
const MODE: u32 = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
// Avoid GENERIC_WRITE, which also grants FILE_CREATE_PIPE_INSTANCE.
const WRITER_ACCESS: u32 = FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SetupError {
    Random(i32),
    Native(u32),
    Identity { client: u32, server: u32 },
    AlreadyAttempted,
}

fn checked(ok: i32) -> Result<(), SetupError> {
    if ok == 0 {
        Err(SetupError::Native(unsafe { GetLastError() }))
    } else {
        Ok(())
    }
}

fn pipe_name() -> Result<Vec<u16>, SetupError> {
    let mut nonce = [0u8; 16];
    // SAFETY: system provider, writable fixed-size output.
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            nonce.as_mut_ptr(),
            16,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(SetupError::Random(status));
    }
    Ok(format!(r"\\.\pipe\gev-{:032x}", u128::from_ne_bytes(nonce))
        .encode_utf16()
        .chain([0])
        .collect())
}

// Publish before instrumentation, including the test handle bookkeeping.
fn install(
    slot: &mut Option<OwnedHandle>,
    raw: HANDLE,
    sentinel: HandleFailureSentinel,
) -> Result<(), SetupError> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        let code = if raw.is_null() == (sentinel == HandleFailureSentinel::Null) {
            unsafe { GetLastError() }
        } else {
            ERROR_INVALID_HANDLE
        };
        return Err(SetupError::Native(code));
    }
    *slot = Some(OwnedHandle::from_successful_output(raw));
    #[cfg(test)]
    super::test_seams::note_handle_open(raw);
    Ok(())
}

fn create_server(slot: &mut Option<OwnedHandle>, name: &[u16]) -> Result<(), SetupError> {
    // GetCurrentThreadEffectiveToken pseudo-handle (Windows 8+). No token
    // handle to close. TokenLogonSid returns one TOKEN_GROUPS entry with
    // inline SID storage. Fail closed on missing/oversize logon information.
    const EFFECTIVE_TOKEN: HANDLE = -6isize as HANDLE;
    let mut groups = [0usize; 32];
    let mut acl = [0u32; 32];
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let mut len = 0;
    let acl_len = size_of_val(&acl) as u32;
    let acl = acl.as_mut_ptr().cast();
    let sd = ptr::from_mut(&mut descriptor).cast();
    // SAFETY: aligned buffers cover a single maximum-size SID and ACE.
    // The token result, ACL and absolute descriptor live through creation.
    unsafe {
        checked(GetTokenInformation(
            EFFECTIVE_TOKEN,
            TokenLogonSid,
            groups.as_mut_ptr().cast(),
            size_of_val(&groups) as u32,
            &mut len,
        ))?;
        let logon = &*groups.as_ptr().cast::<TOKEN_GROUPS>();
        if logon.GroupCount != 1 || logon.Groups[0].Sid.is_null() {
            return Err(SetupError::Native(
                windows_sys::Win32::Foundation::ERROR_NO_SUCH_LOGON_SESSION,
            ));
        }
        checked(InitializeAcl(acl, acl_len, ACL_REVISION))?;
        checked(AddAccessAllowedAce(
            acl,
            ACL_REVISION,
            WRITER_ACCESS,
            logon.Groups[0].Sid,
        ))?;
        checked(InitializeSecurityDescriptor(sd, 1))?;
        checked(SetSecurityDescriptorDacl(sd, 1, acl, 0))?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let raw = CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            MODE,
            1,
            0,
            CHUNK as u32,
            0,
            &attributes,
        );
        install(slot, raw, HandleFailureSentinel::InvalidHandleValue)
    }
}

fn open_writer(slot: &mut Option<OwnedHandle>, name: &[u16]) -> Result<(), SetupError> {
    // SAFETY: live nul-terminated local name. No overlapped flag or inheritance.
    let raw = unsafe {
        CreateFileW(
            name.as_ptr(),
            WRITER_ACCESS,
            0,
            ptr::null(),
            OPEN_EXISTING,
            SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            ptr::null_mut(),
        )
    };
    install(slot, raw, HandleFailureSentinel::InvalidHandleValue)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Peers {
    pub client: u32,
    pub server: u32,
}

fn verify(server: HANDLE, writer: HANDLE, expected: u32) -> Result<Peers, SetupError> {
    let mut client = 0;
    let mut peer = 0;
    // SAFETY: both endpoints are owned throughout both queries.
    unsafe {
        checked(GetNamedPipeClientProcessId(server, &mut client))?;
        checked(GetNamedPipeServerProcessId(writer, &mut peer))?;
    }
    if client != expected || peer != expected {
        return Err(SetupError::Identity {
            client,
            server: peer,
        });
    }
    Ok(Peers {
        client,
        server: peer,
    })
}

struct KernelStorage {
    operation: UnsafeCell<OVERLAPPED>,
    bytes: UnsafeCell<[u8; CHUNK]>,
    _pin: PhantomPinned,
}

struct Storage {
    _allocation: Pin<Box<KernelStorage>>,
    operation: *mut OVERLAPPED,
    bytes: *mut u8,
}

// SAFETY: the sole lease moves between threads, never the allocation.
// Only the kernel can mutate either cell during flight. Raw pointers cached
// before issue avoid even reborrowing the storage to poll or cancel. There
// is no Sync implementation, shared consumer, or thread-affine resource.
unsafe impl Send for Storage {}

impl Storage {
    fn new() -> Self {
        let allocation = Box::pin(KernelStorage {
            operation: UnsafeCell::new(OVERLAPPED::default()),
            bytes: UnsafeCell::new([0; CHUNK]),
            _pin: PhantomPinned,
        });
        Self {
            operation: allocation.operation.get(),
            bytes: allocation.bytes.get().cast(),
            _allocation: allocation,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Disposal {
    pub writer: Option<HandleCloseOutcome>,
    pub server: Option<HandleCloseOutcome>,
    pub event: Option<HandleCloseOutcome>,
}

#[derive(Default)]
struct Endpoints {
    server: Option<OwnedHandle>,
    writer: Option<OwnedHandle>,
    event: Option<OwnedHandle>,
}

impl Endpoints {
    fn live(&self) -> bool {
        [&self.server, &self.writer, &self.event]
            .into_iter()
            .any(|s| raw(s).is_some())
    }
}

fn raw(slot: &Option<OwnedHandle>) -> Option<HANDLE> {
    slot.as_ref().and_then(OwnedHandle::raw)
}

struct Reader {
    storage: Storage,
    ends: Endpoints,
    attempted: bool,
    ready: bool,
    disposal: Disposal,
    next: Option<Box<Reader>>,
}

// Allocation-free emergency deposit only. Ordinary failures and caught
// panics stay in the caller's lease. Never run user code under this lock.
// A lost outer slot must not free kernel memory even in this private slice.
static DEPOSITS: Mutex<Option<Box<Reader>>> = Mutex::new(None);

#[must_use]
pub(super) struct ReaderLease(Option<Box<Reader>>);

impl Drop for ReaderLease {
    fn drop(&mut self) {
        if let Some(mut reader) = self.0.take() {
            if reader.ends.live() {
                let mut head = DEPOSITS.lock().unwrap_or_else(|e| e.into_inner());
                reader.next = head.take();
                *head = Some(reader);
            }
        }
    }
}

impl ReaderLease {
    pub(super) fn new() -> Self {
        Self(Some(Box::new(Reader {
            storage: Storage::new(),
            ends: Endpoints::default(),
            attempted: false,
            ready: false,
            disposal: Disposal::default(),
            next: None,
        })))
    }

    pub(super) fn recover_deposit() -> Option<Self> {
        let mut head = DEPOSITS.lock().unwrap_or_else(|e| e.into_inner());
        let mut reader = head.take()?;
        *head = reader.next.take();
        Some(Self(Some(reader)))
    }

    fn reader(&mut self) -> &mut Reader {
        self.0.as_deref_mut().unwrap()
    }

    pub(super) fn prepare(&mut self) -> Result<Peers, SetupError> {
        self.prepare_named(&pipe_name()?, unsafe { GetCurrentProcessId() })
    }

    fn prepare_named(&mut self, name: &[u16], expected: u32) -> Result<Peers, SetupError> {
        let r = self.reader();
        if r.attempted {
            return Err(SetupError::AlreadyAttempted);
        }
        r.attempted = true;
        let result = r.connect(name, expected);
        if result.is_err() {
            self.dispose();
        }
        result
    }

    /// Hand only the verified writer to WindowsChildStdio. Its existing
    /// two-entry handle list controls inheritance at spawn time.
    pub(super) fn take_writer(&mut self) -> Option<OwnedHandle> {
        let r = self.reader();
        if !r.ready {
            return None;
        }
        r.ends.writer.take()
    }

    pub(super) fn residual(&self) -> bool {
        self.0.as_ref().unwrap().ends.live()
    }

    pub(super) fn disposal(&self) -> Disposal {
        self.0.as_ref().unwrap().disposal
    }

    pub(super) fn dispose(&mut self) {
        let r = self.reader();
        r.ready = false;
        close(&mut r.ends.writer, &mut r.disposal.writer);
        close(&mut r.ends.server, &mut r.disposal.server);
        close(&mut r.ends.event, &mut r.disposal.event);
    }
}

fn close(slot: &mut Option<OwnedHandle>, evidence: &mut Option<HandleCloseOutcome>) {
    if let Some(handle) = slot.as_mut().filter(|h| h.raw().is_some()) {
        *evidence = Some(HandleCloseOutcome::Interrupted);
        *evidence = Some(handle.try_close_in_place());
    }
}

impl Reader {
    fn connect(&mut self, name: &[u16], expected: u32) -> Result<Peers, SetupError> {
        create_server(&mut self.ends.server, name)?;
        self.connect_writer(name, expected)
    }

    fn connect_writer(&mut self, name: &[u16], expected: u32) -> Result<Peers, SetupError> {
        open_writer(&mut self.ends.writer, name)?;
        let peers = verify(
            raw(&self.ends.server).unwrap(),
            raw(&self.ends.writer).unwrap(),
            expected,
        )?;
        // SAFETY: unnamed, noninheritable, manual reset, initially unsignalled.
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        install(&mut self.ends.event, event, HandleFailureSentinel::Null)?;
        self.ready = true;
        Ok(peers)
    }
}

#[cfg(test)]
mod tests;
