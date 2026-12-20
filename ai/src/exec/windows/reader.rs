//! A separately testable reader lease. The caller installs this owner before
//! setup and borrows it through every fallible boundary, including disposal.
//! The combined supervisor installs it before process acquisition, borrows it
//! through unwind and transfers both together. Wait on the pending event and
//! leader together, check control between turns, then final_drain once and
//! cancel_and_reap under the outer attempt cutoff. Freeze delivered output.
//! Require both io_settled and explicit disposal proof before release.
//! Custody keeps residuals reachable by dispatch through failed transfers,
//! quarantine and terminal retention. Retry only the unsettled component,
//! never an old consumer. No job proof authorizes reader release.

use super::{HandleCloseOutcome, HandleFailureSentinel, OwnedHandle, SUPERVISOR_POLL_SLICE};
use std::cell::UnsafeCell;
use std::marker::PhantomPinned;
use std::mem::{size_of, size_of_val};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::ptr;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_BROKEN_PIPE, ERROR_INVALID_DATA, ERROR_INVALID_HANDLE, ERROR_IO_INCOMPLETE,
    ERROR_IO_PENDING, ERROR_NOT_FOUND, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
    ERROR_PIPE_NOT_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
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
    CreateFileW, ReadFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    FILE_READ_ATTRIBUTES, FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_INBOUND,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, SYNCHRONIZE,
};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, ResetEvent, WaitForSingleObject,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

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
    #[cfg(test)]
    super::tests::stability::opened(&[raw], "reader");
    Ok(())
}

fn create_server(slot: &mut Option<OwnedHandle>, name: &[u16]) -> Result<(), SetupError> {
    assert_eq!(name.last(), Some(&0));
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
    assert_eq!(name.last(), Some(&0));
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

#[cfg(test)]
impl Drop for Storage {
    fn drop(&mut self) {
        super::tests::stability::allocation(-1);
    }
}

impl Storage {
    fn new() -> Self {
        #[cfg(test)]
        super::tests::stability::allocation(1);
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
    phase: Phase,
    signalled: bool,
    evidence: Evidence,
    draining: bool,
    secondary_panic: Option<Box<dyn std::any::Any + Send>>,
    #[cfg(test)]
    faults: Faults,
}

// The ordinary transfer unit is the entire WindowsLease. Before issue
// the reader also has an emergency link to that same reservation. It
// can deposit a standalone interrupted setup without allocating a new
// owner slot. Registry handoff disarms the link to avoid a core cycle.
#[must_use]
pub(super) struct ReaderLease(
    Option<Box<Reader>>,
    Option<super::CustodyDeposit<super::WindowsBackend>>,
);

impl Drop for ReaderLease {
    fn drop(&mut self) {
        if let Some(deposit) = self.1.take() {
            if self.residual() || !self.io_settled() {
                let mut lease = super::WindowsLease::empty();
                lease.reader = Some(Self(self.0.take(), None));
                deposit.on_owned_drop(lease);
            }
        }
    }
}

impl ReaderLease {
    pub(super) fn registered(
        reservation: &super::CustodyReservation<super::WindowsBackend>,
    ) -> Self {
        let mut lease = Self::new();
        lease.attach(reservation);
        lease
    }

    pub(super) fn attach(
        &mut self,
        reservation: &super::CustodyReservation<super::WindowsBackend>,
    ) {
        debug_assert!(
            self.1.is_none(),
            "ReaderLease deposit link attached more than once"
        );
        self.1 = Some(reservation.deposit_handle());
    }

    pub(super) fn disarm(&mut self) {
        self.1 = None;
    }

    fn new() -> Self {
        Self(
            Some(Box::new(Reader {
                storage: Storage::new(),
                ends: Endpoints::default(),
                attempted: false,
                ready: false,
                disposal: Disposal::default(),
                phase: Phase::Idle,
                signalled: false,
                evidence: Evidence::default(),
                draining: false,
                secondary_panic: None,
                #[cfg(test)]
                faults: Faults::default(),
            })),
            None,
        )
    }

    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        Self::new()
    }

    fn reader(&mut self) -> &mut Reader {
        self.0.as_deref_mut().unwrap()
    }

    #[cfg(test)]
    pub(super) fn faults(&mut self) -> &mut Faults {
        &mut self.reader().faults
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

    pub(super) fn disposal_lost(&self) -> bool {
        let d = self.disposal();
        [d.writer, d.server, d.event]
            .into_iter()
            .any(|outcome| matches!(outcome, Some(HandleCloseOutcome::IdentityLost { .. })))
    }

    pub(super) fn disposal(&self) -> Disposal {
        self.0.as_ref().unwrap().disposal
    }

    pub(super) fn dispose(&mut self) {
        let r = self.reader();
        if r.phase != Phase::Idle {
            return;
        }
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

const TURN_READS: usize = 16;
const DRAIN_CAP: usize = 1024 * 1024;
pub(super) const DRAIN_BOUND: Duration = Duration::from_millis(100);
pub(super) const REAP_BOUND: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    // No unwinding code between this marker and publication. If issuance
    // ever becomes unknowable, never interpret zeroed storage as a result.
    Issuing,
    Synchronous,
    Pending,
    Completed(Result<usize, u32>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stop {
    Eof,
    Cap,
    Deadline,
    ReadError,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cancellation {
    Requested,
    NotFound,
    Failed(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    Pending,
    Yield,
    Stopped,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Evidence {
    pub capture_failed: bool,
    pub diagnostic: Option<u32>,
    pub stop: Option<Stop>,
    pub eof_reached: bool,
    pub cancellation: Option<Cancellation>,
    pub cancel_accepted: bool,
    pub aborted: bool,
    // As in DrainReport, count only deliveries during final drain.
    pub handed_to_consumer: usize,
    pub discarded_observed: usize,
}

impl Evidence {
    pub(super) fn unobserved_remaining_possible(self) -> bool {
        self.capture_failed || !self.eof_reached || self.stop != Some(Stop::Eof)
    }

    fn fail(&mut self, code: u32) {
        self.capture_failed = true;
        self.diagnostic.get_or_insert(code);
        self.stop.get_or_insert(Stop::ReadError);
    }
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct Faults {
    pub hold_until_drain: bool,
    pub panic_at: Option<&'static str>,
    pub panic_cancel: bool,
    pub cancel_result: Option<Cancellation>,
    pub hide_result: bool,
    pub gate: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub observations: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
    pub query_error: Option<u32>,
    wait_error: Option<u32>,
    // Complete without entering the kernel, only from idle.
    completions: usize,
    result: Option<Result<usize, u32>>,
}

#[cfg(test)]
impl Faults {
    fn hook(&mut self, at: &'static str) {
        if self.panic_at == Some(at) {
            self.panic_at = None;
            std::panic::panic_any(at);
        }
    }
}

impl Reader {
    fn issue(&mut self) {
        if !self.ready || self.phase != Phase::Idle || self.evidence.stop.is_some() {
            return;
        }
        let event = raw(&self.ends.event).unwrap();
        let pipe = raw(&self.ends.server).unwrap();
        let op = self.storage.operation;
        #[cfg(test)]
        self.faults.hook("before issue");
        // SAFETY: idle implies no kernel access. Initialize the entire
        // operation and manual event before publishing the issuing marker.
        unsafe {
            if ResetEvent(event) == 0 {
                self.evidence.fail(GetLastError());
                return;
            }
            op.write(OVERLAPPED {
                hEvent: event,
                ..OVERLAPPED::default()
            });
        }
        #[cfg(test)]
        if self.faults.completions > 0 {
            self.faults.completions -= 1;
            self.phase = Phase::Completed(self.faults.result.unwrap());
            return;
        }

        self.signalled = false;
        self.phase = Phase::Issuing;
        // SAFETY: pinned, exclusively kernel-accessible cells. No callback,
        // allocation, formatting or other fallible work until publication.
        self.phase = unsafe {
            if ReadFile(pipe, self.storage.bytes, CHUNK as u32, ptr::null_mut(), op) != 0 {
                Phase::Synchronous
            } else {
                match GetLastError() {
                    ERROR_IO_PENDING | ERROR_IO_INCOMPLETE => Phase::Pending,
                    code => Phase::Completed(Err(code)),
                }
            }
        };
        #[cfg(test)]
        super::tests::stability::operation(1);
        #[cfg(test)]
        self.faults.hook("after issue");
    }

    fn observe(&mut self) {
        if !matches!(self.phase, Phase::Pending | Phase::Synchronous) {
            return;
        }
        #[cfg(test)]
        {
            self.faults.hook("before observation");
            if let Some(counter) = &self.faults.observations {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            if self
                .faults
                .gate
                .as_ref()
                .is_some_and(|gate| gate.load(std::sync::atomic::Ordering::SeqCst))
            {
                return;
            }
            if self.faults.hide_result || (self.faults.hold_until_drain && !self.draining) {
                return;
            }
            if let Some(code) = self.faults.query_error.take() {
                self.record_query(Err(code));
                return;
            }
        }
        let mut count = 0;
        let pipe = raw(&self.ends.server).unwrap();
        // SAFETY: exact outstanding operation, wait=false. Do not touch
        // the storage even for a synchronous issue until the count is known.
        let result = unsafe {
            if GetOverlappedResult(pipe, self.storage.operation, &mut count, 0) != 0 {
                Ok(count as usize)
            } else {
                Err(GetLastError())
            }
        };
        self.record_query(result);
        #[cfg(test)]
        self.faults.hook("after observation");
    }

    fn record_query(&mut self, result: Result<usize, u32>) {
        match result {
            Ok(_)
            | Err(
                ERROR_BROKEN_PIPE
                | ERROR_NO_DATA
                | ERROR_OPERATION_ABORTED
                | ERROR_PIPE_NOT_CONNECTED,
            ) => self.phase = Phase::Completed(result),
            Err(ERROR_IO_INCOMPLETE) => self.phase = Phase::Pending,
            // No evidence that this was a terminal I/O status rather than
            // failure to observe it. Retain the original operation.
            Err(code) => self.evidence.fail(code),
        }
    }

    // Retire before handing off bytes. The caller cannot recover consumed
    // data through a second query, even if delivery unwinds.
    fn retire(&mut self, cutoff: impl Into<Option<Instant>>, consume: &mut impl FnMut(&[u8])) {
        let Phase::Completed(result) = self.phase else {
            return;
        };
        self.phase = Phase::Idle;
        #[cfg(test)]
        super::tests::stability::operation(-1);
        let evidence = &mut self.evidence;
        if cutoff.into().is_some_and(|end| Instant::now() >= end) {
            evidence.stop.get_or_insert(Stop::Deadline);
        }
        let n = match result {
            Ok(n) if n <= CHUNK => n,
            Ok(_) => {
                evidence.fail(ERROR_INVALID_DATA);
                return;
            }
            Err(ERROR_BROKEN_PIPE) => {
                evidence.eof_reached = true;
                evidence.stop.get_or_insert(if evidence.capture_failed {
                    Stop::ReadError
                } else {
                    Stop::Eof
                });
                return;
            }
            Err(ERROR_OPERATION_ABORTED) => {
                evidence.aborted = true;
                if !evidence.cancel_accepted {
                    evidence.fail(ERROR_OPERATION_ABORTED);
                }
                return;
            }
            Err(code) => {
                // In particular ERROR_NO_DATA does not prove clean EOF.
                evidence.fail(code);
                return;
            }
        };
        let take = if evidence.stop.is_some() {
            0
        } else if self.draining {
            let take = n.min(DRAIN_CAP - evidence.handed_to_consumer);
            evidence.handed_to_consumer += take;
            if evidence.handed_to_consumer == DRAIN_CAP {
                evidence.stop = Some(Stop::Cap);
            }
            take
        } else {
            n
        };
        evidence.discarded_observed += n - take;
        if take != 0 {
            // SAFETY: completion is definitive, count checked, and exclusive
            // lease access prevents reissue for the lifetime of the slice.
            consume(unsafe { std::slice::from_raw_parts(self.storage.bytes, take) });
        }
    }

    fn cancel(&mut self) {
        if self.phase != Phase::Pending {
            return;
        }
        #[cfg(test)]
        {
            if std::mem::take(&mut self.faults.panic_cancel) {
                panic!("secondary cancel panic");
            }
            if let Some(result) = self.faults.cancel_result {
                self.evidence.cancellation = Some(result);
                self.evidence.cancel_accepted |= result == Cancellation::Requested;
                return;
            }
        }
        let pipe = raw(&self.ends.server).unwrap();
        // SAFETY: exact still-owned operation, even across issuer exit.
        self.evidence.cancellation = Some(unsafe {
            if CancelIoEx(pipe, self.storage.operation) != 0 {
                Cancellation::Requested
            } else {
                match GetLastError() {
                    ERROR_NOT_FOUND => Cancellation::NotFound,
                    code => Cancellation::Failed(code),
                }
            }
        });
        self.evidence.cancel_accepted |=
            self.evidence.cancellation == Some(Cancellation::Requested);
        // Cancellation never changes phase.
    }

    fn wait_slice(&mut self, until: Instant) -> bool {
        let timeout = until
            .saturating_duration_since(Instant::now())
            .min(SUPERVISOR_POLL_SLICE);
        if timeout.is_zero() {
            return false;
        }
        #[cfg(test)]
        if let Some(code) = self.faults.wait_error.take() {
            self.evidence.fail(code);
            return false;
        }
        // If a wake did not produce a conclusive result, pace subsequent
        // probes instead of spinning on a permanently signalled event.
        if self.signalled || timeout.as_millis() == 0 {
            std::thread::sleep(timeout);
            return true;
        }
        let event = raw(&self.ends.event).unwrap();
        // SAFETY: still-owned event, bounded finite millisecond conversion.
        match unsafe { WaitForSingleObject(event, timeout.as_millis() as u32) } {
            WAIT_OBJECT_0 => {
                self.signalled = true;
                true
            }
            WAIT_TIMEOUT => true,
            _ => {
                self.evidence.fail(unsafe { GetLastError() });
                false
            }
        }
    }
}

impl ReaderLease {
    pub(super) fn evidence(&self) -> Evidence {
        self.0.as_ref().unwrap().evidence
    }

    pub(super) fn take_diagnostic(&mut self) -> Option<u32> {
        self.reader().evidence.diagnostic.take()
    }

    /// A drained operation and successful disposal are separate proofs.
    pub(super) fn io_settled(&self) -> bool {
        self.0.as_ref().unwrap().phase == Phase::Idle
    }

    /// Borrow for 1d's bounded wait with the leader. Never reset or close.
    #[cfg(test)]
    pub(super) fn allocation(&self) -> usize {
        self.0.as_ref().unwrap().storage.operation as usize
    }

    pub(super) fn pending_event(&self) -> Option<HANDLE> {
        let r = self.0.as_ref().unwrap();
        if r.phase == Phase::Pending {
            raw(&r.ends.event)
        } else {
            None
        }
    }

    /// The published process guard owns panic recovery and the one counted
    /// attempt. Execution expiry yields a completion to the final drain,
    /// without imposing the execution cutoff on capture itself.
    pub(super) fn running_turn(
        &mut self,
        mut stop: impl FnMut() -> bool,
        mut consume: impl FnMut(&[u8]),
    ) -> Turn {
        self.reader().work(None, &mut stop, &mut consume)
    }

    #[cfg(test)]
    pub(super) fn identities(&self) -> (HANDLE, HANDLE, usize, usize) {
        let r = self.0.as_ref().unwrap();
        (
            raw(&r.ends.server).unwrap(),
            raw(&r.ends.event).unwrap(),
            r.storage.operation as usize,
            r.storage.bytes as usize,
        )
    }

    pub(super) fn stop_after_panic(&mut self) {
        let e = &mut self.reader().evidence;
        e.capture_failed = true;
        e.stop.get_or_insert(Stop::ReadError);
    }

    pub(super) fn wait_failed(&mut self, code: u32) {
        self.reader().evidence.fail(code);
    }

    pub(super) fn wait_event(&self) -> Option<HANDLE> {
        self.pending_event()
            .filter(|_| !self.0.as_ref().unwrap().signalled)
    }

    pub(super) fn note_signal(&mut self) {
        self.reader().signalled = true;
    }

    /// The caller supplies nonblocking control and delivery callbacks. It
    /// must keep this lease outside its catch boundary. An emergency reap
    /// uses only the remaining outer budget and never invokes either callback.
    fn protected<T>(&mut self, outer: Instant, work: impl FnOnce(&mut Reader) -> T) -> T {
        match catch_unwind(AssertUnwindSafe(|| work(self.reader()))) {
            Ok(value) => value,
            Err(original) => {
                self.stop_after_panic();
                if let Err(secondary) =
                    catch_unwind(AssertUnwindSafe(|| self.cancel_and_reap(outer)))
                {
                    self.reader().secondary_panic = Some(secondary);
                }
                resume_unwind(original)
            }
        }
    }

    /// Nonblocking work. A control yield leaves the absolute scheduling
    /// decision to 1d. Zero-length completions also spend a read credit.
    pub(super) fn turn(
        &mut self,
        cutoff: Instant,
        mut should_yield: impl FnMut() -> bool,
        mut consume: impl FnMut(&[u8]),
    ) -> Turn {
        self.protected(cutoff, |r| {
            r.work(Some(cutoff), &mut should_yield, &mut consume)
        })
    }

    /// Final drain never waits on an already-signalled process. The first
    /// stop freezes delivery. Later custody work only counts discarded data.
    pub(super) fn final_drain(
        &mut self,
        outer: Instant,
        mut consume: impl FnMut(&[u8]),
    ) -> Evidence {
        self.protected(outer, |r| r.drain(outer, &mut consume))
    }

    /// The joint owner handles panic recovery and attempt accounting.
    pub(super) fn drain_owned(&mut self, outer: Instant, mut consume: impl FnMut(&[u8])) {
        self.reader().drain(outer, &mut consume);
    }

    /// One bounded settlement attempt. On false the caller must retain the
    /// actual lease, even if the job is empty. Retry only under a separately
    /// authorized attempt budget. No issued operation is ever replaced here.
    pub(super) fn cancel_and_reap(&mut self, outer: Instant) -> bool {
        let until = outer.min(Instant::now() + REAP_BOUND);
        let r = self.reader();
        r.evidence.stop.get_or_insert(Stop::Cancelled);
        if r.phase == Phase::Issuing {
            return false;
        }
        r.cancel();
        loop {
            r.observe();
            r.retire(until, &mut |_| {});
            if r.phase == Phase::Idle {
                return true;
            }
            if !r.wait_slice(until) {
                return false;
            }
            if Instant::now() >= until {
                return false;
            }
        }
    }
}

impl Reader {
    fn drain(&mut self, outer: Instant, consume: &mut impl FnMut(&[u8])) -> Evidence {
        let until = outer.min(Instant::now() + DRAIN_BOUND);
        self.draining = true;
        loop {
            match self.work(Some(until), &mut || false, consume) {
                Turn::Stopped => break,
                Turn::Yield => continue,
                Turn::Pending => {
                    if !self.wait_slice(until) {
                        self.evidence.stop.get_or_insert(Stop::Deadline);
                        break;
                    }
                }
            }
        }
        self.evidence
    }

    fn work(
        &mut self,
        cutoff: Option<Instant>,
        should_yield: &mut impl FnMut() -> bool,
        consume: &mut impl FnMut(&[u8]),
    ) -> Turn {
        for _ in 0..TURN_READS {
            if !self.ready || self.evidence.stop.is_some() || self.phase == Phase::Issuing {
                return Turn::Stopped;
            }
            if should_yield() {
                return Turn::Yield;
            }
            if cutoff.is_some_and(|end| Instant::now() >= end) {
                self.evidence.stop = Some(Stop::Deadline);
                return Turn::Stopped;
            }
            if self.phase == Phase::Idle {
                self.issue();
            }
            self.observe();
            if cutoff.is_none() && should_yield() {
                return Turn::Yield;
            }
            self.retire(cutoff, consume);
            if self.evidence.stop.is_some() {
                return Turn::Stopped;
            }
            if self.phase != Phase::Idle {
                return Turn::Pending;
            }
        }
        Turn::Yield
    }
}

#[cfg(test)]
pub(super) mod tests;
