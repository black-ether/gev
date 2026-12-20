use super::*;
use crate::exec::{CaptureStatus, OutputSnapshot, StreamStop};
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
        let registry = WindowsOwnershipRegistry::new();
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
            &NullSink,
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
        let registry = WindowsOwnershipRegistry::new();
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
        let registry = WindowsOwnershipRegistry::new();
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
            if cancel { &sink } else { &NullSink },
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
    let registry = WindowsOwnershipRegistry::new();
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
        let registry = WindowsOwnershipRegistry::new();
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
