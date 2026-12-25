use std::ptr;
use std::time::Instant;

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
};

use super::super::custody::{BackendAttempt, BackendDisposition};
use super::super::{
    collector::BoundedCollector, CleanupFailure, CleanupStatus, DispatchId, ExecControl,
    ExecOutcome, ExecResult, OutputExcerpt, OutputLimits,
};
use super::acquisition::PublishedProcess;
use super::combined::{self, supervise_running_leader, Capture};
use super::handle::{close_optional_owned, disposal_residual_message};
#[cfg(test)]
use super::handle::HandleCloseState;
use super::lease::{
    cleanup_status_from_attempt, classify_resume_thread, finish_prelaunch_run,
    inline_capture_cleanup, install_private_job, AssignmentState, PrelaunchSetup, ResumeState,
    ResumeThreadClass,
};
use super::native::{call_resume_thread, ProcThreadAttributeList};
use super::registry::WindowsOwnershipRegistry;
use super::resources::{self, WindowsResourcePolicy};
use super::spec::{
    pre_spawn_run, validate_absolute_path, validate_command_line, validate_environment_block,
    WindowsProcessRun, WindowsProcessSpec,
};

#[cfg(test)]
use super::{test_seams, tests};


#[derive(Debug)]
pub(super) enum TerminalCause {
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
    let policy = resources::configured_policy();
    execute_with_output_using_policy(
        registry,
        dispatch_id,
        spec,
        &policy,
        control,
        OutputLimits::default(),
        &[],
        None,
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
    let policy = resources::configured_policy();
    execute_with_output_using_policy(
        registry,
        dispatch_id,
        spec,
        &policy,
        control,
        limits,
        secrets,
        None,
        progress,
    )
}

/// Shared supervisor entry carrying the executor's single resource policy.
/// Admission is measured once before reservation; the exact sized limits
/// are installed on the private Job Object before creation or execution.
pub(super) fn execute_with_output_using_policy(
    registry: &WindowsOwnershipRegistry,
    dispatch_id: DispatchId,
    spec: &mut WindowsProcessSpec,
    policy: &WindowsResourcePolicy,
    control: ExecControl,
    limits: OutputLimits,
    secrets: &[String],
    spill: Option<crate::exec::spool::SpillHandle>,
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

    // Measure exact system commit and apply admission before any custody
    // reservation, Job Object or process creation. The exact sized limits
    // from this one snapshot are carried to lease setup; no second measure
    // occurs after this point.
    let admitted_resources = match resources::measure_and_admit(policy) {
        Ok(plan) => plan,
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

    if let Err(mut reason) = install_private_job(&mut setup, admitted_resources.limits) {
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
    let mut capture = Capture::new_with_spill(limits, secrets, spill, progress);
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
    let creation_flags = CREATE_NO_WINDOW
        | CREATE_SUSPENDED
        | EXTENDED_STARTUPINFO_PRESENT
        | CREATE_UNICODE_ENVIRONMENT;
    let acquire_result = armed.acquire_process(|outputs| {
        #[cfg(feature = "test-support")]
        super::PROCESS_CREATION_ATTEMPTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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
