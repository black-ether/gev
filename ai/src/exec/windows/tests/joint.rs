use super::*;
use crate::exec::{CaptureStatus, ExecutionSink, OutputSnapshot, StreamStop};
use std::sync::atomic::AtomicUsize;

fn captured(dispatch: DispatchId, args: &[&str]) -> WindowsProcessSpec {
    let (stdin, writer) = create_pipe_pair();
    writer.close().unwrap();
    make_spec(
        ExecutionId(dispatch.0),
        &helper_exe(),
        &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        &temp_dir("combined"),
        &simple_env(),
        Duration::from_secs(5),
        WindowsChildStdio::capture(stdin),
    )
}

fn faults(spec: &mut WindowsProcessSpec) -> &mut reader::Faults {
    spec.stdio
        .as_mut()
        .unwrap()
        .reader
        .as_mut()
        .unwrap()
        .faults()
}

fn complete(run: &WindowsProcessRun) {
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.live_members, Some(0));
    assert!(run.leader_exit_known);
    assert!(run.result.custody_id.is_none());
}

#[test]
fn merged_eof_and_exact_exit_with_pending_data_at_natural_exit() {
    let _fixture = fixture_guard();
    for defer in [false, true] {
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let mut spec = captured(dispatch, &["merged"]);
        faults(&mut spec).hold_until_drain = defer;
        let run = execute_with_output(
            &registry,
            dispatch,
            &mut spec,
            ExecControl::new(),
            OutputLimits::default(),
            &["secret".into()],
            &mut |_| {},
        );
        complete(&run);
        assert_eq!(run.result.outcome, ExecOutcome::Exited(259));
        let output = &run.result.output;
        assert_eq!(output.raw_bytes_observed, b"eof:stdout:secret:stderr".len());
        assert!(output.text.starts_with("eof:stdout:"));
        assert!(output.text.ends_with(":stderr"));
        assert!(output.boundary_safe_redaction && !output.text.contains("secret"));
        assert_eq!(run.result.redactions, 1);
        let stream = run.result.stream.unwrap();
        assert!(stream.complete && stream.eof_reached);
        if defer {
            assert_eq!(stream.drain_handed_bytes, output.raw_bytes_observed);
        }
        assert_eq!(registry.status_for_dispatch(dispatch).unwrap().attempts, 1);
        assert!(spec.stdio.is_none());
    }
}

#[test]
fn silent_exit_and_many_turns_preserve_stream_vs_retention() {
    let _fixture = fixture_guard();
    for (args, bytes) in [(["silent", "60"], 0), (["flood", "48"], 48 * 8192)] {
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let run = execute_process(
            &registry,
            dispatch,
            &mut captured(dispatch, &args),
            ExecControl::new(),
        );
        complete(&run);
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        assert_eq!(run.result.output.raw_bytes_observed, bytes);
        assert!(run.result.stream.unwrap().complete);
        if bytes != 0 {
            assert_eq!(run.result.output.capture, CaptureStatus::Truncated);
            assert!(run.result.output.retained_bytes <= OutputLimits::default().max_bytes);
        }
    }
}

struct CancelOnFourth(AtomicUsize, ExecControl);
impl ExecutionSink for CancelOnFourth {
    fn progress(&self, snapshot: &OutputSnapshot) {
        assert!(snapshot.boundary_safe_redaction);
        if self.0.fetch_add(1, Ordering::SeqCst) == 3 {
            self.1.cancel();
        }
    }
}

#[test]
fn continuous_output_checks_control_inside_turn_and_preserves_final_drain() {
    let _fixture = fixture_guard();
    for cancel in [true, false] {
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let mut spec = captured(dispatch, &["flood", "1000000"]);
        let control = ExecControl::new();
        let sink = CancelOnFourth(AtomicUsize::new(0), control.clone());
        if !cancel {
            spec.timeout = Duration::from_millis(350);
        }
        let run = execute_with_output(
            &registry,
            dispatch,
            &mut spec,
            control,
            OutputLimits {
                max_bytes: 256,
                max_lines: 50,
            },
            &[],
            &mut |c| {
                if cancel {
                    sink.progress(&c.progress_snapshot());
                }
            },
        );
        complete(&run);
        assert_eq!(
            run.result.outcome,
            if cancel {
                ExecOutcome::Cancelled
            } else {
                ExecOutcome::TimedOut
            }
        );
        let report = run.result.stream.unwrap();
        let running = run.result.output.raw_bytes_observed - report.drain_handed_bytes;
        assert!(running > 0);
        if cancel {
            assert!(running <= 4 * 8192);
            assert!(sink.0.load(Ordering::SeqCst) >= 4);
        }
        assert!(run.result.duration < Duration::from_secs(3));
        assert!(report.drain_handed_bytes <= 1024 * 1024);
    }
}

#[test]
fn failed_read_stops_live_leader_without_preventing_cleanup() {
    let _fixture = fixture_guard();
    let dispatch = fresh_dispatch();
    let mut spec = captured(dispatch, &["silent", "30000"]);
    faults(&mut spec).query_error = Some(5);
    let registry = WindowsOwnershipRegistry::fixture();
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    complete(&run);
    assert!(matches!(run.result.outcome, ExecOutcome::Uncertain(_)));
    let stream = run.result.stream.unwrap();
    assert_eq!(stream.stop, StreamStop::ReadError);
    assert!(stream.unobserved_remaining_possible && !stream.complete);
    assert_eq!(test_seams::terminate_job_calls(), 1);
}

#[test]
fn cancellation_and_assignment_failure_prevent_release() {
    let _fixture = fixture_guard();
    for cancel in [true, false] {
        let dispatch = fresh_dispatch();
        let registry = WindowsOwnershipRegistry::fixture();
        if cancel {
            test_seams::arm_cancel_at(test_seams::STAGE_BEFORE_FINAL_PRE_RESUME);
        } else {
            test_seams::arm_assignment_failure(5);
        }
        let run = execute_process(
            &registry,
            dispatch,
            &mut captured(dispatch, &["merged"]),
            ExecControl::new(),
        );
        complete(&run);
        assert_eq!(run.resume_state, ResumeState::NotAttempted);
        assert_eq!(test_seams::resume_calls(), 0);
        assert_eq!(run.result.output.raw_bytes_observed, 0);
        if cancel {
            assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
        } else {
            assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
        }
    }
}

use reader::tests::write_to;
use reader::{Cancellation, Stop, Turn};
use std::sync::atomic::AtomicBool;

// Hold a real synchronous duplicate outside the private job. The accepted
// suspended test helper does not inherit stdio. We control the only other
// writer and the timing of each late byte or EOF.
fn external_writer(
    registry: &WindowsOwnershipRegistry,
    dispatch: DispatchId,
) -> (PublishedProcess, OwnedHandle) {
    use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut io = captured(dispatch, &["exit", "0"]).stdio.take().unwrap();
    io.prepare_output().unwrap();
    let mut duplicate = ptr::null_mut();
    let process = unsafe { GetCurrentProcess() };
    assert_ne!(
        unsafe {
            DuplicateHandle(
                process,
                io.stdout_raw().unwrap(),
                process,
                &mut duplicate,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        },
        0
    );
    let writer = OwnedHandle::from_null_on_failure(duplicate).unwrap();
    let published = suspended_with_stdio(
        registry,
        dispatch,
        &temp_dir("held-writer"),
        create_private_job().unwrap(),
        io,
    );
    (published, writer)
}

fn start_read(lease: &mut WindowsLease) {
    let reader = lease.reader.as_mut().unwrap();
    assert_eq!(
        reader.running_turn(|| false, |_| panic!("silent pipe")),
        Turn::Pending
    );
    assert!(reader.pending_event().is_some());
    assert!(!reader.io_settled());
}

fn query_calls() -> usize {
    test_seams::QUERY_CALLS.load(Ordering::SeqCst)
}

#[test]
fn external_writer_drain_deadline_and_real_cancellation_allow_complete_cleanup() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let (mut published, writer) = external_writer(&registry, dispatch);
    let lease = published.lease.as_mut().unwrap();
    start_read(lease);
    let mut ignore = |_: &BoundedCollector| {};
    let mut capture = Capture::new(OutputLimits::default(), &[], &mut ignore);
    let start = Instant::now();
    let attempt = inline_capture_cleanup(published.reservation.as_ref(), lease, Some(&mut capture));
    assert!(start.elapsed() >= reader::DRAIN_BOUND);
    assert_eq!(attempt.disposition, BackendDisposition::Reclaimed);
    let reader = lease.reader.as_ref().unwrap();
    assert!(reader.io_settled() && !reader.residual());
    let e = reader.evidence();
    assert_eq!(e.stop, Some(Stop::Deadline));
    assert!(e.cancel_accepted && e.aborted && !e.eof_reached);
    assert!(!combined::stream_report(e).complete);
    writer.close().unwrap();
    assert_eq!(published.settle(None, None), None);
    assert_eq!(registry.status_for_dispatch(dispatch).unwrap().attempts, 1);
}

#[test]
fn zero_members_and_real_pending_io_retain_storage_then_discard_late_data_or_eof() {
    let _fixture = fixture_guard();
    for data in [true, false] {
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let (mut published, writer) = external_writer(&registry, dispatch);
        let lease = published.lease.as_mut().unwrap();
        start_read(lease);
        let reader = lease.reader.as_mut().unwrap();
        let ids = reader.identities();
        reader.faults().cancel_result = Some(Cancellation::Failed(5));
        let mut ignore = |_: &BoundedCollector| {};
        let mut capture = Capture::new(OutputLimits::default(), &[], &mut ignore);
        let start = Instant::now();
        let attempt =
            inline_capture_cleanup(published.reservation.as_ref(), lease, Some(&mut capture));
        assert!(start.elapsed() >= reader::DRAIN_BOUND + reader::REAP_BOUND);
        assert_eq!(attempt.disposition, BackendDisposition::Unresolved);
        assert!(attempt.last_error.unwrap().contains("reader operation"));
        assert!(lease.process_proved && lease.process_settled);
        assert_eq!(lease.observe().live_members, Some(0));
        assert_eq!(lease.observe().state, BackendObservedState::Residual);
        assert!(lease.process_raw().is_none() && lease.job_raw().is_none());
        let reader = lease.reader.as_mut().unwrap();
        assert_eq!(reader.identities(), ids);
        assert!(handle_is_open(ids.0) && handle_is_open(ids.1));
        assert_eq!(unsafe { WaitForSingleObject(ids.1, 0) }, WAIT_TIMEOUT);
        assert_eq!(
            reader.evidence().cancellation,
            Some(Cancellation::Failed(5))
        );
        let frozen = combined::stream_report(reader.evidence());
        assert_eq!(frozen.stop, StreamStop::Deadline);
        assert_eq!(capture.finish().0.raw_bytes_observed, 0);
        let before = (query_calls(), test_seams::terminate_process_calls());
        if data {
            write_to(writer.raw().unwrap(), b"late");
        }
        writer.close().unwrap();
        assert_eq!(unsafe { WaitForSingleObject(ids.1, 2000) }, WAIT_OBJECT_0);
        reader.faults().cancel_result = None;
        let recovery = inline_cleanup(published.reservation.as_ref(), lease);
        assert_eq!(recovery.disposition, BackendDisposition::Reclaimed);
        let e = lease.reader.as_ref().unwrap().evidence();
        assert_eq!(e.discarded_observed, if data { 4 } else { 0 });
        assert_eq!(e.eof_reached, !data);
        assert_eq!(e.stop, Some(Stop::Deadline));
        assert!(!combined::stream_report(e).complete);
        assert_eq!(frozen.drain_discarded_observed_bytes, 0);
        assert_eq!(
            inline_cleanup(published.reservation.as_ref(), lease).disposition,
            BackendDisposition::Reclaimed
        );
        assert_eq!(
            before,
            (query_calls(), test_seams::terminate_process_calls())
        );
        assert_eq!(published.settle(None, None), None);
        assert_eq!(registry.status_for_dispatch(dispatch).unwrap().attempts, 2);
    }
}

#[test]
fn withheld_native_completion_transfers_once_at_zero_or_unknown_members() {
    let _fixture = fixture_guard();
    for both in [false, true] {
        reset_process_seams();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let mut spec = captured(dispatch, &["merged"]);
        let gate = Arc::new(AtomicBool::new(true));
        let observations = Arc::new(AtomicUsize::new(0));
        faults(&mut spec).gate = Some(gate.clone());
        faults(&mut spec).observations = Some(observations.clone());
        if both {
            test_seams::arm_job_query_failure(5, usize::MAX);
        }
        let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        assert_eq!(run.result.outcome, ExecOutcome::Exited(259));
        let frozen = run.result.clone();
        let CleanupStatus::Failed(ref failure) = run.result.cleanup else {
            panic!("{run:?}")
        };
        assert_eq!(failure.attempts, 1);
        assert_eq!(failure.live_members, (!both).then_some(0));
        assert!(failure.reason.contains("reader"));
        assert!(failure.leader_exit_known && failure.resources_not_reclaimed);
        let id = run.result.custody_id.unwrap();
        let report = registry.status_for_dispatch(dispatch).unwrap();
        assert_eq!(report.custody_id, id);
        assert_eq!(report.live_members, failure.live_members);
        assert!(!report.phase.releases_barrier());
        assert_eq!(registry.outstanding().len(), 1);
        assert_eq!(run.result.stream.unwrap().stop, StreamStop::Deadline);
        assert_eq!(run.result.output.raw_bytes_observed, 0);
        let polls = observations.load(Ordering::SeqCst);
        assert!(polls > 0 && polls < 100, "signalled reader spun: {polls}");
        if both {
            assert!(run.result.duration >= TERMINATION_SETTLEMENT_BOUND);
            assert!(query_calls() < 120);
            test_seams::clear_job_query_failure();
        }
        let before = (query_calls(), test_seams::terminate_job_calls());
        gate.store(false, Ordering::SeqCst);
        let final_report = wait_for_phase(&registry, dispatch, CustodyPhase::Reclaimed);
        assert!(final_report.attempts >= 2);
        if !both {
            assert_eq!(before, (query_calls(), test_seams::terminate_job_calls()));
        }
        assert_eq!(run.result, frozen);
        assert!(registry.outstanding().is_empty());
    }
}

#[test]
fn process_only_retry_keeps_reader_proof_and_frozen_cancellation() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let mut spec = captured(dispatch, &["flood", "1000000"]);
    let observations = Arc::new(AtomicUsize::new(0));
    faults(&mut spec).observations = Some(observations.clone());
    test_seams::arm_job_query_failure(5, usize::MAX);
    let control = ExecControl::new();
    let sink = CancelOnFourth(AtomicUsize::new(0), control.clone());
    let run = execute_with_output(
        &registry,
        dispatch,
        &mut spec,
        control,
        OutputLimits::default(),
        &[],
        &mut |c| sink.progress(&c.progress_snapshot()),
    );
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    assert!(run.result.custody_id.is_some());
    assert!(run.result.stream.unwrap().complete);
    let before = (
        observations.load(Ordering::SeqCst),
        sink.0.load(Ordering::SeqCst),
    );
    assert!(before.0 > 0 && before.1 >= 4);
    test_seams::clear_job_query_failure();
    let report = wait_for_phase(&registry, dispatch, CustodyPhase::Reclaimed);
    assert!(report.attempts >= 2);
    assert_eq!(
        before,
        (
            observations.load(Ordering::SeqCst),
            sink.0.load(Ordering::SeqCst)
        )
    );
}

#[test]
fn rejected_reader_disposal_is_independent_of_positive_proofs() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let (mut published, writer) = external_writer(&registry, dispatch);
    writer.close().unwrap();
    let lease = published.lease.as_mut().unwrap();
    let event = lease.reader.as_ref().unwrap().identities().1;
    protect_handle(event, true);
    let attempt = inline_cleanup(published.reservation.as_ref(), lease);
    assert_eq!(attempt.disposition, BackendDisposition::Unresolved);
    assert!(attempt
        .last_error
        .as_ref()
        .unwrap()
        .contains("reader disposal"));
    assert!(lease.process_settled && lease.reader.as_ref().unwrap().io_settled());
    assert_eq!(lease.observe().state, BackendObservedState::Residual);
    assert!(handle_is_open(event));
    let before = (query_calls(), test_seams::terminate_process_calls());
    let id = published
        .settle(attempt.last_error, attempt.live_members)
        .unwrap();
    assert!(!registry.status(id).unwrap().phase.releases_barrier());
    protect_handle(event, false);
    let report = wait_for_phase(&registry, dispatch, CustodyPhase::Reclaimed);
    assert!(report.attempts >= 2);
    assert!(test_seams::handle_was_closed(event));
    assert_eq!(
        before,
        (query_calls(), test_seams::terminate_process_calls())
    );
}

#[test]
fn acquisition_and_publication_unwind_keep_reader_with_process() {
    let _fixture = fixture_guard();
    for (arm, expected, spawned) in [
        (
            test_seams::arm_panic_before_arming as fn(),
            "before arming",
            false,
        ),
        (
            test_seams::arm_panic_before_acquisition,
            "before acquisition",
            false,
        ),
        (
            test_seams::arm_panic_after_acquisition_success,
            "after confirmed acquisition",
            true,
        ),
        (
            test_seams::arm_panic_after_publication,
            "after publication",
            true,
        ),
    ] {
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let mut spec = captured(dispatch, &["merged"]);
        test_seams::reset_close_attempts();
        arm();
        let err = catch_unwind(AssertUnwindSafe(|| {
            execute_process(&registry, dispatch, &mut spec, ExecControl::new())
        }))
        .unwrap_err();
        assert!(test_payload_message(err.as_ref()).contains(expected));
        assert!(spec.stdio.is_none());
        let report = registry.status_for_dispatch(dispatch);
        if spawned {
            let report = report.unwrap();
            assert_eq!(report.phase, CustodyPhase::Reclaimed);
            assert_eq!(report.attempts, 1);
        } else {
            assert!(report.is_none());
        }
        // job, both child ends, server, event and optional leader/thread
        assert_eq!(
            test_seams::global_close_attempts(),
            if spawned { 7 } else { 5 }
        );
    }
}

#[test]
fn reader_panic_runs_one_published_emergency_attempt() {
    let _fixture = fixture_guard();
    for at in [
        "before issue",
        "after issue",
        "before observation",
        "after observation",
    ] {
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let mut spec = captured(dispatch, &["silent", "30000"]);
        faults(&mut spec).panic_at = Some(at);
        let err = catch_unwind(AssertUnwindSafe(|| {
            execute_process(&registry, dispatch, &mut spec, ExecControl::new())
        }))
        .unwrap_err();
        assert_eq!(err.downcast_ref::<&str>(), Some(&at));
        let report = registry.status_for_dispatch(dispatch).unwrap();
        assert_eq!(report.phase, CustodyPhase::Reclaimed);
        assert_eq!(report.attempts, 1);
        assert!(report.leader_exit_known);
        assert_eq!(report.live_members, Some(0));
    }
}

#[derive(Default)]
struct PanicOnce(AtomicUsize);
impl ExecutionSink for PanicOnce {
    fn progress(&self, _: &OutputSnapshot) {
        self.0.fetch_add(1, Ordering::SeqCst);
        std::panic::panic_any(0x5E2B_u32);
    }
}

#[test]
fn running_and_final_drain_consumer_panics_never_replay_or_repeat_process_proof() {
    let _fixture = fixture_guard();
    for drain in [false, true] {
        reset_process_seams();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let mut spec = if drain {
            captured(dispatch, &["merged"])
        } else {
            captured(dispatch, &["flood", "1000000"])
        };
        faults(&mut spec).hold_until_drain = drain;
        let sink = PanicOnce::default();
        let err = catch_unwind(AssertUnwindSafe(|| {
            execute_with_output(
                &registry,
                dispatch,
                &mut spec,
                ExecControl::new(),
                OutputLimits::default(),
                &[],
                &mut |c| sink.progress(&c.progress_snapshot()),
            )
        }))
        .unwrap_err();
        assert_eq!(err.downcast_ref::<u32>(), Some(&0x5E2B));
        assert_eq!(sink.0.load(Ordering::SeqCst), 1);
        let report = registry.status_for_dispatch(dispatch).unwrap();
        assert_eq!(report.phase, CustodyPhase::Reclaimed);
        assert_eq!(report.attempts, if drain { 2 } else { 1 });
        assert_eq!(test_seams::CLEANUP_CALLS.load(Ordering::SeqCst), 1);
        if drain {
            assert_normal_exit_job_termination_contract("final-drain panic normal exit");
            assert_eq!(test_seams::terminate_process_calls(), 0);
        }
    }
}

#[test]
fn secondary_process_cleanup_panic_quarantines_both_actual_owners_until_explicit_release() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let mut spec = captured(dispatch, &["silent", "30000"]);
    let gate = Arc::new(AtomicBool::new(true));
    faults(&mut spec).gate = Some(gate.clone());
    faults(&mut spec).panic_at = Some("after issue");
    test_seams::arm_capture_spawn();
    test_seams::arm_cleanup_panic("secondary process panic");
    test_seams::reset_close_attempts();
    let err = catch_unwind(AssertUnwindSafe(|| {
        execute_process(&registry, dispatch, &mut spec, ExecControl::new())
    }))
    .unwrap_err();
    assert_eq!(err.downcast_ref::<&str>(), Some(&"after issue"));
    let saved = test_seams::captured_spawn().unwrap();
    let report = registry.status_for_dispatch(dispatch).unwrap();
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert_eq!(report.attempts, 1);
    assert!(!report.phase.releases_barrier());
    assert!(handle_is_open(saved.job as HANDLE) && handle_is_open(saved.process as HANDLE));
    assert_eq!(test_seams::global_close_attempts(), 3);
    assert_eq!(
        registry.resources()[0].owner,
        crate::exec::custody::ResourceState::Quarantined
    );
    let abandoned = registry.abandon(report.custody_id).unwrap();
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert_eq!(abandoned.attempts, report.attempts);
    assert!(test_seams::handle_was_closed(saved.job as HANDLE));
    let row = &registry.resources()[0];
    assert!(row.charged && row.report.resources_not_reclaimed);
    assert!(matches!(
        row.owner,
        crate::exec::custody::ResourceState::Retained {
            panicked: false,
            ..
        }
    ));
    let mut reader = registry
        .registry
        .take_fixture_lease(report.custody_id)
        .unwrap()
        .reader
        .unwrap();
    assert!(!reader.io_settled());
    assert!(reader.pending_event().is_some());
    gate.store(false, Ordering::SeqCst);
    assert!(reader.cancel_and_reap(Instant::now() + Duration::from_secs(1)));
    reader.dispose();
    assert!(!reader.residual());
    assert!(registry
        .registry
        .take_fixture_lease(report.custody_id)
        .is_none());
}

#[test]
fn secondary_cancel_panic_keeps_original_payload_and_pending_storage() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let mut spec = captured(dispatch, &["silent", "30000"]);
    let f = faults(&mut spec);
    f.panic_at = Some("after issue");
    f.panic_cancel = true;
    test_seams::reset_close_attempts();
    let err = catch_unwind(AssertUnwindSafe(|| {
        execute_process(&registry, dispatch, &mut spec, ExecControl::new())
    }))
    .unwrap_err();
    assert_eq!(err.downcast_ref::<&str>(), Some(&"after issue"));
    let report = registry.status_for_dispatch(dispatch).unwrap();
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert_eq!(report.attempts, 1);
    assert_eq!(test_seams::global_close_attempts(), 5);
    assert_eq!(
        registry.resources()[0].owner,
        crate::exec::custody::ResourceState::Quarantined
    );
    let before = query_calls();
    assert_eq!(registry.abandon(report.custody_id).unwrap().attempts, 1);
    let row = &registry.resources()[0];
    assert!(row.charged && row.report.resources_not_reclaimed);
    assert!(matches!(
        row.owner,
        crate::exec::custody::ResourceState::Retained {
            panicked: false,
            ..
        }
    ));
    let mut reader = registry
        .registry
        .take_fixture_lease(report.custody_id)
        .unwrap()
        .reader
        .unwrap();
    assert!(reader.pending_event().is_some());
    assert!(reader.cancel_and_reap(Instant::now() + Duration::from_secs(1)));
    reader.dispose();
    assert_eq!(query_calls(), before);
    assert_eq!(test_seams::global_close_attempts(), 7);
}

#[test]
fn lost_leader_does_not_consume_independent_reader_or_retry_lost_identity() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let (mut published, writer) = external_writer(&registry, dispatch);
    let lease = published.lease.as_mut().unwrap();
    start_read(lease);
    let raw = lease.process_raw().unwrap();
    // Test harness terminates the unassigned fixture before simulating loss.
    terminate_process_handle(raw).unwrap();
    assert!(wait_process_handle(raw, 2000).unwrap());
    lease.mark_process_lost();
    close_manual(raw);
    let reader = lease.reader.as_mut().unwrap();
    reader.faults().cancel_result = Some(Cancellation::Failed(5));
    let before = (query_calls(), test_seams::terminate_process_calls());
    let attempt = inline_cleanup(published.reservation.as_ref(), lease);
    assert_eq!(attempt.disposition, BackendDisposition::OwnershipLost);
    assert!(attempt.residual_ownership);
    assert!(!lease.reader.as_ref().unwrap().io_settled());
    assert!(lease.child_stdout_raw().is_none());
    let event = lease.reader.as_ref().unwrap().pending_event().unwrap();
    writer.close().unwrap();
    assert_eq!(unsafe { WaitForSingleObject(event, 2000) }, WAIT_OBJECT_0);
    let recovered = inline_cleanup(published.reservation.as_ref(), lease);
    assert_eq!(recovered.disposition, BackendDisposition::OwnershipLost);
    assert!(!lease.has_reader_resources());
    assert_eq!(
        before,
        (query_calls(), test_seams::terminate_process_calls())
    );
    let id = published
        .settle(recovered.last_error, recovered.live_members)
        .unwrap();
    assert_eq!(
        registry.status(id).unwrap().phase,
        CustodyPhase::OwnershipLost
    );
    assert_eq!(registry.abandon(id).unwrap().attempts, 2);
}

#[test]
fn combined_turn_drain_cap_and_cap_plus_one_count_only_observed_tail() {
    let _fixture = fixture_guard();
    for excess in [0, 1] {
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let (mut published, writer) = external_writer(&registry, dispatch);
        let lease = published.lease.as_mut().unwrap();
        lease.close_child_handles_explicitly().unwrap();
        let handle = writer.raw().unwrap();
        let reader = lease.reader.as_mut().unwrap();
        let block = [42; 8192];
        write_to(handle, &block);
        let mut calls = 0;
        assert_eq!(
            reader.running_turn(
                || false,
                |data| {
                    assert_eq!(data, block);
                    calls += 1;
                    if calls < 16 {
                        write_to(handle, &block);
                    }
                }
            ),
            Turn::Yield
        );
        assert_eq!(calls, 16);
        write_to(handle, if excess == 1 { &block[..1] } else { &block });
        let mut delivered = 0;
        reader.drain_owned(Instant::now() + Duration::from_secs(1), |b| {
            delivered += b.len();
            if delivered < 1 << 20 {
                write_to(handle, &block);
            }
        });
        let report = combined::stream_report(reader.evidence());
        assert_eq!(report.stop, StreamStop::Cap);
        assert_eq!(report.drain_handed_bytes, 1 << 20);
        assert_eq!(report.drain_discarded_observed_bytes, excess);
        assert!(!report.complete && report.unobserved_remaining_possible);
        writer.close().unwrap();
        assert_eq!(
            inline_cleanup(published.reservation.as_ref(), lease).disposition,
            BackendDisposition::Reclaimed
        );
        assert_eq!(published.settle(None, None), None);
    }
}

#[test]
fn one_short_outer_cutoff_bounds_both_outstanding_components() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let (mut published, writer) = external_writer(&registry, dispatch);
    let lease = published.lease.as_mut().unwrap();
    start_read(lease);
    lease.reader.as_mut().unwrap().faults().cancel_result = Some(Cancellation::Failed(5));
    test_seams::arm_job_query_failure(5, usize::MAX);
    let start = Instant::now();
    let budget = Duration::from_millis(35);
    published
        .reservation
        .as_ref()
        .unwrap()
        .begin_cleanup_attempt(false);
    let attempt = WindowsBackend.attempt(lease, budget);
    assert_eq!(attempt.disposition, BackendDisposition::Unresolved);
    assert!(start.elapsed() >= budget);
    assert!(lease.reap_cutoff.unwrap() <= Instant::now());
    assert!(!lease.process_proved && !lease.reader.as_ref().unwrap().io_settled());
    assert!(query_calls() < 10);
    let e = lease.reader.as_ref().unwrap().evidence();
    assert_eq!(e.cancellation, Some(Cancellation::Failed(5)));
    writer.close().unwrap();
    test_seams::clear_job_query_failure();
    assert_eq!(
        inline_cleanup(published.reservation.as_ref(), lease).disposition,
        BackendDisposition::Reclaimed
    );
    assert_eq!(published.settle(None, None), None);
    assert_eq!(registry.status_for_dispatch(dispatch).unwrap().attempts, 2);
}

#[test]
fn lost_disposal_identity_cannot_be_reported_as_a_successful_close() {
    let _fixture = fixture_guard();
    for event in [true, false] {
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let (mut published, writer) = external_writer(&registry, dispatch);
        writer.close().unwrap();
        let lease = published.lease.as_mut().unwrap();
        let handle = if event {
            lease.reader.as_ref().unwrap().identities().1
        } else {
            lease.job_raw().unwrap()
        };
        protect_handle(handle, true);
        assert_eq!(
            inline_cleanup(published.reservation.as_ref(), lease).disposition,
            BackendDisposition::Unresolved
        );
        assert!(lease.process_proved && lease.reader.as_ref().unwrap().io_settled());
        let before = (
            query_calls(),
            test_seams::terminate_process_calls(),
            test_seams::global_close_attempts(),
        );
        // Simulate a definitive invalid identity at revalidation. The harness
        // still owns the witness and closes it after the terminal transition.
        test_seams::arm_handle_probe_failure(ERROR_INVALID_HANDLE);
        let retry = inline_cleanup(published.reservation.as_ref(), lease);
        assert_eq!(
            retry.disposition,
            BackendDisposition::OwnershipLost,
            "reader event = {event}"
        );
        assert_eq!(lease.observe().state, BackendObservedState::OwnershipLost);
        assert_eq!(retry.live_members, Some(0));
        let id = published
            .settle(retry.last_error, retry.live_members)
            .unwrap();
        assert_eq!(
            registry.status(id).unwrap().phase,
            CustodyPhase::OwnershipLost
        );
        assert_eq!(registry.abandon(id).unwrap().attempts, 2);
        assert_eq!(
            before,
            (
                query_calls(),
                test_seams::terminate_process_calls(),
                test_seams::global_close_attempts()
            )
        );
        protect_handle(handle, false);
        close_manual(handle);
    }
}

#[test]
fn confirmed_create_failure_retains_unproved_reader_setup_disposal() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let mut io = captured(dispatch, &["merged"]).stdio.take().unwrap();
    io.prepare_output().unwrap();
    let event = io.reader.as_ref().unwrap().identities().1;
    protect_handle(event, true);
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(dispatch.0), ExecControl::new())
        .unwrap();
    let slot = pre.arm_process_output_slot_with_setup(create_private_job().unwrap(), io);
    let failure = slot.acquire_process(|_| false).err().unwrap();
    assert!(failure.cleanup_error.unwrap().contains("reader"));
    let id = failure.custody_id.unwrap();
    let report = registry.status(id).unwrap();
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert_eq!(report.attempts, 0);
    assert!(handle_is_open(event));
    protect_handle(event, false);
    assert_eq!(registry.abandon(id).unwrap().attempts, 0);
    assert!(test_seams::handle_was_closed(event));
}

#[test]
fn real_leader_signal_beats_cancel_and_expiry_with_a_pending_read() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let (mut published, writer) = external_writer(&registry, dispatch);
    let lease = published.lease.as_mut().unwrap();
    let process = lease.process_raw().unwrap();
    lease.assignment = AssignmentState::AttemptedUnknown;
    assert_ne!(
        unsafe { AssignProcessToJobObject(lease.job_raw().unwrap(), process) },
        0
    );
    lease.assignment = AssignmentState::Confirmed;
    lease.close_child_handles_explicitly().unwrap();
    start_read(lease);
    lease.resume = ResumeState::EnteredAmbiguous;
    assert_eq!(call_resume_thread(lease.thread_raw().unwrap()).0, 1);
    lease.resume = ResumeState::Released;
    assert!(wait_process_handle(process, 2000).unwrap());
    let control = ExecControl::new();
    control.cancel();
    let mut ignore = |_: &BoundedCollector| {};
    let mut capture = Capture::new(OutputLimits::default(), &[], &mut ignore);
    let cause = supervise_running_leader(lease, &control, Instant::now(), &mut capture);
    assert!(matches!(cause, TerminalCause::Natural(0)));
    assert!(!lease.reader.as_ref().unwrap().io_settled());
    write_to(writer.raw().unwrap(), b"buffered");
    writer.close().unwrap();
    let attempt = inline_capture_cleanup(published.reservation.as_ref(), lease, Some(&mut capture));
    assert_eq!(attempt.disposition, BackendDisposition::Reclaimed);
    let report = combined::stream_report(lease.reader.as_ref().unwrap().evidence());
    assert!(report.complete);
    assert_eq!(report.drain_handed_bytes, 8);
    assert_eq!(capture.finish().0.text, "buffered");
    assert_eq!(published.settle(None, None), None);
}
