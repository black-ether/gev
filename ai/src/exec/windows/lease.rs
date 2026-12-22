use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_INVALID_HANDLE, HANDLE, HANDLE_FLAG_INHERIT,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

use super::super::custody::{
    BackendAttempt, BackendDisposition, BackendObservation, BackendObservedState, CustodyBackend,
    CustodyReservation,
};
use super::super::{
    CleanupFailure, CleanupStatus, CustodyId, CustodyPhase, ExecOutcome, ExecutionId,
};
use super::acquisition::PreCreationOwnership;
use super::combined::{self, Capture};
use super::handle::{
    close_optional_owned, close_optional_settlement, disposal_residual_message, HandleCloseError,
    HandleCloseOutcome, HandleIdentityProbe, OwnedHandle, SettlementHandle,
};
use super::reader::{self, ReaderLease};
use super::resources::SizedResourceLimits;
use super::{
    exit_code_of_process, pre_spawn_run, process_is_in_job, probe_handle_identity,
    query_job_active_processes, set_job_extended_limits, terminate_job_handle,
    terminate_process_handle, wait_process_handle, WindowsProcessRun, SUPERVISOR_POLL_SLICE,
    TERMINATION_SETTLEMENT_BOUND,
};

#[cfg(test)]
use super::{test_seams, tests};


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
    pub(super) stdin: OwnedHandle,
    pub(super) stdout: Option<OwnedHandle>,
    pub(super) reader: Option<ReaderLease>,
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

    pub(super) fn prepare_output(&mut self) -> Result<(), String> {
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

    pub(super) fn stdin_raw(&self) -> Option<HANDLE> {
        self.stdin.raw()
    }

    pub(super) fn stdout_raw(&self) -> Option<HANDLE> {
        self.stdout.as_ref().and_then(OwnedHandle::raw)
    }

    pub(super) fn make_inheritable(&self) -> Result<(), u32> {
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

    pub(super) fn close_explicitly(&mut self) -> Result<(), HandleCloseError> {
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

    pub(super) fn has_residual_handles(&self) -> bool {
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
pub(super) struct PrelaunchSetup<'a> {
    pub(super) stdio: &'a mut Option<WindowsChildStdio>,
    pub(super) job: Option<OwnedHandle>,
    admission: Option<PreCreationOwnership>,
    finished: bool,
}

impl<'a> PrelaunchSetup<'a> {
    pub(super) fn new(stdio: &'a mut Option<WindowsChildStdio>) -> Self {
        PrelaunchSetup {
            stdio,
            job: None,
            admission: None,
            finished: false,
        }
    }

    pub(super) fn stdio(&self) -> &WindowsChildStdio {
        self.stdio.as_ref().expect("prelaunch stdio still owned")
    }

    #[cfg(test)]
    pub(super) fn install_job(&mut self, job: OwnedHandle) {
        assert!(self.job.replace(job).is_none(), "setup job installed once");
    }

    pub(super) fn install_admission(&mut self, admission: PreCreationOwnership) {
        assert!(
            self.admission.replace(admission).is_none(),
            "setup admission installed once"
        );
    }

    /// Only test fixtures can inject external endpoints. Real setup
    /// acquires both pipe ends inside the admitted guard. Use the spare
    /// output slot for the stdin writer until EOF is established, so
    /// even interrupted closure has a prearranged residual owner.
    pub(super) fn prepare_stdio(&mut self) -> Result<(), String> {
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

    pub(super) fn take_armed_setup(&mut self) -> (OwnedHandle, WindowsChildStdio) {
        let job = self.job.take().expect("setup job still owned");
        let stdio = self.stdio.take().expect("setup stdio still owned");
        (job, stdio)
    }

    pub(super) fn take_admitted_armed_setup(&mut self) -> (PreCreationOwnership, OwnedHandle, WindowsChildStdio) {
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

pub(super) fn finish_prelaunch_run(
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

pub(super) fn install_private_job(
    setup: &mut PrelaunchSetup<'_>,
    limits: SizedResourceLimits,
) -> Result<(), String> {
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
    configure_private_job(setup.job.as_ref().unwrap(), limits)
}

fn configure_private_job(
    job: &OwnedHandle,
    limits: SizedResourceLimits,
) -> Result<(), String> {
    #[cfg(test)]
    if let Some(code) = test_seams::take_job_configuration_failure() {
        return Err(format!(
            "private Job Object limit configuration failed (Win32 error {code})"
        ));
    }
    let job_commit_limit = usize::try_from(limits.job_commit_limit).map_err(|_| {
        format!(
            "private Job Object limit configuration failed: job commit limit {} exceeds platform addressable range",
            limits.job_commit_limit
        )
    })?;
    let job_raw = job.raw().expect("valid job handle");
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_JOB_MEMORY;
    info.BasicLimitInformation.ActiveProcessLimit = limits.active_process_limit;
    // Submit the exact sized bytes; Windows readback/enforcement rounds the
    // effective JobMemoryLimit down to whole pages when it is not page-aligned.
    info.JobMemoryLimit = job_commit_limit;
    set_job_extended_limits(job_raw, &info).map_err(|code| {
        format!("private Job Object limit configuration failed (Win32 error {code})")
    })
}

#[cfg(test)]
pub(super) fn create_private_job() -> Result<OwnedHandle, String> {
    create_private_job_with_limits(SizedResourceLimits {
        active_process_limit: super::resources::ACTIVE_PROCESS_LIMIT_CANDIDATE,
        job_commit_limit: super::resources::JOB_COMMIT_CAP_BYTES_CANDIDATE,
    })
}

#[cfg(test)]
pub(super) fn create_private_job_with_limits(
    limits: SizedResourceLimits,
) -> Result<OwnedHandle, String> {
    let mut slot = None;
    let mut setup = PrelaunchSetup::new(&mut slot);
    install_private_job(&mut setup, limits)?;
    Ok(setup.job.take().unwrap())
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
    pub(super) job: Option<SettlementHandle>,
    pub(super) process: Option<SettlementHandle>,
    pub(super) thread: Option<OwnedHandle>,
    pub(super) child_stdin: Option<OwnedHandle>,
    pub(super) child_stdout: Option<OwnedHandle>,
    pub(super) reader: Option<ReaderLease>,
    pub(super) inline_cutoff: Option<Instant>,
    pub(super) reap_cutoff: Option<Instant>,
    pub(super) assignment: AssignmentState,
    pub(super) assignment_error: Option<u32>,
    pub(super) resume: ResumeState,
    pub(super) leader_exit_known: bool,
    pub(super) leader_exit_code: Option<u32>,
    pub(super) process_proved: bool,
    pub(super) process_settled: bool,
    pub(super) ownership_lost: bool,
    pub(super) job_lost: bool,
    pub(super) process_lost: bool,
    pub(super) setup_cleanup_failed: bool,
    pub(super) disposal_identity_lost: bool,
    pub(super) last_error: Option<String>,
    pub(super) historical_error: Option<String>,
}

impl WindowsLease {
    pub(super) fn empty() -> WindowsLease {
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

    pub(super) fn with_setup(job: OwnedHandle, stdio: WindowsChildStdio) -> WindowsLease {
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
    pub(super) fn publish_successful_creation(&mut self, process: HANDLE, thread: HANDLE) {
        self.process = Some(SettlementHandle::from_successful_output(process));
        self.thread = Some(OwnedHandle::from_successful_output(thread));
    }

    pub(super) fn has_residual_ownership(&self) -> bool {
        self.has_process_resources() || self.has_reader_resources()
    }

    pub(super) fn has_reader_resources(&self) -> bool {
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

    pub(super) fn job_raw(&self) -> Option<HANDLE> {
        self.job.as_ref().and_then(SettlementHandle::raw)
    }

    pub(super) fn process_raw(&self) -> Option<HANDLE> {
        self.process.as_ref().and_then(SettlementHandle::raw)
    }

    pub(super) fn thread_raw(&self) -> Option<HANDLE> {
        self.thread.as_ref().and_then(OwnedHandle::raw)
    }

    pub(super) fn child_stdin_raw(&self) -> Option<HANDLE> {
        self.child_stdin.as_ref().and_then(OwnedHandle::raw)
    }

    pub(super) fn child_stdout_raw(&self) -> Option<HANDLE> {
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

    pub(super) fn close_child_handles_explicitly(&mut self) -> Result<(), HandleCloseError> {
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

    pub(super) fn close_thread_handle_explicitly(&mut self) -> Result<(), HandleCloseError> {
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

    pub(super) fn mark_process_lost(&mut self) {
        self.process_lost = true;
        self.ownership_lost = true;
        if let Some(mut process) = self.process.take() {
            process.forget_without_close();
        }
        if self.last_error.is_none() {
            self.last_error = Some("leader process handle ownership lost".to_string());
        }
    }

    pub(super) fn dispose_no_process_setup(&mut self) -> bool {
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
    pub(super) fn dispose_settled_handles(&mut self) -> Result<(), String> {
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
    pub(super) fn observe(&self) -> BackendObservation {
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

pub(super) fn cleanup_status_from_attempt(attempt: &BackendAttempt) -> CleanupStatus {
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
pub(super) fn inline_cleanup(
    reservation: Option<&CustodyReservation<WindowsBackend>>,
    lease: &mut WindowsLease,
) -> BackendAttempt {
    inline_capture_cleanup(reservation, lease, None)
}

pub(super) fn inline_capture_cleanup(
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
