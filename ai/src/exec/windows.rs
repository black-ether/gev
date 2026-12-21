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
pub(crate) mod test_seams {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::Mutex;

    pub(crate) const STAGE_AFTER_CREATION: u8 = 1;
    pub(crate) const STAGE_AFTER_ASSIGNMENT: u8 = 2;
    pub(crate) const STAGE_BEFORE_FINAL_PRE_RESUME: u8 = 3;

    static PANIC_BEFORE_ACQUISITION: AtomicBool = AtomicBool::new(false);
    static PANIC_AFTER_ACQUISITION_SUCCESS: AtomicBool = AtomicBool::new(false);
    static PANIC_AFTER_PUBLICATION: AtomicBool = AtomicBool::new(false);
    pub(super) static DENY_TERMINATE: AtomicBool = AtomicBool::new(false);
    pub(super) static DENY_EXIT_CODE: AtomicBool = AtomicBool::new(false);
    pub(super) static CLEANUP_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub(super) static QUERY_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub(super) static ABANDONED_JOB: AtomicUsize = AtomicUsize::new(0);
    pub(super) static PANIC_BEFORE_RESERVE: AtomicBool = AtomicBool::new(false);
    static PANIC_BEFORE_ARMING: AtomicBool = AtomicBool::new(false);
    static PANIC_BEFORE_CLOSE: AtomicBool = AtomicBool::new(false);
    static CAPTURE_SPAWN_ARMED: AtomicBool = AtomicBool::new(false);
    static CANCEL_STAGE: AtomicU64 = AtomicU64::new(0);
    static PRE_RESUME_BARRIER_ARMED: AtomicBool = AtomicBool::new(false);
    static PRE_RESUME_BARRIER_ENTERED: AtomicBool = AtomicBool::new(false);
    static PRE_RESUME_BARRIER_RELEASED: AtomicBool = AtomicBool::new(false);
    static FORCE_ASSIGNMENT_UNKNOWN: AtomicBool = AtomicBool::new(false);
    static CHILD_HANDLES_CLOSED: AtomicBool = AtomicBool::new(false);
    static FORCED_ASSIGNMENT_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
    static FORCED_RESUME: Mutex<Option<(u32, u32)>> = Mutex::new(None);
    static JOB_QUERY_FAILURE: Mutex<Option<(u32, usize)>> = Mutex::new(None);
    static FORCED_JOB_CREATION_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
    static FORCED_JOB_CONFIGURATION_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
    static FORCED_ATTRIBUTE_LIST_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
    static CLEANUP_PANIC_MESSAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static CAPTURED_SPAWN: Mutex<Option<CapturedSpawn>> = Mutex::new(None);
    static HANDLE_PROBE_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
    static PANIC_ON_CAPTURED_PROCESS_CLOSE: AtomicBool = AtomicBool::new(false);
    static LAST_SETUP_JOB: Mutex<Option<usize>> = Mutex::new(None);
    static PROTECT_NEXT_SETUP_JOB: AtomicBool = AtomicBool::new(false);
    static JOB_TERMINATION_OBSERVATIONS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    // Last tracked state per numeric handle value: true while an owned value
    // was acquired, false after successful native close. Tracking acquisition
    // prevents a later reused handle slot from being mistaken for an earlier
    // closed handle.
    static HANDLE_STATES: Mutex<Option<HashMap<usize, bool>>> = Mutex::new(None);

    static ASSIGN_CALLS: AtomicUsize = AtomicUsize::new(0);
    static RESUME_CALLS: AtomicUsize = AtomicUsize::new(0);
    static TERMINATE_JOB_CALLS: AtomicUsize = AtomicUsize::new(0);
    static TERMINATE_PROCESS_CALLS: AtomicUsize = AtomicUsize::new(0);
    static GLOBAL_CLOSE_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);

    thread_local! {
        static CLOSE_ATTEMPTS: Cell<usize> = const { Cell::new(0) };
    }

    /// Handles captured immediately after confirmed acquisition ownership was
    /// recorded, for test-only observation of non-inheritance and disposal.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct CapturedSpawn {
        pub(crate) process_id: u32,
        pub(crate) job: usize,
        pub(crate) process: usize,
        pub(crate) thread: usize,
        pub(crate) child_stdin: usize,
        pub(crate) child_stdout: usize,
    }

    pub(crate) fn arm_panic_before_acquisition() {
        PANIC_BEFORE_ACQUISITION.store(true, Ordering::SeqCst);
    }

    pub(crate) fn arm_panic_after_acquisition_success() {
        PANIC_AFTER_ACQUISITION_SUCCESS.store(true, Ordering::SeqCst);
    }

    pub(crate) fn arm_panic_after_publication() {
        PANIC_AFTER_PUBLICATION.store(true, Ordering::SeqCst);
    }

    pub(crate) fn arm_panic_before_arming() {
        PANIC_BEFORE_ARMING.store(true, Ordering::SeqCst);
    }

    pub(crate) fn maybe_panic_before_arming() {
        if PANIC_BEFORE_ARMING.swap(false, Ordering::SeqCst) {
            panic!("ownership test seam: panic after setup before arming");
        }
    }

    pub(crate) fn arm_panic_before_close() {
        PANIC_BEFORE_CLOSE.store(true, Ordering::SeqCst);
    }

    pub(crate) fn maybe_panic_before_close() {
        if PANIC_BEFORE_CLOSE.swap(false, Ordering::SeqCst) {
            panic!("ownership test seam: panic immediately before native CloseHandle");
        }
    }

    /// Deterministic fault seam inside the protected acquisition operation
    /// after arming but before the acquisition attempt is marked. Unwinding
    /// here must roll back as no-spawn without fabricating ownership.
    pub(crate) fn maybe_panic_before_acquisition_attempt() {
        if PANIC_BEFORE_ACQUISITION.swap(false, Ordering::SeqCst) {
            panic!("ownership test seam: panic after arming before acquisition");
        }
    }

    /// Deterministic fault seam after confirmed acquisition success has been
    /// recorded in the lease, but before normal publication returns to the
    /// caller. Unwinding here must retain the actual handles.
    pub(crate) fn maybe_panic_after_acquisition_success() {
        if PANIC_AFTER_ACQUISITION_SUCCESS.swap(false, Ordering::SeqCst) {
            panic!(
                "ownership test seam: panic after confirmed acquisition success before publication"
            );
        }
    }

    /// Deterministic fault seam immediately after publication: simulates a
    /// panic while the published owner is live, exercising deposit/quarantine
    /// without destructive Drop cleanup.
    pub(crate) fn maybe_panic_after_publication() {
        if PANIC_AFTER_PUBLICATION.swap(false, Ordering::SeqCst) {
            panic!("ownership test seam: panic after publication");
        }
    }

    pub(crate) fn arm_capture_spawn() {
        CAPTURE_SPAWN_ARMED.store(true, Ordering::SeqCst);
        *CAPTURED_SPAWN.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub(crate) fn maybe_capture_spawn(
        process_id: u32,
        job: Option<usize>,
        process: Option<usize>,
        thread: Option<usize>,
        child_stdin: Option<usize>,
        child_stdout: Option<usize>,
    ) {
        if CAPTURE_SPAWN_ARMED.swap(false, Ordering::SeqCst) {
            for raw in [job, process, thread, child_stdin, child_stdout]
                .into_iter()
                .flatten()
            {
                note_handle_open(raw as super::HANDLE);
            }
            *CAPTURED_SPAWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(CapturedSpawn {
                process_id,
                job: job.unwrap_or(0),
                process: process.unwrap_or(0),
                thread: thread.unwrap_or(0),
                child_stdin: child_stdin.unwrap_or(0),
                child_stdout: child_stdout.unwrap_or(0),
            });
        }
    }

    pub(crate) fn captured_spawn() -> Option<CapturedSpawn> {
        *CAPTURED_SPAWN.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn arm_cancel_at(stage: u8) {
        CANCEL_STAGE.store(stage as u64, Ordering::SeqCst);
    }

    pub(crate) fn arm_pre_resume_barrier() {
        PRE_RESUME_BARRIER_ENTERED.store(false, Ordering::SeqCst);
        PRE_RESUME_BARRIER_RELEASED.store(false, Ordering::SeqCst);
        PRE_RESUME_BARRIER_ARMED.store(true, Ordering::SeqCst);
    }

    pub(crate) fn release_pre_resume_barrier() {
        PRE_RESUME_BARRIER_RELEASED.store(true, Ordering::SeqCst);
    }

    pub(crate) fn reset_pre_resume_barrier() {
        PRE_RESUME_BARRIER_ARMED.store(false, Ordering::SeqCst);
        PRE_RESUME_BARRIER_RELEASED.store(true, Ordering::SeqCst);
    }

    pub(crate) fn maybe_block_before_final_pre_resume() {
        if PRE_RESUME_BARRIER_ARMED.swap(false, Ordering::SeqCst) {
            PRE_RESUME_BARRIER_ENTERED.store(true, Ordering::SeqCst);
            while !PRE_RESUME_BARRIER_RELEASED.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }

    pub(crate) fn pre_resume_barrier_entered() -> bool {
        PRE_RESUME_BARRIER_ENTERED.load(Ordering::SeqCst)
    }

    pub(crate) fn maybe_cancel_at(stage: u8, control: &super::ExecControl) {
        if CANCEL_STAGE
            .compare_exchange(stage as u64, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            control.cancel();
        }
    }

    pub(crate) fn note_child_handles_closed() {
        CHILD_HANDLES_CLOSED.store(true, Ordering::SeqCst);
    }

    pub(crate) fn child_handles_closed() -> bool {
        CHILD_HANDLES_CLOSED.load(Ordering::SeqCst)
    }

    pub(crate) fn arm_assignment_unknown() {
        FORCE_ASSIGNMENT_UNKNOWN.store(true, Ordering::SeqCst);
    }

    pub(crate) fn take_assignment_unknown() -> bool {
        FORCE_ASSIGNMENT_UNKNOWN.swap(false, Ordering::SeqCst)
    }

    pub(crate) fn arm_assignment_failure(error: u32) {
        *FORCED_ASSIGNMENT_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(error);
    }

    pub(crate) fn arm_job_creation_failure(error: u32) {
        *FORCED_JOB_CREATION_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(error);
    }

    pub(crate) fn take_job_creation_failure() -> Option<u32> {
        FORCED_JOB_CREATION_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub(crate) fn arm_job_configuration_failure(error: u32) {
        *FORCED_JOB_CONFIGURATION_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(error);
    }

    pub(crate) fn take_job_configuration_failure() -> Option<u32> {
        FORCED_JOB_CONFIGURATION_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub(crate) fn arm_attribute_list_failure(error: u32) {
        *FORCED_ATTRIBUTE_LIST_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(error);
    }

    pub(crate) fn take_attribute_list_failure() -> Option<u32> {
        FORCED_ATTRIBUTE_LIST_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub(crate) fn arm_handle_probe_failure(error: u32) {
        *HANDLE_PROBE_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(error);
    }

    pub(crate) fn take_handle_probe_failure() -> Option<u32> {
        HANDLE_PROBE_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub(crate) fn arm_panic_on_captured_process_close() {
        PANIC_ON_CAPTURED_PROCESS_CLOSE.store(true, Ordering::SeqCst);
    }

    pub(crate) fn maybe_panic_on_captured_process_close(raw: super::HANDLE) {
        if PANIC_ON_CAPTURED_PROCESS_CLOSE.load(Ordering::SeqCst)
            && captured_spawn()
                .is_some_and(|captured| captured.process == raw as usize)
            && PANIC_ON_CAPTURED_PROCESS_CLOSE.swap(false, Ordering::SeqCst)
        {
            panic!("ownership test seam: panic before closing captured process after proof");
        }
    }

    pub(crate) fn arm_capture_setup_job() {
        *LAST_SETUP_JOB.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub(crate) fn note_setup_job(raw: super::HANDLE) {
        *LAST_SETUP_JOB.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(raw as usize);
    }

    pub(crate) fn setup_job_raw() -> Option<usize> {
        *LAST_SETUP_JOB.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn arm_protect_next_setup_job() {
        PROTECT_NEXT_SETUP_JOB.store(true, Ordering::SeqCst);
    }

    pub(crate) fn maybe_protect_setup_job(raw: super::HANDLE) {
        if PROTECT_NEXT_SETUP_JOB.swap(false, Ordering::SeqCst) {
            let mask = windows_sys::Win32::Foundation::HANDLE_FLAG_PROTECT_FROM_CLOSE;
            // SAFETY: `raw` is a newly acquired valid job handle in a test.
            let ok = unsafe {
                windows_sys::Win32::Foundation::SetHandleInformation(raw, mask, mask)
            };
            assert_ne!(ok, 0, "protect setup job handle");
        }
    }

    pub(crate) fn note_job_termination_observation(
        leader_signaled: bool,
        active: Option<u32>,
        assignment: super::AssignmentState,
        query_error: Option<u32>,
    ) {
        JOB_TERMINATION_OBSERVATIONS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(format!(
                "leader_signaled={leader_signaled} active={active:?} assignment={assignment:?} query_error={query_error:?}"
            ));
    }

    pub(crate) fn job_termination_observations() -> Vec<String> {
        JOB_TERMINATION_OBSERVATIONS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn note_handle_open(raw: super::HANDLE) {
        HANDLE_STATES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(raw as usize, true);
    }

    pub(crate) fn note_closed_handle(raw: super::HANDLE) {
        HANDLE_STATES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(raw as usize, false);
    }

    pub(crate) fn handle_was_closed(raw: super::HANDLE) -> bool {
        HANDLE_STATES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|states| states.get(&(raw as usize)).copied())
            == Some(false)
    }

    pub(crate) fn reset_blocking_faults_for_teardown() {
        PANIC_BEFORE_ACQUISITION.store(false, Ordering::SeqCst);
        PANIC_AFTER_ACQUISITION_SUCCESS.store(false, Ordering::SeqCst);
        PANIC_AFTER_PUBLICATION.store(false, Ordering::SeqCst);
        DENY_TERMINATE.store(false, Ordering::SeqCst);
        DENY_EXIT_CODE.store(false, Ordering::SeqCst);
        ABANDONED_JOB.store(0, Ordering::SeqCst);
        PANIC_BEFORE_RESERVE.store(false, Ordering::SeqCst);
        PANIC_BEFORE_ARMING.store(false, Ordering::SeqCst);
        PANIC_BEFORE_CLOSE.store(false, Ordering::SeqCst);
        PANIC_ON_CAPTURED_PROCESS_CLOSE.store(false, Ordering::SeqCst);
        CANCEL_STAGE.store(0, Ordering::SeqCst);
        PRE_RESUME_BARRIER_ARMED.store(false, Ordering::SeqCst);
        PRE_RESUME_BARRIER_ENTERED.store(false, Ordering::SeqCst);
        PRE_RESUME_BARRIER_RELEASED.store(true, Ordering::SeqCst);
        *JOB_QUERY_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        CLEANUP_PANIC_MESSAGES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub(crate) fn arm_cleanup_panic(message: &str) {
        CLEANUP_PANIC_MESSAGES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(message.to_string());
    }

    pub(crate) fn maybe_panic_in_cleanup() {
        let message = {
            let mut messages = CLEANUP_PANIC_MESSAGES
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if messages.is_empty() {
                None
            } else {
                Some(messages.remove(0))
            }
        };
        if let Some(message) = message {
            panic!("{message}");
        }
    }

    pub(crate) fn take_assignment_failure() -> Option<u32> {
        FORCED_ASSIGNMENT_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub(crate) fn arm_forced_resume(result: u32, last_error: u32) {
        *FORCED_RESUME.lock().unwrap_or_else(|e| e.into_inner()) = Some((result, last_error));
    }

    pub(crate) fn take_forced_resume() -> Option<(u32, u32)> {
        FORCED_RESUME
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub(crate) fn arm_job_query_failure(error: u32, calls: usize) {
        *JOB_QUERY_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = Some((error, calls));
    }

    pub(crate) fn clear_job_query_failure() {
        *JOB_QUERY_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub(crate) fn take_job_query_failure() -> Option<u32> {
        let mut guard = JOB_QUERY_FAILURE.lock().unwrap_or_else(|e| e.into_inner());
        let Some((error, remaining)) = guard.as_mut() else {
            return None;
        };
        let error = *error;
        if *remaining == usize::MAX {
            return Some(error);
        }
        if *remaining == 0 {
            *guard = None;
            return None;
        }
        *remaining -= 1;
        if *remaining == 0 {
            *guard = None;
        }
        Some(error)
    }

    pub(crate) fn note_assign_call() {
        ASSIGN_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn note_resume_call() {
        RESUME_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn note_terminate_job_call() {
        TERMINATE_JOB_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn note_terminate_process_call() {
        TERMINATE_PROCESS_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn assign_calls() -> usize {
        ASSIGN_CALLS.load(Ordering::SeqCst)
    }

    pub(crate) fn resume_calls() -> usize {
        RESUME_CALLS.load(Ordering::SeqCst)
    }

    pub(crate) fn terminate_job_calls() -> usize {
        TERMINATE_JOB_CALLS.load(Ordering::SeqCst)
    }

    pub(crate) fn terminate_process_calls() -> usize {
        TERMINATE_PROCESS_CALLS.load(Ordering::SeqCst)
    }

    pub(crate) fn note_close_attempt() {
        CLOSE_ATTEMPTS.with(|count| count.set(count.get() + 1));
        GLOBAL_CLOSE_ATTEMPTS.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn close_attempts() -> usize {
        CLOSE_ATTEMPTS.with(|count| count.get())
    }

    pub(crate) fn global_close_attempts() -> usize {
        GLOBAL_CLOSE_ATTEMPTS.load(Ordering::SeqCst)
    }

    pub(crate) fn reset_close_attempts() {
        CLOSE_ATTEMPTS.with(|count| count.set(0));
        GLOBAL_CLOSE_ATTEMPTS.store(0, Ordering::SeqCst);
    }

    pub(crate) fn reset_operation_counters() {
        CLEANUP_CALLS.store(0, Ordering::SeqCst);
        QUERY_CALLS.store(0, Ordering::SeqCst);
        ASSIGN_CALLS.store(0, Ordering::SeqCst);
        RESUME_CALLS.store(0, Ordering::SeqCst);
        TERMINATE_JOB_CALLS.store(0, Ordering::SeqCst);
        TERMINATE_PROCESS_CALLS.store(0, Ordering::SeqCst);
        GLOBAL_CLOSE_ATTEMPTS.store(0, Ordering::SeqCst);
        CHILD_HANDLES_CLOSED.store(false, Ordering::SeqCst);
        JOB_TERMINATION_OBSERVATIONS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        *HANDLE_STATES.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Reset every process-wide seam, switch, barrier and counter before a
    /// fixture starts. Tests are internally serialized by `fixture_guard`, so
    /// no unrelated test can arm, consume or reset another test's state.
    pub(crate) fn reset_fixture_state() {
        PANIC_BEFORE_ACQUISITION.store(false, Ordering::SeqCst);
        PANIC_AFTER_ACQUISITION_SUCCESS.store(false, Ordering::SeqCst);
        PANIC_AFTER_PUBLICATION.store(false, Ordering::SeqCst);
        DENY_TERMINATE.store(false, Ordering::SeqCst);
        DENY_EXIT_CODE.store(false, Ordering::SeqCst);
        ABANDONED_JOB.store(0, Ordering::SeqCst);
        PANIC_BEFORE_RESERVE.store(false, Ordering::SeqCst);
        PANIC_BEFORE_ARMING.store(false, Ordering::SeqCst);
        PANIC_BEFORE_CLOSE.store(false, Ordering::SeqCst);
        CAPTURE_SPAWN_ARMED.store(false, Ordering::SeqCst);
        CANCEL_STAGE.store(0, Ordering::SeqCst);
        PRE_RESUME_BARRIER_ARMED.store(false, Ordering::SeqCst);
        PRE_RESUME_BARRIER_ENTERED.store(false, Ordering::SeqCst);
        PRE_RESUME_BARRIER_RELEASED.store(true, Ordering::SeqCst);
        FORCE_ASSIGNMENT_UNKNOWN.store(false, Ordering::SeqCst);
        CHILD_HANDLES_CLOSED.store(false, Ordering::SeqCst);
        *FORCED_ASSIGNMENT_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *FORCED_RESUME.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *JOB_QUERY_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *FORCED_JOB_CREATION_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *FORCED_JOB_CONFIGURATION_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *FORCED_ATTRIBUTE_LIST_FAILURE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        CLEANUP_PANIC_MESSAGES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        *CAPTURED_SPAWN.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *HANDLE_PROBE_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        PANIC_ON_CAPTURED_PROCESS_CLOSE.store(false, Ordering::SeqCst);
        *LAST_SETUP_JOB.lock().unwrap_or_else(|e| e.into_inner()) = None;
        PROTECT_NEXT_SETUP_JOB.store(false, Ordering::SeqCst);
        reset_operation_counters();
        CLOSE_ATTEMPTS.with(|count| count.set(0));
    }
}

/// Test-only accounting of Windows worker threads so serialized fixtures
/// cannot leak reclaimer or supervisor activity into the next fixture's
/// process-wide seams.
#[cfg(test)]
pub(crate) mod test_fixture_support {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::ExecControl;

    static ACTIVE_RECLAIMERS: AtomicUsize = AtomicUsize::new(0);
    static ACTIVE_SUPERVISORS: AtomicUsize = AtomicUsize::new(0);
    static NEXT_SUPERVISOR_ID: AtomicU64 = AtomicU64::new(1);
    static ACTIVE_SUPERVISOR_CONTROLS: Mutex<Vec<(u64, ExecControl)>> = Mutex::new(Vec::new());

    pub(crate) struct ReclaimerGuard;

    impl ReclaimerGuard {
        pub(crate) fn enter() -> ReclaimerGuard {
            ACTIVE_RECLAIMERS.fetch_add(1, Ordering::SeqCst);
            ReclaimerGuard
        }
    }

    impl Drop for ReclaimerGuard {
        fn drop(&mut self) {
            ACTIVE_RECLAIMERS.fetch_sub(1, Ordering::SeqCst);
        }
    }

    pub(crate) struct SupervisorGuard {
        id: u64,
    }

    impl SupervisorGuard {
        pub(crate) fn enter(control: ExecControl) -> SupervisorGuard {
            let id = NEXT_SUPERVISOR_ID.fetch_add(1, Ordering::SeqCst);
            ACTIVE_SUPERVISOR_CONTROLS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((id, control));
            ACTIVE_SUPERVISORS.fetch_add(1, Ordering::SeqCst);
            SupervisorGuard { id }
        }
    }

    impl Drop for SupervisorGuard {
        fn drop(&mut self) {
            ACTIVE_SUPERVISOR_CONTROLS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(id, _)| *id != self.id);
            ACTIVE_SUPERVISORS.fetch_sub(1, Ordering::SeqCst);
        }
    }

    pub(crate) fn active_reclaimers() -> usize {
        ACTIVE_RECLAIMERS.load(Ordering::SeqCst)
    }

    pub(crate) fn active_supervisors() -> usize {
        ACTIVE_SUPERVISORS.load(Ordering::SeqCst)
    }

    pub(crate) fn cancel_active_supervisors() {
        let controls: Vec<ExecControl> = ACTIVE_SUPERVISOR_CONTROLS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(_, control)| control.clone())
            .collect();
        for control in controls {
            control.cancel();
        }
    }

    pub(crate) fn wait_reclaimers_idle() {
        let deadline = Instant::now() + Duration::from_secs(5);
        while ACTIVE_RECLAIMERS.load(Ordering::SeqCst) != 0 {
            assert!(
                Instant::now() < deadline,
                "previous Windows reclaimer did not exit before next fixture"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(crate) fn wait_workers_idle() -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while ACTIVE_RECLAIMERS.load(Ordering::SeqCst) != 0
            || ACTIVE_SUPERVISORS.load(Ordering::SeqCst) != 0
        {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }
}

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
pub(crate) mod tests {
    mod joint;
    pub(crate) mod registered;
    pub(super) mod stability;
    mod transport;

    use super::super::CustodyPhase;
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::ptr;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::GetHandleInformation;
    use windows_sys::Win32::System::Threading::CreateEventW;

    static NEXT_DISPATCH: AtomicU64 = AtomicU64::new(1);

    fn fresh_dispatch() -> DispatchId {
        DispatchId(NEXT_DISPATCH.fetch_add(1, Ordering::SeqCst))
    }

    fn create_event_raw() -> HANDLE {
        // SAFETY: all optional out/attributes pointers are null; the call has
        // no other preconditions.
        let raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        assert!(!raw.is_null(), "CreateEventW failed");
        assert_ne!(raw, INVALID_HANDLE_VALUE);
        raw
    }

    fn create_event_handle() -> OwnedHandle {
        OwnedHandle::from_null_on_failure(create_event_raw()).expect("valid event handle")
    }

    fn handle_is_open(raw: HANDLE) -> bool {
        let mut flags = 0u32;
        // SAFETY: `raw` is a handle value under test and `flags` is a valid
        // writable pointer for the duration of the call.
        unsafe { GetHandleInformation(raw, &mut flags) != 0 }
    }

    fn protect_handle(raw: HANDLE, protected: bool) {
        let mask = windows_sys::Win32::Foundation::HANDLE_FLAG_PROTECT_FROM_CLOSE;
        let ok = unsafe {
            windows_sys::Win32::Foundation::SetHandleInformation(
                raw,
                mask,
                if protected { mask } else { 0 },
            )
        };
        assert_ne!(ok, 0, "SetHandleInformation for close protection");
    }

    fn wait_pre_resume_barrier_entered() {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !test_seams::pre_resume_barrier_entered() {
            assert!(Instant::now() < deadline, "pre-resume barrier not reached");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn write_outputs_ptr(outputs: *mut PROCESS_INFORMATION, process: HANDLE, thread: HANDLE) {
        // SAFETY: `outputs` points at the protected slot-owned
        // PROCESS_INFORMATION for the duration of the acquisition call.
        unsafe {
            *outputs = PROCESS_INFORMATION {
                hProcess: process,
                hThread: thread,
                dwProcessId: 0,
                dwThreadId: 0,
            };
        }
    }

    fn close_manual(raw: HANDLE) {
        OwnedHandle::from_null_on_failure(raw)
            .expect("valid test handle")
            .close()
            .expect("manual cleanup");
    }

    fn wait_for_phase(
        registry: &WindowsOwnershipRegistry,
        dispatch: DispatchId,
        phase: super::super::CustodyPhase,
    ) -> CustodyReport {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(report) = registry.status_for_dispatch(dispatch) {
                if report.phase == phase {
                    return report;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for phase {phase:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn valid_disposable_handle_acquisition_and_release() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let event = create_event_handle();
        let raw = event.raw().expect("valid handle has raw value");
        assert!(handle_is_open(raw));

        event.close().expect("close succeeds");
        assert!(test_seams::handle_was_closed(raw));
        assert_eq!(test_seams::close_attempts(), 1);
    }

    #[test]
    fn invalid_handle_sentinels_are_rejected_per_acquisition_api() {
        let _fixture = fixture_guard();
        assert_eq!(
            match OwnedHandle::from_null_on_failure(ptr::null_mut()) {
                Ok(_) => panic!("NULL must be rejected for a NULL-failure API"),
                Err(error) => error,
            },
            HandleAcquireError::FailureSentinel(HandleFailureSentinel::Null)
        );
        assert_eq!(
            match OwnedHandle::from_invalid_value_on_failure(INVALID_HANDLE_VALUE) {
                Ok(_) => panic!(
                    "INVALID_HANDLE_VALUE must be rejected for an INVALID_HANDLE_VALUE-failure API"
                ),
                Err(error) => error,
            },
            HandleAcquireError::FailureSentinel(HandleFailureSentinel::InvalidHandleValue)
        );
        assert_eq!(
            match OwnedHandle::from_null_on_failure(INVALID_HANDLE_VALUE) {
                Ok(_) => panic!("INVALID_HANDLE_VALUE is not a valid owned handle"),
                Err(error) => error,
            },
            HandleAcquireError::UnexpectedInvalidHandleValue
        );
        assert_eq!(
            match OwnedHandle::from_invalid_value_on_failure(ptr::null_mut()) {
                Ok(_) => panic!("NULL is not a valid owned handle"),
                Err(error) => error,
            },
            HandleAcquireError::UnexpectedNull
        );
    }

    #[test]
    fn ownership_transfer_moves_resource_owner_without_copy() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let raw = create_event_raw();
        let disposable = OwnedHandle::from_null_on_failure(raw).expect("valid event handle");
        let settlement = SettlementHandle::from_owned_handle(disposable);
        assert_eq!(settlement.raw(), Some(raw));

        let mut lease = WindowsLease {
            process: Some(settlement),
            ..WindowsLease::empty()
        };
        assert_eq!(lease.process_raw(), Some(raw));
        let backend = WindowsBackend;
        backend.release_reclaimed(&mut lease);
        assert!(test_seams::handle_was_closed(raw));
        assert_eq!(test_seams::close_attempts(), 1);
    }

    #[test]
    fn exactly_once_disposal_closes_only_once() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let event = create_event_handle();
        let raw = event.raw().expect("raw handle");
        let mut owner = event;
        assert_eq!(owner.try_close_in_place(), HandleCloseOutcome::Closed);
        assert_eq!(
            owner.try_close_in_place(),
            HandleCloseOutcome::AlreadyReleased
        );
        assert!(test_seams::handle_was_closed(raw));
        assert_eq!(test_seams::close_attempts(), 1);
    }

    #[test]
    fn reservation_rollback_when_no_resource_acquired() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let execution = ExecutionId(1);
        let pre = registry
            .reserve_pre_creation(dispatch, execution, ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let before = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch lookup exists before creation");
        assert_eq!(before.custody_id, id);
        assert_eq!(before.phase, super::super::CustodyPhase::Running);

        pre.cancel_no_spawn();
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert!(registry.outstanding().is_empty());
        assert_eq!(test_seams::close_attempts(), 0);
    }

    #[test]
    fn explicit_acquisition_failure_ignores_undefined_outputs_and_rolls_back() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(2), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();

        // Failure outputs may be undefined garbage. Write real open handles
        // into the output slot to prove explicit failure ignores them and
        // never infers success from nonzero/non-null output fields.
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();
        let result = armed.acquire_process(|outputs| {
            write_outputs_ptr(outputs, process_raw, thread_raw);
            false
        });
        assert!(result.is_err());

        assert!(registry.status(id).is_none());
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert!(registry.outstanding().is_empty());
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        close_manual(process_raw);
        close_manual(thread_raw);
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn panic_before_arming_rolls_back_without_fabricating_ownership() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(3), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();

        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _pre = pre;
            panic!("ownership test seam: panic before arming");
        }));
        assert!(panic.is_err());

        assert!(registry.status(id).is_none());
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert!(registry.outstanding().is_empty());
        assert_eq!(test_seams::close_attempts(), 0);
    }

    #[test]
    fn panic_after_arming_before_acquisition_rolls_back_without_fabricating_ownership() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(4), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();

        test_seams::arm_panic_before_acquisition();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = armed.acquire_process(|_outputs| {
                panic!("acquisition closure must not run after pre-acquisition panic")
            });
        }));
        assert!(panic.is_err());

        assert!(registry.status(id).is_none());
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert!(registry.outstanding().is_empty());
        assert_eq!(test_seams::close_attempts(), 0);
    }

    #[test]
    fn unknown_acquisition_outcome_retains_entry_without_adopting_outputs() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(5), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();

        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = armed.acquire_process(|outputs| {
                write_outputs_ptr(outputs, process_raw, thread_raw);
                panic!("simulated acquisition interrupted before outcome was confirmed");
            });
        }));
        assert!(panic.is_err());

        let report = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch lookup must survive unknown acquisition unwind");
        let row = &registry.resources()[0];
        assert!(row.acquisition_unknown && row.charged);
        assert_eq!(
            row.owner,
            crate::exec::custody::ResourceState::UnknownAcquisition
        );
        assert_eq!(report.custody_id, id);
        assert_eq!(report.phase, CustodyPhase::Failed);
        let error = report
            .last_error
            .as_deref()
            .expect("truthful unknown-acquisition error");
        assert!(error.contains("acquisition outcome unknown"));
        assert!(error.contains("not interpreted"));
        assert!(registry.status(id).is_some());
        assert_eq!(registry.outstanding().len(), 1);
        // Output fields were undefined and must never be adopted or closed.
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(abandoned
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("acquisition outcome unknown")));
        assert!(registry.outstanding().is_empty());
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        close_manual(process_raw);
        close_manual(thread_raw);
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn panic_after_confirmed_acquisition_success_retains_handles_in_quarantine() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(6), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();

        test_seams::arm_panic_after_acquisition_success();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = armed.acquire_process(|outputs| {
                write_outputs_ptr(outputs, process_raw, thread_raw);
                true
            });
        }));
        assert!(panic.is_err());

        let report = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch lookup must survive unwind after confirmed acquisition");
        assert_eq!(report.custody_id, id);
        assert_eq!(report.phase, CustodyPhase::Failed);
        let error = report.last_error.as_deref().expect("truthful unwind error");
        assert!(error.contains("unwind"));
        assert!(error.contains("quarantined"));
        assert!(error.contains("not reclaimed"));
        assert!(registry.status(id).is_some());
        assert_eq!(registry.outstanding().len(), 1);
        // Actual acquired handles remain open and owned by quarantine until
        // explicit recorded abandonment.
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(registry.outstanding().is_empty());
        assert!(test_seams::handle_was_closed(process_raw));
        assert!(test_seams::handle_was_closed(thread_raw));
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn panic_after_publication_deposits_accountable_lease_without_closing() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(7), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();

        test_seams::arm_panic_after_publication();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let published = match armed.acquire_process(|outputs| {
                write_outputs_ptr(outputs, process_raw, thread_raw);
                true
            }) {
                Ok(published) => published,
                Err(_) => panic!("simulated acquisition success must publish"),
            };
            assert_eq!(published.process_handle(), Some(process_raw));
            assert_eq!(published.thread_handle(), Some(thread_raw));
            test_seams::maybe_panic_after_publication();
            drop(published);
        }));
        assert!(panic.is_err());

        let report = registry
            .status_for_dispatch(dispatch)
            .expect("published entry remains accountable after panic");
        assert_eq!(report.custody_id, id);
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(report
            .last_error
            .as_deref()
            .is_some_and(|error| { error.contains("unwind") && error.contains("not reclaimed") }));
        assert_eq!(registry.outstanding().len(), 1);
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(test_seams::handle_was_closed(process_raw));
        assert!(test_seams::handle_was_closed(thread_raw));
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn recorded_abandonment_disposes_quarantined_handles_exactly_once() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(8), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();

        test_seams::arm_panic_after_acquisition_success();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = armed.acquire_process(|outputs| {
                write_outputs_ptr(outputs, process_raw, thread_raw);
                true
            });
        }));
        assert!(panic.is_err());
        assert_eq!(
            registry
                .status_for_dispatch(dispatch)
                .expect("retained")
                .phase,
            CustodyPhase::Failed
        );
        assert_eq!(test_seams::close_attempts(), 0);

        let abandoned = registry.abandon(id).expect("first abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(test_seams::handle_was_closed(process_raw));
        assert!(test_seams::handle_was_closed(thread_raw));
        assert_eq!(test_seams::close_attempts(), 2);

        let repeated = registry.abandon(id).expect("recorded abandon report");
        assert_eq!(repeated.phase, CustodyPhase::Abandoned);
        assert_eq!(repeated.custody_id, id);
        assert!(repeated.resources_not_reclaimed);
        assert!(test_seams::handle_was_closed(process_raw));
        assert!(test_seams::handle_was_closed(thread_raw));
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn unresolved_resource_owner_drop_is_non_destructive() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let raw = create_event_raw();
        let owner = OwnedHandle::from_null_on_failure(raw).expect("valid event handle");
        let lease = WindowsLease {
            process: Some(SettlementHandle::from_owned_handle(owner)),
            ..WindowsLease::empty()
        };
        drop(lease);

        assert!(handle_is_open(raw));
        assert_eq!(test_seams::close_attempts(), 0);

        close_manual(raw);
        assert_eq!(test_seams::close_attempts(), 1);
    }

    #[test]
    fn simulated_acquisition_success_preserves_accountable_ownership() {
        let _fixture = fixture_guard();
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(9), ExecControl::new())
            .expect("reservation succeeds");
        let reservation_id = pre.custody_id();
        let armed = pre.arm_process_output_slot();
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();

        let published = match armed.acquire_process(|outputs| {
            write_outputs_ptr(outputs, process_raw, thread_raw);
            true
        }) {
            Ok(published) => published,
            Err(_) => panic!("simulated acquisition success must publish"),
        };
        assert_eq!(published.process_handle(), Some(process_raw));
        assert_eq!(published.thread_handle(), Some(thread_raw));
        let running = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch lookup preserved after publication");
        assert_eq!(running.custody_id, reservation_id);
        assert_eq!(running.phase, CustodyPhase::Running);
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        let custody_id = published
            .settle(None, None)
            .expect("residual lease remains observable");
        let failed = wait_for_phase(&registry, dispatch, CustodyPhase::Failed);
        assert_eq!(failed.custody_id, custody_id);
        assert!(failed
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("not reclaimed")));
        // No cleanup proof exists in 1a: the reclaimer quarantines the lease
        // without closing either handle.
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        let abandoned = registry.abandon(custody_id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(test_seams::handle_was_closed(process_raw));
        assert!(test_seams::handle_was_closed(thread_raw));
        assert_eq!(test_seams::close_attempts(), 2);
    }

    // -----------------------------------------------------------------
    // SE2b.1b native Windows process supervision tests
    // -----------------------------------------------------------------

    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::{mpsc, Arc, OnceLock};
    use std::thread;
    use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, WAIT_TIMEOUT};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::ReadFile;
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    };
    use windows_sys::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SET_QUOTA, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);
    static HELPER_EXE: OnceLock<PathBuf> = OnceLock::new();

    const HELPER_SOURCE: &str = r##"
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

type HANDLE = *mut core::ffi::c_void;
type BOOL = i32;

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(attrs: *const core::ffi::c_void, name: *const u16) -> HANDLE;
    fn AssignProcessToJobObject(job: HANDLE, process: HANDLE) -> BOOL;
    fn OpenProcess(access: u32, inherit: BOOL, pid: u32) -> HANDLE;
    fn CreateEventW(attrs: *const core::ffi::c_void, manual: BOOL, initial: BOOL, name: *const u16) -> HANDLE;
    fn SetEvent(handle: HANDLE) -> BOOL;
    fn GetLastError() -> u32;
}

fn write_atomic(path: &str, content: &str) {
    let tmp = format!("{path}.tmp");
    fs::write(&tmp, content).expect("write temp marker");
    fs::rename(&tmp, path).expect("publish marker");
}

fn wait_for_path(path: &str, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while !Path::new(path).exists() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
    true
}

fn run_files(pid_file: &str, ready_file: &str, sleep_ms: u64) {
    write_atomic(pid_file, &std::process::id().to_string());
    write_atomic(ready_file, "OK");
    thread::sleep(Duration::from_millis(sleep_ms));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("merged") => {
            let mut stdin = Vec::new();
            assert_eq!(std::io::stdin().read_to_end(&mut stdin).unwrap(), 0);
            thread::sleep(Duration::from_millis(40));
            std::io::stdout().write_all(b"eof:stdout:sec").unwrap();
            std::io::stdout().flush().unwrap();
            std::io::stderr().write_all(b"ret:stderr").unwrap();
            std::process::exit(259);
        }
        Some("flood") => {
            let count: usize = args[2].parse().unwrap();
            let mut out = std::io::stdout().lock();
            for _ in 0..count {
                out.write_all(&[b'x'; 8192]).unwrap();
            }
            out.flush().unwrap();
        }
        Some("silent") => thread::sleep(Duration::from_millis(args[2].parse().unwrap())),
        Some("exit") => {
            let code: u32 = args[2].parse().unwrap();
            std::process::exit(code as i32);
        }
        Some("run") => {
            run_files(&args[2], &args[3], args[4].parse().unwrap());
            std::process::exit(0);
        }
        Some("marker_run") => {
            fs::write(&args[2], "RAN").expect("write marker");
            run_files(&args[3], &args[4], args[5].parse().unwrap());
            std::process::exit(0);
        }
        Some("descendant") => {
            run_files(&args[2], &args[3], args[4].parse().unwrap());
            std::process::exit(0);
        }
        Some("leader_descendant") => {
            let exe = std::env::current_exe().expect("current exe");
            let _child = Command::new(exe)
                .arg("descendant")
                .arg(&args[3])
                .arg(&args[4])
                .arg("30000")
                .spawn()
                .expect("spawn descendant");
            if !wait_for_path(&args[4], 5000) {
                std::process::exit(10);
            }
            write_atomic(&args[2], &std::process::id().to_string());
            write_atomic(&args[5], "OK");
            if !wait_for_path(&args[6], 10000) {
                std::process::exit(11);
            }
            std::process::exit(0);
        }
        Some("nested_job") => {
            let inner_job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if inner_job.is_null() {
                write_atomic(&args[5], "ERR create job");
                std::process::exit(90);
            }
            let exe = std::env::current_exe().expect("current exe");
            let child = Command::new(exe)
                .arg("descendant")
                .arg(&args[3])
                .arg(&args[4])
                .arg("30000")
                .spawn()
                .expect("spawn nested descendant");
            let desc_pid = child.id();
            if !wait_for_path(&args[4], 5000) {
                write_atomic(&args[5], "ERR desc ready");
                std::process::exit(91);
            }
            let desc_handle = unsafe {
                OpenProcess(0x0001 | 0x0100 | 0x1000, 0, desc_pid)
            };
            if desc_handle.is_null() {
                write_atomic(&args[5], "ERR open desc");
                std::process::exit(92);
            }
            let assigned = unsafe { AssignProcessToJobObject(inner_job, desc_handle) };
            if assigned == 0 {
                let error = unsafe { GetLastError() };
                write_atomic(&args[5], &format!("ERR assign {error}"));
                std::process::exit(93);
            }
            write_atomic(&args[2], &std::process::id().to_string());
            write_atomic(&args[5], "OK");
            thread::sleep(Duration::from_millis(30000));
            let _ = (inner_job, desc_handle);
            std::process::exit(0);
        }
        Some("inheritance") => {
            let event_handle: usize = args[2].parse().unwrap();
            let token = &args[3];
            let ready = &args[4];
            let trigger = &args[5];
            let mut stdin_bytes = Vec::new();
            let stdin_ok = matches!(std::io::stdin().read_to_end(&mut stdin_bytes), Ok(0));
            let env_ok = std::env::var("GEV_TEST_TOKEN").ok().as_deref() == Some(token.as_str());
            let path_absent = std::env::var_os("PATH").is_none();
            let mut out = String::new();
            if stdin_ok { out.push_str("EOF_OK\n"); } else { out.push_str("EOF_BAD\n"); }
            if env_ok { out.push_str("ENV_OK\n"); } else { out.push_str("ENV_BAD\n"); }
            if path_absent { out.push_str("PATH_ABSENT\n"); } else { out.push_str("PATH_PRESENT\n"); }
            out.push_str("STDOUT_OK\n");
            let set_result = unsafe { SetEvent(event_handle as HANDLE) };
            if set_result == 0 {
                out.push_str("EVENT_NOT_INHERITED\n");
            } else {
                out.push_str("EVENT_LEAKED\n");
            }
            let mut stdout = std::io::stdout();
            stdout.write_all(out.as_bytes()).expect("write stdout");
            stdout.flush().expect("flush stdout");
            let mut stderr = std::io::stderr();
            stderr.write_all(b"STDERR_OK\n").expect("write stderr");
            stderr.flush().expect("flush stderr");
            write_atomic(ready, "OK");
            if !wait_for_path(trigger, 10000) {
                std::process::exit(12);
            }
            std::process::exit(0);
        }
        _ => std::process::exit(2),
    }
}
"##;

    fn create_unique_temp_dir(prefix: &str) -> PathBuf {
        loop {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "{prefix}-{}-{}-{}",
                std::process::id(),
                nanos,
                NEXT_TEMP.fetch_add(1, Ordering::SeqCst)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => return dir,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create unique test temp dir failed: {error}"),
            }
        }
    }

    fn helper_exe() -> PathBuf {
        HELPER_EXE
            .get_or_init(|| {
                let dir = create_unique_temp_dir("gev-se2b1b-helper");
                let source = dir.join("helper.rs");
                let binary = dir.join("helper.exe");
                fs::write(&source, HELPER_SOURCE).expect("write helper source");
                let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
                let output = Command::new(rustc)
                    .arg("--edition=2021")
                    .arg("-O")
                    .arg(&source)
                    .arg("-o")
                    .arg(&binary)
                    .output()
                    .expect("run rustc for helper");
                assert!(
                    output.status.success(),
                    "helper compile failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                binary
            })
            .clone()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        create_unique_temp_dir(&format!("gev-se2b1b-{tag}"))
    }

    fn quote_arg(arg: &str) -> String {
        if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '"')) {
            return arg.to_string();
        }
        let mut quoted = String::from("\"");
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            match ch {
                '\\' => backslashes += 1,
                '"' => {
                    for _ in 0..=backslashes {
                        quoted.push('\\');
                    }
                    quoted.push('"');
                    backslashes = 0;
                }
                _ => {
                    for _ in 0..backslashes {
                        quoted.push('\\');
                    }
                    backslashes = 0;
                    quoted.push(ch);
                }
            }
        }
        for _ in 0..backslashes {
            quoted.push('\\');
        }
        quoted.push('"');
        quoted
    }

    fn command_line(exe: &Path, args: &[String]) -> Vec<u16> {
        let mut text = quote_arg(&exe.to_string_lossy());
        for arg in args {
            text.push(' ');
            text.push_str(&quote_arg(arg));
        }
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn environment_block(entries: &[(&str, &str)]) -> Vec<u16> {
        let mut block = Vec::new();
        for (key, value) in entries {
            let entry = format!("{key}={value}");
            block.extend(entry.encode_utf16());
            block.push(0);
        }
        block.push(0);
        block
    }

    pub(super) fn create_pipe_pair() -> (OwnedHandle, OwnedHandle) {
        let mut read = ptr::null_mut();
        let mut write = ptr::null_mut();
        // SAFETY: both output pointers are valid and attributes are null.
        let ok = unsafe { CreatePipe(&mut read, &mut write, ptr::null(), 0) };
        assert_ne!(ok, 0, "CreatePipe failed");
        (
            OwnedHandle::from_null_on_failure(read).expect("valid pipe read handle"),
            OwnedHandle::from_null_on_failure(write).expect("valid pipe write handle"),
        )
    }

    // Separate process competing for the first connection. Use the accepted
    // registered supervisor and its own independent stdio for the witness.
    pub(super) fn with_pipe_client(name: &str, check: impl FnOnce(u32)) {
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("foreign-pipe-client");
        let (stdin, input) = create_pipe_pair();
        let (output, stdout) = create_pipe_pair();
        input.close().unwrap();
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &std::env::current_exe().unwrap(),
            &["--exact".into(), "exec::windows::reader::tests::native_foreign_first_client".into()],
            &dir,
            &[("GEV_TEST_PIPE_CLIENT", name)],
            Duration::from_secs(8),
            WindowsChildStdio::new(stdin, stdout),
        );
        let (rx, worker) = spawn_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
        let pid = read_pid(&dir.join("ready"));
        check(pid);
        fs::write(dir.join("release"), "done").unwrap();
        let run = await_supervisor(rx, worker, Duration::from_secs(5));
        output.close().unwrap();
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    }

    // The helper writes less than one pipe buffer. Finish process-only
    // supervision before starting any reads.
    pub(super) fn run_pipe_writer(lease: &mut reader::ReaderLease, excluded: HANDLE) {
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("named-writer");
        let trigger = dir.join("trigger");
        fs::write(&trigger, "go").unwrap();
        let args = [
            "inheritance".into(),
            (excluded as usize).to_string(),
            "pipe".into(),
            dir.join("ready").to_string_lossy().into_owned(),
            trigger.to_string_lossy().into_owned(),
        ];
        let (stdin, input) = create_pipe_pair();
        input.close().unwrap();
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &helper_exe(),
            &args,
            &dir,
            &[("GEV_TEST_TOKEN", "pipe")],
            Duration::from_secs(4),
            WindowsChildStdio::new(stdin, lease.take_writer().unwrap()),
        );
        let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    }

    fn test_child_stdio() -> WindowsChildStdio {
        let (stdin_read, stdin_write) = create_pipe_pair();
        let (stdout_read, stdout_write) = create_pipe_pair();
        let _ = stdin_write.close();
        let _ = stdout_read.close();
        WindowsChildStdio::new(stdin_read, stdout_write)
    }

    fn suspended_process_for_test(
        registry: &WindowsOwnershipRegistry,
        dispatch: DispatchId,
        cwd: &Path,
        job: OwnedHandle,
    ) -> PublishedProcess {
        suspended_with_stdio(registry, dispatch, cwd, job, test_child_stdio())
    }

    fn suspended_with_stdio(
        registry: &WindowsOwnershipRegistry,
        dispatch: DispatchId,
        cwd: &Path,
        job: OwnedHandle,
        stdio: WindowsChildStdio,
    ) -> PublishedProcess {
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(dispatch.0), ExecControl::new())
            .expect("reserve suspended test process");
        let slot = pre.arm_process_output_slot_with_setup(job, stdio);
        let exe = helper_exe();
        let exe_wide = validate_absolute_path(&exe).expect("absolute helper path");
        let cwd_wide = validate_absolute_path(cwd).expect("absolute cwd");
        let mut command = command_line(&exe, &["exit".to_string(), "0".to_string()]);
        let environment = environment_block(&simple_env());
        let mut startup = STARTUPINFOW::default();
        startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        slot.acquire_process(|outputs| unsafe {
            CreateProcessW(
                exe_wide.as_ptr(),
                command.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr().cast(),
                cwd_wide.as_ptr(),
                &startup,
                outputs,
            ) != 0
        })
        .expect("suspended native process")
    }

    fn make_spec(
        execution_id: ExecutionId,
        exe: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(&str, &str)],
        timeout: Duration,
        stdio: WindowsChildStdio,
    ) -> WindowsProcessSpec {
        WindowsProcessSpec {
            execution_id,
            application: exe.to_path_buf(),
            command_line: command_line(exe, args),
            cwd: cwd.to_path_buf(),
            environment_block: environment_block(env),
            timeout,
            timeout_clamped: false,
            stdio: Some(stdio),
        }
    }

    fn spawn_supervisor(
        registry: Arc<WindowsOwnershipRegistry>,
        dispatch: DispatchId,
        mut spec: WindowsProcessSpec,
        control: ExecControl,
    ) -> (mpsc::Receiver<WindowsProcessRun>, thread::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel();
        let worker = test_fixture_support::SupervisorGuard::enter(control.clone());
        let handle = thread::Builder::new()
            .name("gev-windows-test-supervisor".to_string())
            .spawn(move || {
                let _worker = worker;
                let run = execute_process(&registry, dispatch, &mut spec, control);
                let _ = tx.send(run);
                drop(registry);
            })
            .expect("spawn supervisor thread");
        (rx, handle)
    }

    fn await_supervisor(
        rx: mpsc::Receiver<WindowsProcessRun>,
        handle: thread::JoinHandle<()>,
        bound: Duration,
    ) -> WindowsProcessRun {
        let run = rx
            .recv_timeout(bound)
            .expect("supervisor did not return within watchdog bound");
        handle.join().expect("supervisor thread panicked");
        run
    }

    fn run_supervisor(
        registry: Arc<WindowsOwnershipRegistry>,
        dispatch: DispatchId,
        spec: WindowsProcessSpec,
        control: ExecControl,
    ) -> WindowsProcessRun {
        let (rx, handle) = spawn_supervisor(registry, dispatch, spec, control);
        await_supervisor(rx, handle, Duration::from_secs(6))
    }

    fn wait_for_file(path: &Path, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(content) = fs::read_to_string(path) {
                if !content.is_empty() {
                    return content;
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for {path:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn read_pid(path: &Path) -> u32 {
        wait_for_file(path, Duration::from_secs(3))
            .trim()
            .parse()
            .expect("valid pid file")
    }

    struct TestProcess {
        handle: Option<OwnedHandle>,
    }

    impl TestProcess {
        fn open(pid: u32) -> TestProcess {
            // SAFETY: test-only open by reported PID; no supervisor retargeting.
            let raw = unsafe {
                OpenProcess(
                    PROCESS_SYNCHRONIZE
                        | PROCESS_QUERY_LIMITED_INFORMATION
                        | PROCESS_TERMINATE
                        | PROCESS_SET_QUOTA,
                    0,
                    pid,
                )
            };
            let handle = OwnedHandle::from_null_on_failure(raw)
                .expect("OpenProcess for retained test handle");
            TestProcess {
                handle: Some(handle),
            }
        }

        fn raw(&self) -> HANDLE {
            self.handle
                .as_ref()
                .expect("handle held")
                .raw()
                .expect("raw")
        }

        fn is_alive(&self) -> bool {
            // SAFETY: handle is valid while retained by this test.
            unsafe { WaitForSingleObject(self.raw(), 0) == WAIT_TIMEOUT }
        }

        fn wait_signaled(&self, timeout: Duration) -> bool {
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            // SAFETY: handle is valid while retained by this test.
            unsafe { WaitForSingleObject(self.raw(), ms) == WAIT_OBJECT_0 }
        }
    }

    impl Drop for TestProcess {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                if let Some(raw) = handle.raw() {
                    // SAFETY: test cleanup of a retained helper handle.
                    unsafe {
                        TerminateProcess(raw, 0x7fff_ffff);
                    }
                }
                let _ = handle.close();
            }
        }
    }

    fn wait_captured_spawn(timeout: Duration) -> test_seams::CapturedSpawn {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(captured) = test_seams::captured_spawn() {
                return captured;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for captured spawn"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn read_pipe_to_eof(handle: HANDLE) -> Vec<u8> {
        let mut all = Vec::new();
        let mut buffer = [0u8; 512];
        loop {
            let mut read = 0u32;
            // SAFETY: handle is a valid pipe read handle and buffer is writable.
            let ok = unsafe {
                ReadFile(
                    handle,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    &mut read,
                    ptr::null_mut(),
                )
            };
            if ok != 0 {
                all.extend_from_slice(&buffer[..read as usize]);
                if read == 0 {
                    return all;
                }
            } else {
                let error = unsafe { GetLastError() };
                if error == ERROR_BROKEN_PIPE {
                    return all;
                }
                panic!("ReadFile failed with Win32 error {error}");
            }
        }
    }

    fn simple_env() -> Vec<(&'static str, &'static str)> {
        vec![("GEV_TEST_TOKEN", "se2b1b")]
    }

    fn reset_process_seams() {
        test_seams::reset_operation_counters();
        test_seams::clear_job_query_failure();
        let _ = test_seams::take_forced_resume();
        let _ = test_seams::take_assignment_unknown();
        let _ = test_seams::take_assignment_failure();
        test_seams::reset_pre_resume_barrier();
    }

    /// Serialize fixtures that share process-wide seams and counters. The
    /// guard is held for the whole test, preserving concurrency inside each
    /// test between its supervisor/observer threads and the test thread.
    pub(super) struct FixtureGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for FixtureGuard {
        fn drop(&mut self) {
            let panicking = thread::panicking();
            test_fixture_support::cancel_active_supervisors();
            test_seams::release_pre_resume_barrier();
            if !test_fixture_support::wait_workers_idle() {
                // Emergency teardown of blocking seams only; the next fixture
                // still performs the full reset only after workers finish.
                test_seams::reset_blocking_faults_for_teardown();
                test_fixture_support::cancel_active_supervisors();
                test_seams::release_pre_resume_barrier();
                let idle = test_fixture_support::wait_workers_idle();
                if !panicking {
                    assert!(idle, "Windows workers did not finish before fixture release");
                }
            }
        }
    }

    static FIXTURE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(super) fn fixture_guard() -> FixtureGuard {
        let guard = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert!(
            test_fixture_support::wait_workers_idle(),
            "previous Windows workers did not finish before fixture reset"
        );
        test_seams::reset_fixture_state();
        FixtureGuard { _lock: guard }
    }

    #[test]
    fn parallel_fixture_isolation_serializes_interacting_fixtures() {
        let _fixture = fixture_guard();
        let (blocked_tx, blocked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let waiter = thread::spawn(move || {
            assert!(matches!(
                FIXTURE_LOCK.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            ));
            blocked_tx.send(()).unwrap();
            let _waiter_fixture = fixture_guard();
            let _ = release_tx.send(());
        });
        blocked_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("waiter observed exclusion");
        assert!(matches!(
            release_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        drop(_fixture);
        // Other complete fixtures can be queued ahead of this waiter.
        release_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("second fixture did not proceed after the first released");
        waiter.join().expect("waiter fixture joined");
    }

    #[test]
    fn prelaunch_early_exits_close_supplied_standard_handles_exactly_once() {
        let _fixture = fixture_guard();
        let exe = helper_exe();
        let cases = [
            ("cancel", 2usize),
            ("expired", 2),
            ("overflow", 2),
            ("relative", 2),
            ("cwd", 2),
            ("command", 2),
            ("env", 2),
            ("closed", 2),
            ("job_create", 2),
            ("job_config", 3),
            ("attribute_list", 3),
            ("missing", 3),
        ];
        for (mode, expected_closes) in cases {
            test_seams::reset_operation_counters();
            test_seams::reset_close_attempts();
            let registry = WindowsOwnershipRegistry::fixture();
            let dispatch = fresh_dispatch();
            let control = ExecControl::new();
            let dir = temp_dir(&format!("prelaunch-{mode}"));
            let (stdin_read, stdin_write) = create_pipe_pair();
            let _ = stdin_write.close();
            let (stdout_read, stdout_write) = create_pipe_pair();
            let mut spec = make_spec(
                ExecutionId(dispatch.0),
                &exe,
                &["marker_run".to_string(), "unused".to_string()],
                &dir,
                &simple_env(),
                Duration::from_secs(5),
                WindowsChildStdio::new(stdin_read, stdout_write),
            );
            let stdin_raw = spec.stdio.as_ref().unwrap().stdin_raw().expect("stdin raw");
            let stdout_write_raw = spec.stdio.as_ref().unwrap().stdout_raw().expect("stdout raw");
            let stdout_read_raw = stdout_read.raw().expect("stdout read raw");
            match mode {
                "cancel" => control.cancel(),
                "expired" => spec.timeout = Duration::ZERO,
                "overflow" => spec.timeout = Duration::MAX,
                "relative" => spec.application = PathBuf::from("relative.exe"),
                "cwd" => spec.cwd = PathBuf::from("relative-dir"),
                "command" => spec.command_line.clear(),
                "env" => spec.environment_block.clear(),
                "closed" => {
                    let _ = registry.shutdown(Duration::ZERO);
                }
                "job_create" => test_seams::arm_job_creation_failure(5),
                "job_config" => test_seams::arm_job_configuration_failure(5),
                "attribute_list" => test_seams::arm_attribute_list_failure(5),
                "missing" => spec.application = dir.join("absent.exe"),
                _ => unreachable!(),
            }
            test_seams::reset_close_attempts();
            let run = execute_process(&registry, dispatch, &mut spec, control);
            assert_eq!(run.result.cleanup, CleanupStatus::Complete, "{mode}");
            match mode {
                "cancel" => assert_eq!(run.result.outcome, ExecOutcome::Cancelled),
                "expired" => assert_eq!(run.result.outcome, ExecOutcome::TimedOut),
                _ => assert!(
                    matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)),
                    "{mode}: {:?}",
                    run.result.outcome
                ),
            }
            assert_eq!(
                test_seams::global_close_attempts(),
                expected_closes,
                "{mode} exact close accounting"
            );
            assert!(test_seams::handle_was_closed(stdin_raw), "{mode} stdin closed");
            assert!(
                test_seams::handle_was_closed(stdout_write_raw),
                "{mode} stdout writer closed"
            );
            let mut available = 0u32;
            let peek = unsafe {
                PeekNamedPipe(
                    stdout_read_raw,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut available,
                    ptr::null_mut(),
                )
            };
            assert_eq!(peek, 0, "{mode} read end sees broken pipe");
            assert_eq!(unsafe { GetLastError() }, ERROR_BROKEN_PIPE, "{mode}");
            assert!(registry.status_for_dispatch(dispatch).is_none(), "{mode}");
            assert!(registry.outstanding().is_empty(), "{mode}");
            let _ = stdout_read.close();
        }
    }

    #[test]
    fn prelaunch_panic_before_arming_closes_setup_and_rolls_back() {
        let _fixture = fixture_guard();
        let exe = helper_exe();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("prelaunch-panic");
        let (stdin_read, stdin_write) = create_pipe_pair();
        let _ = stdin_write.close();
        let (stdout_read, stdout_write) = create_pipe_pair();
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["marker_run".to_string(), "unused".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            WindowsChildStdio::new(stdin_read, stdout_write),
        );
        let stdin_raw = spec.stdio.as_ref().unwrap().stdin_raw().expect("stdin raw");
        let stdout_write_raw = spec.stdio.as_ref().unwrap().stdout_raw().expect("stdout raw");
        let stdout_read_raw = stdout_read.raw().expect("stdout read raw");
        test_seams::reset_close_attempts();
        test_seams::arm_panic_before_arming();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        }));
        let payload = panic.expect_err("pre-arming seam must unwind");
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .unwrap_or_else(|| payload.downcast_ref::<String>().map(String::as_str).unwrap());
        assert!(message.contains("before arming"), "{message}");
        assert_eq!(test_seams::global_close_attempts(), 3);
        assert!(test_seams::handle_was_closed(stdin_raw));
        assert!(test_seams::handle_was_closed(stdout_write_raw));
        let mut available = 0u32;
        let peek = unsafe {
            PeekNamedPipe(
                stdout_read_raw,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        };
        assert_eq!(peek, 0);
        assert_eq!(unsafe { GetLastError() }, ERROR_BROKEN_PIPE);
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert!(registry.outstanding().is_empty());
        let _ = stdout_read.close();
    }

    #[test]
    fn prelaunch_setup_ownership_transfers_once_into_armed_lease() {
        let _fixture = fixture_guard();
        let job = create_private_job().expect("private setup job");
        let job_raw = job.raw().expect("job raw");
        let stdio = test_child_stdio();
        let stdin_raw = stdio.stdin_raw().expect("stdin raw");
        let stdout_raw = stdio.stdout_raw().expect("stdout raw");
        let mut slot = Some(stdio);
        let mut setup = PrelaunchSetup::new(&mut slot);
        setup.install_job(job);
        let (job, stdio) = setup.take_armed_setup();
        assert!(setup.job.is_none() && setup.stdio.is_none());
        test_seams::reset_close_attempts();
        assert_eq!(test_seams::global_close_attempts(), 0);
        drop(setup);
        assert_eq!(test_seams::global_close_attempts(), 0);
        assert!(handle_is_open(job_raw));
        assert!(handle_is_open(stdin_raw));
        assert!(handle_is_open(stdout_raw));

        let lease = WindowsLease::with_setup(job, stdio);
        assert_eq!(lease.job_raw(), Some(job_raw));
        assert_eq!(lease.child_stdin_raw(), Some(stdin_raw));
        assert_eq!(lease.child_stdout_raw(), Some(stdout_raw));
        assert_eq!(test_seams::global_close_attempts(), 0);
        drop(lease);
        assert_eq!(test_seams::global_close_attempts(), 0);
        assert!(handle_is_open(job_raw));
        assert!(handle_is_open(stdin_raw));
        assert!(handle_is_open(stdout_raw));
        close_manual(job_raw);
        close_manual(stdin_raw);
        close_manual(stdout_raw);
        assert_eq!(test_seams::global_close_attempts(), 3);
    }

    fn test_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
        if let Some(message) = payload.downcast_ref::<&str>() {
            (*message).to_string()
        } else if let Some(message) = payload.downcast_ref::<String>() {
            message.clone()
        } else {
            "non-string panic payload".to_string()
        }
    }

    #[test]
    fn confirmed_acquisition_unresolved_panic_deposits_actual_residual() {
        let _fixture = fixture_guard();
        test_seams::arm_capture_spawn();
        test_seams::arm_panic_after_acquisition_success();
        test_seams::arm_job_query_failure(5, usize::MAX);
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("confirmed-panic-unresolved");
        let marker = dir.join("ran");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let exe = helper_exe();
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &[
                "marker_run".to_string(),
                marker.to_string_lossy().into_owned(),
                pid_file.to_string_lossy().into_owned(),
                ready.to_string_lossy().into_owned(),
                "30000".to_string(),
            ],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            test_child_stdio(),
        );
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        }));
        let payload = panic.expect_err("confirmed acquisition seam must unwind");
        assert!(test_payload_message(payload.as_ref()).contains("after confirmed acquisition success"));
        let captured = test_seams::captured_spawn().expect("captured confirmed spawn");
        assert!(!marker.exists());
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch retained after confirmed acquisition panic");
        assert_eq!(report.attempts, 1);
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(report.last_error.is_some());
        assert!(handle_is_open(captured.process as HANDLE));
        assert!(handle_is_open(captured.job as HANDLE));
        assert_eq!(test_seams::terminate_process_calls(), 1);
        assert!(wait_process_handle(captured.process as HANDLE, 0).unwrap());
        let kills = test_seams::terminate_process_calls();
        let kills_job = test_seams::terminate_job_calls();
        let abandoned = registry
            .abandon(report.custody_id)
            .expect("abandon residual confirmed custody");
        assert_eq!(abandoned.attempts, report.attempts);
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert_eq!(test_seams::terminate_process_calls(), kills);
        assert_eq!(test_seams::terminate_job_calls(), kills_job);
    }

    #[test]
    fn post_publication_cleanup_panic_preserves_original_payload_and_lease() {
        let _fixture = fixture_guard();
        test_seams::arm_capture_spawn();
        test_seams::arm_cleanup_panic("original publication cleanup panic");
        test_seams::arm_cleanup_panic("secondary emergency cleanup panic");
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("publication-panic");
        let exe = helper_exe();
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            test_child_stdio(),
        );
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        }));
        let payload = panic.expect_err("supervision cleanup seam must unwind");
        assert!(
            test_payload_message(payload.as_ref()).contains("original publication cleanup panic"),
            "original panic payload was replaced"
        );
        let captured = test_seams::captured_spawn().expect("captured published spawn");
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch retained after publication panic");
        assert_eq!(report.attempts, 2);
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(handle_is_open(captured.process as HANDLE));
        assert!(handle_is_open(captured.job as HANDLE));
        let abandoned = registry
            .abandon(report.custody_id)
            .expect("abandon residual published custody");
        assert_eq!(abandoned.attempts, report.attempts);
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
    }

    #[test]
    fn secondary_cleanup_panic_does_not_abort_isolated_process() {
        let _fixture = fixture_guard();
        let exe = std::env::current_exe().expect("test executable");
        let mut child = Command::new(exe)
            .arg("--exact")
            .arg("exec::windows::tests::panic_cleanup_helper_body")
            .arg("--nocapture")
            .env("GEV_SE2B1B_PANIC_CLEANUP", "1")
            .spawn()
            .expect("spawn isolated panic-cleanup helper");
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll panic helper") {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                panic!("panic-cleanup helper did not finish within watchdog");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(status.success(), "isolated panic-cleanup helper failed: {status:?}");
    }

    #[test]
    fn panic_cleanup_helper_body() {
        let _fixture = fixture_guard();
        if std::env::var_os("GEV_SE2B1B_PANIC_CLEANUP").is_none() {
            return;
        }
        let exe = helper_exe();
        // Confirmed acquisition unwind with a secondary cleanup panic.
        {
            test_seams::arm_capture_spawn();
            test_seams::arm_panic_after_acquisition_success();
            test_seams::arm_cleanup_panic("secondary confirmed acquisition cleanup panic");
            let registry = WindowsOwnershipRegistry::fixture();
            let dispatch = fresh_dispatch();
            let dir = temp_dir("isolated-confirmed-panic");
            let marker = dir.join("ran");
            let mut spec = make_spec(
                ExecutionId(dispatch.0),
                &exe,
                &[
                    "marker_run".to_string(),
                    marker.to_string_lossy().into_owned(),
                    dir.join("pid").to_string_lossy().into_owned(),
                    dir.join("ready").to_string_lossy().into_owned(),
                    "30000".to_string(),
                ],
                &dir,
                &simple_env(),
                Duration::from_secs(5),
                test_child_stdio(),
            );
            let panic = catch_unwind(AssertUnwindSafe(|| {
                let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
            }));
            let payload = panic.expect_err("confirmed acquisition panic must survive");
            assert!(
                test_payload_message(payload.as_ref()).contains("after confirmed acquisition success")
            );
            let captured = test_seams::captured_spawn().expect("captured spawn");
            assert!(!marker.exists());
            let report = registry
                .status_for_dispatch(dispatch)
                .expect("dispatch retained");
            assert_eq!(report.phase, CustodyPhase::Failed);
            assert!(handle_is_open(captured.process as HANDLE));
            assert!(handle_is_open(captured.job as HANDLE));
            let raw = unsafe {
                OpenProcess(
                    PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                    0,
                    captured.process_id,
                )
            };
            assert!(!raw.is_null(), "reopen suspended process for teardown");
            assert_ne!(unsafe { TerminateProcess(raw, 0x7fff_fffe) }, 0);
            assert!(wait_process_handle(raw, 2000).unwrap());
            close_manual(raw);
            let abandoned = registry.abandon(report.custody_id).expect("abandon");
            assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
            assert!(abandoned.resources_not_reclaimed);
        }
        test_fixture_support::wait_reclaimers_idle();
        test_seams::reset_fixture_state();
        // Post-publication original panic preserved across a secondary
        // emergency-cleanup panic.
        {
            test_seams::arm_capture_spawn();
            test_seams::arm_cleanup_panic("original isolated publication panic");
            test_seams::arm_cleanup_panic("secondary isolated emergency panic");
            let registry = WindowsOwnershipRegistry::fixture();
            let dispatch = fresh_dispatch();
            let dir = temp_dir("isolated-publication-panic");
            let mut spec = make_spec(
                ExecutionId(dispatch.0),
                &exe,
                &["exit".to_string(), "0".to_string()],
                &dir,
                &simple_env(),
                Duration::from_secs(5),
                test_child_stdio(),
            );
            let panic = catch_unwind(AssertUnwindSafe(|| {
                let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
            }));
            let payload = panic.expect_err("publication cleanup panic must survive");
            assert!(
                test_payload_message(payload.as_ref()).contains("original isolated publication panic")
            );
            let captured = test_seams::captured_spawn().expect("captured spawn");
            let report = registry
                .status_for_dispatch(dispatch)
                .expect("dispatch retained");
            assert_eq!(report.phase, CustodyPhase::Failed);
            assert!(handle_is_open(captured.process as HANDLE));
            assert!(handle_is_open(captured.job as HANDLE));
            let abandoned = registry.abandon(report.custody_id).expect("abandon");
            assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
            assert!(abandoned.resources_not_reclaimed);
        }
    }

    #[test]
    fn protected_supplied_stdio_close_failure_blocks_completion_and_reclamation() {
        let _fixture = fixture_guard();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("protected-stdio");
        let exe = helper_exe();
        let stdio = test_child_stdio();
        let raw_stdout = stdio.stdout_raw().expect("supplied stdout raw");
        protect_handle(raw_stdout, true);
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            stdio,
        );
        let run = run_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
        assert!(
            matches!(run.result.cleanup, CleanupStatus::Failed(_)),
            "protected handle disposal must not report Complete: {:?}",
            run.result.cleanup
        );
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("residual report retained");
        assert_ne!(report.phase, CustodyPhase::Reclaimed);
        assert!(handle_is_open(raw_stdout));
        let custody_id = run.result.custody_id.expect("residual custody token");
        let abandoned = registry.abandon(custody_id).expect("recorded abandonment");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert_ne!(abandoned.phase, CustodyPhase::Reclaimed);
        assert!(handle_is_open(raw_stdout));
        protect_handle(raw_stdout, false);
        close_manual(raw_stdout);
    }

    #[test]
    fn protected_job_close_failure_blocks_reclamation_and_retains_actual_handle() {
        let _fixture = fixture_guard();
        test_seams::arm_capture_spawn();
        test_seams::arm_pre_resume_barrier();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("protected-job");
        let exe = helper_exe();
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            test_child_stdio(),
        );
        let (rx, thread) = spawn_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
        wait_pre_resume_barrier_entered();
        let captured = wait_captured_spawn(Duration::from_secs(2));
        let raw_job = captured.job as HANDLE;
        protect_handle(raw_job, true);
        test_seams::release_pre_resume_barrier();
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        assert!(
            matches!(run.result.cleanup, CleanupStatus::Failed(_)),
            "protected Job Object close must not report Complete: {:?}",
            run.result.cleanup
        );
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("residual job report retained");
        assert_ne!(report.phase, CustodyPhase::Reclaimed);
        assert!(handle_is_open(raw_job));
        let custody_id = run.result.custody_id.expect("residual custody token");
        let abandoned = registry.abandon(custody_id).expect("recorded abandonment");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(handle_is_open(raw_job));
        protect_handle(raw_job, false);
        close_manual(raw_job);
    }

    #[test]
    fn disposal_recovery_after_process_proof_does_not_repeat_termination() {
        let _fixture = fixture_guard();
        test_seams::arm_capture_spawn();
        test_seams::arm_pre_resume_barrier();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("recovery-no-ret");
        let exe = helper_exe();
        let control = ExecControl::new();
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &[
                "marker_run".to_string(),
                dir.join("ran").to_string_lossy().into_owned(),
                dir.join("pid").to_string_lossy().into_owned(),
                dir.join("ready").to_string_lossy().into_owned(),
                "30000".to_string(),
            ],
            &dir,
            &simple_env(),
            Duration::from_secs(10),
            test_child_stdio(),
        );
        let (rx, thread) = spawn_supervisor(registry.clone(), dispatch, spec, control.clone());
        wait_pre_resume_barrier_entered();
        let captured = wait_captured_spawn(Duration::from_secs(2));
        let raw_job = captured.job as HANDLE;
        protect_handle(raw_job, true);
        control.cancel();
        test_seams::release_pre_resume_barrier();
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
        assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
        let kills = test_seams::terminate_job_calls();
        assert_eq!(kills, 1, "positive process proof performed one termination");
        assert!(handle_is_open(raw_job));
        let custody_id = run.result.custody_id.expect("residual custody token");
        protect_handle(raw_job, false);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let reclaimed = registry
                .status(custody_id)
                .is_some_and(|report| report.phase == CustodyPhase::Reclaimed);
            if reclaimed && test_seams::handle_was_closed(raw_job) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "disposal recovery did not reclaim after clearing protection"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(test_seams::terminate_job_calls(), kills);
        assert_eq!(test_seams::terminate_process_calls(), 0);
        assert!(test_seams::handle_was_closed(raw_job));
    }

    #[test]
    fn panic_immediately_before_native_close_retains_actual_lease_ownership() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let mut published = suspended_process_for_test(
            &registry,
            fresh_dispatch(),
            &temp_dir("panic-close"),
            create_private_job().expect("job"),
        );
        let lease = published.lease.as_mut().expect("published lease");
        let _ = lease.close_child_handles_explicitly();
        let _ = lease.close_thread_handle_explicitly();
        let raw_process = lease.process_raw().expect("process raw");
        let raw_job = lease.job_raw().expect("job raw");
        assert!(handle_is_open(raw_process));
        assert!(handle_is_open(raw_job));
        test_seams::reset_close_attempts();
        test_seams::arm_panic_before_close();
        let first = catch_unwind(AssertUnwindSafe(|| {
            WindowsBackend.release_reclaimed(lease);
        }));
        assert!(first.is_err(), "seam must unwind before native close");
        assert_eq!(lease.process_raw(), Some(raw_process));
        assert_eq!(lease.job_raw(), Some(raw_job));
        assert!(handle_is_open(raw_process));
        assert!(handle_is_open(raw_job));
        assert_eq!(test_seams::close_attempts(), 0);

        // Interrupted disposal is not blindly retried on a possibly stale
        // handle number; the actual residual remains in the borrowed lease.
        let second = catch_unwind(AssertUnwindSafe(|| {
            WindowsBackend.release_reclaimed(lease);
        }));
        assert!(second.is_err());
        assert_eq!(lease.process_raw(), Some(raw_process));
        // The interrupted process handle is not retried, while the independent
        // Job Object handle is safely disposed once.
        assert_eq!(lease.job_raw(), None);
        assert!(handle_is_open(raw_process));
        assert!(test_seams::handle_was_closed(raw_job));
        assert_eq!(test_seams::close_attempts(), 1);

        // Test teardown: terminate the suspended unassigned process and close
        // the manually retained native handle outside the interrupted lease.
        let process_slot = lease.process.take();
        assert_ne!(unsafe { TerminateProcess(raw_process, 99) }, 0);
        assert!(wait_process_handle(raw_process, 2000).unwrap());
        close_manual(raw_process);
        drop(process_slot);
        let _ = published.settle(None, None);
    }

    #[test]
    fn protected_handle_close_rejection_retains_then_recovers_after_identity_check() {
        let _fixture = fixture_guard();
        let raw = create_event_raw();
        let mut lease = WindowsLease {
            process: Some(SettlementHandle::from_owned_handle(
                OwnedHandle::from_null_on_failure(raw).expect("event handle"),
            )),
            ..WindowsLease::empty()
        };
        protect_handle(raw, true);
        test_seams::reset_close_attempts();
        let first = catch_unwind(AssertUnwindSafe(|| {
            WindowsBackend.release_reclaimed(&mut lease);
        }));
        assert!(first.is_err(), "rejected close must retain residual lease");
        assert_eq!(lease.process_raw(), Some(raw));
        assert!(handle_is_open(raw));
        assert_eq!(test_seams::close_attempts(), 1);

        protect_handle(raw, false);
        WindowsBackend.release_reclaimed(&mut lease);
        assert_eq!(lease.process_raw(), None);
        assert!(test_seams::handle_was_closed(raw));
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn early_exit_setup_close_failure_does_not_report_complete() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let control = ExecControl::new();
        control.cancel();
        let dir = temp_dir("early-close-failure");
        let exe = helper_exe();
        let stdio = test_child_stdio();
        let raw_stdout = stdio.stdout_raw().expect("stdout raw");
        protect_handle(raw_stdout, true);
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            stdio,
        );
        let run = execute_process(&registry, dispatch, &mut spec, control);
        assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
        assert!(
            matches!(run.result.cleanup, CleanupStatus::Failed(_)),
            "setup disposal failure must not report Complete: {:?}",
            run.result.cleanup
        );
        assert!(handle_is_open(raw_stdout));
        protect_handle(raw_stdout, false);
        assert_eq!(spec.stdio.as_mut().unwrap().dispose_in_place(), None);
    }

    #[test]
    fn native_creation_failure_with_protected_setup_retains_custody_and_fails_cleanup() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("creation-close-failure");
        let exe = helper_exe();
        let stdio = test_child_stdio();
        let raw_stdout = stdio.stdout_raw().expect("stdout raw");
        protect_handle(raw_stdout, true);
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            stdio,
        );
        spec.application = dir.join("absent.exe");
        let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
        assert!(
            matches!(run.result.cleanup, CleanupStatus::Failed(_)),
            "native creation failure with residual setup must not report Complete"
        );
        let custody_id = run
            .result
            .custody_id
            .expect("residual setup custody token");
        let report = registry.status(custody_id).expect("residual report");
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(handle_is_open(raw_stdout));
        let abandoned = registry.abandon(custody_id).expect("recorded abandonment");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(handle_is_open(raw_stdout));
        protect_handle(raw_stdout, false);
        close_manual(raw_stdout);
    }

    #[test]
    fn normal_process_exit_is_reclaimed_with_complete_cleanup() {
        let _fixture = fixture_guard();
        reset_process_seams();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("normal-exit");
        let exe = helper_exe();
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            test_child_stdio(),
        );
        let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.assignment_state, AssignmentState::Confirmed);
        assert_eq!(run.resume_state, ResumeState::Released);
        assert!(run.leader_exit_known);
        assert_eq!(run.live_members, Some(0));
        assert!(run.result.custody_id.is_none());
        assert_eq!(test_seams::terminate_job_calls(), 0);
        assert_eq!(test_seams::terminate_process_calls(), 0);
    }

    #[test]
    fn normal_leader_exit_terminates_surviving_descendant_and_proves_empty_job() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("leader-descendant");
        let leader_pid_file = dir.join("leader.pid");
        let desc_pid_file = dir.join("desc.pid");
        let desc_ready = dir.join("desc.ready");
        let ready = dir.join("leader.ready");
        let trigger = dir.join("leader.trigger");
        let exe = helper_exe();
        let args = vec![
            "leader_descendant".to_string(),
            leader_pid_file.to_string_lossy().into_owned(),
            desc_pid_file.to_string_lossy().into_owned(),
            desc_ready.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            trigger.to_string_lossy().into_owned(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(10),
            test_child_stdio(),
        );
        let (rx, thread) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
        wait_for_file(&ready, Duration::from_secs(4));
        let leader_pid = read_pid(&leader_pid_file);
        let desc_pid = read_pid(&desc_pid_file);
        let leader = TestProcess::open(leader_pid);
        let descendant = TestProcess::open(desc_pid);
        assert!(leader.is_alive());
        assert!(descendant.is_alive());
        let captured = wait_captured_spawn(Duration::from_secs(2));
        assert!(process_is_in_job(descendant.raw(), captured.job as HANDLE).unwrap());
        fs::write(&trigger, "go").expect("trigger leader exit");
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.live_members, Some(0));
        // Zero active members at supervisor return is deliberately distinct
        // from eventual signalling of an independently retained descendant
        // handle. Record the return-time observation and then require the
        // bounded independent watchdog wait to succeed.
        let signaled_at_return = !descendant.is_alive();
        let _ = signaled_at_return;
        assert!(
            descendant.wait_signaled(Duration::from_secs(3)),
            "independently retained descendant handle did not signal"
        );
        assert!(leader.wait_signaled(Duration::from_secs(1)));
    }

    #[test]
    fn explicit_cancellation_observes_running_leader_and_reclaims_job() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("cancellation");
        let marker = dir.join("ran");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let exe = helper_exe();
        let control = ExecControl::new();
        let args = vec![
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(10),
            test_child_stdio(),
        );
        let (rx, thread) = spawn_supervisor(registry, dispatch, spec, control.clone());
        wait_for_file(&ready, Duration::from_secs(4));
        assert!(marker.exists(), "helper must have run before cancellation");
        let child = TestProcess::open(read_pid(&pid_file));
        assert!(child.is_alive());
        let captured = wait_captured_spawn(Duration::from_secs(2));
        assert!(process_is_in_job(child.raw(), captured.job as HANDLE).unwrap());
        control.cancel();
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.live_members, Some(0));
        assert!(run.leader_exit_known);
        assert!(child.wait_signaled(Duration::from_secs(2)));
    }

    #[test]
    fn timeout_is_bounded_and_terminates_owned_job() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("timeout");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let exe = helper_exe();
        let args = vec![
            "run".to_string(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_millis(350),
            test_child_stdio(),
        );
        let started = Instant::now();
        let (rx, thread) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
        wait_for_file(&ready, Duration::from_secs(2));
        let child = TestProcess::open(read_pid(&pid_file));
        assert!(child.is_alive());
        let captured = wait_captured_spawn(Duration::from_secs(2));
        assert!(process_is_in_job(child.raw(), captured.job as HANDLE).unwrap());
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        let elapsed = started.elapsed();
        assert_eq!(run.result.outcome, ExecOutcome::TimedOut);
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.live_members, Some(0));
        assert!(elapsed >= Duration::from_millis(250), "elapsed {elapsed:?}");
        assert!(elapsed < Duration::from_secs(3), "elapsed {elapsed:?}");
        assert!(child.wait_signaled(Duration::from_secs(2)));
    }

    #[test]
    fn nested_job_member_is_terminated_by_owned_outer_job() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("nested-job");
        let leader_pid_file = dir.join("leader.pid");
        let desc_pid_file = dir.join("desc.pid");
        let desc_ready = dir.join("desc.ready");
        let ready = dir.join("ready");
        let exe = helper_exe();
        let control = ExecControl::new();
        let args = vec![
            "nested_job".to_string(),
            leader_pid_file.to_string_lossy().into_owned(),
            desc_pid_file.to_string_lossy().into_owned(),
            desc_ready.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(10),
            test_child_stdio(),
        );
        let (rx, thread) = spawn_supervisor(registry, dispatch, spec, control.clone());
        let ready_text = wait_for_file(&ready, Duration::from_secs(4));
        assert_eq!(ready_text.trim(), "OK", "nested job assignment failed");
        let leader = TestProcess::open(read_pid(&leader_pid_file));
        let descendant = TestProcess::open(read_pid(&desc_pid_file));
        assert!(leader.is_alive());
        assert!(descendant.is_alive());
        let captured = wait_captured_spawn(Duration::from_secs(2));
        assert!(process_is_in_job(descendant.raw(), captured.job as HANDLE).unwrap());
        control.cancel();
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.live_members, Some(0));
        assert!(descendant.wait_signaled(Duration::from_secs(3)));
        assert!(leader.wait_signaled(Duration::from_secs(2)));
    }

    #[test]
    fn restrictive_parent_job_refuses_creation_in_isolated_process() {
        let _fixture = fixture_guard();
        let exe = std::env::current_exe().expect("test executable");
        let mut child = Command::new(exe)
            .arg("--exact")
            .arg("exec::windows::tests::restrictive_parent_helper_body")
            .arg("--nocapture")
            .env("GEV_SE2B1B_RESTRICTIVE_PARENT_JOB", "1")
            .spawn()
            .expect("spawn isolated restrictive-parent helper");
        let deadline = Instant::now() + Duration::from_secs(8);
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll restrictive helper") {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                panic!("restrictive-parent helper did not finish within watchdog");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(status.success(), "isolated restrictive-parent test failed");
    }

    #[test]
    fn restrictive_parent_helper_body() {
        let _fixture = fixture_guard();
        if std::env::var_os("GEV_SE2B1B_RESTRICTIVE_PARENT_JOB").is_none() {
            return;
        }
        reset_process_seams();
        let exe = helper_exe();
        let job = create_parent_limit_one_job();
        let current = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() };
        // SAFETY: both handles are valid; active limit 1 with this process
        // already charged makes CreateProcessW refuse creation with 1816.
        let assigned = unsafe { AssignProcessToJobObject(job.raw().expect("job raw"), current) };
        assert_ne!(assigned, 0, "assign current process to restrictive job");
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("restrictive-parent");
        let marker = dir.join("ran");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let args = vec![
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ];
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(2),
            test_child_stdio(),
        );
        let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        assert!(
            matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)),
            "restrictive parent must fail closed, got {:?}",
            run.result.outcome
        );
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert!(!marker.exists(), "refused child must not run");
        let _ = job.close();
    }

    fn create_parent_limit_one_job() -> OwnedHandle {
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        let job = OwnedHandle::from_null_on_failure(raw).expect("create parent job");
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        info.BasicLimitInformation.ActiveProcessLimit = 1;
        let ok = unsafe {
            SetInformationJobObject(
                job.raw().expect("job raw"),
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        assert_ne!(ok, 0, "configure parent active-process limit");
        job
    }

    #[test]
    fn assignment_failure_with_intact_suspension_never_resumes_and_reclaims() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_assignment_failure(1816);
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("assignment-failure");
        let marker = dir.join("ran");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let exe = helper_exe();
        let args = vec![
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(2),
            test_child_stdio(),
        );
        let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
        assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.assignment_state, AssignmentState::Failed);
        assert_eq!(run.resume_state, ResumeState::NotAttempted);
        assert_eq!(test_seams::resume_calls(), 0);
        assert!(!marker.exists(), "failed assignment must never resume");
        assert_eq!(run.live_members, Some(0));
    }

    #[test]
    fn cancellation_after_creation_before_assignment_prevents_assignment_and_resume() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_cancel_at(test_seams::STAGE_AFTER_CREATION);
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("cancel-after-create");
        let marker = dir.join("ran");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let exe = helper_exe();
        let args = vec![
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(2),
            test_child_stdio(),
        );
        let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
        assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.assignment_state, AssignmentState::NotAttempted);
        assert_eq!(run.resume_state, ResumeState::NotAttempted);
        assert_eq!(test_seams::assign_calls(), 0);
        assert_eq!(test_seams::resume_calls(), 0);
        assert!(!marker.exists());
    }

    #[test]
    fn cancellation_after_assignment_and_at_final_pre_resume_boundary_prevents_resume() {
        let _fixture = fixture_guard();
        for stage in [
            test_seams::STAGE_AFTER_ASSIGNMENT,
            test_seams::STAGE_BEFORE_FINAL_PRE_RESUME,
        ] {
            reset_process_seams();
            test_seams::arm_cancel_at(stage);
            let registry = Arc::new(WindowsOwnershipRegistry::fixture());
            let dispatch = fresh_dispatch();
            let dir = temp_dir("cancel-pre-resume");
            let marker = dir.join("ran");
            let pid_file = dir.join("pid");
            let ready = dir.join("ready");
            let exe = helper_exe();
            let args = vec![
                "marker_run".to_string(),
                marker.to_string_lossy().into_owned(),
                pid_file.to_string_lossy().into_owned(),
                ready.to_string_lossy().into_owned(),
                "30000".to_string(),
            ];
            let spec = make_spec(
                ExecutionId(dispatch.0),
                &exe,
                &args,
                &dir,
                &simple_env(),
                Duration::from_secs(2),
                test_child_stdio(),
            );
            let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
            assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
            assert_eq!(run.result.cleanup, CleanupStatus::Complete);
            assert_eq!(run.assignment_state, AssignmentState::Confirmed);
            assert_eq!(run.resume_state, ResumeState::NotAttempted);
            assert_eq!(test_seams::assign_calls(), 1);
            assert_eq!(test_seams::resume_calls(), 0);
            assert!(!marker.exists(), "pre-resume cancellation must not execute");
        }
    }

    #[test]
    fn ambiguous_assignment_and_resume_outcomes_retain_truthful_classification() {
        let _fixture = fixture_guard();
        // Ambiguous assignment: never resume; settle both unassigned process
        // and private job.
        reset_process_seams();
        test_seams::arm_assignment_unknown();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("ambiguous-assignment");
        let marker = dir.join("ran");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let exe = helper_exe();
        let args = vec![
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(2),
            test_child_stdio(),
        );
        let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
        assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.assignment_state, AssignmentState::Failed);
        assert_eq!(run.resume_state, ResumeState::NotAttempted);
        assert_eq!(test_seams::resume_calls(), 0);
        assert!(!marker.exists());

        // ResumeThread classification table: 0, 2..MAX-1 and MAX are all
        // ambiguous/uncertain, never proven never-executed; no loop occurs.
        for (raw, last_error, expected_state) in [
            (0u32, 0u32, ResumeState::AlreadyUnsuspended),
            (3u32, 0u32, ResumeState::StillSuspended(3)),
            (u32::MAX, 5u32, ResumeState::Failed(5)),
        ] {
            reset_process_seams();
            test_seams::arm_forced_resume(raw, last_error);
            let registry = Arc::new(WindowsOwnershipRegistry::fixture());
            let dispatch = fresh_dispatch();
            let dir = temp_dir("ambiguous-resume");
            let marker = dir.join("ran");
            let pid_file = dir.join("pid");
            let ready = dir.join("ready");
            let args = vec![
                "marker_run".to_string(),
                marker.to_string_lossy().into_owned(),
                pid_file.to_string_lossy().into_owned(),
                ready.to_string_lossy().into_owned(),
                "30000".to_string(),
            ];
            let spec = make_spec(
                ExecutionId(dispatch.0),
                &exe,
                &args,
                &dir,
                &simple_env(),
                Duration::from_secs(2),
                test_child_stdio(),
            );
            let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
            assert!(matches!(run.result.outcome, ExecOutcome::Uncertain(_)));
            assert_eq!(run.result.cleanup, CleanupStatus::Complete);
            assert_eq!(run.resume_state, expected_state);
            assert_eq!(test_seams::resume_calls(), 1);
            assert!(!marker.exists());
        }

        assert_eq!(
            classify_resume_thread(0, 0),
            ResumeThreadClass::AlreadyUnsuspended
        );
        assert_eq!(classify_resume_thread(1, 0), ResumeThreadClass::Released);
        assert_eq!(
            classify_resume_thread(2, 0),
            ResumeThreadClass::StillSuspended(2)
        );
        assert_eq!(
            classify_resume_thread(u32::MAX - 1, 0),
            ResumeThreadClass::StillSuspended(u32::MAX - 1)
        );
        assert_eq!(
            classify_resume_thread(u32::MAX, 9),
            ResumeThreadClass::CallFailed(9)
        );
    }

    #[test]
    fn native_exit_code_bits_include_259_and_high_bit() {
        let _fixture = fixture_guard();
        let cases = [("259", 259i32), ("3735928559", 0xdead_beef_u32 as i32)];
        for (arg, expected) in cases {
            reset_process_seams();
            let registry = Arc::new(WindowsOwnershipRegistry::fixture());
            let dispatch = fresh_dispatch();
            let dir = temp_dir("exit-bits");
            let exe = helper_exe();
            let spec = make_spec(
                ExecutionId(dispatch.0),
                &exe,
                &["exit".to_string(), arg.to_string()],
                &dir,
                &simple_env(),
                Duration::from_secs(5),
                test_child_stdio(),
            );
            let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
            assert_eq!(run.result.outcome, ExecOutcome::Exited(expected));
            assert_eq!(run.result.cleanup, CleanupStatus::Complete);
            assert_eq!(run.live_members, Some(0));
        }
    }

    #[test]
    fn restricted_inheritance_lists_only_two_child_handles_and_closes_parent_copies() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("inheritance");
        let ready = dir.join("ready");
        let trigger = dir.join("trigger");
        let exe = helper_exe();
        let token = "se2b1b-token";
        let (stdin_read, stdin_write) = create_pipe_pair();
        let (stdout_read, stdout_write) = create_pipe_pair();
        let _ = stdin_write.close();
        let mut event_attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: ptr::null_mut(),
            bInheritHandle: 1,
        };
        let event_raw = unsafe { CreateEventW(&mut event_attrs, 1, 0, ptr::null()) };
        let event = OwnedHandle::from_null_on_failure(event_raw).expect("inheritable event");
        let event_raw = event.raw().expect("event raw");
        assert!(handle_is_open(event_raw));
        let args = vec![
            "inheritance".to_string(),
            (event_raw as usize).to_string(),
            token.to_string(),
            ready.to_string_lossy().into_owned(),
            trigger.to_string_lossy().into_owned(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &[("GEV_TEST_TOKEN", token)],
            Duration::from_secs(10),
            WindowsChildStdio::new(stdin_read, stdout_write),
        );
        test_seams::arm_pre_resume_barrier();
        let (rx, thread) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
        let captured = wait_captured_spawn(Duration::from_secs(2));
        let barrier_deadline = Instant::now() + Duration::from_secs(2);
        while !test_seams::pre_resume_barrier_entered() {
            assert!(
                Instant::now() < barrier_deadline,
                "pre-resume barrier not reached"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        // Parent copies of child-only standard handles were closed before
        // resume; only the two listed handles were inheritable during create.
        // Numeric handle-slot reuse makes GetHandleInformation alias-prone in
        // this multi-threaded host, so the exact pre-resume closure is also
        // observed through the deterministic seam.
        assert!(test_seams::child_handles_closed());
        // Process, thread and Job Object handles remain valid and
        // non-inheritable while the child is still suspended pre-resume.
        for raw in [captured.job, captured.process, captured.thread] {
            let raw = raw as HANDLE;
            assert!(handle_is_open(raw));
            let mut flags = 0u32;
            let ok = unsafe { GetHandleInformation(raw, &mut flags) };
            assert_ne!(ok, 0);
            assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
        }
        // The unlisted event was inheritable in the parent (positive control
        // for the hazard) but the child could not signal it.
        let mut event_flags = 0u32;
        assert_ne!(
            unsafe { GetHandleInformation(event_raw, &mut event_flags) },
            0
        );
        assert_ne!(event_flags & HANDLE_FLAG_INHERIT, 0);
        assert_eq!(unsafe { WaitForSingleObject(event_raw, 0) }, WAIT_TIMEOUT);
        test_seams::release_pre_resume_barrier();
        wait_for_file(&ready, Duration::from_secs(4));
        fs::write(&trigger, "go").expect("release inheritance helper");
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        let output = read_pipe_to_eof(stdout_read.raw().expect("stdout read raw"));
        let text = String::from_utf8_lossy(&output);
        for expected in [
            "EOF_OK",
            "ENV_OK",
            "PATH_ABSENT",
            "STDOUT_OK",
            "STDERR_OK",
            "EVENT_NOT_INHERITED",
        ] {
            assert!(text.contains(expected), "missing {expected} in {text:?}");
        }
        assert!(
            !text.contains("EVENT_LEAKED"),
            "unlisted event was inherited"
        );
        assert_eq!(unsafe { WaitForSingleObject(event_raw, 0) }, WAIT_TIMEOUT);
        let _ = event.close();
        let _ = stdout_read.close();
    }

    #[test]
    fn external_leader_termination_is_natural_exit_and_cleans_descendant() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("external-kill");
        let leader_pid_file = dir.join("leader.pid");
        let desc_pid_file = dir.join("desc.pid");
        let desc_ready = dir.join("desc.ready");
        let ready = dir.join("ready");
        let trigger = dir.join("trigger");
        let exe = helper_exe();
        let args = vec![
            "leader_descendant".to_string(),
            leader_pid_file.to_string_lossy().into_owned(),
            desc_pid_file.to_string_lossy().into_owned(),
            desc_ready.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            trigger.to_string_lossy().into_owned(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(10),
            test_child_stdio(),
        );
        let (rx, thread) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
        wait_for_file(&ready, Duration::from_secs(4));
        let leader = TestProcess::open(read_pid(&leader_pid_file));
        let descendant = TestProcess::open(read_pid(&desc_pid_file));
        assert!(leader.is_alive());
        assert!(descendant.is_alive());
        let captured = wait_captured_spawn(Duration::from_secs(2));
        assert!(process_is_in_job(descendant.raw(), captured.job as HANDLE).unwrap());
        let killed = unsafe { TerminateProcess(leader.raw(), 77) };
        assert_ne!(killed, 0, "external leader termination");
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        assert_eq!(run.result.outcome, ExecOutcome::Exited(77));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.live_members, Some(0));
        assert!(descendant.wait_signaled(Duration::from_secs(3)));
    }

    #[test]
    fn transient_query_failure_does_not_suppress_job_termination_and_rechecks_proof() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("query-failure");
        let leader_pid_file = dir.join("leader.pid");
        let desc_pid_file = dir.join("desc.pid");
        let desc_ready = dir.join("desc.ready");
        let ready = dir.join("ready");
        let trigger = dir.join("trigger");
        let exe = helper_exe();
        let args = vec![
            "leader_descendant".to_string(),
            leader_pid_file.to_string_lossy().into_owned(),
            desc_pid_file.to_string_lossy().into_owned(),
            desc_ready.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            trigger.to_string_lossy().into_owned(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(10),
            test_child_stdio(),
        );
        let (rx, thread) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
        wait_for_file(&ready, Duration::from_secs(4));
        let descendant = TestProcess::open(read_pid(&desc_pid_file));
        assert!(descendant.is_alive());
        let captured = wait_captured_spawn(Duration::from_secs(2));
        assert!(process_is_in_job(descendant.raw(), captured.job as HANDLE).unwrap());
        test_seams::arm_job_query_failure(5, 1);
        fs::write(&trigger, "go").expect("trigger leader exit");
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.live_members, Some(0));
        assert!(
            test_seams::terminate_job_calls() >= 1,
            "transient query failure must not suppress job termination"
        );
        assert!(descendant.wait_signaled(Duration::from_secs(3)));
    }

    #[test]
    fn missing_or_empty_published_lease_cannot_release_dispatch_without_proof() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        for missing in [true, false] {
            let dispatch = fresh_dispatch();
            let pre = registry
                .reserve_pre_creation(dispatch, ExecutionId(1), ExecControl::new())
                .unwrap();
            let id = pre.custody_id();
            pre.reservation.mark_post_fork();
            let observation = pre.lease.observe();
            assert_eq!(observation.state, BackendObservedState::Residual);
            assert!(!observation.leader_exit_known);
            assert_eq!(observation.live_members, None);
            let published = PublishedProcess {
                lease: (!missing).then_some(pre.lease),
                reservation: Some(pre.reservation),
                deposit: Some(pre.deposit),
            };
            assert_eq!(published.settle(None, None), Some(id));
            let report = wait_for_phase(&registry, dispatch, CustodyPhase::Failed);
            assert!(!report.leader_exit_known);
            assert_eq!(report.live_members, None);
            assert_eq!(report.attempts, u32::from(!missing));
            assert_eq!(registry.abandon(id).unwrap().attempts, report.attempts);
        }
    }

    #[test]
    fn cached_settlement_observation_never_starts_an_attempt() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let mut pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(1), ExecControl::new())
            .unwrap();
        pre.reservation.mark_post_fork();
        pre.lease.process_proved = true;
        pre.lease.leader_exit_known = true;
        pre.lease.dispose_settled_handles().unwrap();
        let cached = inline_cleanup(Some(&pre.reservation), &mut pre.lease);
        assert_eq!(cached.disposition, BackendDisposition::Reclaimed);
        assert_eq!(pre.lease.observe().state, BackendObservedState::Reclaimed);
        pre.reservation.settle(pre.lease, None, None);
        let report = registry.status_for_dispatch(dispatch).unwrap();
        assert_eq!(report.phase, CustodyPhase::Reclaimed);
        assert_eq!(report.attempts, 0);
    }

    fn settlement_spec(dispatch: DispatchId) -> WindowsProcessSpec {
        make_spec(
            ExecutionId(dispatch.0),
            &helper_exe(),
            &["exit".into(), "0".into()],
            &temp_dir("settlement"),
            &simple_env(),
            Duration::from_secs(5),
            test_child_stdio(),
        )
    }

    #[test]
    fn unassigned_leader_needs_independent_signal_and_exit_code() {
        let _fixture = fixture_guard();
        for live in [true, false] {
            let registry = WindowsOwnershipRegistry::fixture();
            let dispatch = fresh_dispatch();
            test_seams::arm_assignment_failure(5);
            test_seams::DENY_TERMINATE.store(live, Ordering::SeqCst);
            test_seams::DENY_EXIT_CODE.store(!live, Ordering::SeqCst);
            let run = execute_process(
                &registry,
                dispatch,
                &mut settlement_spec(dispatch),
                ExecControl::new(),
            );
            test_seams::DENY_TERMINATE.store(false, Ordering::SeqCst);
            test_seams::DENY_EXIT_CODE.store(false, Ordering::SeqCst);
            assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
            let CleanupStatus::Failed(failure) = run.result.cleanup else {
                panic!("missing proof")
            };
            assert_eq!(failure.phase, CustodyPhase::Unresolved);
            assert_eq!(failure.leader_exit_known, !live);
            assert_eq!(failure.live_members, (!live).then_some(0));
            assert_eq!(failure.attempts, 1);
            assert!(run.result.custody_id.is_some());
            let report = wait_for_phase(&registry, dispatch, CustodyPhase::Reclaimed);
            assert!(report.attempts >= 2);
        }
    }

    #[test]
    fn lost_job_still_uses_unassigned_exact_leader_once() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        test_seams::arm_capture_spawn();
        test_seams::arm_cancel_at(test_seams::STAGE_AFTER_CREATION);
        test_seams::arm_job_query_failure(ERROR_INVALID_HANDLE, usize::MAX);
        let run = execute_process(
            &registry,
            dispatch,
            &mut settlement_spec(dispatch),
            ExecControl::new(),
        );
        let captured = test_seams::captured_spawn().unwrap();
        assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
        let report = registry.status_for_dispatch(dispatch).unwrap();
        assert_eq!(report.phase, CustodyPhase::OwnershipLost);
        assert!(report.leader_exit_known);
        assert_eq!(report.live_members, None);
        assert!(wait_process_handle(captured.process as HANDLE, 0).unwrap());
        assert_eq!(registry.abandon(report.custody_id).unwrap().attempts, 1);
        assert_eq!(test_seams::terminate_process_calls(), 1);
        assert_eq!(test_seams::terminate_job_calls(), 0);
        assert_eq!(test_seams::QUERY_CALLS.load(Ordering::SeqCst), 1);
        close_manual(captured.job as HANDLE); // simulated loss
    }

    #[test]
    fn persistent_accounting_failure_paces_and_counts_authorized_final_attempt() {
        let _fixture = fixture_guard();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        test_seams::arm_job_query_failure(5, usize::MAX);
        let (rx, worker) = spawn_supervisor(
            registry.clone(),
            dispatch,
            settlement_spec(dispatch),
            ExecControl::new(),
        );
        let cleaning = wait_for_phase(&registry, dispatch, CustodyPhase::Cleaning);
        assert_eq!(cleaning.attempts, 1);
        assert!(cleaning.leader_exit_known);
        let run = await_supervisor(rx, worker, Duration::from_secs(5));
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        let id = run.result.custody_id.unwrap();
        let before = registry.status(id).unwrap().attempts;
        let report = registry.abandon(id).unwrap();
        assert_eq!(report.phase, CustodyPhase::Abandoned);
        assert!(report.attempts > before);
        let calls = test_seams::CLEANUP_CALLS.load(Ordering::SeqCst);
        assert_eq!(report.attempts as usize, calls);
        let polls = test_seams::QUERY_CALLS.load(Ordering::SeqCst);
        let per_attempt =
            TERMINATION_SETTLEMENT_BOUND.as_millis() / SUPERVISOR_POLL_SLICE.as_millis();
        assert!(
            polls <= calls * (per_attempt as usize + 2),
            "{polls} polls for {calls} attempts"
        );
        assert_eq!(registry.abandon(id).unwrap().attempts, report.attempts);
    }

    #[test]
    fn genuine_ownership_loss_stops_job_operations_and_is_not_retargeted() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        test_seams::arm_job_query_failure(ERROR_INVALID_HANDLE, usize::MAX);
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("ownership-loss");
        let marker = dir.join("ran");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let exe = helper_exe();
        let control = ExecControl::new();
        let args = vec![
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(10),
            test_child_stdio(),
        );
        let (rx, thread) = spawn_supervisor(registry.clone(), dispatch, spec, control.clone());
        wait_for_file(&ready, Duration::from_secs(4));
        let mut child = TestProcess::open(read_pid(&pid_file));
        assert!(child.is_alive());
        let captured = wait_captured_spawn(Duration::from_secs(2));
        control.cancel();
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        let failure = match &run.result.cleanup {
            CleanupStatus::Failed(failure) => failure,
            other => panic!("expected failed cleanup, got {other:?}"),
        };
        assert_eq!(failure.phase, CustodyPhase::OwnershipLost);
        assert!(!failure.leader_exit_known);
        assert_eq!(failure.live_members, None);
        assert!(failure.resources_not_reclaimed);
        assert_eq!(test_seams::terminate_job_calls(), 0);
        let custody_id = run.result.custody_id.expect("ownership lost custody token");
        let report = registry.status(custody_id).expect("ownership lost report");
        assert_eq!(report.phase, CustodyPhase::OwnershipLost);
        // The genuinely lost job handle was forgotten without a stale close;
        // the exact process was not retargeted by PID or terminated.
        assert!(handle_is_open(captured.job as HANDLE));
        assert!(child.is_alive());
        // Test-only cleanup of the unresolved helper and the simulated-lost
        // native handle (the supervisor itself must not close it).
        let _ = child.handle.as_mut().and_then(|handle| {
            handle.raw().map(|raw| unsafe {
                TerminateProcess(raw, 0);
            })
        });
        assert!(child.wait_signaled(Duration::from_secs(2)));
        test_seams::clear_job_query_failure();
        let abandoned = registry.abandon(custody_id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        // Simulated lost handle stayed open for the test to close manually.
        let leaked_job = OwnedHandle::from_null_on_failure(captured.job as HANDLE)
            .expect("captured lost job raw");
        let _ = leaked_job.close();
    }

    #[test]
    fn panic_after_confirmed_acquisition_emergency_cleanup_settles_suspended_process() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        test_seams::arm_panic_after_acquisition_success();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("panic-acquisition");
        let marker = dir.join("ran");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let exe = helper_exe();
        let args = vec![
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ];
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(2),
            test_child_stdio(),
        );
        let panic = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        }));
        assert!(
            panic.is_err(),
            "seam must unwind after confirmed acquisition"
        );
        assert!(!marker.exists());
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch lookup survives acquisition panic");
        assert_eq!(report.attempts, 1);
        assert_eq!(report.phase, CustodyPhase::Reclaimed);
        let captured = wait_captured_spawn(Duration::from_secs(2));
        for raw in [
            captured.process,
            captured.thread,
            captured.job,
            captured.child_stdin,
            captured.child_stdout,
        ] {
            assert!(test_seams::handle_was_closed(raw as HANDLE));
        }
        // The exact suspended process was terminated by the emergency unwind
        // path; if the process object is still openable it must be signaled.
        let raw = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                captured.process_id,
            )
        };
        if !raw.is_null() {
            let handle = OwnedHandle::from_null_on_failure(raw).expect("reopened process");
            let signaled =
                unsafe { WaitForSingleObject(handle.raw().expect("raw"), 2000) == WAIT_OBJECT_0 };
            let _ = handle.close();
            assert!(
                signaled,
                "emergency unwind did not terminate suspended child"
            );
        }
        assert!(!marker.exists(), "suspended process must never resume");
    }

    #[test]
    fn unresolved_process_custody_is_retained_then_proven_by_reclaimer() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        test_seams::arm_job_query_failure(5, usize::MAX);
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("unresolved-custody");
        let marker = dir.join("ran");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let exe = helper_exe();
        let control = ExecControl::new();
        let args = vec![
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(10),
            test_child_stdio(),
        );
        let (rx, thread) = spawn_supervisor(registry.clone(), dispatch, spec, control.clone());
        wait_for_file(&ready, Duration::from_secs(4));
        let child = TestProcess::open(read_pid(&pid_file));
        assert!(child.is_alive());
        let captured = wait_captured_spawn(Duration::from_secs(2));
        assert!(process_is_in_job(child.raw(), captured.job as HANDLE).unwrap());
        control.cancel();
        let run = await_supervisor(rx, thread, Duration::from_secs(5));
        let failure = match &run.result.cleanup {
            CleanupStatus::Failed(failure) => failure,
            other => panic!("expected unresolved cleanup, got {other:?}"),
        };
        assert_eq!(failure.phase, CustodyPhase::Unresolved);
        assert!(failure.leader_exit_known);
        assert_eq!(failure.live_members, None);
        let custody_id = run.result.custody_id.expect("unresolved custody token");
        let report = registry.status(custody_id).expect("retained report");
        assert!(!report.phase.releases_barrier());
        assert!(child.wait_signaled(Duration::from_secs(2)));
        assert!(handle_is_open(captured.process as HANDLE));
        assert!(handle_is_open(captured.job as HANDLE));
        // Clear the deterministic query fault and let the single reclaimer
        // produce the positive proof and release the retained handles.
        test_seams::clear_job_query_failure();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let reclaimed = registry
                .status(custody_id)
                .is_some_and(|report| report.phase == CustodyPhase::Reclaimed);
            if reclaimed
                && test_seams::handle_was_closed(captured.process as HANDLE)
                && test_seams::handle_was_closed(captured.job as HANDLE)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "reclaimer did not settle retained custody"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let attempts = registry.status(custody_id).unwrap().attempts;
        assert!(attempts >= 2);
        assert_eq!(
            attempts as usize,
            test_seams::CLEANUP_CALLS.load(Ordering::SeqCst)
        );
        let terminated_after_proof = test_seams::terminate_job_calls();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(test_seams::terminate_job_calls(), terminated_after_proof);
    }

    #[test]
    fn safely_settled_resources_are_disposed_exactly_once() {
        let _fixture = fixture_guard();
        reset_process_seams();
        test_seams::arm_capture_spawn();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("exactly-once");
        let exe = helper_exe();
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            test_child_stdio(),
        );
        test_seams::reset_operation_counters();
        let run = run_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(registry.status_for_dispatch(dispatch).unwrap().attempts, 1);
        assert_eq!(run.live_members, Some(0));
        let captured = wait_captured_spawn(Duration::from_secs(2));
        for raw in [
            captured.process,
            captured.thread,
            captured.job,
            captured.child_stdin,
            captured.child_stdout,
        ] {
            assert!(test_seams::handle_was_closed(raw as HANDLE));
        }
        // Five owned handles: job, process, thread, child stdin, child stdout.
        assert_eq!(test_seams::global_close_attempts(), 5);
        let job_terminations = test_seams::terminate_job_calls();
        let observations = test_seams::job_termination_observations();
        assert_eq!(
            observations.len(),
            job_terminations,
            "every job termination must have a captured local accounting observation: {observations:?}"
        );
        if job_terminations > 0 {
            assert_eq!(
                job_terminations, 1,
                "at most one permitted initial job termination before positive proof"
            );
            eprintln!(
                "C2 permitted initial job termination accounting observation: {observations:?}"
            );
            for observation in &observations {
                assert!(
                    !(observation.contains("leader_signaled=true")
                        && observation.contains("active=Some(0)")),
                    "job termination after positive leader/zero-active observation: {observation}"
                );
            }
        }
        assert_eq!(test_seams::terminate_process_calls(), 0);
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("terminal reclaimed report retained");
        assert_eq!(report.phase, CustodyPhase::Reclaimed);
        let abandoned = registry.abandon(report.custody_id);
        assert_eq!(
            abandoned.map(|report| report.phase),
            Some(CustodyPhase::Reclaimed)
        );
        assert_eq!(test_seams::global_close_attempts(), 5);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            test_seams::terminate_job_calls(),
            job_terminations,
            "no repeated termination after positive proof"
        );
        assert_eq!(test_seams::terminate_process_calls(), 0);
    }

    #[test]
    fn admission_refusal_returns_caller_owned_setup_residual() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("admission-refusal-residual");
        let exe = helper_exe();
        let (stdin_read, stdin_write) = create_pipe_pair();
        let _ = stdin_write.close();
        let (stdout_read, stdout_write) = create_pipe_pair();
        let stdin_raw = stdin_read.raw().expect("stdin raw");
        let stdout_raw = stdout_write.raw().expect("stdout raw");
        let stdout_read_raw = stdout_read.raw().expect("stdout read raw");
        protect_handle(stdout_raw, true);
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            WindowsChildStdio::new(stdin_read, stdout_write),
        );
        let _ = registry.shutdown(Duration::ZERO);
        test_seams::reset_close_attempts();
        let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
        assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
        assert!(run.result.custody_id.is_none());
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert!(registry.outstanding().is_empty());
        assert!(test_seams::handle_was_closed(stdin_raw));
        assert!(handle_is_open(stdout_raw));
        let alive = unsafe {
            PeekNamedPipe(
                stdout_read_raw,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } != 0;
        assert!(alive, "writer remained functional behind protected handle");
        let residual = spec.stdio.as_mut().expect("caller retains refused setup");
        assert_eq!(residual.stdout_raw(), Some(stdout_raw));
        protect_handle(stdout_raw, false);
        assert_eq!(residual.dispose_in_place(), None);
        assert!(!residual.has_residual_handles());
        assert!(test_seams::handle_was_closed(stdout_raw));
        let peek = unsafe {
            PeekNamedPipe(
                stdout_read_raw,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        assert_eq!(peek, 0);
        assert_eq!(unsafe { GetLastError() }, ERROR_BROKEN_PIPE);
        let _ = stdout_read.close();
    }

    #[test]
    fn setup_failure_after_reservation_deposits_residual_custody() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("setup-reservation-residual");
        let exe = helper_exe();
        let (stdin_read, stdin_write) = create_pipe_pair();
        let _ = stdin_write.close();
        let (stdout_read, stdout_write) = create_pipe_pair();
        let stdout_raw = stdout_write.raw().expect("stdout raw");
        let stdout_read_raw = stdout_read.raw().expect("stdout read raw");
        protect_handle(stdout_raw, true);
        test_seams::arm_capture_setup_job();
        test_seams::arm_attribute_list_failure(5);
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            WindowsChildStdio::new(stdin_read, stdout_write),
        );
        let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        let job_raw = test_seams::setup_job_raw().expect("setup job captured") as HANDLE;
        assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
        assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
        let custody_id = run
            .result
            .custody_id
            .expect("admitted reservation retained residual custody");
        let report = registry.status(custody_id).expect("residual report");
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(test_seams::handle_was_closed(job_raw));
        assert!(handle_is_open(stdout_raw));
        let peek = unsafe {
            PeekNamedPipe(
                stdout_read_raw,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        assert_ne!(peek, 0);
        protect_handle(stdout_raw, false);
        let abandoned = registry.abandon(custody_id).expect("recorded abandonment");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(test_seams::handle_was_closed(stdout_raw));
        let _ = stdout_read.close();
    }

    #[test]
    fn setup_panics_keep_actual_owners_on_both_sides_of_admission() {
        let _fixture = fixture_guard();
        for (admitted, secondary) in [(false, false), (false, true), (true, false)] {
            let registry = WindowsOwnershipRegistry::fixture();
            let dispatch = fresh_dispatch();
            let io = test_child_stdio();
            let a = io.stdin_raw().unwrap();
            let b = io.stdout_raw().unwrap();
            let mut spec = make_spec(
                ExecutionId(dispatch.0), &helper_exe(), &[], &temp_dir("setup-owner"),
                &simple_env(), Duration::from_secs(5), io,
            );
            if admitted {
                test_seams::arm_capture_setup_job();
                test_seams::arm_job_configuration_failure(5);
            } else {
                protect_handle(b, true);
                test_seams::PANIC_BEFORE_RESERVE.store(true, Ordering::SeqCst);
            }
            if secondary || admitted {
                test_seams::arm_panic_before_close();
            }
            let err = catch_unwind(AssertUnwindSafe(|| {
                execute_process(&registry, dispatch, &mut spec, ExecControl::new())
            })).unwrap_err();
            let message = test_payload_message(err.as_ref());
            if admitted {
                assert!(message.contains("before native CloseHandle"));
                let j = test_seams::setup_job_raw().unwrap();
                let report = registry.status_for_dispatch(dispatch).unwrap();
                assert_eq!(report.phase, CustodyPhase::Failed);
                assert_eq!(query_job_active_processes(j as HANDLE), Ok(0));
                assert!(spec.stdio.is_none());
                assert_eq!(registry.abandon(report.custody_id).unwrap().phase, CustodyPhase::Abandoned);
                assert_eq!(test_seams::ABANDONED_JOB.load(Ordering::SeqCst), j);
                assert!(handle_is_open(j as HANDLE));
                close_manual(j as HANDLE); // seam interrupted before the actual syscall
            } else {
                assert_eq!(message, "pre-reservation");
                assert!(registry.status_for_dispatch(dispatch).is_none());
                let owner = spec.stdio.as_mut().unwrap();
                assert_eq!(owner.stdin_raw(), secondary.then_some(a));
                assert_eq!(owner.stdout_raw(), Some(b));
                assert!(handle_is_open(b));
                protect_handle(b, false);
                assert_eq!(owner.dispose_in_place().is_some(), secondary);
                assert!(owner.stdout_raw().is_none());
                if secondary {
                    assert!(handle_is_open(a));
                    close_manual(a);
                }
            }
        }
    }

    #[test]
    fn job_configuration_failure_with_rejected_disposal_retains_job() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("job-config-residual");
        let exe = helper_exe();
        test_seams::arm_capture_setup_job();
        test_seams::arm_protect_next_setup_job();
        test_seams::arm_job_configuration_failure(5);
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            test_child_stdio(),
        );
        let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        let job_raw = test_seams::setup_job_raw().expect("setup job captured") as HANDLE;
        let outcome = match &run.result.outcome {
            ExecOutcome::SpawnFailed(reason) => reason,
            other => panic!("expected SpawnFailed, got {other:?}"),
        };
        assert!(outcome.contains("configuration failed"), "{outcome}");
        assert!(outcome.contains("cleanup failed"), "{outcome}");
        assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
        let custody_id = run
            .result
            .custody_id
            .expect("reservation retained rejected job disposal");
        let report = registry.status(custody_id).expect("residual report");
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(handle_is_open(job_raw));
        protect_handle(job_raw, false);
        let abandoned = registry.abandon(custody_id).expect("recorded abandonment");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(test_seams::handle_was_closed(job_raw));
    }

    #[test]
    fn prearm_panic_with_disposal_panic_preserves_original_and_residuals() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("prearm-double");
        let exe = helper_exe();
        let stdio = test_child_stdio();
        let stdin_raw = stdio.stdin_raw().expect("stdin raw");
        let stdout_raw = stdio.stdout_raw().expect("stdout raw");
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            stdio,
        );
        test_seams::arm_capture_setup_job();
        test_seams::arm_panic_before_arming();
        test_seams::arm_panic_before_close();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        }));
        let payload = panic.expect_err("pre-arming panic must be preserved");
        assert!(test_payload_message(payload.as_ref()).contains("before arming"));
        let job_raw = test_seams::setup_job_raw().expect("setup job captured") as HANDLE;
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("residual setup custody retained after disposal panic");
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(handle_is_open(stdin_raw));
        assert!(handle_is_open(stdout_raw));
        assert!(handle_is_open(job_raw));
        let abandoned = registry
            .abandon(report.custody_id)
            .expect("recorded abandonment");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(test_seams::handle_was_closed(stdin_raw));
        assert!(test_seams::handle_was_closed(stdout_raw));
        // The job close was interrupted before native CloseHandle and is not
        // blindly retried against a potentially stale numeric value.
        assert!(handle_is_open(job_raw));
        close_manual(job_raw);
    }

    #[test]
    fn native_creation_failure_with_disposal_panic_retains_residual() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("creation-disposal-panic");
        let exe = helper_exe();
        let stdio = test_child_stdio();
        let stdin_raw = stdio.stdin_raw().expect("stdin raw");
        let stdout_raw = stdio.stdout_raw().expect("stdout raw");
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            stdio,
        );
        spec.application = dir.join("absent.exe");
        test_seams::arm_panic_before_close();
        test_seams::reset_close_attempts();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        }));
        let payload = panic.expect_err("disposal panic must be preserved");
        assert!(test_payload_message(payload.as_ref()).contains("before native CloseHandle"));
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("residual creation-failure custody retained");
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(handle_is_open(stdin_raw));
        assert!(test_seams::handle_was_closed(stdout_raw));
        let abandoned = registry
            .abandon(report.custody_id)
            .expect("recorded abandonment");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(handle_is_open(stdin_raw));
        close_manual(stdin_raw);
    }

    #[test]
    fn emergency_post_proof_disposal_panic_preserves_original_and_retains_handles() {
        let _fixture = fixture_guard();
        let exe = helper_exe();
        for confirmed in [true, false] {
            test_seams::reset_fixture_state();
            test_seams::arm_capture_spawn();
            if confirmed {
                test_seams::arm_panic_after_acquisition_success();
            } else {
                test_seams::arm_cleanup_panic("original published panic");
            }
            test_seams::arm_panic_on_captured_process_close();
            let registry = WindowsOwnershipRegistry::fixture();
            let dispatch = fresh_dispatch();
            let dir = temp_dir(if confirmed {
                "emergency-confirmed"
            } else {
                "emergency-published"
            });
            let mut spec = make_spec(
                ExecutionId(dispatch.0),
                &exe,
                &["exit".to_string(), "0".to_string()],
                &dir,
                &simple_env(),
                Duration::from_secs(5),
                test_child_stdio(),
            );
            let panic = catch_unwind(AssertUnwindSafe(|| {
                let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
            }));
            let payload = panic.expect_err("original panic must be resumed");
            let message = test_payload_message(payload.as_ref());
            if confirmed {
                assert!(message.contains("after confirmed acquisition success"), "{message}");
            } else {
                assert!(message.contains("original published panic"), "{message}");
                assert!(!message.contains("secondary process close"), "{message}");
            }
            let captured = test_seams::captured_spawn().expect("captured spawn");
            let process = captured.process as HANDLE;
            let job = captured.job as HANDLE;
            let report = registry
                .status_for_dispatch(dispatch)
                .expect("residual custody retained after emergency disposal panic");
            assert_eq!(report.phase, CustodyPhase::Failed);
            assert!(handle_is_open(process), "process residual lost");
            assert!(handle_is_open(job), "job residual lost");
            assert!(wait_process_handle(process, 0).unwrap());
            let kills_before = (
                test_seams::terminate_process_calls(),
                test_seams::terminate_job_calls(),
            );
            if confirmed {
                assert_eq!(kills_before, (1, 0));
            }
            let abandoned = registry
                .abandon(report.custody_id)
                .expect("recorded abandonment");
            assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
            assert!(abandoned.resources_not_reclaimed);
            assert_eq!(
                (
                    test_seams::terminate_process_calls(),
                    test_seams::terminate_job_calls()
                ),
                kills_before,
                "abandonment/disposal must not repeat termination after proof"
            );
            assert!(test_seams::handle_was_closed(job), "job should dispose after unprotect/abandon");
            assert!(
                handle_is_open(process),
                "interrupted process close must not be blindly retried"
            );
            close_manual(process);
            drop(registry);
            test_fixture_support::wait_reclaimers_idle();
        }
        test_seams::reset_fixture_state();
    }

    #[test]
    fn inconclusive_revalidation_preserves_open_handle_without_retry() {
        let _fixture = fixture_guard();
        let raw = create_event_raw();
        let mut owner = OwnedHandle::from_null_on_failure(raw).expect("event handle");
        protect_handle(raw, true);
        test_seams::reset_close_attempts();
        let first = owner.try_close_in_place();
        let code = match first {
            HandleCloseOutcome::Rejected { code } => code,
            other => panic!("expected rejected close, got {other:?}"),
        };
        assert_eq!(owner.raw(), Some(raw));
        assert!(handle_is_open(raw));
        assert_eq!(test_seams::close_attempts(), 1);
        test_seams::arm_handle_probe_failure(5);
        assert_eq!(
            owner.try_close_in_place(),
            HandleCloseOutcome::Ambiguous {
                code,
                probe_code: Some(5),
            }
        );
        assert_eq!(owner.raw(), Some(raw));
        assert!(handle_is_open(raw));
        assert_eq!(test_seams::close_attempts(), 1);
        assert_eq!(
            owner.try_close_in_place(),
            HandleCloseOutcome::Ambiguous {
                code,
                probe_code: Some(5),
            }
        );
        assert_eq!(owner.raw(), Some(raw));
        assert!(handle_is_open(raw));
        assert_eq!(test_seams::close_attempts(), 1);
        protect_handle(raw, false);
        owner.forget_without_close();
        close_manual(raw);
        assert!(test_seams::handle_was_closed(raw));
    }

    #[test]
    fn explicit_invalid_handle_revalidation_prevents_stale_close() {
        let _fixture = fixture_guard();
        let raw = create_event_raw();
        let mut owner = OwnedHandle::from_null_on_failure(raw).expect("event handle");
        protect_handle(raw, true);
        test_seams::reset_close_attempts();
        let first = owner.try_close_in_place();
        let code = match first {
            HandleCloseOutcome::Rejected { code } => code,
            other => panic!("expected rejected close, got {other:?}"),
        };
        assert_eq!(owner.raw(), Some(raw));
        assert_eq!(test_seams::close_attempts(), 1);
        protect_handle(raw, false);
        let closed = unsafe { windows_sys::Win32::Foundation::CloseHandle(raw) };
        assert_ne!(closed, 0, "simulate established external invalidation");
        assert_eq!(
            owner.try_close_in_place(),
            HandleCloseOutcome::IdentityLost { code }
        );
        assert_eq!(owner.raw(), None);
        assert_eq!(
            test_seams::close_attempts(),
            1,
            "explicit invalidity must prevent a stale numeric close"
        );
    }

    #[test]
    fn reclaimer_startup_accounting_and_spawn_failure_rollback() {
        let _fixture = fixture_guard();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        super::super::custody::test_seams::FAIL_RECLAIMER_START.store(true, Ordering::SeqCst);
        let refused = registry.reserve_pre_creation(
            dispatch,
            ExecutionId(dispatch.0),
            ExecControl::new(),
        );
        super::super::custody::test_seams::FAIL_RECLAIMER_START.store(false, Ordering::SeqCst);
        assert!(refused.is_err());
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert_eq!(test_fixture_support::active_reclaimers(), 0);
        assert_eq!(test_fixture_support::active_supervisors(), 0);

        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(dispatch.0), ExecControl::new())
            .expect("reclaimer startup succeeds");
        assert!(
            test_fixture_support::active_reclaimers() >= 1,
            "reclaimer was accounted before it could escape fixture ownership"
        );
        drop(pre);
        drop(registry);
        test_fixture_support::wait_reclaimers_idle();
        assert_eq!(test_fixture_support::active_reclaimers(), 0);
    }

    #[test]
    fn fixture_teardown_cancels_and_joins_active_supervisors() {
        let fixture = fixture_guard();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("fixture-teardown");
        let marker = dir.join("ran");
        let exe = helper_exe();
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &[
                "marker_run".to_string(),
                marker.to_string_lossy().into_owned(),
                dir.join("pid").to_string_lossy().into_owned(),
                dir.join("ready").to_string_lossy().into_owned(),
                "30000".to_string(),
            ],
            &dir,
            &simple_env(),
            Duration::from_secs(10),
            test_child_stdio(),
        );
        test_seams::arm_pre_resume_barrier();
        let (rx, handle) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
        wait_pre_resume_barrier_entered();
        assert!(test_fixture_support::active_supervisors() >= 1);
        drop(fixture);
        // Reproduce another fixture entering before this test checks its worker.
        let _next = fixture_guard();
        let _other = test_fixture_support::SupervisorGuard::enter(ExecControl::new());
        assert_eq!(test_fixture_support::active_supervisors(), 1);
        let run = rx.try_recv().expect("previous supervisor sent before fixture release");
        handle.join().expect("supervisor thread joined");
        assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert!(!marker.exists());
    }

    #[test]
    fn temp_dirs_are_uniquely_created_without_reusing_readiness() {
        let _fixture = fixture_guard();
        let first = temp_dir("uniqueness");
        let readiness = first.join("ready");
        fs::write(&readiness, "OK").expect("write first fixture readiness");
        let second = temp_dir("uniqueness");
        let third = temp_dir("uniqueness");
        assert_ne!(first, second);
        assert_ne!(second, third);
        assert_ne!(first, third);
        assert!(first.exists() && second.exists() && third.exists());
        assert!(readiness.exists());
        assert!(!second.join("ready").exists());
        assert!(!third.join("ready").exists());
    }
}
