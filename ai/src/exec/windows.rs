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

mod handle;
mod lease;
mod registry;
mod acquisition;


/// Test-only deterministic seams for ownership transitions, close counts and
/// rare native supervision failure paths. Inert in production builds.
#[cfg(test)]
pub(crate) mod test_seams;

/// Test-only accounting of Windows worker threads so serialized fixtures
/// cannot leak reclaimer or supervisor activity into the next fixture's
/// process-wide seams.
#[cfg(test)]
pub(crate) mod test_fixture_support;

use super::{collector::BoundedCollector, OutputLimits};
use combined::{supervise_running_leader, Capture};
use reader::ReaderLease;

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    GetHandleInformation, GetLastError, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_HANDLE, HANDLE,
    WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
#[cfg(test)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE};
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
    EXTENDED_STARTUPINFO_PRESENT, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, STARTUPINFOW,
};
#[cfg(test)]
use windows_sys::Win32::System::Threading::PROCESS_INFORMATION;

use super::custody::{BackendAttempt, BackendDisposition, CustodyDeposit, CustodyReservation};
#[cfg(test)]
use super::custody::{BackendObservedState, CustodyBackend};
use super::{
    CleanupFailure, CleanupStatus, DispatchId, ExecControl, ExecOutcome, ExecResult, ExecutionId,
    OutputExcerpt,
};
#[cfg(test)]
use super::{CustodyId, CustodyReport, ShutdownOutcome};

use acquisition::*;
use handle::*;
use lease::*;
use registry::*;

/// Maximum supervision wait between cancellation, deadline and leader-state
/// observations (10 ms).
pub(crate) const SUPERVISOR_POLL_SLICE: Duration = Duration::from_millis(10);
/// Bounded process/job termination settlement budget (500 ms).
pub(crate) const TERMINATION_SETTLEMENT_BOUND: Duration = Duration::from_millis(500);
const CLEANUP_EXIT_CODE: u32 = 1;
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
