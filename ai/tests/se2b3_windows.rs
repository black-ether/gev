//! Public Windows executor boundary. No host attachment.
#![cfg(windows)]

use gev_ai::exec::windows_shell::{
    prepare_shell_and_env, ResourceState, ShellSelection, WINDOWS_COMMAND_LINE_MAX_UTF16,
};
use gev_ai::exec::{
    CaptureStatus, CleanupStatus, CustodyPhase, DispatchId, ExecControl, ExecOutcome, ExecResult,
    ExecutionId, ExecutionSink, OutputLimits, OutputSnapshot, PreparedExecRequest, RedactionConfig,
    ShellExecutor, WindowsShellExecutor,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn request(command: &str) -> PreparedExecRequest {
    let prepared = prepare_shell_and_env(
        ShellSelection::Explicit("pwsh"),
        &[("Path".into(), std::env::var_os("PATH").unwrap())],
        &[],
        &[],
    )
    .unwrap();
    PreparedExecRequest {
        execution_id: ExecutionId(1),
        dispatch_id: DispatchId::mint(),
        command: command.into(),
        shell: prepared.shell,
        cwd: std::env::current_dir().unwrap(),
        env: vec![("SystemRoot".into(), std::env::var_os("SystemRoot").unwrap())],
        timeout: Duration::from_secs(15),
        timeout_clamped: true,
        output_limits: OutputLimits::default(),
        redaction: RedactionConfig::default(),
    }
}

struct Forbidden;
impl ExecutionSink for Forbidden {
    fn progress(&self, _: &OutputSnapshot) {
        panic!("host callback on supervisor thread");
    }
}

fn run(executor: &WindowsShellExecutor, req: PreparedExecRequest) -> ExecResult {
    let dispatch = req.dispatch_id;
    let r = executor.execute(req, ExecControl::new(), Arc::new(Forbidden));
    assert_eq!(r.execution_id, ExecutionId(1));
    assert!(r.timeout_clamped);
    assert_eq!(r.cleanup, CleanupStatus::Complete);
    assert!(r.stream.is_some_and(|s| s.complete), "{r:?}");
    assert!(executor.take_progress(dispatch).is_none());
    let other = WindowsShellExecutor::new();
    let report = other.custody_status_for_dispatch(dispatch).unwrap();
    assert_eq!(report.phase, CustodyPhase::Reclaimed);
    assert_eq!(report.execution_id, r.execution_id);
    assert!(other
        .resources()
        .iter()
        .any(|row| row.report.dispatch_id == dispatch
            && !row.charged
            && row.owner == ResourceState::Disposed));
    other.acknowledge_custody(report.custody_id);
    r
}

#[test]
fn pinned_validation_and_cancel_do_not_reserve_or_leak_input() {
    let executor = WindowsShellExecutor::default();
    for case in 0..4 {
        let mut req = request("'private-data'");
        let control = ExecControl::new();
        match case {
            0 => control.cancel(),
            1 => req.cwd.push("missing-private-data"),
            2 => req
                .command
                .push_str(&"x".repeat(WINDOWS_COMMAND_LINE_MAX_UTF16)),
            _ => req.shell.executable = req.cwd.join("absent-private-data/pwsh.exe"),
        }
        let dispatch = req.dispatch_id;
        let r = executor.execute(req, control, Arc::new(Forbidden));
        if case == 0 {
            assert_eq!(r.outcome, ExecOutcome::Cancelled);
        } else {
            assert!(matches!(&r.outcome, ExecOutcome::SpawnFailed(s)
                if !s.contains("private-data") && (case != 2 || s.contains("32767"))));
        }
        assert!(r.stream.is_none() && r.custody_id.is_none());
        assert!(executor.custody_status_for_dispatch(dispatch).is_none());
    }
}

#[test]
fn invalid_environment_entries_are_dropped_and_execution_continues() {
    let executor = WindowsShellExecutor::new();
    let mut req = request("$env:KEEP");
    req.env.extend([
        ("".into(), "drop".into()),
        ("BAD=NAME".into(), "drop".into()),
        ("NUL_VALUE".into(), "a\0b".into()),
        ("KEEP".into(), "kept".into()),
    ]);
    let r = run(&executor, req);
    assert_eq!(r.outcome, ExecOutcome::Exited(0), "{r:?}");
    assert_eq!(r.output.text.trim(), "kept");
}

#[test]
fn native_exit_bits_empty_environment_and_encoded_fidelity() {
    let executor = WindowsShellExecutor::new();
    for bits in [0u32, 259, 0x8000_0000, 0xffff_ffff] {
        let mut req = request(&format!(
            "$x = '世界 ''quoted'''\n$x + '|' + (6 * 7)\nexit {}",
            bits as i32
        ));
        if bits == 0 {
            req.env.clear();
            req.command = format!("#{}\n{}", "p".repeat(12_000), req.command);
        }
        let r = run(&executor, req);
        assert_eq!(r.outcome, ExecOutcome::Exited(bits as i32), "{r:?}");
        assert_eq!(r.output.text.trim_end(), "世界 'quoted'|42");
        assert_eq!(r.outcome.signal(), None);
    }
}

#[test]
fn secret_longer_than_reader_chunk_is_scrubbed_before_truncation() {
    let executor = WindowsShellExecutor::new();
    let mut req = request("'head' + ('x' * 8190) + 'end-key' + ('m' * 60000) + 'end-key' + 'tail'");
    req.redaction = RedactionConfig::new(vec![
        format!("{}end-key", "x".repeat(8190)),
        "end-key".into(),
    ]);
    req.output_limits = OutputLimits {
        max_bytes: 256,
        max_lines: 10,
    };
    let r = run(&executor, req);
    assert_eq!(r.outcome, ExecOutcome::Exited(0));
    assert_eq!(r.redactions, 2);
    assert_eq!(r.output.capture, CaptureStatus::Truncated);
    assert!(r.output.boundary_safe_redaction && r.output.retained_bytes <= 256);
    assert!(r.output.text.starts_with("head[redacted]"));
    assert!(r.output.text.trim_end().ends_with("[redacted]tail"));
    assert!(!format!("{r:?}").contains("end-key"));
    assert!(!r.output.text.contains("xxx"));
}

#[test]
fn same_execution_id_has_isolated_live_progress_and_independent_cancellation() {
    let executor = Arc::new(WindowsShellExecutor::new());
    let mut workers = Vec::new();
    for label in ["alpha", "bravo"] {
        let mut req = request(&format!(
            "'{label}:hide-me:' + ('x' * 6000); Start-Sleep 30"
        ));
        req.redaction = RedactionConfig::new(vec!["hide-me".into()]);
        let dispatch = req.dispatch_id;
        let control = ExecControl::new();
        let cancel = control.clone();
        let ex = executor.clone();
        let worker = std::thread::spawn(move || ex.execute(req, control, Arc::new(Forbidden)));
        workers.push((worker, dispatch, cancel, label));
    }
    for (worker, dispatch, cancel, label) in workers {
        let end = Instant::now() + Duration::from_secs(10);
        let snapshot = loop {
            if let Some(s) = executor.take_progress(dispatch) {
                break s;
            }
            assert!(Instant::now() < end && !worker.is_finished(), "no progress");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(snapshot.text.starts_with(&format!("{label}:[redacted]:")));
        assert!(snapshot.boundary_safe_redaction && !snapshot.text.contains("hide-me"));
        // A host holding the owned snapshot can block indefinitely.
        // The worker must join without waiting for that consumer.
        let (release, blocked) = std::sync::mpsc::channel();
        let consumer = std::thread::spawn(move || {
            blocked.recv_timeout(Duration::from_secs(10)).unwrap();
            drop(snapshot);
        });
        let started = Instant::now();
        cancel.cancel();
        let r = worker.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        release.send(()).unwrap();
        consumer.join().unwrap();
        assert_eq!(r.outcome, ExecOutcome::Cancelled);
        assert_eq!(r.cleanup, CleanupStatus::Complete);
        assert_eq!(r.redactions, 1);
        assert!(r.output.text.starts_with(label));
        assert!(executor.take_progress(dispatch).is_none());
        let report = executor.custody_status_for_dispatch(dispatch).unwrap();
        assert_eq!(report.phase, CustodyPhase::Reclaimed);
        executor.acknowledge_custody(report.custody_id);
    }
}
