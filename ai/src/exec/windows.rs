#![allow(dead_code)]
//! Native Windows resource ownership, process supervision and output reader.
//!
//! This module owns native Windows handle primitives, the durable
//! pre-creation custody boundary, suspended `CreateProcessW` containment in a
//! private kill-on-close Job Object, assignment/resume state separation,
//! cancellation/deadline supervision, and process/job termination proof.
//! Captured runs install the private [reader] before acquisition. The
//! supervisor borrows a bounded collector and sink only for this execution.
//! Shell transport, registered host execution and enablement remain separate.
//!
//! # Ownership types
//!
//! - [`OwnedHandle`] owns exactly one valid native handle from an acquisition
//!   API. Callers must use the constructor matching that API's failure
//!   sentinel (`NULL` or `INVALID_HANDLE_VALUE`). It is move-only, never
//!   copied, and closes exactly once through an explicit `close`. Its `Drop`
//!   does **not** close the handle: an unclaimed resource leaks rather than
//!   triggering hidden destructive cleanup during unwinding.
//! - [`SettlementHandle`] is deliberately distinct from an ordinary
//!   disposable handle. It wraps a handle whose owner requires confirmed
//!   settlement before release (a process or job handle). It has no ordinary
//!   close operation; only the backend terminal paths can close it after
//!   reclamation, ownership loss or a recorded abandonment.
//! - [`WindowsLease`] is the residual resource ownership carried by the
//!   accepted [`super::custody::CustodyBackend`] contract. It owns the private
//!   Job Object, settlement-required process handle, disposable thread handle,
//!   temporary child standard-handle parent copies and the assignment, resume
//!   and settlement state. Its destructor performs no cleanup.
//!
//! # Pre-creation ownership
//!
//! [`WindowsOwnershipRegistry`] keeps the caller-visible custody registry.
//! [`WindowsOwnershipRegistry::reserve_pre_creation`] reserves a dispatch
//! entry before any creation attempt, so lookup by [`DispatchId`] works even
//! if a later panic prevents returning a token.
//! [`PreCreationOwnership::arm_process_output_slot`] moves that reservation
//! into an [`ArmedProcessOutputSlot`] that owns a zeroed
//! `PROCESS_INFORMATION` output slot and an explicit [`AcquisitionState`]
//! boundary. Acquisition is performed through the single protected
//! [`ArmedProcessOutputSlot::acquire_process`] operation, which marks the
//! attempt before the API call and records confirmed success immediately with
//! no fallible operation between the API result and accountable lease
//! ownership. Failure output values are never interpreted as resources.
//!
//! Unwind behaviour follows the acquisition state:
//!
//! - **Not attempted**: the reservation rolls back as no-spawn and no handle
//!   ownership is fabricated.
//! - **Attempted, outcome unknown**: the dispatch entry is retained as a
//!   truthful terminal failure describing the unknown acquisition outcome;
//!   undefined output fields are ignored, never adopted or closed.
//! - **Confirmed failure**: explicit failure rolls the reservation back as
//!   no-spawn and ignores undefined outputs completely.
//! - **Confirmed success**: the actual process/thread handles are recorded in
//!   the lease immediately. An unwind before publication runs the unified
//!   bounded process cleanup while the child is still suspended and
//!   unassigned; confirmed settlement is released through the reservation and
//!   an unconfirmed lease is deposited into registry quarantine.
//! - **Published ownership**: [`PublishedProcess`] unwinds through its
//!   deposit guard into the same accountable quarantine path unless the
//!   surrounding supervisor catches the unwind for emergency cleanup.
//!
//! [`WindowsBackend::attempt`] runs the same bounded process/job termination
//! and reader settlement proof as the supervisor. The registered owner remains charged
//! through terminal disposal, including any retained native resources.

mod combined;
mod reader;
pub mod transport;

use super::{collector::BoundedCollector, OutputLimits};
use combined::{supervise_running_leader, Capture};
use reader::ReaderLease;

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetHandleInformation, GetLastError, ERROR_INSUFFICIENT_BUFFER,
    ERROR_INVALID_HANDLE, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, WAIT_FAILED,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
};

use super::custody::{
    BackendAttempt, BackendDisposition, BackendObservation, BackendObservedState, CustodyBackend,
    CustodyDeposit, CustodyRegistry, CustodyReservation,
};
use super::{
    CleanupFailure, CleanupStatus, CustodyId, CustodyPhase, CustodyReport, DispatchId, ExecControl,
    ExecOutcome, ExecResult, ExecutionId, OutputExcerpt, ShutdownOutcome,
};

/// Which failure sentinel an acquisition API uses for its raw handle result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandleFailureSentinel {
    /// The API returns `NULL` on failure (for example `CreateEventW` and
    /// `CreateJobObjectW`).
    Null,
    /// The API returns `INVALID_HANDLE_VALUE` on failure (for example
    /// `CreateFileW` and `CreateNamedPipeW`).
    InvalidHandleValue,
}

/// Rejection of a raw handle value presented for ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandleAcquireError {
    /// The acquisition API's own failure sentinel was returned.
    FailureSentinel(HandleFailureSentinel),
    /// `NULL` was returned by an API whose documented failure sentinel is
    /// `INVALID_HANDLE_VALUE`.
    UnexpectedNull,
    /// `INVALID_HANDLE_VALUE` was returned by an API whose documented failure
    /// sentinel is `NULL`.
    UnexpectedInvalidHandleValue,
}

/// Error returned by `CloseHandle` for a handle this process owned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HandleCloseError {
    pub code: u32,
}

/// Outcome of one explicit disposal attempt while the owner keeps the handle
/// unless close success or genuine identity loss is established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandleCloseOutcome {
    Closed,
    AlreadyReleased,
    /// CloseHandle failed and the handle identity is still established.
    Rejected { code: u32 },
    /// CloseHandle failed and identity is no longer valid (genuine loss).
    IdentityLost { code: u32 },
    /// CloseHandle failed and identity could not be confirmed either way.
    Ambiguous { code: u32, probe_code: Option<u32> },
    /// Disposal was interrupted by unwinding before a native result existed.
    Interrupted,
}

impl HandleCloseOutcome {
    fn is_residual(self) -> bool {
        matches!(
            self,
            HandleCloseOutcome::Rejected { .. }
                | HandleCloseOutcome::Ambiguous { .. }
                | HandleCloseOutcome::Interrupted
        )
    }

    fn residual_code(self) -> u32 {
        match self {
            HandleCloseOutcome::Rejected { code } | HandleCloseOutcome::IdentityLost { code } => {
                code
            }
            HandleCloseOutcome::Ambiguous { code, .. } => code,
            HandleCloseOutcome::Interrupted => 0,
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandleCloseState {
    Open,
    Rejected { code: u32 },
    Ambiguous { code: u32, probe_code: Option<u32> },
    Interrupted,
}

/// Tri-state identity probe: positive validity, explicit invalid-handle
/// evidence, or an inconclusive query failure that preserves ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandleIdentityProbe {
    Valid,
    InvalidHandle,
    Inconclusive(u32),
}

/// Test-only deterministic seams for ownership transitions, close counts and
/// rare native supervision failure paths. Inert in production builds.
#[cfg(test)]
pub(crate) mod test_seams;

/// Test-only accounting of Windows worker threads so serialized fixtures
/// cannot leak reclaimer or supervisor activity into the next fixture's
/// process-wide seams.
#[cfg(test)]
pub(crate) mod test_fixture_support;

fn close_handle_once(raw: HANDLE) -> Result<(), HandleCloseError> {
    #[cfg(test)]
    test_seams::maybe_panic_before_close();
    #[cfg(test)]
    test_seams::maybe_panic_on_captured_process_close(raw);
    #[cfg(test)]
    test_seams::note_close_attempt();
    // SAFETY: `raw` came from a successful acquisition and is owned solely by
    // the caller; this function is called at most once for that raw value.
    let ok = unsafe { CloseHandle(raw) };
    if ok != 0 {
        #[cfg(test)]
        test_seams::note_closed_handle(raw);
        #[cfg(test)]
        tests::stability::closed(raw);
        Ok(())
    } else {
        // SAFETY: `GetLastError` has no preconditions and reads the calling
        // thread's last-error value.
        Err(HandleCloseError {
            code: unsafe { GetLastError() },
        })
    }
}

/// Exact ownership of one valid native handle for an ordinary safely
/// disposable resource.
///
/// Move-only by construction (`Clone`/`Copy` are not implemented). No `Drop`
/// implementation closes the handle: explicit `close`/`try_close_in_place`
/// performs the one allowed `CloseHandle` call, and dropping an undisposed
/// owner leaks rather than running hidden cleanup.
pub(crate) struct OwnedHandle {
    raw: Option<HANDLE>,
    close_state: HandleCloseState,
}

// SAFETY: `OwnedHandle` is a unique, move-only owner of a kernel handle
// value. Windows handles are process-wide and may be used/closed from any
// thread; the raw pointer is never dereferenced, and unique ownership means
// only one thread accesses the owner at a time.
unsafe impl Send for OwnedHandle {}

impl OwnedHandle {
    /// Adopt a raw handle returned by an API whose failure sentinel is `NULL`.
    pub(crate) fn from_null_on_failure(raw: HANDLE) -> Result<OwnedHandle, HandleAcquireError> {
        OwnedHandle::from_api_output(raw, HandleFailureSentinel::Null)
    }

    /// Adopt a raw handle returned by an API whose failure sentinel is
    /// `INVALID_HANDLE_VALUE`.
    pub(crate) fn from_invalid_value_on_failure(
        raw: HANDLE,
    ) -> Result<OwnedHandle, HandleAcquireError> {
        OwnedHandle::from_api_output(raw, HandleFailureSentinel::InvalidHandleValue)
    }

    fn from_api_output(
        raw: HANDLE,
        sentinel: HandleFailureSentinel,
    ) -> Result<OwnedHandle, HandleAcquireError> {
        if raw.is_null() {
            return Err(match sentinel {
                HandleFailureSentinel::Null => {
                    HandleAcquireError::FailureSentinel(HandleFailureSentinel::Null)
                }
                HandleFailureSentinel::InvalidHandleValue => HandleAcquireError::UnexpectedNull,
            });
        }
        if raw == INVALID_HANDLE_VALUE {
            return Err(match sentinel {
                HandleFailureSentinel::Null => HandleAcquireError::UnexpectedInvalidHandleValue,
                HandleFailureSentinel::InvalidHandleValue => {
                    HandleAcquireError::FailureSentinel(HandleFailureSentinel::InvalidHandleValue)
                }
            });
        }
        #[cfg(test)]
        test_seams::note_handle_open(raw);
        Ok(OwnedHandle {
            raw: Some(raw),
            close_state: HandleCloseState::Open,
        })
    }

    /// Infallible publication constructor used only after an acquisition API
    /// has already reported success. No validation, allocation, callback or
    /// test hook runs between success and ownership publication.
    fn from_successful_output(raw: HANDLE) -> OwnedHandle {
        OwnedHandle {
            raw: Some(raw),
            close_state: HandleCloseState::Open,
        }
    }

    /// Explicit ownership transfer into a settlement-required resource.
    /// Consumes the ordinary owner; no copy of ownership remains.
    fn into_settlement(self) -> SettlementHandle {
        SettlementHandle { handle: self }
    }

    fn raw(&self) -> Option<HANDLE> {
        self.raw
    }

    /// Attempt disposal while preserving the actual handle number until close
    /// success or genuine identity loss is established. A rejected close with
    /// identity still established may be retried only after revalidating that
    /// identity; an ambiguous or interrupted disposal is never blindly retried.
    fn try_close_in_place(&mut self) -> HandleCloseOutcome {
        let Some(raw) = self.raw else {
            return HandleCloseOutcome::AlreadyReleased;
        };
        match self.close_state {
            HandleCloseState::Interrupted => return HandleCloseOutcome::Interrupted,
            HandleCloseState::Ambiguous { code, probe_code } => {
                return HandleCloseOutcome::Ambiguous { code, probe_code };
            }
            HandleCloseState::Rejected { code } => {
                // Identity was established at rejection; revalidate before any
                // later retry so a recycled stale handle number is never closed.
                // Only explicit invalid-handle evidence establishes loss;
                // positive validity allows a retry and an inconclusive probe
                // preserves the actual retained handle without blind retry.
                match probe_handle_identity(raw) {
                    HandleIdentityProbe::Valid => {}
                    HandleIdentityProbe::InvalidHandle => {
                        self.raw = None;
                        self.close_state = HandleCloseState::Open;
                        return HandleCloseOutcome::IdentityLost { code };
                    }
                    HandleIdentityProbe::Inconclusive(probe_code) => {
                        self.close_state = HandleCloseState::Ambiguous {
                            code,
                            probe_code: Some(probe_code),
                        };
                        return HandleCloseOutcome::Ambiguous {
                            code,
                            probe_code: Some(probe_code),
                        };
                    }
                }
            }
            HandleCloseState::Open => {}
        }
        // Mark interrupted before the native call. If anything unwinds before
        // a result is published, the owner keeps the actual handle and later
        // recovery will not blindly retry a potentially stale number.
        self.close_state = HandleCloseState::Interrupted;
        match close_handle_once(raw) {
            Ok(()) => {
                self.raw = None;
                self.close_state = HandleCloseState::Open;
                HandleCloseOutcome::Closed
            }
            Err(error) => {
                let code = error.code;
                // Before probing identity, block any retry: the close call was
                // rejected and the handle may still be valid or may have been
                // consumed. GetHandleInformation distinguishes the cases.
                self.close_state = HandleCloseState::Ambiguous {
                    code,
                    probe_code: None,
                };
                match probe_handle_identity(raw) {
                    HandleIdentityProbe::Valid => {
                        self.close_state = HandleCloseState::Rejected { code };
                        HandleCloseOutcome::Rejected { code }
                    }
                    HandleIdentityProbe::InvalidHandle => {
                        self.raw = None;
                        self.close_state = HandleCloseState::Open;
                        HandleCloseOutcome::IdentityLost { code }
                    }
                    HandleIdentityProbe::Inconclusive(probe_code) => {
                        self.close_state = HandleCloseState::Ambiguous {
                            code,
                            probe_code: Some(probe_code),
                        };
                        HandleCloseOutcome::Ambiguous {
                            code,
                            probe_code: Some(probe_code),
                        }
                    }
                }
            }
        }
    }

    /// Consume the owner and close it exactly once. Residual ownership after a
    /// failed close is reported as an error; identity loss is accounted as a
    /// released handle.
    pub(crate) fn close(mut self) -> Result<(), HandleCloseError> {
        match self.try_close_in_place() {
            HandleCloseOutcome::Closed
            | HandleCloseOutcome::AlreadyReleased
            | HandleCloseOutcome::IdentityLost { .. } => Ok(()),
            outcome => Err(HandleCloseError {
                code: outcome.residual_code(),
            }),
        }
    }

    /// Drop a handle value that is genuinely known to be lost or stale
    /// without issuing `CloseHandle`, preventing a stale numeric close from
    /// targeting an unrelated recycled handle slot.
    fn forget_without_close(&mut self) {
        self.raw = None;
        self.close_state = HandleCloseState::Open;
    }
}

/// A handle whose resource requires confirmed settlement before release.
///
/// This deliberately exposes no ordinary disposable close operation. Only the
/// backend terminal methods (after confirmed reclamation, recorded ownership
/// loss, or recorded abandonment) may consume its handle.
pub(crate) struct SettlementHandle {
    handle: OwnedHandle,
}

impl SettlementHandle {
    fn from_successful_output(raw: HANDLE) -> SettlementHandle {
        OwnedHandle::from_successful_output(raw).into_settlement()
    }

    fn from_owned_handle(handle: OwnedHandle) -> SettlementHandle {
        handle.into_settlement()
    }

    fn raw(&self) -> Option<HANDLE> {
        self.handle.raw()
    }

    fn try_close_in_place(&mut self) -> HandleCloseOutcome {
        self.handle.try_close_in_place()
    }

    fn close_after_terminal_transition(&mut self) -> Result<bool, HandleCloseError> {
        match self.try_close_in_place() {
            HandleCloseOutcome::Closed => Ok(true),
            HandleCloseOutcome::AlreadyReleased | HandleCloseOutcome::IdentityLost { .. } => {
                Ok(false)
            }
            outcome => Err(HandleCloseError {
                code: outcome.residual_code(),
            }),
        }
    }

    fn forget_without_close(&mut self) {
        self.handle.forget_without_close();
    }
}

fn close_optional_owned(slot: &mut Option<OwnedHandle>) -> HandleCloseOutcome {
    let Some(handle) = slot.as_mut() else {
        return HandleCloseOutcome::AlreadyReleased;
    };
    let outcome = handle.try_close_in_place();
    if !outcome.is_residual() {
        *slot = None;
    }
    outcome
}

fn close_optional_settlement(slot: &mut Option<SettlementHandle>) -> HandleCloseOutcome {
    let Some(handle) = slot.as_mut() else {
        return HandleCloseOutcome::AlreadyReleased;
    };
    let outcome = handle.try_close_in_place();
    if !outcome.is_residual() {
        *slot = None;
    }
    outcome
}

fn disposal_residual_message(label: &str, outcome: HandleCloseOutcome) -> Option<String> {
    match outcome {
        HandleCloseOutcome::IdentityLost { code } => Some(format!(
            "{label} failed (Win32 error {code}); handle identity lost"
        )),
        HandleCloseOutcome::Rejected { code } => Some(format!(
            "{label} failed (Win32 error {code}); handle identity retained"
        )),
        HandleCloseOutcome::Ambiguous { code, probe_code } => Some(format!(
            "{label} ambiguous (Win32 error {code}; identity probe {})",
            probe_code
                .map(|value| format!("Win32 error {value}"))
                .unwrap_or_else(|| "not available".to_string())
        )),
        HandleCloseOutcome::Interrupted => Some(format!(
            "{label} interrupted before native close; handle identity retained"
        )),
        _ => None,
    }
}

/// Maximum supervision wait between cancellation, deadline and leader-state
/// observations (10 ms).
pub(crate) const SUPERVISOR_POLL_SLICE: Duration = Duration::from_millis(10);
/// Bounded process/job termination settlement budget (500 ms).
pub(crate) const TERMINATION_SETTLEMENT_BOUND: Duration = Duration::from_millis(500);
const CLEANUP_EXIT_CODE: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TerminalTransition {
    Reclaimed,
    OwnershipLost,
    Abandoned,
}

/// Job assignment state, independent from the resume state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AssignmentState {
    /// Assignment was reliably never attempted; a private job has no members.
    NotAttempted,
    /// Assignment was entered but no confirmed outcome was recorded.
    AttemptedUnknown,
    /// Assignment was confirmed by a successful `AssignProcessToJobObject`.
    Confirmed,
    /// Assignment explicitly failed and was never retried.
    Failed,
}

/// Thread resume state, independent from assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResumeState {
    NotAttempted,
    /// Entered before `ResumeThread`; an interrupted call remains ambiguous.
    EnteredAmbiguous,
    /// `ResumeThread` returned 1: the process may have run immediately.
    Released,
    /// `ResumeThread` returned 0: already unsuspended, history uncertain.
    AlreadyUnsuspended,
    /// `ResumeThread` returned 2..=DWORD_MAX-1: still suspended at that
    /// instant, unexpected interference makes the history uncertain.
    StillSuspended(u32),
    /// `ResumeThread` returned DWORD_MAX with this saved error; the outcome
    /// says nothing conclusive about current liveness.
    Failed(u32),
}

/// Return-value classification from the reviewed `ResumeThread` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResumeThreadClass {
    Released,
    AlreadyUnsuspended,
    StillSuspended(u32),
    CallFailed(u32),
}

pub(crate) fn classify_resume_thread(return_value: u32, last_error: u32) -> ResumeThreadClass {
    match return_value {
        0 => ResumeThreadClass::AlreadyUnsuspended,
        1 => ResumeThreadClass::Released,
        u32::MAX => ResumeThreadClass::CallFailed(last_error),
        other => ResumeThreadClass::StillSuspended(other),
    }
}

/// One-shot standard handles for one child. Exactly two distinct
/// handles are marked inheritable: child stdin read and the common
/// stdout/stderr write. Captured runs prepare the verified writer in place.
pub(crate) struct WindowsChildStdio {
    stdin: OwnedHandle,
    stdout: Option<OwnedHandle>,
    reader: Option<ReaderLease>,
}

impl WindowsChildStdio {
    #[cfg(test)]
    pub(crate) fn new(stdin: OwnedHandle, stdout: OwnedHandle) -> WindowsChildStdio {
        WindowsChildStdio {
            stdin,
            stdout: Some(stdout),
            reader: None,
        }
    }

    /// Caller supplies the read end of stdin with its writer already closed.
    #[cfg(test)]
    pub(crate) fn capture(stdin: OwnedHandle) -> Self {
        Self {
            stdin,
            stdout: None,
            reader: Some(ReaderLease::fixture()),
        }
    }

    fn prepare_output(&mut self) -> Result<(), String> {
        if let Some(reader) = &mut self.reader {
            reader
                .prepare()
                .map_err(|e| format!("private output pipe setup failed: {e:?}"))?;
            self.stdout = reader.take_writer();
            if self.stdout.is_none() {
                return Err("verified output writer unavailable".into());
            }
        }
        Ok(())
    }

    fn stdin_raw(&self) -> Option<HANDLE> {
        self.stdin.raw()
    }

    fn stdout_raw(&self) -> Option<HANDLE> {
        self.stdout.as_ref().and_then(OwnedHandle::raw)
    }

    fn make_inheritable(&self) -> Result<(), u32> {
        let Some(stdin) = self.stdin.raw() else {
            return Err(6);
        };
        let Some(stdout) = self.stdout_raw() else {
            return Err(6);
        };
        if stdin == stdout {
            return Err(6);
        }
        for handle in [stdin, stdout] {
            // SAFETY: `handle` is an owned valid handle from acquisition.
            let ok = unsafe {
                windows_sys::Win32::Foundation::SetHandleInformation(
                    handle,
                    HANDLE_FLAG_INHERIT,
                    HANDLE_FLAG_INHERIT,
                )
            };
            if ok == 0 {
                // SAFETY: GetLastError has no preconditions.
                return Err(unsafe { GetLastError() });
            }
        }
        Ok(())
    }

    fn close_explicitly(&mut self) -> Result<(), HandleCloseError> {
        let stdin_result = self.stdin.try_close_in_place();
        let stdout_result = close_optional_owned(&mut self.stdout);
        let residual = if stdin_result.is_residual() {
            Some(stdin_result)
        } else if stdout_result.is_residual() {
            Some(stdout_result)
        } else {
            None
        };
        match residual {
            None => Ok(()),
            Some(outcome) => Err(HandleCloseError {
                code: outcome.residual_code(),
            }),
        }
    }

    pub(crate) fn dispose_in_place(&mut self) -> Option<String> {
        let mut errors: Vec<String> = Vec::new();
        let stdin = self.stdin.try_close_in_place();
        if let Some(message) = disposal_residual_message("supplied child stdin disposal", stdin) {
            errors.push(message);
        }
        let stdout = close_optional_owned(&mut self.stdout);
        if let Some(message) = disposal_residual_message("supplied child stdout disposal", stdout) {
            errors.push(message);
        }
        if let Some(reader) = &mut self.reader {
            reader.dispose();
            if reader.residual() || reader.disposal_lost() {
                errors.push("private reader setup disposal incomplete".into());
            }
        }
        if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        }
    }

    fn has_residual_handles(&self) -> bool {
        self.stdin.raw().is_some()
            || self.stdout_raw().is_some()
            || self.reader.as_ref().is_some_and(ReaderLease::residual)
    }
}

fn unwind_panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

struct PrelaunchFailure {
    cleanup: CleanupStatus,
    custody_id: Option<CustodyId>,
}

/// Narrow pre-spawn ownership guard for supplied child standard handles, the
/// optional admitted reservation/deposit, and the proven-idle setup Job Object.
/// Once setup is transferred into the armed lease this guard is disarmed; it
/// never owns an unresolved process or Job Object after creation.
struct PrelaunchSetup<'a> {
    stdio: &'a mut Option<WindowsChildStdio>,
    job: Option<OwnedHandle>,
    admission: Option<PreCreationOwnership>,
    finished: bool,
}

impl<'a> PrelaunchSetup<'a> {
    fn new(stdio: &'a mut Option<WindowsChildStdio>) -> Self {
        PrelaunchSetup {
            stdio,
            job: None,
            admission: None,
            finished: false,
        }
    }

    fn stdio(&self) -> &WindowsChildStdio {
        self.stdio.as_ref().expect("prelaunch stdio still owned")
    }

    #[cfg(test)]
    fn install_job(&mut self, job: OwnedHandle) {
        assert!(self.job.replace(job).is_none(), "setup job installed once");
    }

    fn install_admission(&mut self, admission: PreCreationOwnership) {
        assert!(
            self.admission.replace(admission).is_none(),
            "setup admission installed once"
        );
    }

    /// Only test fixtures can inject external endpoints. Real setup
    /// acquires both pipe ends inside the admitted guard. Use the spare
    /// output slot for the stdin writer until EOF is established, so
    /// even interrupted closure has a prearranged residual owner.
    fn prepare_stdio(&mut self) -> Result<(), String> {
        let reservation = &self.admission.as_ref().expect("admitted setup").reservation;
        let created_stdio = self.stdio.is_none();
        if created_stdio {
            let reader = ReaderLease::registered(reservation);
            let mut input = ptr::null_mut();
            let mut writer = ptr::null_mut();
            // SAFETY: distinct writable slots, default non-inheritable handles.
            if unsafe {
                windows_sys::Win32::System::Pipes::CreatePipe(
                    &mut input,
                    &mut writer,
                    ptr::null(),
                    0,
                )
            } == 0
            {
                return Err(format!("stdin pipe creation failed: {}", unsafe {
                    GetLastError()
                }));
            }
            *self.stdio = Some(WindowsChildStdio {
                stdin: OwnedHandle::from_successful_output(input),
                stdout: Some(OwnedHandle::from_successful_output(writer)),
                reader: Some(reader),
            });
            #[cfg(test)]
            tests::stability::opened(&[input, writer], "stdin");
            let io = self.stdio.as_mut().unwrap();
            let closed = close_optional_owned(&mut io.stdout);
            if closed != HandleCloseOutcome::Closed {
                return Err(format!("stdin writer disposal failed: {closed:?}"));
            }
        }
        let stdio = self.stdio.as_mut().unwrap();
        #[cfg(test)]
        if !created_stdio {
            if let Some(reader) = &mut stdio.reader {
                reader.attach(reservation);
            }
        }
        stdio.prepare_output()
    }

    fn job_raw(&self) -> Option<HANDLE> {
        self.job.as_ref().and_then(OwnedHandle::raw)
    }

    fn take_armed_setup(&mut self) -> (OwnedHandle, WindowsChildStdio) {
        let job = self.job.take().expect("setup job still owned");
        let stdio = self.stdio.take().expect("setup stdio still owned");
        (job, stdio)
    }

    fn take_admitted_armed_setup(&mut self) -> (PreCreationOwnership, OwnedHandle, WindowsChildStdio) {
        let admission = self
            .admission
            .take()
            .expect("setup admission still owned before arming");
        let job = self.job.take().expect("setup job still owned");
        let stdio = self.stdio.take().expect("setup stdio still owned");
        self.finished = true;
        (admission, job, stdio)
    }

    fn has_residual(&self) -> bool {
        self.job.is_some()
            || self
                .stdio
                .as_ref()
                .is_some_and(WindowsChildStdio::has_residual_handles)
    }

    fn take_residual_lease(&mut self) -> Option<WindowsLease> {
        if !self.has_residual() {
            return None;
        }
        let mut lease = WindowsLease::empty();
        if let Some(job) = self.job.take() {
            lease.job = Some(SettlementHandle::from_owned_handle(job));
        }
        if let Some(stdio) = self.stdio.take() {
            lease.child_stdin = Some(stdio.stdin);
            lease.child_stdout = stdio.stdout;
            lease.reader = stdio.reader;
        }
        Some(lease)
    }

    fn dispose(&mut self) -> Result<(), String> {
        let mut errors: Vec<String> = Vec::new();
        let job_outcome = close_optional_owned(&mut self.job);
        if let Some(message) =
            disposal_residual_message("prelaunch private Job Object cleanup", job_outcome)
        {
            errors.push(message);
        }
        if let Some(stdio) = self.stdio.as_mut() {
            if let Some(message) = stdio.dispose_in_place() {
                errors.push(message);
            }
            if !stdio.has_residual_handles() {
                *self.stdio = None;
            }
        }
        if errors.is_empty() && !self.has_residual() {
            Ok(())
        } else if errors.is_empty() {
            Err("prelaunch setup cleanup incomplete".to_string())
        } else {
            Err(errors.join("; "))
        }
    }

    /// Borrow the setup owner to dispose it without consuming ownership merely
    /// to return a diagnostic. Residual resources remain in the setup or are
    /// transferred to the admitted reservation / explicit caller owner.
    fn finish(&mut self) -> Result<(), String> {
        self.dispose()
    }

    fn resolve_failed(&mut self) -> PrelaunchFailure {
        let disposal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.dispose()));
        let reason = match disposal {
            Ok(Ok(())) => None,
            Ok(Err(reason)) => Some(reason),
            Err(payload) => Some(format!(
                "prelaunch setup cleanup panicked: {}",
                unwind_panic_text(payload.as_ref())
            )),
        };
        if self.has_residual() {
            let reason = reason
                .unwrap_or_else(|| "prelaunch setup cleanup left unresolved resources".to_string());
            let custody_id = self.admission.take().map(|admission| {
                let mut lease = self.take_residual_lease().expect("residual setup");
                lease.last_error = Some(reason.clone());
                admission.deposit_setup_residual(lease)
            });
            self.finished = true;
            PrelaunchFailure {
                cleanup: CleanupStatus::Failed(CleanupFailure::new(reason)),
                custody_id,
            }
        } else {
            if let Some(admission) = self.admission.take() {
                admission.cancel_no_spawn();
            }
            self.finished = true;
            let cleanup = match reason {
                None => CleanupStatus::Complete,
                Some(reason) => CleanupStatus::Failed(CleanupFailure::new(reason)),
            };
            PrelaunchFailure {
                cleanup,
                custody_id: None,
            }
        }
    }
}

impl Drop for PrelaunchSetup<'_> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        // A destructor may dispose proven-idle setup but must not let a
        // secondary disposal panic escape during unwinding. Retain the actual
        // residual through the admitted reservation when one exists.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = self.dispose();
        }));
        if self.has_residual() {
            if let Some(admission) = self.admission.take() {
                if let Some(lease) = self.take_residual_lease() {
                    let _ = admission.deposit_setup_residual(lease);
                }
            }
        } else if let Some(admission) = self.admission.take() {
            admission.cancel_no_spawn();
        }
    }
}

fn prelaunch_cleanup_status(cleanup: Result<(), String>) -> CleanupStatus {
    match cleanup {
        Ok(()) => CleanupStatus::Complete,
        Err(reason) => CleanupStatus::Failed(CleanupFailure::new(reason)),
    }
}

fn finish_prelaunch_run(
    setup: &mut PrelaunchSetup,
    execution_id: ExecutionId,
    timeout_clamped: bool,
    started: Instant,
    outcome: ExecOutcome,
) -> WindowsProcessRun {
    let resolution = setup.resolve_failed();
    let mut run = pre_spawn_run(
        execution_id,
        timeout_clamped,
        started,
        outcome,
        resolution.cleanup,
    );
    run.result.custody_id = resolution.custody_id;
    run
}

/// Residual Windows resource ownership carried by the custody backend.
///
/// The lease owns the private Job Object, exact leader process handle,
/// disposable thread handle, temporary child standard-handle parent copies,
/// optional reader (including kernel storage) and independent proof state.
/// Its destructor never closes handles or runs active cleanup.
/// Explicit terminal backend methods close valid handles only after the
/// recorded transition; genuinely lost handles are forgotten without a
/// stale numeric close.
pub(crate) struct WindowsLease {
    job: Option<SettlementHandle>,
    process: Option<SettlementHandle>,
    thread: Option<OwnedHandle>,
    child_stdin: Option<OwnedHandle>,
    child_stdout: Option<OwnedHandle>,
    reader: Option<ReaderLease>,
    inline_cutoff: Option<Instant>,
    reap_cutoff: Option<Instant>,
    assignment: AssignmentState,
    assignment_error: Option<u32>,
    resume: ResumeState,
    leader_exit_known: bool,
    leader_exit_code: Option<u32>,
    process_proved: bool,
    process_settled: bool,
    ownership_lost: bool,
    job_lost: bool,
    process_lost: bool,
    setup_cleanup_failed: bool,
    disposal_identity_lost: bool,
    last_error: Option<String>,
    historical_error: Option<String>,
}

impl WindowsLease {
    fn empty() -> WindowsLease {
        WindowsLease {
            job: None,
            process: None,
            thread: None,
            child_stdin: None,
            child_stdout: None,
            reader: None,
            inline_cutoff: None,
            reap_cutoff: None,
            assignment: AssignmentState::NotAttempted,
            assignment_error: None,
            resume: ResumeState::NotAttempted,
            leader_exit_known: false,
            leader_exit_code: None,
            process_proved: false,
            process_settled: false,
            ownership_lost: false,
            job_lost: false,
            process_lost: false,
            setup_cleanup_failed: false,
            disposal_identity_lost: false,
            last_error: None,
            historical_error: None,
        }
    }

    fn with_setup(job: OwnedHandle, stdio: WindowsChildStdio) -> WindowsLease {
        WindowsLease {
            job: Some(SettlementHandle::from_owned_handle(job)),
            child_stdin: Some(stdio.stdin),
            child_stdout: stdio.stdout,
            reader: stdio.reader,
            ..Self::empty()
        }
    }

    /// Infallible ownership publication after successful creation. Raw values
    /// are consumed from the API output slot; no validation or fallible work
    /// occurs here because the API success already established validity.
    fn publish_successful_creation(&mut self, process: HANDLE, thread: HANDLE) {
        self.process = Some(SettlementHandle::from_successful_output(process));
        self.thread = Some(OwnedHandle::from_successful_output(thread));
    }

    fn has_residual_ownership(&self) -> bool {
        self.has_process_resources() || self.has_reader_resources()
    }

    fn has_reader_resources(&self) -> bool {
        self.reader
            .as_ref()
            .is_some_and(|r| !r.io_settled() || r.residual())
    }

    fn has_process_resources(&self) -> bool {
        self.job.is_some()
            || self.process.is_some()
            || self.thread.is_some()
            || self.child_stdin.is_some()
            || self.child_stdout.is_some()
    }

    fn job_raw(&self) -> Option<HANDLE> {
        self.job.as_ref().and_then(SettlementHandle::raw)
    }

    fn process_raw(&self) -> Option<HANDLE> {
        self.process.as_ref().and_then(SettlementHandle::raw)
    }

    fn thread_raw(&self) -> Option<HANDLE> {
        self.thread.as_ref().and_then(OwnedHandle::raw)
    }

    fn child_stdin_raw(&self) -> Option<HANDLE> {
        self.child_stdin.as_ref().and_then(OwnedHandle::raw)
    }

    fn child_stdout_raw(&self) -> Option<HANDLE> {
        self.child_stdout.as_ref().and_then(OwnedHandle::raw)
    }

    fn record_disposal_error(&mut self, message: String) {
        if self.last_error.as_deref() == Some(message.as_str()) {
            return;
        }
        match self.last_error.take() {
            Some(existing) if !existing.is_empty() => {
                if !existing.contains(&message) {
                    self.last_error = Some(format!("{existing}; {message}"));
                } else {
                    self.last_error = Some(existing);
                }
            }
            _ => self.last_error = Some(message),
        }
    }

    // Lost disposal identity is sticky. Do not set process ownership_lost
    // for a temporary handle: the job may still require termination.
    fn note_disposal(&mut self, outcome: HandleCloseOutcome) {
        self.disposal_identity_lost |= matches!(outcome, HandleCloseOutcome::IdentityLost { .. });
    }

    fn disposal_loss(&self) -> Option<&'static str> {
        if self.disposal_identity_lost {
            Some("Windows process resource identity lost during disposal")
        } else if self.reader.as_ref().is_some_and(ReaderLease::disposal_lost) {
            Some("Windows reader handle identity lost during disposal")
        } else {
            None
        }
    }

    fn close_child_handles_explicitly(&mut self) -> Result<(), HandleCloseError> {
        let mut first: Option<HandleCloseOutcome> = None;
        let stdin = close_optional_owned(&mut self.child_stdin);
        self.note_disposal(stdin);
        if let Some(message) =
            disposal_residual_message("temporary child standard-handle cleanup", stdin)
        {
            self.setup_cleanup_failed = true;
            self.record_disposal_error(message);
            first = Some(stdin);
        }
        let stdout = close_optional_owned(&mut self.child_stdout);
        self.note_disposal(stdout);
        if let Some(message) =
            disposal_residual_message("temporary child standard-handle cleanup", stdout)
        {
            self.setup_cleanup_failed = true;
            self.record_disposal_error(message);
            if first.is_none() {
                first = Some(stdout);
            }
        }
        match first {
            None => Ok(()),
            Some(outcome) => Err(HandleCloseError {
                code: outcome.residual_code(),
            }),
        }
    }

    fn close_thread_handle_explicitly(&mut self) -> Result<(), HandleCloseError> {
        let outcome = close_optional_owned(&mut self.thread);
        self.note_disposal(outcome);
        match disposal_residual_message("temporary thread handle cleanup", outcome) {
            None => Ok(()),
            Some(message) => {
                self.setup_cleanup_failed = true;
                self.record_disposal_error(message);
                Err(HandleCloseError {
                    code: outcome.residual_code(),
                })
            }
        }
    }

    fn mark_job_lost(&mut self) {
        self.job_lost = true;
        self.ownership_lost = true;
        if let Some(mut job) = self.job.take() {
            job.forget_without_close();
        }
        if self.last_error.is_none() {
            self.last_error = Some("private Job Object ownership lost".to_string());
        }
    }

    fn mark_process_lost(&mut self) {
        self.process_lost = true;
        self.ownership_lost = true;
        if let Some(mut process) = self.process.take() {
            process.forget_without_close();
        }
        if self.last_error.is_none() {
            self.last_error = Some("leader process handle ownership lost".to_string());
        }
    }

    fn dispose_no_process_setup(&mut self) -> bool {
        if let Some(reader) = &mut self.reader {
            reader.dispose();
            if reader.residual() {
                self.record_disposal_error("private reader setup disposal incomplete".into());
            }
        }
        let _ = self.close_child_handles_explicitly();
        let _ = self.close_thread_handle_explicitly();
        if self.job_lost {
            if let Some(mut job) = self.job.take() {
                job.forget_without_close();
            }
        } else {
            let outcome = close_optional_settlement(&mut self.job);
            self.note_disposal(outcome);
            if let Some(message) = disposal_residual_message("private Job Object disposal", outcome)
            {
                self.record_disposal_error(message);
            }
        }
        if let Some(reason) = self.disposal_loss() {
            self.record_disposal_error(reason.into());
            return true;
        }
        self.has_residual_ownership()
    }

    fn close_terminal(&mut self, transition: TerminalTransition) -> Result<(), String> {
        let process = self.close_process_handles(transition);
        if let Some(reader) = &mut self.reader {
            // No cancel, wait or new attempt here. On abandonment the
            // backend returns the unresolved reader in the same lease.
            if reader.io_settled() {
                reader.dispose();
                if reader.residual() {
                    return Err("terminal reader disposal incomplete".into());
                }
            } else if transition != TerminalTransition::Abandoned {
                return Err("terminal reader operation unresolved".into());
            }
        }
        process
    }

    fn close_process_handles(&mut self, transition: TerminalTransition) -> Result<(), String> {
        // Only positive process proof or a terminal hook permits this
        // transition. Ordinary disposable close paths never touch the
        // settlement-required handles. Ownership fields are mutated in place,
        // so a panic before the native close leaves the actual handle in the
        // borrowed lease for the core to retain.
        let _ = transition;
        let mut errors: Vec<String> = Vec::new();
        for outcome in [
            close_optional_owned(&mut self.child_stdin),
            close_optional_owned(&mut self.child_stdout),
            close_optional_owned(&mut self.thread),
        ] {
            if let Some(message) =
                disposal_residual_message("terminal temporary handle disposal", outcome)
            {
                self.record_disposal_error(message.clone());
                errors.push(message);
            }
        }
        if self.process_lost {
            if let Some(mut process) = self.process.take() {
                process.forget_without_close();
            }
        } else {
            let outcome = close_optional_settlement(&mut self.process);
            self.note_disposal(outcome);
            if let Some(message) =
                disposal_residual_message("terminal leader process handle disposal", outcome)
            {
                self.record_disposal_error(message.clone());
                errors.push(message);
            }
        }
        if self.job_lost {
            if let Some(mut job) = self.job.take() {
                job.forget_without_close();
            }
        } else {
            let outcome = close_optional_settlement(&mut self.job);
            self.note_disposal(outcome);
            if let Some(message) =
                disposal_residual_message("terminal Job Object handle disposal", outcome)
            {
                self.record_disposal_error(message.clone());
                errors.push(message);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    /// Dispose settlement handles only after positive process settlement proof.
    /// Termination is never repeated here; if any close remains unproved, the
    /// actual handle stays in the lease and the method reports the residual.
    fn dispose_settled_handles(&mut self) -> Result<(), String> {
        debug_assert!(self.process_proved || self.process_settled);
        if self.process_settled {
            return if self.has_process_resources() {
                Err("settled lease unexpectedly retains residual handles".to_string())
            } else {
                Ok(())
            };
        }
        let close_result = self.close_process_handles(TerminalTransition::Reclaimed);
        if self.has_process_resources() {
            Err(close_result.err().unwrap_or_else(|| {
                "settled lease still retains residual handles".to_string()
            }))
        } else {
            self.process_settled = true;
            Ok(())
        }
    }

    /// Observe already-established lease facts without initiating cleanup.
    fn observe(&self) -> BackendObservation {
        let lost = self.ownership_lost || self.disposal_loss().is_some();
        if !lost && self.process_settled && !self.has_residual_ownership() {
            return BackendObservation {
                state: BackendObservedState::Reclaimed,
                leader_exit_known: true,
                live_members: Some(0),
                last_error: None,
                historical_error: self.historical_error.clone(),
                residual_ownership: false,
            };
        }
        if lost {
            return BackendObservation {
                state: BackendObservedState::OwnershipLost,
                leader_exit_known: self.leader_exit_known,
                live_members: self.process_proved.then_some(0),
                last_error: self
                    .disposal_loss()
                    .map(str::to_owned)
                    .or_else(|| self.last_error.clone()),
                historical_error: self.historical_error.clone(),
                residual_ownership: self.ownership_lost || self.has_residual_ownership(),
            };
        }
        // A missing handle is not a settlement witness. Even an empty
        // unproved lease must take the residual path and fail closed.
        BackendObservation {
            state: BackendObservedState::Residual,
            leader_exit_known: self.leader_exit_known,
            live_members: self.process_proved.then_some(0),
            last_error: self.last_error.clone(),
            historical_error: self.historical_error.clone(),
            residual_ownership: self.has_residual_ownership(),
        }
    }
}

/// Native Windows custody backend carrying real process/job settlement proof.
pub(crate) struct WindowsBackend;

impl CustodyBackend for WindowsBackend {
    type Lease = WindowsLease;

    fn attempt(&self, lease: &mut WindowsLease, budget: Duration) -> BackendAttempt {
        cleanup_and_finalize_windows_lease(lease, budget)
    }

    fn observe(&self, lease: &WindowsLease) -> BackendObservation {
        lease.observe()
    }

    fn disarm_drop(&self, lease: &mut WindowsLease) {
        // The core now owns the whole lease through LeaseOwner. Break
        // the emergency reader link before quarantine or queue delivery.
        if let Some(reader) = &mut lease.reader {
            reader.disarm();
        }
    }

    fn release_reclaimed(&self, lease: &mut WindowsLease) {
        if let Err(reason) = lease.close_terminal(TerminalTransition::Reclaimed) {
            panic!("Windows terminal disposal incomplete: {reason}");
        }
    }

    fn release_ownership_lost(&self, lease: &mut WindowsLease) {
        if let Err(reason) = lease.close_terminal(TerminalTransition::OwnershipLost) {
            panic!("Windows terminal disposal incomplete: {reason}");
        }
    }

    fn abandoned_residual(&self, lease: &WindowsLease) -> Option<&'static str> {
        lease
            .has_reader_resources()
            .then_some("reader completion unknown, pinned operation and endpoints retained")
    }

    fn dispose_abandoned(&self, lease: &mut WindowsLease) {
        #[cfg(test)]
        if let Some(job) = lease.job_raw() {
            test_seams::ABANDONED_JOB.store(job as usize, std::sync::atomic::Ordering::SeqCst);
        }
        if let Err(reason) = lease.close_terminal(TerminalTransition::Abandoned) {
            panic!("Windows terminal disposal incomplete: {reason}");
        }
    }
}

/// Durable caller-accessible Windows custody registry for pre-creation
/// ownership.
pub(crate) struct WindowsOwnershipRegistry {
    registry: CustodyRegistry<WindowsBackend>,
    #[cfg(test)]
    isolated_fixture: bool,
}

impl WindowsOwnershipRegistry {
    /// Production facades share the actual bounded registry. Recreating
    /// a facade cannot reset a charge, lose dispatch lookup or bypass
    /// shutdown. The process anchor owns no additional resource pool.
    pub(crate) fn new() -> WindowsOwnershipRegistry {
        static CORE: std::sync::OnceLock<CustodyRegistry<WindowsBackend>> =
            std::sync::OnceLock::new();
        WindowsOwnershipRegistry {
            registry: CORE
                .get_or_init(|| CustodyRegistry::anchored(WindowsBackend))
                .clone(),
            #[cfg(test)]
            isolated_fixture: false,
        }
    }

    #[cfg(test)]
    fn fixture() -> Self {
        Self::with_capacity(super::custody::CUSTODY_REGISTRY_CAPACITY)
    }

    #[cfg(test)]
    fn with_capacity(capacity: usize) -> Self {
        Self {
            registry: CustodyRegistry::with_backend_capacity(WindowsBackend, capacity),
            isolated_fixture: true,
        }
    }

    pub(crate) fn resources(&self) -> Vec<super::custody::ResourceStatus> {
        self.registry.resources()
    }

    pub(crate) fn capacity(&self) -> usize {
        self.registry.capacity()
    }

    /// Reserve registry capacity and reclaimer availability before any
    /// process-creation attempt. The entry is immediately visible through
    /// `status_for_dispatch` even if the caller later loses its returned
    /// guard to a panic.
    pub(crate) fn reserve_pre_creation(
        &self,
        dispatch_id: DispatchId,
        execution_id: ExecutionId,
        control: ExecControl,
    ) -> Result<PreCreationOwnership, String> {
        let reservation = self.registry.reserve(dispatch_id, execution_id, control)?;
        let deposit = reservation.deposit_handle();
        Ok(PreCreationOwnership {
            reservation,
            deposit,
            lease: WindowsLease::empty(),
        })
    }

    pub(crate) fn status(&self, id: CustodyId) -> Option<CustodyReport> {
        self.registry.status(id)
    }

    /// Caller-accessible dispatch lookup used before creation and to recover
    /// accountability if a panic prevents returning a token.
    pub(crate) fn status_for_dispatch(&self, dispatch_id: DispatchId) -> Option<CustodyReport> {
        self.registry.status_for_dispatch(dispatch_id)
    }

    pub(crate) fn outstanding(&self) -> Vec<CustodyReport> {
        self.registry.outstanding()
    }

    pub(crate) fn acknowledge(&self, id: CustodyId) {
        self.registry.acknowledge(id);
    }

    pub(crate) fn abandon(&self, id: CustodyId) -> Option<CustodyReport> {
        self.registry.abandon(id)
    }

    /// Bounded process-terminal shutdown for the process-lifetime
    /// Windows registry. Admission closes permanently for the whole
    /// process, so this is never per-session teardown and a recreated
    /// facade shares the closed registry. Hosts must surface retained
    /// rows through `resources()`: acknowledgement and `outstanding()`
    /// deliberately hide barrier-released retained ownership.
    pub(crate) fn shutdown(&self, deadline: Duration) -> ShutdownOutcome {
        self.registry.shutdown(deadline)
    }
}

#[cfg(test)]
impl Drop for WindowsOwnershipRegistry {
    fn drop(&mut self) {
        if !self.isolated_fixture {
            return;
        }
        // Test-only fixture teardown: a failed fixture must not leave a
        // detached reclaimer retaining quarantine or barrier-held entries.
        // Explicit recorded abandonment is the ordinary accountable release;
        // no cleanup attempt is added and no report is rewritten silently.
        let outstanding = self.registry.outstanding();
        if outstanding.is_empty() {
            return;
        }
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for report in outstanding {
                let _ = self.registry.abandon(report.custody_id);
            }
        }));
    }
}

/// Pre-creation ownership guard: a settled-able reservation plus prepared
/// deposit and empty lease. Dropping it before creation rolls the reservation
/// back as no-spawn and touches no handle.
pub(crate) struct PreCreationOwnership {
    reservation: CustodyReservation<WindowsBackend>,
    deposit: CustodyDeposit<WindowsBackend>,
    lease: WindowsLease,
}

impl PreCreationOwnership {
    pub(crate) fn custody_id(&self) -> CustodyId {
        self.reservation.id()
    }

    /// Arm the process/thread output storage before the future creation call.
    /// The output slot stays owned by this guard and is never interpreted as
    /// a resource until a confirmed successful acquisition is recorded.
    pub(crate) fn arm_process_output_slot(self) -> ArmedProcessOutputSlot {
        let PreCreationOwnership {
            reservation,
            deposit,
            lease,
        } = self;
        let custody_id = reservation.id();
        ArmedProcessOutputSlot {
            custody_id,
            guard: AcquisitionGuard::new(reservation, deposit, lease),
            outputs: PROCESS_INFORMATION::default(),
        }
    }

    /// Arm the output slot together with the already-acquired private Job
    /// Object, child standard handles and optional reader. They enter the
    /// accountable lease before the acquisition call so confirmed success
    /// records only infallible field writes and any later unwind retains the
    /// real setup ownership with the process.
    pub(crate) fn arm_process_output_slot_with_setup(
        self,
        job: OwnedHandle,
        stdio: WindowsChildStdio,
    ) -> ArmedProcessOutputSlot {
        let PreCreationOwnership {
            reservation,
            deposit,
            lease,
        } = self;
        let custody_id = reservation.id();
        drop(lease);
        let lease = WindowsLease::with_setup(job, stdio);
        ArmedProcessOutputSlot {
            custody_id,
            guard: AcquisitionGuard::new(reservation, deposit, lease),
            outputs: PROCESS_INFORMATION::default(),
        }
    }

    /// Explicit no-resource rollback before arming/publication. Never cancels
    /// an admitted reservation while its lease still carries residual
    /// resources; those are deposited into accountable quarantine instead.
    pub(crate) fn cancel_no_spawn(self) {
        let PreCreationOwnership {
            reservation,
            deposit,
            lease,
        } = self;
        if lease.has_residual_ownership() {
            reservation.mark_post_fork();
            deposit.on_owned_drop(lease);
            drop(reservation);
            return;
        }
        reservation.cancel_no_spawn();
        drop(deposit);
        drop(lease);
    }

    /// Deposit residual pre-creation setup ownership into the admitted
    /// reservation's accountable quarantine. The reservation remains live and
    /// publishes a terminal `Failed` custody record instead of cancelling.
    pub(crate) fn deposit_setup_residual(self, residual: WindowsLease) -> CustodyId {
        let PreCreationOwnership {
            reservation,
            deposit,
            lease,
        } = self;
        let id = reservation.id();
        debug_assert!(!lease.has_residual_ownership());
        drop(lease);
        reservation.mark_post_fork();
        deposit.on_owned_drop(residual);
        drop(reservation);
        id
    }
}

/// Explicit acquisition-state boundary for the armed output slot.
///
/// The distinction matters across unwinding: only states strictly before
/// acquisition may roll back as no-spawn; once acquisition may have occurred
/// the custody record must survive, and confirmed success must retain the
/// actual acquired handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AcquisitionState {
    /// The armed slot exists but no acquisition call has been attempted.
    NotAttempted,
    /// The acquisition call was entered, but no confirmed success/failure
    /// outcome was recorded. Undefined outputs must not be adopted.
    AttemptedUnknown,
    /// The acquisition API explicitly reported failure. No resource exists;
    /// output fields are undefined and must be ignored.
    ConfirmedFailure,
    /// The acquisition API reported success and the actual process/thread
    /// handles have been recorded in the lease.
    ConfirmedSuccess,
    /// Confirmed ownership has been published to the caller as
    /// [`PublishedProcess`].
    Published,
}

/// Confirmed no-spawn acquisition result: the API reported failure, its
/// output fields were ignored, and known setup resources were disposed or
/// accountably retained. The saved last-error code is captured before any
/// cleanup call can clobber it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AcquisitionFailure {
    pub(crate) last_error: Option<u32>,
    pub(crate) cleanup_error: Option<String>,
    pub(crate) custody_id: Option<CustodyId>,
}

struct ConfirmedFailureRollback {
    cleanup_error: Option<String>,
    custody_id: Option<CustodyId>,
}

/// Unwind-safe owner of the pre-creation reservation, deposit and lease.
///
/// State transitions are explicit and infallible; `Drop` implements the
/// state-dependent unwind boundary without ever interpreting undefined API
/// output fields or running hidden destructive cleanup.
struct AcquisitionGuard {
    reservation: Option<CustodyReservation<WindowsBackend>>,
    deposit: Option<CustodyDeposit<WindowsBackend>>,
    lease: Option<WindowsLease>,
    state: AcquisitionState,
}

impl AcquisitionGuard {
    fn new(
        reservation: CustodyReservation<WindowsBackend>,
        deposit: CustodyDeposit<WindowsBackend>,
        lease: WindowsLease,
    ) -> AcquisitionGuard {
        AcquisitionGuard {
            reservation: Some(reservation),
            deposit: Some(deposit),
            lease: Some(lease),
            state: AcquisitionState::NotAttempted,
        }
    }

    /// Mark the acquisition call as about to run. From this point on an
    /// implicit unwind can never remove the custody entry as no-spawn.
    fn mark_attempted(&mut self) {
        self.state = AcquisitionState::AttemptedUnknown;
        if let Some(reservation) = self.reservation.as_ref() {
            reservation.mark_post_fork();
        }
    }

    /// Confirmed acquisition failure: deliberately roll back as no-spawn and
    /// explicitly dispose known pre-creation setup handles (no process exists).
    /// If any known setup handle cannot be disposed, retain that residual lease
    /// in accountable quarantine rather than dropping the last owner.
    fn confirm_failure_and_rollback(&mut self) -> ConfirmedFailureRollback {
        self.state = AcquisitionState::ConfirmedFailure;
        if self.lease.is_none() {
            if let Some(reservation) = self.reservation.take() {
                reservation.cancel_no_spawn();
            }
            self.state = AcquisitionState::Published;
            return ConfirmedFailureRollback {
                cleanup_error: None,
                custody_id: None,
            };
        }
        // Borrow the lease through the potentially panicking disposal. If a
        // disposal panic unwinds, the guard still owns the actual lease and
        // its Drop deposits the retained residual without cancelling.
        let residual = self
            .lease
            .as_mut()
            .is_some_and(WindowsLease::dispose_no_process_setup);
        if residual {
            let lease = self
                .lease
                .take()
                .expect("residual setup lease remains owned by guard");
            let cleanup_error = lease
                .last_error
                .clone()
                .or_else(|| Some("preliminary setup disposal failed".to_string()));
            let custody_id = self.reservation.as_ref().map(|reservation| reservation.id());
            if let Some(reservation) = self.reservation.as_ref() {
                reservation.mark_post_fork();
            }
            self.deposit_residual(lease);
            self.state = AcquisitionState::Published;
            return ConfirmedFailureRollback {
                cleanup_error,
                custody_id,
            };
        }
        let _ = self.lease.take();
        if let Some(reservation) = self.reservation.take() {
            reservation.cancel_no_spawn();
        }
        self.state = AcquisitionState::Published;
        ConfirmedFailureRollback {
            cleanup_error: None,
            custody_id: None,
        }
    }

    /// Record confirmed acquisition success immediately. Every operation here
    /// is an infallible field write; nothing fallible or observable occurs
    /// between the API result and accountable lease ownership.
    fn record_confirmed_success(&mut self, process: HANDLE, thread: HANDLE) {
        if let Some(lease) = self.lease.as_mut() {
            lease.publish_successful_creation(process, thread);
        }
        self.state = AcquisitionState::ConfirmedSuccess;
    }

    /// Move confirmed ownership into normal published ownership. No
    /// allocation, validation, callback, test hook or fallible conversion
    /// occurs here.
    fn into_published(mut self) -> PublishedProcess {
        let deposit = self
            .deposit
            .take()
            .expect("acquisition guard retains one deposit authority");
        self.state = AcquisitionState::Published;
        PublishedProcess {
            lease: self.lease.take(),
            deposit: Some(deposit),
            reservation: self.reservation.take(),
        }
    }

    /// Deposit actual residual ownership without running active cleanup.
    fn deposit_residual(&mut self, lease: WindowsLease) {
        // on_owned_drop consumes this single-use authority and installs the
        // shared LeaseOwner before any backend hook. Do not move the sole
        // lease into a catch_unwind closure.
        let deposit = self
            .deposit
            .take()
            .expect("acquisition guard retains one deposit authority");
        deposit.on_owned_drop(lease);
    }

    /// Confirm the complete pre-arm/no-spawn disposal and settlement while
    /// retaining the actual lease inside the guard throughout the protected
    /// disposal. Never cancels an admitted reservation while residual setup
    /// resources still require custody.
    fn finish_unarmed_guard(&mut self, attempted_unknown: bool) {
        let disposal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            match self.lease.as_mut() {
                Some(lease) => lease.dispose_no_process_setup(),
                None => false,
            }
        }));
        let residual = match disposal {
            Ok(residual) => residual,
            Err(_) => self.lease.is_some(),
        };
        if residual {
            if attempted_unknown {
                if let Some(reservation) = &self.reservation {
                    reservation.note_unknown_acquisition();
                }
            }
            if let Some(lease) = self.lease.take() {
                if let Some(reservation) = self.reservation.as_ref() {
                    reservation.mark_post_fork();
                }
                self.deposit_residual(lease);
            }
            self.state = AcquisitionState::Published;
            return;
        }
        let _ = self.lease.take();
        if attempted_unknown {
            if let Some(reservation) = self.reservation.take() {
                reservation.fail_unwound_without_lease(
                    "process acquisition outcome unknown during unwind; \
                     API output fields not interpreted and no handle ownership recorded",
                );
            }
        } else {
            if let Some(reservation) = self.reservation.take() {
                reservation.cancel_no_spawn();
            }
        }
        self.state = AcquisitionState::Published;
    }

    /// Protected emergency cleanup for a confirmed acquisition that unwound
    /// before publication. The guard keeps the actual lease outside the whole
    /// protected cleanup + post-proof disposal operation; any cleanup or
    /// disposal panic deposits the actual residual ownership without replacing
    /// the original unwind payload and without repeating positive proof.
    fn handle_confirmed_success_unwind(&mut self) {
        let protected = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Some(lease) = self.lease.as_mut() else {
                return false;
            };
            let attempt = inline_cleanup(self.reservation.as_ref(), lease);
            attempt.disposition == BackendDisposition::Reclaimed
                && !lease.has_residual_ownership()
        }));
        if matches!(protected, Ok(true)) {
            if let Some(lease) = self.lease.take() {
                if let Some(reservation) = self.reservation.take() {
                    let _ = reservation.settle(lease, None, None);
                } else {
                    drop(lease);
                }
            }
        } else if let Some(lease) = self.lease.take() {
            self.deposit_residual(lease);
        }
        self.state = AcquisitionState::Published;
    }
}

impl Drop for AcquisitionGuard {
    fn drop(&mut self) {
        match self.state {
            AcquisitionState::NotAttempted | AcquisitionState::ConfirmedFailure => {
                self.finish_unarmed_guard(false);
            }
            AcquisitionState::AttemptedUnknown => {
                // The API may have created a process, but its outcome was never
                // confirmed. Output storage is undefined and is intentionally
                // ignored (never adopted, closed or treated as a handle). The
                // known pre-creation job/stdio setup handles are disposable
                // because assignment cannot have occurred before publication.
                self.finish_unarmed_guard(true);
            }
            AcquisitionState::ConfirmedSuccess => {
                // A destructor may deposit actual residual ownership into the
                // prearranged custody sink, but must not run active process /
                // Job Object supervision while unwinding.
                if let Some(lease) = self.lease.take() {
                    self.deposit_residual(lease);
                }
            }
            AcquisitionState::Published => {}
        }
    }
}

/// Armed pre-creation ownership slot that owns the zeroed future
/// `PROCESS_INFORMATION` output storage and the explicit acquisition-state
/// guard.
///
/// Acquisition and confirmed-success recording are encapsulated in the single
/// protected [`ArmedProcessOutputSlot::acquire_process`] operation so later
/// `CreateProcessW` integration cannot insert fallible work between API
/// success and accountable ownership. Unwinding before the attempt rolls back
/// as no-spawn; unwinding after acquisition may have occurred retains the
/// dispatch entry; confirmed success retains the actual handles in quarantine.
pub(crate) struct ArmedProcessOutputSlot {
    custody_id: CustodyId,
    guard: AcquisitionGuard,
    outputs: PROCESS_INFORMATION,
}

impl ArmedProcessOutputSlot {
    pub(crate) fn custody_id(&self) -> CustodyId {
        self.custody_id
    }

    /// Run the creation call and record its result inside one protected
    /// acquisition operation.
    ///
    /// The closure represents only the raw acquisition API call: it receives
    /// the stable, zeroed `PROCESS_INFORMATION` output storage and returns the
    /// API's success boolean. The closure must not perform fallible work after
    /// the API call before returning that boolean; success recording is
    /// performed immediately here with infallible field writes. On `false` the
    /// undefined outputs are ignored and the reservation is explicitly rolled
    /// back as no-spawn.
    pub(crate) fn acquire_process<F>(
        mut self,
        acquire: F,
    ) -> Result<PublishedProcess, AcquisitionFailure>
    where
        F: FnOnce(*mut PROCESS_INFORMATION) -> bool,
    {
        #[cfg(test)]
        test_seams::maybe_panic_before_acquisition_attempt();
        self.guard.mark_attempted();
        let success = acquire(&mut self.outputs as *mut PROCESS_INFORMATION);
        if !success {
            // Capture the failure error before any cleanup call can clobber it.
            // The closure itself remains only the raw acquisition API call.
            let last_error = Some(unsafe { GetLastError() });
            let rollback = self.guard.confirm_failure_and_rollback();
            return Err(AcquisitionFailure {
                last_error,
                cleanup_error: rollback.cleanup_error,
                custody_id: rollback.custody_id,
            });
        }
        // Confirmed success: capture the actual handles and record ownership
        // immediately, with no intervening fallible operation or test hook.
        let process = self.outputs.hProcess;
        let thread = self.outputs.hThread;
        self.guard.record_confirmed_success(process, thread);
        #[cfg(test)]
        {
            let lease = self.guard.lease.as_ref().expect("confirmed lease");
            tests::stability::created(lease, self.outputs.dwProcessId);
            test_seams::maybe_capture_spawn(
                self.outputs.dwProcessId,
                lease.job_raw().map(|h| h as usize),
                lease.process_raw().map(|h| h as usize),
                lease.thread_raw().map(|h| h as usize),
                lease.child_stdin_raw().map(|h| h as usize),
                lease.child_stdout_raw().map(|h| h as usize),
            );
            // This seam runs only after successful ownership is accountable.
            let seam = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                test_seams::maybe_panic_after_acquisition_success();
            }));
            if let Err(payload) = seam {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.guard.handle_confirmed_success_unwind();
                }));
                std::panic::resume_unwind(payload);
            }
        }
        let guard = self.guard;
        Ok(guard.into_published())
    }

    /// Explicit confirmed no-spawn failure before an acquisition result is
    /// recorded: ignore output storage completely and roll back.
    pub(crate) fn fail_no_spawn(mut self) {
        let _ = self.guard.confirm_failure_and_rollback();
    }
}

/// Post-creation ownership guard.
///
/// Explicit settlement consumes the reservation and lease through the shared
/// custody core. An unwind or unhandled drop deposits the actual lease into
/// the registry's failure/quarantine path without invoking destructive Drop
/// cleanup or closing handles.
pub(crate) struct PublishedProcess {
    lease: Option<WindowsLease>,
    deposit: Option<CustodyDeposit<WindowsBackend>>,
    reservation: Option<CustodyReservation<WindowsBackend>>,
}

impl PublishedProcess {
    pub(crate) fn process_handle(&self) -> Option<HANDLE> {
        self.lease.as_ref().and_then(WindowsLease::process_raw)
    }

    pub(crate) fn thread_handle(&self) -> Option<HANDLE> {
        self.lease.as_ref().and_then(WindowsLease::thread_raw)
    }

    /// Settle the registered execution through the accepted custody core.
    /// Returns the custody token when the entry remains observable after
    /// delivery; a residual lease is quarantined in this slice rather than
    /// represented as reclaimed.
    pub(crate) fn settle(
        mut self,
        last_error: Option<String>,
        live_members: Option<usize>,
    ) -> Option<CustodyId> {
        let lease = self.lease.take();
        let reservation = self.reservation.take();
        match (lease, reservation) {
            (Some(lease), Some(reservation)) => reservation.settle(lease, last_error, live_members),
            (Some(lease), None) => {
                let deposit = self
                    .deposit
                    .take()
                    .expect("published process retains one deposit authority");
                let id = deposit.id();
                deposit.on_owned_drop(lease);
                Some(id)
            }
            (None, Some(reservation)) => {
                let id = reservation.id();
                reservation.fail_unwound_without_lease(
                    "published process lease missing; settlement unknown",
                );
                Some(id)
            }
            (None, None) => None,
        }
    }

    /// Deposit the actual residual lease into the prearranged accountable
    /// custody sink without running active supervision or destructive Drop
    /// cleanup. Used when emergency cleanup/disposal itself unwinds.
    fn deposit_residual_ownership(&mut self) {
        let Some(lease) = self.lease.take() else {
            return;
        };
        let deposit = self
            .deposit
            .take()
            .expect("published process retains one deposit authority");
        deposit.on_owned_drop(lease);
    }
}

impl Drop for PublishedProcess {
    fn drop(&mut self) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.deposit_residual_ownership();
        }));
    }
}

/// Explicit specification for one supervised Windows process (SE2b.1b).
///
/// The caller supplies already prepared absolute executable/cwd paths, a
/// mutable NUL-terminated UTF-16 command line, a double-NUL-terminated UTF-16
/// environment block. Native standard handles are prepared after admission.
pub(crate) struct WindowsProcessSpec {
    pub execution_id: ExecutionId,
    pub application: PathBuf,
    pub command_line: Vec<u16>,
    pub cwd: PathBuf,
    pub environment_block: Vec<u16>,
    pub timeout: Duration,
    pub timeout_clamped: bool,
    /// Only component tests supply their own independently owned endpoints.
    #[cfg(test)]
    stdio: Option<WindowsChildStdio>,
}

/// Result of one supervised process together with the truthful state/proof
/// facts used by the 1b native regressions.
#[derive(Debug)]
pub(crate) struct WindowsProcessRun {
    pub(crate) result: ExecResult,
    pub(crate) assignment_state: AssignmentState,
    pub(crate) resume_state: ResumeState,
    pub(crate) leader_exit_known: bool,
    pub(crate) live_members: Option<usize>,
}

fn validate_absolute_path(path: &Path) -> Result<Vec<u16>, String> {
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err(
            "application and working-directory paths must be non-empty absolute paths".to_string(),
        );
    }
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err("paths must not contain an embedded NUL".to_string());
    }
    wide.push(0);
    Ok(wide)
}

fn validate_command_line(command_line: &[u16]) -> Result<(), String> {
    if command_line.len() < 2 || *command_line.last().unwrap_or(&1) != 0 {
        return Err("command line must be non-empty and NUL-terminated".to_string());
    }
    if command_line[..command_line.len() - 1].contains(&0) {
        return Err("command line must not contain an interior NUL".to_string());
    }
    Ok(())
}

fn validate_environment_block(block: &[u16]) -> Result<(), String> {
    if block.len() < 2 || block[block.len() - 1] != 0 || block[block.len() - 2] != 0 {
        return Err("environment block must be double-NUL-terminated UTF-16".to_string());
    }
    let body = &block[..block.len() - 2];
    if body.is_empty() {
        return Ok(());
    }
    let mut entry_start = 0usize;
    for index in 0..=body.len() {
        let at_end = index == body.len();
        if at_end || body[index] == 0 {
            let entry = &body[entry_start..index];
            if entry.is_empty() {
                return Err("environment block must not contain empty entries".to_string());
            }
            if !entry.contains(&(b'=' as u16)) {
                return Err("environment entries must be KEY=VALUE pairs".to_string());
            }
            entry_start = index + 1;
        }
    }
    Ok(())
}

struct ProcThreadAttributeList {
    storage: Vec<usize>,
    handles: Vec<HANDLE>,
    initialized: bool,
}

impl ProcThreadAttributeList {
    fn new(handles: [HANDLE; 2]) -> Result<ProcThreadAttributeList, String> {
        #[cfg(test)]
        if let Some(code) = test_seams::take_attribute_list_failure() {
            return Err(format!(
                "attribute-list setup failed (Win32 error {code})"
            ));
        }
        let mut size = 0usize;
        // SAFETY: the sizing call uses a null list and a valid size pointer.
        let sized = unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size) };
        // The documented sizing call is expected to fail with
        // ERROR_INSUFFICIENT_BUFFER and publish the required byte size.
        if sized != 0 {
            return Err("attribute-list sizing unexpectedly succeeded".to_string());
        }
        let sizing_error = unsafe { GetLastError() };
        if sizing_error != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            return Err(format!(
                "attribute-list sizing failed (Win32 error {sizing_error})"
            ));
        }
        let words = (size + std::mem::size_of::<usize>() - 1) / std::mem::size_of::<usize>();
        let mut list = ProcThreadAttributeList {
            storage: vec![0usize; words],
            handles: handles.to_vec(),
            initialized: false,
        };
        let list_ptr = list.raw();
        // SAFETY: storage is an aligned, stable heap allocation of at least
        // the size returned by the sizing call and lives in this struct.
        let initialized = unsafe { InitializeProcThreadAttributeList(list_ptr, 1, 0, &mut size) };
        if initialized == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!(
                "attribute-list initialization failed (Win32 error {code})"
            ));
        }
        list.initialized = true;
        let handles_ptr = list.handles.as_ptr() as *const std::ffi::c_void;
        let handles_bytes = list.handles.len() * std::mem::size_of::<HANDLE>();
        // SAFETY: the attribute value pointer and byte length describe the
        // stable handle array owned by `list`; both out-pointers are null.
        let updated = unsafe {
            UpdateProcThreadAttribute(
                list_ptr,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles_ptr,
                handles_bytes,
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if updated == 0 {
            let code = unsafe { GetLastError() };
            list.delete();
            return Err(format!(
                "attribute-list handle-list update failed (Win32 error {code})"
            ));
        }
        Ok(list)
    }

    fn raw(&mut self) -> *mut std::ffi::c_void {
        self.storage.as_mut_ptr() as *mut std::ffi::c_void
    }

    fn delete(&mut self) {
        if self.initialized {
            // SAFETY: only an initialized list is deleted, once, and its
            // backing storage is still alive in this struct.
            unsafe { DeleteProcThreadAttributeList(self.raw()) };
            self.initialized = false;
        }
    }
}

impl Drop for ProcThreadAttributeList {
    fn drop(&mut self) {
        self.delete();
    }
}

fn install_private_job(setup: &mut PrelaunchSetup<'_>) -> Result<(), String> {
    assert!(setup.job.is_none());
    #[cfg(test)]
    if let Some(code) = test_seams::take_job_creation_failure() {
        return Err(format!(
            "private Job Object creation failed (Win32 error {code})"
        ));
    }
    // SAFETY: null attributes make the job handle non-inheritable; null name
    // creates an unnamed private job. The call has no other preconditions.
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if raw.is_null() {
        let code = unsafe { GetLastError() };
        return Err(format!("private Job Object creation failed (Win32 error {code})"));
    }
    setup.job = Some(OwnedHandle::from_successful_output(raw));
    #[cfg(test)]
    {
        test_seams::note_handle_open(raw);
        tests::stability::opened(&[raw], "job");
        test_seams::note_setup_job(raw);
        test_seams::maybe_protect_setup_job(raw);
    }
    configure_private_job(setup.job.as_ref().unwrap())
}

fn configure_private_job(job: &OwnedHandle) -> Result<(), String> {
    #[cfg(test)]
    if let Some(code) = test_seams::take_job_configuration_failure() {
        return Err(format!(
            "private Job Object limit configuration failed (Win32 error {code})"
        ));
    }
    let job_raw = job.raw().expect("valid job handle");
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `job_raw` is a valid owned job handle and `info` is a valid
    // initialized structure of the declared length.
    let ok = unsafe {
        SetInformationJobObject(
            job_raw,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!(
            "private Job Object limit configuration failed (Win32 error {code})"
        ));
    }
    Ok(())
}

#[cfg(test)]
fn create_private_job() -> Result<OwnedHandle, String> {
    let mut slot = None;
    let mut setup = PrelaunchSetup::new(&mut slot);
    install_private_job(&mut setup)?;
    Ok(setup.job.take().unwrap())
}

fn query_job_active_processes(job: HANDLE) -> Result<u32, u32> {
    #[cfg(test)]
    test_seams::QUERY_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    #[cfg(test)]
    if let Some(error) = test_seams::take_job_query_failure() {
        return Err(error);
    }
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    let mut returned = 0u32;
    // SAFETY: `job` is a checked valid handle and `info` is a writable
    // structure of the supplied size; `returned` is a valid optional pointer.
    let ok = unsafe {
        QueryInformationJobObject(
            job,
            JobObjectBasicAccountingInformation,
            &mut info as *mut _ as *mut std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            &mut returned,
        )
    };
    if ok != 0 {
        Ok(info.ActiveProcesses)
    } else {
        Err(unsafe { GetLastError() })
    }
}

fn wait_process_handle(handle: HANDLE, timeout_ms: u32) -> Result<bool, u32> {
    // SAFETY: `handle` is a checked owned process handle value.
    match unsafe { WaitForSingleObject(handle, timeout_ms) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        WAIT_FAILED => Err(unsafe { GetLastError() }),
        _ => Err(unsafe { GetLastError() }),
    }
}

fn exit_code_of_process(handle: HANDLE) -> Result<u32, u32> {
    #[cfg(test)]
    if test_seams::DENY_EXIT_CODE.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(5);
    }
    let mut code = 0u32;
    // SAFETY: `handle` is a validated process handle and `code` is writable.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    if ok != 0 {
        Ok(code)
    } else {
        Err(unsafe { GetLastError() })
    }
}

fn terminate_process_handle(handle: HANDLE) -> Result<(), u32> {
    #[cfg(test)]
    if test_seams::DENY_TERMINATE.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(5);
    }
    #[cfg(test)]
    test_seams::note_terminate_process_call();
    #[cfg(test)]
    tests::stability::stamp("terminate");
    // SAFETY: `handle` is the exact owned leader process handle, never a PID.
    let ok = unsafe { TerminateProcess(handle, CLEANUP_EXIT_CODE) };
    if ok != 0 {
        Ok(())
    } else {
        Err(unsafe { GetLastError() })
    }
}

fn terminate_job_handle(job: HANDLE) -> Result<(), u32> {
    #[cfg(test)]
    test_seams::note_terminate_job_call();
    #[cfg(test)]
    tests::stability::stamp("terminate");
    // SAFETY: `job` is the exact owned private Job Object handle.
    let ok = unsafe { TerminateJobObject(job, CLEANUP_EXIT_CODE) };
    if ok != 0 {
        Ok(())
    } else {
        Err(unsafe { GetLastError() })
    }
}

fn process_is_in_job(process: HANDLE, job: HANDLE) -> Result<bool, u32> {
    let mut in_job = 0i32;
    // SAFETY: both handles are checked owned handles and `in_job` is writable.
    let ok = unsafe { IsProcessInJob(process, job, &mut in_job) };
    if ok != 0 {
        Ok(in_job != 0)
    } else {
        Err(unsafe { GetLastError() })
    }
}

fn handle_is_valid(handle: HANDLE) -> bool {
    let mut flags = 0u32;
    // SAFETY: `handle` is a candidate handle value and `flags` is writable.
    unsafe { GetHandleInformation(handle, &mut flags) != 0 }
}

fn probe_handle_identity(handle: HANDLE) -> HandleIdentityProbe {
    #[cfg(test)]
    if let Some(error) = test_seams::take_handle_probe_failure() {
        return if error == ERROR_INVALID_HANDLE {
            HandleIdentityProbe::InvalidHandle
        } else {
            HandleIdentityProbe::Inconclusive(error)
        };
    }
    if handle_is_valid(handle) {
        HandleIdentityProbe::Valid
    } else {
        // SAFETY: GetLastError has no preconditions.
        let code = unsafe { GetLastError() };
        if code == ERROR_INVALID_HANDLE {
            HandleIdentityProbe::InvalidHandle
        } else {
            HandleIdentityProbe::Inconclusive(code)
        }
    }
}

fn call_resume_thread(thread: HANDLE) -> (u32, u32) {
    #[cfg(test)]
    {
        test_seams::note_resume_call();
        if let Some((raw, error)) = test_seams::take_forced_resume() {
            return (raw, error);
        }
    }
    // SAFETY: `thread` is the exact owned primary-thread handle.
    let raw = unsafe { ResumeThread(thread) };
    let error = if raw == u32::MAX {
        // Save the failure error immediately after the call.
        unsafe { GetLastError() }
    } else {
        0
    };
    (raw, error)
}

#[derive(Debug)]
enum TerminalCause {
    Natural(u32),
    Cancelled,
    TimedOut,
    SpawnFailed(String),
    Uncertain(String),
}

impl TerminalCause {
    fn into_outcome(self) -> ExecOutcome {
        match self {
            TerminalCause::Natural(code) => ExecOutcome::Exited(code as i32),
            TerminalCause::Cancelled => ExecOutcome::Cancelled,
            TerminalCause::TimedOut => ExecOutcome::TimedOut,
            TerminalCause::SpawnFailed(reason) => ExecOutcome::SpawnFailed(reason),
            TerminalCause::Uncertain(reason) => ExecOutcome::Uncertain(reason),
        }
    }
}

fn cleanup_status_from_attempt(attempt: &BackendAttempt) -> CleanupStatus {
    match attempt.disposition {
        BackendDisposition::Reclaimed => CleanupStatus::Complete,
        BackendDisposition::OwnershipLost => CleanupStatus::Failed(CleanupFailure {
            reason: attempt
                .last_error
                .clone()
                .unwrap_or_else(|| "Windows process ownership was lost".to_string()),
            phase: CustodyPhase::OwnershipLost,
            leader_exit_known: attempt.leader_exit_known,
            live_members: attempt.live_members,
            attempts: 1,
            resources_not_reclaimed: true,
        }),
        BackendDisposition::Unresolved | BackendDisposition::Quarantined => {
            CleanupStatus::Failed(CleanupFailure {
                reason: attempt
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "Windows process settlement was not confirmed".to_string()),
                phase: CustodyPhase::Unresolved,
                leader_exit_known: attempt.leader_exit_known,
                live_members: attempt.live_members,
                attempts: 1,
                resources_not_reclaimed: true,
            })
        }
    }
}

fn pre_spawn_run(
    execution_id: ExecutionId,
    timeout_clamped: bool,
    started: Instant,
    outcome: ExecOutcome,
    cleanup: CleanupStatus,
) -> WindowsProcessRun {
    WindowsProcessRun {
        result: ExecResult {
            execution_id,
            outcome,
            duration: started.elapsed(),
            timeout_clamped,
            output: OutputExcerpt::empty(),
            redactions: 0,
            cleanup,
            custody_id: None,
            stream: None,
        },
        assignment_state: AssignmentState::NotAttempted,
        resume_state: ResumeState::NotAttempted,
        leader_exit_known: false,
        live_members: None,
    }
}

/// Unified process/job cleanup and settlement proof. Used by the supervisor,
/// emergency unwind path and custody backend reclaimer/abandonment path.
fn cleanup_windows_lease(lease: &mut WindowsLease, deadline: Instant) -> BackendAttempt {
    if lease.process_settled {
        return BackendAttempt {
            disposition: BackendDisposition::Reclaimed,
            leader_exit_known: true,
            live_members: Some(0),
            last_error: None,
            historical_error: lease.historical_error.clone(),
            residual_ownership: false,
        };
    }
    if lease.ownership_lost {
        // Independent temporary handles remain disposable. In particular
        // our own writer must not keep a pending reader alive after loss.
        let _ = lease.close_child_handles_explicitly();
        let _ = lease.close_thread_handle_explicitly();
        return BackendAttempt {
            disposition: BackendDisposition::OwnershipLost,
            leader_exit_known: lease.leader_exit_known,
            live_members: None,
            last_error: lease.last_error.clone(),
            historical_error: lease.historical_error.clone(),
            residual_ownership: true,
        };
    }
    #[cfg(test)]
    test_seams::CLEANUP_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    #[cfg(test)]
    test_seams::maybe_panic_in_cleanup();
    if lease.job_raw().is_none()
        && !lease.process_proved
        && lease.assignment == AssignmentState::NotAttempted
    {
        // A lease with no private Job Object cannot establish the reviewed
        // settlement proof (for example the SE2b.1a synthetic acquisition
        // regressions). Preserve every handle and quarantine truthfully.
        return BackendAttempt {
            disposition: BackendDisposition::Quarantined,
            leader_exit_known: lease.leader_exit_known,
            live_members: None,
            last_error: Some(
                "lease holds no private Job Object; process settlement cannot be proven, \
                 not reclaimed"
                    .to_string(),
            ),
            historical_error: lease.historical_error.clone(),
            residual_ownership: lease.has_residual_ownership(),
        };
    }
    let _ = lease.close_child_handles_explicitly();
    let _ = lease.close_thread_handle_explicitly();
    lease.setup_cleanup_failed =
        lease.child_stdin.is_some() || lease.child_stdout.is_some() || lease.thread.is_some();

    if !lease.process_proved {
        let settle_budget = deadline.saturating_duration_since(Instant::now());
        let mut termination_job_done = false;
        let mut termination_process_done = false;
        let mut last_active: Option<u32> = None;

        loop {
            if lease.assignment == AssignmentState::AttemptedUnknown && !lease.job_lost {
                match (lease.process_raw(), lease.job_raw()) {
                    (Some(process), Some(job)) => match process_is_in_job(process, job) {
                        Ok(true) => lease.assignment = AssignmentState::Confirmed,
                        Ok(false) => lease.assignment = AssignmentState::Failed,
                        Err(code) if code == ERROR_INVALID_HANDLE => {
                            let process_probe = probe_handle_identity(process);
                            let job_probe = probe_handle_identity(job);
                            match (process_probe, job_probe) {
                                (
                                    HandleIdentityProbe::InvalidHandle,
                                    HandleIdentityProbe::InvalidHandle,
                                ) => {
                                    lease.mark_process_lost();
                                    lease.mark_job_lost();
                                }
                                (HandleIdentityProbe::InvalidHandle, _) => {
                                    lease.mark_process_lost();
                                }
                                (_, HandleIdentityProbe::InvalidHandle) => {
                                    lease.mark_job_lost();
                                }
                                (HandleIdentityProbe::Valid, HandleIdentityProbe::Valid) => {
                                    lease.last_error = Some(
                                        "assignment membership query reported invalid handle while both handles remain valid; ownership retained"
                                            .to_string(),
                                    );
                                }
                                (
                                    HandleIdentityProbe::Inconclusive(probe_code),
                                    _,
                                ) => {
                                    lease.last_error = Some(format!(
                                        "assignment membership query reported invalid handle; process identity probe inconclusive (Win32 error {probe_code}); handle retained"
                                    ));
                                }
                                (_, HandleIdentityProbe::Inconclusive(probe_code)) => {
                                    lease.last_error = Some(format!(
                                        "assignment membership query reported invalid handle; job identity probe inconclusive (Win32 error {probe_code}); handle retained"
                                    ));
                                }
                            }
                            if !lease.job_lost || lease.process_lost {
                                break;
                            }
                        }
                        Err(code) => {
                            lease.last_error = Some(format!(
                                "assignment membership query failed (Win32 error {code})"
                            ));
                        }
                    },
                    _ => {
                        if lease.job_raw().is_some() {
                            // A missing process field does not justify
                            // forgetting a still-owned Job Object handle.
                            lease.ownership_lost = true;
                            lease.last_error = Some(
                                "assignment state could not be resolved because the leader process handle is missing; private Job Object retained"
                                    .to_string(),
                            );
                        } else {
                            lease.mark_job_lost();
                        }
                        if !lease.job_lost {
                            break;
                        }
                    }
                }
            }

            let Some(process) = lease.process_raw() else {
                lease.mark_process_lost();
                break;
            };
            let mut leader_signaled = lease.leader_exit_known;
            match wait_process_handle(process, 0) {
                Ok(signaled) => {
                    leader_signaled |= signaled;
                    if signaled {
                        lease.leader_exit_known = true;
                        if lease.leader_exit_code.is_none() {
                            match exit_code_of_process(process) {
                                Ok(code) => lease.leader_exit_code = Some(code),
                                Err(code) if code == ERROR_INVALID_HANDLE => {
                                    lease.mark_process_lost();
                                    break;
                                }
                                Err(code) => {
                                    lease.last_error = Some(format!(
                                        "leader exit code unavailable (Win32 error {code})"
                                    ));
                                }
                            }
                        }
                    }
                }
                Err(code) if code == ERROR_INVALID_HANDLE => {
                    lease.mark_process_lost();
                    break;
                }
                Err(code) => {
                    lease.last_error = Some(format!(
                        "leader wait failed during settlement (Win32 error {code})"
                    ));
                }
            }

            // Losing the job invalidates only that identity. During this
            // attempt still settle the exact, possibly unassigned leader.
            let (active, active_query_error) = match lease.job_raw().map(query_job_active_processes)
            {
                Some(Ok(count)) => (Some(count), None),
                None | Some(Err(ERROR_INVALID_HANDLE)) => {
                    if !lease.job_lost {
                        lease.mark_job_lost();
                    }
                    (None, Some(ERROR_INVALID_HANDLE))
                }
                Some(Err(code)) => {
                    lease.last_error =
                        Some(format!("job accounting query failed (Win32 error {code})"));
                    (None, Some(code))
                }
            };
            last_active = active;

            if leader_signaled
                && active == Some(0)
                && (lease.assignment == AssignmentState::Confirmed
                    || lease.leader_exit_code.is_some())
                && lease.assignment != AssignmentState::AttemptedUnknown
                && !lease.ownership_lost
            {
                lease.process_proved = true;
                break;
            }

            let need_job_termination = matches!(
                lease.assignment,
                AssignmentState::Confirmed
                    | AssignmentState::AttemptedUnknown
                    | AssignmentState::Failed
            ) && (!leader_signaled
                || active.map(|count| count > 0).unwrap_or(true));
            if need_job_termination && !termination_job_done && !lease.job_lost {
                let job = lease.job_raw().expect("accounted private job");
                #[cfg(test)]
                test_seams::note_job_termination_observation(
                    leader_signaled,
                    active,
                    lease.assignment,
                    active_query_error,
                );
                #[cfg(not(test))]
                let _ = active_query_error;
                match terminate_job_handle(job) {
                    Ok(()) => termination_job_done = true,
                    Err(code) if code == ERROR_INVALID_HANDLE => {
                        lease.mark_job_lost();
                    }
                    Err(code) => {
                        lease.last_error =
                            Some(format!("job termination failed (Win32 error {code})"));
                    }
                }
            }

            if lease.job_lost && (leader_signaled || lease.assignment == AssignmentState::Confirmed)
            {
                break;
            }
            let need_process_termination = !leader_signaled
                && match lease.assignment {
                    AssignmentState::NotAttempted
                    | AssignmentState::AttemptedUnknown
                    | AssignmentState::Failed => true,
                    AssignmentState::Confirmed => !termination_job_done,
                };
            if need_process_termination && !termination_process_done {
                match terminate_process_handle(process) {
                    Ok(()) => termination_process_done = true,
                    Err(code) if code == ERROR_INVALID_HANDLE => {
                        lease.mark_process_lost();
                        break;
                    }
                    Err(code) => {
                        lease.last_error =
                            Some(format!("process termination failed (Win32 error {code})"));
                    }
                }
            }

            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(now);
            // A signalled process stays ready. Waiting on it cannot pace
            // retries for accounting or missing exit-code evidence.
            if leader_signaled {
                std::thread::sleep(remaining.min(SUPERVISOR_POLL_SLICE));
                continue;
            }
            let wait_ms = remaining.min(SUPERVISOR_POLL_SLICE).as_millis() as u32;
            if wait_ms == 0 {
                std::thread::sleep(remaining);
                continue;
            }
            match wait_process_handle(process, wait_ms) {
                Ok(_) => {}
                Err(code) if code == ERROR_INVALID_HANDLE => {
                    lease.mark_process_lost();
                    break;
                }
                Err(code) => {
                    lease.last_error = Some(format!(
                        "leader wait failed during settlement (Win32 error {code})"
                    ));
                    std::thread::sleep(
                        deadline
                            .saturating_duration_since(Instant::now())
                            .min(SUPERVISOR_POLL_SLICE),
                    );
                }
            }
        }

        if lease.ownership_lost {
            return BackendAttempt {
                disposition: BackendDisposition::OwnershipLost,
                leader_exit_known: lease.leader_exit_known,
                live_members: None,
                last_error: lease.last_error.clone(),
                historical_error: lease.historical_error.clone(),
                residual_ownership: true,
            };
        }

        if !lease.process_proved {
            let live_members =
                if lease.assignment == AssignmentState::Confirmed || lease.leader_exit_known {
                    last_active.map(|count| count as usize)
                } else {
                    None // private accounting can exclude the unconfirmed leader
                };
            return BackendAttempt {
                disposition: BackendDisposition::Unresolved,
                leader_exit_known: lease.leader_exit_known,
                live_members,
                last_error: Some(lease.last_error.clone().unwrap_or_else(|| {
                    format!("process settlement not confirmed within {settle_budget:?}")
                })),
                historical_error: lease.historical_error.clone(),
                residual_ownership: true,
            };
        }
    }

    // Positive process settlement proof is established and cached. Temporary
    // setup disposal is checked here, while settlement handle release remains
    // an explicit disposal phase after proof (never repeating termination).
    lease.setup_cleanup_failed =
        lease.child_stdin.is_some() || lease.child_stdout.is_some() || lease.thread.is_some();
    if lease.setup_cleanup_failed {
        let last_error = lease.last_error.clone().unwrap_or_else(|| {
            "process settlement proved but temporary setup disposal is incomplete".to_string()
        });
        return BackendAttempt {
            disposition: BackendDisposition::Unresolved,
            leader_exit_known: true,
            live_members: Some(0),
            last_error: Some(last_error),
            historical_error: lease.historical_error.clone(),
            residual_ownership: true,
        };
    }
    BackendAttempt {
        disposition: BackendDisposition::Reclaimed,
        leader_exit_known: true,
        live_members: Some(0),
        last_error: None,
        historical_error: lease.historical_error.clone(),
        residual_ownership: false,
    }
}

/// Only the inline and emergency paths own this publication. The shared
/// reclaimer counts its own attempts, including its authorized final pass.
fn inline_cleanup(
    reservation: Option<&CustodyReservation<WindowsBackend>>,
    lease: &mut WindowsLease,
) -> BackendAttempt {
    inline_capture_cleanup(reservation, lease, None)
}

fn inline_capture_cleanup(
    reservation: Option<&CustodyReservation<WindowsBackend>>,
    lease: &mut WindowsLease,
    capture: Option<&mut Capture<'_>>,
) -> BackendAttempt {
    let outer = *lease
        .inline_cutoff
        .get_or_insert_with(|| Instant::now() + combined::INLINE_BOUND);
    if (!lease.process_settled && !lease.ownership_lost) || lease.has_reader_resources() {
        reservation
            .expect("registered process")
            .begin_cleanup_attempt(lease.leader_exit_known);
    }
    let process_end = outer - reader::REAP_BOUND - reader::DRAIN_BOUND;
    cleanup_until(lease, process_end, outer, capture)
}

/// Complete cleanup operation used by the supervisor, emergency recovery
/// and custody attempts: process/job settlement proof followed by post-proof
/// disposal and finalization while borrowing the same lease. Callers keep the
/// actual owner outside their protected catch boundary.
fn cleanup_and_finalize_windows_lease(
    lease: &mut WindowsLease,
    budget: Duration,
) -> BackendAttempt {
    let now = Instant::now();
    let outer = now.checked_add(budget).unwrap_or(now);
    // A separately authorized backend attempt gets its own reap window.
    // Inline unwind shares the original cutoffs, including an interrupted reap.
    lease.reap_cutoff = None;
    cleanup_until(
        lease,
        outer.min(now + TERMINATION_SETTLEMENT_BOUND),
        outer,
        None,
    )
}

fn cleanup_until(
    lease: &mut WindowsLease,
    process_end: Instant,
    outer: Instant,
    capture: Option<&mut Capture<'_>>,
) -> BackendAttempt {
    // The process-only disposition is provisional until reader completion
    // and all disposal evidence have been checked. Never publish it directly.
    let mut attempt = cleanup_windows_lease(lease, process_end);
    if attempt.disposition == BackendDisposition::Reclaimed && !lease.process_settled {
        if let Err(reason) = lease.dispose_settled_handles() {
            attempt.disposition = BackendDisposition::Unresolved;
            attempt.last_error = Some(reason);
            attempt.residual_ownership = true;
        }
    }
    combined::finish_reader(lease, outer, capture, &mut attempt);
    if let Some(reason) = lease.disposal_loss() {
        attempt.disposition = BackendDisposition::OwnershipLost;
        attempt.residual_ownership = lease.ownership_lost || lease.has_residual_ownership();
        attempt.last_error = Some(match attempt.last_error.take() {
            Some(previous) => format!("{previous}; {reason}"),
            None => reason.into(),
        });
    }
    attempt
}

struct SupervisionOutcome {
    outcome: ExecOutcome,
    attempt: BackendAttempt,
    assignment_state: AssignmentState,
    resume_state: ResumeState,
    leader_exit_known: bool,
}

fn supervise_published_process(
    published: &mut PublishedProcess,
    control: &ExecControl,
    deadline: Instant,
    capture: &mut Capture<'_>,
) -> SupervisionOutcome {
    let lease = published
        .lease
        .as_mut()
        .expect("published process always holds a lease");
    let mut cause: Option<TerminalCause> = None;

    // Check cancellation then expiry after creation and before assignment.
    #[cfg(test)]
    test_seams::maybe_cancel_at(test_seams::STAGE_AFTER_CREATION, control);
    if control.is_cancelled() {
        cause = Some(TerminalCause::Cancelled);
    } else if Instant::now() >= deadline {
        cause = Some(TerminalCause::TimedOut);
    }
    if cause.is_none() {
        lease.assignment = AssignmentState::AttemptedUnknown;
        #[cfg(test)]
        let forced_unknown = test_seams::take_assignment_unknown();
        #[cfg(not(test))]
        let forced_unknown = false;
        if !forced_unknown {
            #[cfg(test)]
            let forced_failure = test_seams::take_assignment_failure();
            #[cfg(not(test))]
            let forced_failure: Option<u32> = None;
            if let Some(error) = forced_failure {
                lease.assignment = AssignmentState::Failed;
                lease.assignment_error = Some(error);
            } else {
                match (lease.job_raw(), lease.process_raw()) {
                    (Some(job), Some(process)) => {
                        #[cfg(test)]
                        test_seams::note_assign_call();
                        // SAFETY: both handles are checked owned handles.
                        let ok = unsafe { AssignProcessToJobObject(job, process) };
                        let error = if ok == 0 {
                            Some(unsafe { GetLastError() })
                        } else {
                            None
                        };
                        if ok != 0 {
                            lease.assignment = AssignmentState::Confirmed;
                        } else {
                            lease.assignment = AssignmentState::Failed;
                            lease.assignment_error = error;
                        }
                    }
                    _ => {
                        // Let settlement distinguish which identity is missing
                        // and use any independently owned unassigned leader.
                        cause = Some(TerminalCause::Uncertain(
                            "owned job or process handle missing before assignment".to_string(),
                        ));
                    }
                }
            }
        }
        if cause.is_none() {
            match lease.assignment {
                AssignmentState::Confirmed => {
                    #[cfg(test)]
                    test_seams::maybe_cancel_at(test_seams::STAGE_AFTER_ASSIGNMENT, control);
                    if control.is_cancelled() {
                        cause = Some(TerminalCause::Cancelled);
                    } else if Instant::now() >= deadline {
                        cause = Some(TerminalCause::TimedOut);
                    }
                }
                AssignmentState::AttemptedUnknown => {
                    cause = Some(TerminalCause::SpawnFailed(
                        "job assignment outcome unknown; process was never resumed".to_string(),
                    ));
                }
                AssignmentState::Failed => {
                    cause = Some(TerminalCause::SpawnFailed(format!(
                        "job assignment failed (Win32 error {}); process was never resumed",
                        lease.assignment_error.unwrap_or(0)
                    )));
                }
                AssignmentState::NotAttempted => {
                    cause = Some(TerminalCause::SpawnFailed(
                        "job assignment was not attempted; process was never resumed".to_string(),
                    ));
                }
            }
        }
    }

    if cause.is_none() {
        if let Err(error) = lease.close_child_handles_explicitly() {
            cause = Some(TerminalCause::SpawnFailed(format!(
                "failed to close parent child standard handles (Win32 error {})",
                error.code
            )));
        } else {
            #[cfg(test)]
            test_seams::note_child_handles_closed();
        }
    }

    // Final pre-resume decision boundary: cancellation is checked before
    // expiry immediately before entering ResumeThread. A cancellation arriving
    // between this check and the syscall can still allow execution; shutdown
    // closes admission, not an in-flight system call.
    if cause.is_none() {
        #[cfg(test)]
        test_seams::maybe_block_before_final_pre_resume();
        #[cfg(test)]
        tests::stability::assigned(lease);
        #[cfg(test)]
        test_seams::maybe_cancel_at(test_seams::STAGE_BEFORE_FINAL_PRE_RESUME, control);
        if control.is_cancelled() {
            cause = Some(TerminalCause::Cancelled);
        } else if Instant::now() >= deadline {
            cause = Some(TerminalCause::TimedOut);
        }
    }

    if cause.is_none() {
        match lease.thread_raw() {
            Some(thread) => {
                // Enter the ambiguous state before the syscall so an interrupted
                // success can never become a pre-execution failure.
                lease.resume = ResumeState::EnteredAmbiguous;
                let (raw_result, last_error) = call_resume_thread(thread);
                let classification = classify_resume_thread(raw_result, last_error);
                lease.resume = match classification {
                    ResumeThreadClass::Released => ResumeState::Released,
                    ResumeThreadClass::AlreadyUnsuspended => ResumeState::AlreadyUnsuspended,
                    ResumeThreadClass::StillSuspended(return_value) => {
                        ResumeState::StillSuspended(return_value)
                    }
                    ResumeThreadClass::CallFailed(error) => ResumeState::Failed(error),
                };
                let _ = lease.close_thread_handle_explicitly();
                match classification {
                    ResumeThreadClass::Released => {}
                    ResumeThreadClass::AlreadyUnsuspended => {
                        cause = Some(TerminalCause::Uncertain(
                            "ResumeThread returned 0 (already unsuspended); execution history uncertain"
                                .to_string(),
                        ));
                    }
                    ResumeThreadClass::StillSuspended(return_value) => {
                        cause = Some(TerminalCause::Uncertain(format!(
                            "ResumeThread returned unexpected suspend count {return_value}; execution history uncertain"
                        )));
                    }
                    ResumeThreadClass::CallFailed(error) => {
                        cause = Some(TerminalCause::Uncertain(format!(
                            "ResumeThread failed (Win32 error {error}); execution history uncertain"
                        )));
                    }
                }
            }
            None => {
                lease.mark_process_lost();
                cause = Some(TerminalCause::Uncertain(
                    "owned thread handle missing before resume".to_string(),
                ));
            }
        }
    }

    if cause.is_none() {
        cause = Some(supervise_running_leader(lease, control, deadline, capture));
    }
    let cause = cause.expect("supervision always establishes a terminal cause");
    #[cfg(test)]
    tests::stability::stamp("decision");
    let attempt = inline_capture_cleanup(published.reservation.as_ref(), lease, Some(capture));
    SupervisionOutcome {
        outcome: cause.into_outcome(),
        attempt,
        assignment_state: lease.assignment,
        resume_state: lease.resume,
        leader_exit_known: lease.leader_exit_known,
    }
}

impl PublishedProcess {
    /// Emergency cleanup borrows the published owner for the complete
    /// protected operation: termination, waiting, job accounting, exit
    /// observation, settlement classification, post-proof handle disposal
    /// and finalization. The caller keeps `self` outside catch_unwind so a
    /// secondary panic can deposit the actual residual lease.
    fn emergency_cleanup_and_finalize(
        &mut self,
    ) -> (BackendAttempt, AssignmentState, ResumeState, bool) {
        let Some(lease) = self.lease.as_mut() else {
            return (
                BackendAttempt {
                    disposition: BackendDisposition::Quarantined,
                    leader_exit_known: false,
                    live_members: None,
                    last_error: Some(
                        "published lease missing during emergency cleanup".to_string(),
                    ),
                    historical_error: None,
                    residual_ownership: true,
                },
                AssignmentState::NotAttempted,
                ResumeState::NotAttempted,
                false,
            );
        };
        if let Some(reader) = &mut lease.reader {
            reader.stop_after_panic();
        }
        let attempt = inline_cleanup(self.reservation.as_ref(), lease);
        (
            attempt,
            lease.assignment,
            lease.resume,
            lease.leader_exit_known,
        )
    }
}

/// Create, contain, supervise and settle one native Windows process.
///
/// The absolute monotonic deadline is established before preparation. The
/// registry reservation and dispatch identity exist before process creation;
/// the private Job Object and child standard handles are moved into the armed
/// lease before the single raw `CreateProcessW` acquisition closure runs.
pub(crate) fn execute_process(
    registry: &WindowsOwnershipRegistry,
    dispatch_id: DispatchId,
    spec: &mut WindowsProcessSpec,
    control: ExecControl,
) -> WindowsProcessRun {
    execute_with_output(
        registry,
        dispatch_id,
        spec,
        control,
        OutputLimits::default(),
        &[],
        &mut |_| {},
    )
}

/// Capture uses the admitted private pipe. No consumer or secret
/// reference is ever transferred to custody.
pub(crate) fn execute_with_output(
    registry: &WindowsOwnershipRegistry,
    dispatch_id: DispatchId,
    spec: &mut WindowsProcessSpec,
    control: ExecControl,
    limits: OutputLimits,
    secrets: &[String],
    progress: &mut dyn FnMut(&BoundedCollector),
) -> WindowsProcessRun {
    let started = Instant::now();
    // A residual is disposal-only. Never put interrupted or ambiguous
    // handles back into the inheritance list on accidental spec reuse.
    #[cfg(test)]
    if spec.stdio.is_some() {
        assert!(
            spec.stdio
                .as_ref()
                .is_some_and(|io| io.stdin.close_state == HandleCloseState::Open
                    && io.stdin_raw().is_some()
                    && match (&io.stdout, &io.reader) {
                        (Some(writer), None) =>
                            writer.close_state == HandleCloseState::Open && writer.raw().is_some(),
                        (None, Some(reader)) => !reader.residual() && reader.io_settled(),
                        _ => false,
                    }),
            "execution requires fresh child stdio"
        );
    }
    #[cfg(test)]
    let stdio = &mut spec.stdio;
    #[cfg(not(test))]
    let stdio = &mut None;
    let mut setup = PrelaunchSetup::new(stdio);
    let execution_id = spec.execution_id;
    let timeout_clamped = spec.timeout_clamped;
    let timeout = spec.timeout;
    let application = &spec.application;
    let cwd = &spec.cwd;
    let command_line = &mut spec.command_line;
    let environment_block = &spec.environment_block;
    let deadline = match started.checked_add(timeout) {
        Some(deadline) => deadline,
        None => {
            return finish_prelaunch_run(
                &mut setup,
                execution_id,
                timeout_clamped,
                started,
                ExecOutcome::SpawnFailed(
                    "timeout is out of range and cannot form an absolute deadline".to_string(),
                ),
            );
        }
    };

    #[cfg(test)]
    tests::stability::deadline(started, deadline);
    let application_wide = match validate_absolute_path(application) {
        Ok(wide) => wide,
        Err(reason) => {
            return finish_prelaunch_run(
                &mut setup,
                execution_id,
                timeout_clamped,
                started,
                ExecOutcome::SpawnFailed(reason),
            );
        }
    };
    let cwd_wide = match validate_absolute_path(cwd) {
        Ok(wide) => wide,
        Err(reason) => {
            return finish_prelaunch_run(
                &mut setup,
                execution_id,
                timeout_clamped,
                started,
                ExecOutcome::SpawnFailed(reason),
            );
        }
    };
    if let Err(reason) = validate_command_line(command_line) {
        return finish_prelaunch_run(
            &mut setup,
            execution_id,
            timeout_clamped,
            started,
            ExecOutcome::SpawnFailed(reason),
        );
    }
    if let Err(reason) = validate_environment_block(environment_block) {
        return finish_prelaunch_run(
            &mut setup,
            execution_id,
            timeout_clamped,
            started,
            ExecOutcome::SpawnFailed(reason),
        );
    }

    if control.is_cancelled() {
        return finish_prelaunch_run(
            &mut setup,
            execution_id,
            timeout_clamped,
            started,
            ExecOutcome::Cancelled,
        );
    }
    if Instant::now() >= deadline {
        return finish_prelaunch_run(
            &mut setup,
            execution_id,
            timeout_clamped,
            started,
            ExecOutcome::TimedOut,
        );
    }

    #[cfg(test)]
    if test_seams::PANIC_BEFORE_RESERVE.swap(false, std::sync::atomic::Ordering::SeqCst) {
        panic!("pre-reservation");
    }
    let pre = match registry.reserve_pre_creation(dispatch_id, execution_id, control.clone()) {
        Ok(pre) => pre,
        Err(reason) => {
            return finish_prelaunch_run(
                &mut setup,
                execution_id,
                timeout_clamped,
                started,
                ExecOutcome::SpawnFailed(reason),
            );
        }
    };
    setup.install_admission(pre);

    if let Err(mut reason) = install_private_job(&mut setup) {
        // Keep the job in its guarded slot even if the first close unwinds.
        if let Some(message) = disposal_residual_message(
            "private Job Object cleanup", close_optional_owned(&mut setup.job),
        ) {
            reason.push_str("; ");
            reason.push_str(&message);
        }
        return finish_prelaunch_run(
            &mut setup, execution_id, timeout_clamped, started, ExecOutcome::SpawnFailed(reason),
        );
    }
    let mut capture = Capture::new(limits, secrets, progress);
    if let Err(reason) = setup.prepare_stdio() {
        return finish_prelaunch_run(
            &mut setup, execution_id, timeout_clamped, started, ExecOutcome::SpawnFailed(reason),
        );
    }
    if let Err(code) = setup.stdio().make_inheritable() {
        return finish_prelaunch_run(
            &mut setup,
            execution_id,
            timeout_clamped,
            started,
            ExecOutcome::SpawnFailed(format!(
                "child standard handles could not be made inheritable (Win32 error {code})"
            )),
        );
    }
    let stdin_raw = setup.stdio().stdin_raw().expect("owned child stdin");
    let stdout_raw = setup.stdio().stdout_raw().expect("owned child stdout");
    if stdin_raw == stdout_raw {
        return finish_prelaunch_run(
            &mut setup,
            execution_id,
            timeout_clamped,
            started,
            ExecOutcome::SpawnFailed(
                "child standard handles must be two distinct inheritable handles".to_string(),
            ),
        );
    }
    let mut attributes = match ProcThreadAttributeList::new([stdin_raw, stdout_raw]) {
        Ok(attributes) => attributes,
        Err(reason) => {
            return finish_prelaunch_run(
                &mut setup,
                execution_id,
                timeout_clamped,
                started,
                ExecOutcome::SpawnFailed(reason),
            );
        }
    };

    // Final pre-launch check after preparation: cancellation then expiry.
    if control.is_cancelled() {
        attributes.delete();
        return finish_prelaunch_run(
            &mut setup,
            execution_id,
            timeout_clamped,
            started,
            ExecOutcome::Cancelled,
        );
    }
    if Instant::now() >= deadline {
        attributes.delete();
        return finish_prelaunch_run(
            &mut setup,
            execution_id,
            timeout_clamped,
            started,
            ExecOutcome::TimedOut,
        );
    }

    let mut startup_info = STARTUPINFOEXW::default();
    startup_info.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup_info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup_info.StartupInfo.hStdInput = stdin_raw;
    startup_info.StartupInfo.hStdOutput = stdout_raw;
    startup_info.StartupInfo.hStdError = stdout_raw;
    startup_info.lpAttributeList = attributes.raw();

    #[cfg(test)]
    test_seams::maybe_panic_before_arming();
    let (admission, job, stdio) = setup.take_admitted_armed_setup();
    let armed = admission.arm_process_output_slot_with_setup(job, stdio);
    let startup_info_ptr = &startup_info as *const STARTUPINFOEXW as *const STARTUPINFOW;
    let command_line_ptr = command_line.as_mut_ptr();
    let environment_ptr = environment_block.as_ptr() as *const std::ffi::c_void;
    let creation_flags =
        CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT;
    let acquire_result = armed.acquire_process(|outputs| {
        // SAFETY: every pointer refers to stable storage prepared above and
        // live across this raw CreateProcessW invocation; the closure only
        // returns the raw BOOL with no intervening fallible work.
        unsafe {
            CreateProcessW(
                application_wide.as_ptr(),
                command_line_ptr,
                ptr::null(),
                ptr::null(),
                1,
                creation_flags,
                environment_ptr,
                cwd_wide.as_ptr(),
                startup_info_ptr,
                outputs,
            ) != 0
        }
    });
    attributes.delete();
    let mut published = match acquire_result {
        Ok(published) => published,
        Err(failure) => {
            let cleanup = match failure.cleanup_error {
                Some(reason) => CleanupStatus::Failed(CleanupFailure::new(reason)),
                None => CleanupStatus::Complete,
            };
            let mut run = pre_spawn_run(
                execution_id,
                timeout_clamped,
                started,
                ExecOutcome::SpawnFailed(format!(
                    "CreateProcessW failed (Win32 error {})",
                    failure.last_error.unwrap_or(0)
                )),
                cleanup,
            );
            run.result.custody_id = failure.custody_id;
            return run;
        }
    };
    // Keep all preparation storage alive through the CreateProcessW call.
    let _ = (
        &application_wide,
        &command_line,
        &environment_block,
        &cwd_wide,
        &startup_info,
        &attributes,
    );

    let supervised = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(test)]
        test_seams::maybe_panic_after_publication();
        supervise_published_process(&mut published, &control, deadline, &mut capture)
    }));
    let supervision = match supervised {
        Ok(supervision) => supervision,
        Err(payload) => {
            let emergency = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                published.emergency_cleanup_and_finalize()
            }));
            match emergency {
                Ok((attempt, assignment_state, resume_state, leader_exit_known)) => {
                    let last_error = attempt.last_error.clone();
                    let live_members = attempt.live_members;
                    let _ = assignment_state;
                    let _ = resume_state;
                    let _ = leader_exit_known;
                    let _ = published.settle(last_error, live_members);
                }
                Err(_secondary) => {
                    // Emergency cleanup or post-proof disposal unwound. The
                    // published owner still holds the actual lease; deposit it
                    // through the existing accountable sink without running
                    // active supervision, then preserve the original payload.
                    published.deposit_residual_ownership();
                }
            }
            std::panic::resume_unwind(payload);
        }
    };

    let cleanup = cleanup_status_from_attempt(&supervision.attempt);
    let (last_error, live_members) = match supervision.attempt.disposition {
        BackendDisposition::Reclaimed => (None, None),
        _ => (
            supervision.attempt.last_error.clone(),
            supervision.attempt.live_members,
        ),
    };
    let stream = published
        .lease
        .as_ref()
        .and_then(|lease| lease.reader.as_ref())
        .map(|reader| combined::stream_report(reader.evidence()));
    let custody_id = published.settle(last_error, live_members);
    let (output, redactions) = if stream.is_some() {
        capture.finish()
    } else {
        (OutputExcerpt::empty(), 0)
    };
    let result = ExecResult {
        execution_id,
        outcome: supervision.outcome,
        duration: started.elapsed(),
        timeout_clamped,
        output,
        redactions,
        cleanup,
        custody_id,
        stream,
    };
    WindowsProcessRun {
        result,
        assignment_state: supervision.assignment_state,
        resume_state: supervision.resume_state,
        leader_exit_known: supervision.leader_exit_known,
        live_members: supervision.attempt.live_members,
    }
}

#[cfg(test)]
pub(crate) mod tests;
