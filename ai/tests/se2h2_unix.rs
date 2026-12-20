#![cfg(unix)]

//! SE2-H2 abandonment concurrency regressions.
//!
//! The recursive entry-lock defect can hang a test process forever, so
//! every reproduction/regression runs in a watchdog-bounded helper
//! subprocess. The terminal-overwrite probe uses the one-shot quarantine
//! handoff seam to hold the exact ordering window deterministically.

use gev_ai::exec::unix::test_seams;
use gev_ai::exec::unix::CustodyRegistry;
use gev_ai::exec::unix_shell::{resolve_unix_shell, ShellSelection, UnixShellExecutor};
use gev_ai::exec::{
    CustodyId, CustodyPhase, CustodyReport, DispatchId, ExecControl, ExecOutcome, ExecResult,
    ExecutionId, NullSink, OutputLimits, PreparedExecRequest, RedactionConfig, ResolvedShell,
    ShellExecutor, ShutdownOutcome,
};
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Barrier, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const HELPER_ENV: &str = "GEV_SE2H2_HELPER";

fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn s(text: &str) -> OsString {
    OsString::from(text)
}

fn resolved_bash() -> ResolvedShell {
    let env = vec![(s("PATH"), s("/usr/bin:/bin"))];
    resolve_unix_shell(ShellSelection::Explicit("bash"), &env)
        .or_else(|_| resolve_unix_shell(ShellSelection::Auto, &env))
        .expect("a bash or sh must be resolvable on the test host")
}

fn base_env() -> Vec<(OsString, OsString)> {
    vec![(s("PATH"), s("/usr/bin:/bin"))]
}

fn request(
    id: u64,
    command: &str,
    cwd: &Path,
    env: Vec<(OsString, OsString)>,
) -> PreparedExecRequest {
    PreparedExecRequest {
        execution_id: ExecutionId(id),
        dispatch_id: DispatchId::mint(),
        command: command.to_string(),
        shell: resolved_bash(),
        cwd: cwd.to_path_buf(),
        env,
        timeout: Duration::from_secs(30),
        timeout_clamped: false,
        output_limits: OutputLimits::default(),
        redaction: RedactionConfig::default(),
    }
}

fn run(executor: &UnixShellExecutor, req: &PreparedExecRequest) -> ExecResult {
    executor.execute(req.clone(), ExecControl::new(), Arc::new(NullSink))
}

fn wait_phase(
    executor: &UnixShellExecutor,
    id: CustodyId,
    want: CustodyPhase,
    budget: Duration,
) -> CustodyReport {
    let deadline = Instant::now() + budget;
    loop {
        let report = executor
            .custody_status(id)
            .expect("custody entry remains queryable");
        if report.phase == want {
            return report;
        }
        assert!(
            Instant::now() < deadline,
            "custody phase stuck at {:?}, wanted {want:?} (report: {report:?})",
            report.phase
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn assert_same_terminal_evidence(before: &CustodyReport, after: &CustodyReport) {
    assert_eq!(before.custody_id, after.custody_id);
    assert_eq!(before.execution_id, after.execution_id);
    assert_eq!(before.dispatch_id, after.dispatch_id);
    assert_eq!(before.phase, after.phase);
    assert_eq!(before.leader_exit_known, after.leader_exit_known);
    assert_eq!(before.live_members, after.live_members);
    assert_eq!(before.attempts, after.attempts);
    assert_eq!(before.last_error, after.last_error);
    assert_eq!(
        before.resources_not_reclaimed,
        after.resources_not_reclaimed
    );
}

struct SeamGuard(&'static std::sync::atomic::AtomicBool);

impl SeamGuard {
    fn enumeration_failure() -> SeamGuard {
        test_seams::FAIL_GROUP_ENUMERATION.store(true, Ordering::SeqCst);
        SeamGuard(&test_seams::FAIL_GROUP_ENUMERATION)
    }
    fn fail_lease_transfer() -> SeamGuard {
        test_seams::FAIL_LEASE_TRANSFER.store(true, Ordering::SeqCst);
        SeamGuard(&test_seams::FAIL_LEASE_TRANSFER)
    }
}

impl Drop for SeamGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

struct QuarantineHandoffSeam;

impl QuarantineHandoffSeam {
    fn arm() -> Self {
        test_seams::arm_quarantine_before_publish();
        QuarantineHandoffSeam
    }

    fn wait_entered(&self, budget: Duration) {
        let deadline = Instant::now() + budget;
        while !test_seams::QUARANTINE_BEFORE_PUBLISH_ENTERED.load(Ordering::SeqCst) {
            assert!(
                Instant::now() < deadline,
                "quarantine-before-publish seam was never reached"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn release(&self) {
        test_seams::release_quarantine_before_publish();
    }
}

impl Drop for QuarantineHandoffSeam {
    fn drop(&mut self) {
        test_seams::release_quarantine_before_publish();
    }
}

fn reap_zombie(pid: i32) {
    let mut status: libc::c_int = 0;
    loop {
        let r = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if r == pid
            || (r == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn read_pid(path: &Path) -> i32 {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("read pid {}: {e}", path.display()))
        .trim()
        .parse()
        .expect("leader pid")
}

// ---------------------------------------------------------------------
// Helper subprocess body
// ---------------------------------------------------------------------

#[test]
fn se2h2_helper() {
    let Ok(mode) = std::env::var(HELPER_ENV) else {
        return;
    };
    let _g = serial();
    match mode.as_str() {
        "h21_repeated_reclaimed" => helper_h21_repeated_reclaimed(),
        "h21_repeated_abandoned" => helper_h21_repeated_abandoned(),
        "h21_racing_reclamation" => helper_h21_racing_reclamation(),
        "h22_terminal_overwrite" => helper_h22_terminal_overwrite(),
        "h22_eviction_during_handoff" => helper_h22_eviction_during_handoff(),
        "h22_direct_abandon_ack_eviction" => helper_h22_direct_abandon_ack_eviction(),
        other => panic!("unknown SE2-H2 helper mode: {other}"),
    }
    println!("se2h2-helper-{mode}-ok");
}

fn helper_h21_repeated_reclaimed() {
    let dir = gev_ai::temp::TestDir::new("se2h2-h21-reclaimed");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let result = {
        let _seam = SeamGuard::enumeration_failure();
        run(&executor, &request(1, "exit 0", &cwd, base_env()))
    };
    let id = result.custody_id.expect("unresolved custody token");
    let before = wait_phase(
        &executor,
        id,
        CustodyPhase::Reclaimed,
        Duration::from_secs(15),
    );
    for attempt in 0..2 {
        let again = executor
            .abandon_custody(id)
            .unwrap_or_else(|| panic!("repeated abandonment #{attempt} returned None"));
        assert_eq!(again.phase, CustodyPhase::Reclaimed, "{again:?}");
        assert_same_terminal_evidence(&before, &again);
    }
    assert!(matches!(
        executor.shutdown(Duration::from_secs(2)),
        ShutdownOutcome::Drained
    ));
}

fn helper_h21_repeated_abandoned() {
    let dir = gev_ai::temp::TestDir::new("se2h2-h21-abandoned");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let _seam = SeamGuard::enumeration_failure();
    let result = run(&executor, &request(2, "exit 0", &cwd, base_env()));
    let id = result.custody_id.expect("unresolved custody token");
    let first = executor
        .abandon_custody(id)
        .expect("first abandonment report");
    assert_eq!(first.phase, CustodyPhase::Abandoned, "{first:?}");
    assert!(first.resources_not_reclaimed, "{first:?}");
    let before = executor.custody_status(id).expect("status retained");
    for attempt in 0..2 {
        let again = executor
            .abandon_custody(id)
            .unwrap_or_else(|| panic!("repeated abandonment #{attempt} returned None"));
        assert_eq!(again.phase, CustodyPhase::Abandoned, "{again:?}");
        assert_same_terminal_evidence(&before, &again);
    }
    assert!(matches!(
        executor.shutdown(Duration::from_secs(2)),
        ShutdownOutcome::Drained
    ));
}

fn helper_h21_racing_reclamation() {
    let dir = gev_ai::temp::TestDir::new("se2h2-h21-racing");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = Arc::new(UnixShellExecutor::new());
    for i in 0..4u64 {
        let result = {
            let _seam = SeamGuard::enumeration_failure();
            run(
                &executor,
                &request(100 + i, "exit 0", &cwd, base_env()),
            )
        };
        let id = result.custody_id.expect("custody token");
        let racer = executor.clone();
        let abandon = std::thread::spawn(move || racer.abandon_custody(id));
        let report = abandon
            .join()
            .expect("abandon thread")
            .expect("abandonment/racing report");
        assert!(
            matches!(report.phase, CustodyPhase::Reclaimed | CustodyPhase::Abandoned),
            "racing abandonment must settle truthfully: {report:?}"
        );
        let settled = executor.custody_status(id).expect("terminal report retained");
        assert_eq!(report.phase, settled.phase, "{report:?} vs {settled:?}");
        assert_same_terminal_evidence(&settled, &report);
        let again = executor
            .abandon_custody(id)
            .expect("repeated terminal abandonment report");
        assert_eq!(again.phase, settled.phase, "{again:?}");
        assert_same_terminal_evidence(&settled, &again);
    }
}

fn helper_h22_terminal_overwrite() {
    let dir = gev_ai::temp::TestDir::new("se2h2-h22-overwrite");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let pid_file = dir.path().join("leader.pid");
    let command = format!("printf '%s' $$ > {}; exit 0", pid_file.display());
    let executor = Arc::new(UnixShellExecutor::new());
    let handoff = QuarantineHandoffSeam::arm();
    let _enum_seam = SeamGuard::enumeration_failure();
    let _transfer_seam = SeamGuard::fail_lease_transfer();
    let runner = {
        let executor = executor.clone();
        let req = request(200, &command, &cwd, base_env());
        std::thread::spawn(move || run(&executor, &req))
    };
    handoff.wait_entered(Duration::from_secs(10));
    let id = CustodyId(1);
    let during = executor
        .custody_status(id)
        .expect("entry exists during quarantine handoff");
    assert_eq!(during.phase, CustodyPhase::Cleaning, "{during:?}");

    let abandoner = {
        let executor = executor.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let report = executor.abandon_custody(id);
            let _ = done_tx.send(());
            report
        });
        assert!(
            done_rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "queued abandonment must complete while the handoff seam is held"
        );
        let report = handle.join().expect("abandon thread").expect("abandon report");
        assert_eq!(report.phase, CustodyPhase::Abandoned, "{report:?}");
        assert!(report.resources_not_reclaimed, "{report:?}");
        assert_eq!(report.attempts, 1, "{report:?}");
        report
    };

    handoff.release();
    let result = runner.join().expect("execution thread");
    assert_eq!(result.custody_id, Some(id));

    let final_report = executor
        .custody_status(id)
        .expect("terminal entry remains retained");
    assert_eq!(
        final_report.phase,
        CustodyPhase::Abandoned,
        "stale Failed publication must not overwrite recorded abandonment: {final_report:?}"
    );
    assert!(final_report.resources_not_reclaimed, "{final_report:?}");
    assert_same_terminal_evidence(&abandoner, &final_report);
    assert!(matches!(
        executor.shutdown(Duration::from_secs(2)),
        ShutdownOutcome::Drained
    ));
    let leader = read_pid(&pid_file);
    assert_eq!(
        unsafe { libc::kill(leader, 0) },
        0,
        "abandoned quarantined lease must not run hidden cleanup"
    );
    reap_zombie(leader);
}

fn helper_h22_eviction_during_handoff() {
    let dir = gev_ai::temp::TestDir::new("se2h2-h22-evict-handoff");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let pid_file = dir.path().join("leader.pid");
    let command = format!("printf '%s' $$ > {}; exit 0", pid_file.display());
    let executor = Arc::new(UnixShellExecutor::with_registry(
        CustodyRegistry::with_capacity(1),
    ));
    let handoff = QuarantineHandoffSeam::arm();
    let enum_seam = SeamGuard::enumeration_failure();
    let transfer_seam = SeamGuard::fail_lease_transfer();
    let runner = {
        let executor = executor.clone();
        let req = request(400, &command, &cwd, base_env());
        std::thread::spawn(move || run(&executor, &req))
    };
    handoff.wait_entered(Duration::from_secs(10));
    let id = CustodyId(1);
    let abandoner = {
        let executor = executor.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let report = executor.abandon_custody(id);
            let _ = done_tx.send(());
            report
        });
        assert!(
            done_rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "queued abandonment must complete while the handoff seam is held"
        );
        let report = handle.join().expect("abandon thread").expect("abandon report");
        assert_eq!(report.phase, CustodyPhase::Abandoned, "{report:?}");
        report
    };

    // The quarantined failure has already been reached; allow the
    // filler entries to settle inline so only the retained target fills
    // the report capacity.
    drop(enum_seam);
    drop(transfer_seam);

    // Acknowledge and evict the already-recorded terminal report while
    // the original publication is still paused in the handoff seam.
    executor.acknowledge_custody(id);
    let filler_req = request(401, "exit 0", &cwd, base_env());
    let filler = run(&executor, &filler_req);
    assert!(matches!(filler.outcome, ExecOutcome::Exited(0)), "{filler:?}");
    let filler_id = executor
        .custody_status_for_dispatch(filler_req.dispatch_id)
        .expect("reclaimed filler retained")
        .custody_id;
    let evictor = run(&executor, &request(402, "exit 0", &cwd, base_env()));
    assert!(matches!(evictor.outcome, ExecOutcome::Exited(0)), "{evictor:?}");
    assert!(
        executor.custody_status(id).is_none(),
        "acknowledged abandoned target must be evicted during the handoff window"
    );
    assert!(
        executor.custody_status(filler_id).is_some(),
        "unacknowledged filler must remain retained"
    );

    handoff.release();
    let result = runner.join().expect("execution thread");
    assert_eq!(result.custody_id, Some(id));
    assert!(
        executor.custody_status(id).is_none(),
        "stale publication must not resurrect an evicted terminal entry: {:?}",
        executor.custody_status(id)
    );
    assert_eq!(abandoner.phase, CustodyPhase::Abandoned, "{abandoner:?}");
    assert!(abandoner.resources_not_reclaimed, "{abandoner:?}");
    assert_eq!(abandoner.attempts, 1, "{abandoner:?}");
    assert!(matches!(
        executor.shutdown(Duration::from_secs(2)),
        ShutdownOutcome::Drained
    ));
    let leader = read_pid(&pid_file);
    assert_eq!(
        unsafe { libc::kill(leader, 0) },
        0,
        "abandoned quarantined lease must not run hidden cleanup"
    );
    reap_zombie(leader);
}

fn helper_h22_direct_abandon_ack_eviction() {
    let dir = gev_ai::temp::TestDir::new("se2h2-h22-concurrent");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let pid_file = dir.path().join("leader.pid");
    let command = format!("printf '%s' $$ > {}; exit 0", pid_file.display());
    let executor = Arc::new(UnixShellExecutor::with_registry(
        CustodyRegistry::with_capacity(1),
    ));
    let result = {
        let _enum_seam = SeamGuard::enumeration_failure();
        let _transfer_seam = SeamGuard::fail_lease_transfer();
        run(&executor, &request(300, &command, &cwd, base_env()))
    };
    let target = result.custody_id.expect("quarantined failure token");
    let failed = executor.custody_status(target).expect("failed report");
    assert_eq!(failed.phase, CustodyPhase::Failed, "{failed:?}");
    assert_eq!(failed.attempts, 1, "{failed:?}");

    // Early acknowledgment while Failed must not make the future
    // abandoned report evictable (SE2-H1 phase gate).
    executor.acknowledge_custody(target);
    assert_eq!(
        executor.custody_status(target).expect("still failed").phase,
        CustodyPhase::Failed
    );

    // Concurrent direct abandonment from two callers: one accountable
    // transition and one lease disposal, no cleanup attempt.
    let barrier = Arc::new(Barrier::new(3));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let executor = executor.clone();
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            executor.abandon_custody(target)
        }));
    }
    barrier.wait();
    for handle in handles {
        let report = handle.join().expect("abandon thread").expect("abandon report");
        assert_eq!(report.phase, CustodyPhase::Abandoned, "{report:?}");
        assert!(report.resources_not_reclaimed, "{report:?}");
        assert_eq!(report.attempts, 1, "no new cleanup attempt: {report:?}");
    }
    let abandoned = executor.custody_status(target).expect("abandoned report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert_eq!(abandoned.attempts, 1, "{abandoned:?}");

    // Fill the retention cap with an inline Reclaimed report; both
    // reports are unacknowledged, so admission must refuse pre-fork.
    let filler_req = request(301, "exit 0", &cwd, base_env());
    let filler = run(&executor, &filler_req);
    assert!(matches!(filler.outcome, ExecOutcome::Exited(0)), "{filler:?}");
    let filler_id = executor
        .custody_status_for_dispatch(filler_req.dispatch_id)
        .expect("reclaimed filler retained")
        .custody_id;
    let marker = dir.path().join("backpressure-marker");
    let refused_req = request(
        302,
        &format!("touch {}", marker.display()),
        &cwd,
        base_env(),
    );
    let refused = run(&executor, &refused_req);
    assert!(matches!(refused.outcome, ExecOutcome::SpawnFailed(_)), "{refused:?}");
    assert!(!marker.exists(), "refused dispatch must not fork");
    assert_eq!(
        executor.custody_status(target).expect("target retained").phase,
        CustodyPhase::Abandoned
    );

    // Race acknowledgment of the abandoned target against admission
    // eviction under capacity pressure.
    let barrier = Arc::new(Barrier::new(3));
    let ack_thread = {
        let executor = executor.clone();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            barrier.wait();
            executor.acknowledge_custody(target);
        })
    };
    let dispatch_thread = {
        let executor = executor.clone();
        let barrier = barrier.clone();
        let req = request(303, "exit 0", &cwd, base_env());
        std::thread::spawn(move || {
            barrier.wait();
            run(&executor, &req)
        })
    };
    barrier.wait();
    ack_thread.join().expect("ack thread");
    let raced = dispatch_thread.join().expect("dispatch thread");
    match &raced.outcome {
        ExecOutcome::Exited(0) => {
            assert!(
                executor.custody_status(target).is_none(),
                "accepted dispatch after acknowledgment must evict the abandoned target"
            );
        }
        ExecOutcome::SpawnFailed(_) => {
            let retained = executor
                .custody_status(target)
                .expect("refused dispatch must retain the target");
            assert_eq!(retained.phase, CustodyPhase::Abandoned, "{retained:?}");
            let retry = run(&executor, &request(304, "exit 0", &cwd, base_env()));
            assert!(matches!(retry.outcome, ExecOutcome::Exited(0)), "{retry:?}");
            assert!(
                executor.custody_status(target).is_none(),
                "acknowledged abandoned target must be evicted on retry"
            );
        }
        other => panic!("unexpected raced dispatch outcome: {other:?}"),
    }
    assert_eq!(
        executor
            .custody_status(filler_id)
            .expect("unacknowledged filler survives")
            .phase,
        CustodyPhase::Reclaimed
    );
    assert!(matches!(
        executor.shutdown(Duration::from_secs(2)),
        ShutdownOutcome::Drained
    ));
    let leader = read_pid(&pid_file);
    assert_eq!(
        unsafe { libc::kill(leader, 0) },
        0,
        "abandoned quarantined lease must not run hidden cleanup"
    );
    reap_zombie(leader);
}

// ---------------------------------------------------------------------
// Watchdog-bounded parent tests
// ---------------------------------------------------------------------

fn run_helper_with_watchdog(mode: &str, timeout: Duration) {
    let exe = std::env::current_exe().expect("test binary path");
    let mut child = Command::new(&exe)
        .args([
            "--exact",
            "se2h2_helper",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HELPER_ENV, mode)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("SE2-H2 helper spawns");
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    loop {
        match child.try_wait().expect("helper status") {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                timed_out = true;
                let _ = child.kill();
                break;
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    let output = child.wait_with_output().expect("helper output");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if timed_out {
        panic!(
            "watchdog: helper `{mode}` exceeded {timeout:?} (deadlock?) \
             (killed status: {:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status
        );
    }
    assert!(
        output.status.success(),
        "helper `{mode}` failed with {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
}

#[test]
fn h21_repeated_abandon_reclaimed_is_bounded() {
    run_helper_with_watchdog("h21_repeated_reclaimed", Duration::from_secs(12));
}

#[test]
fn h21_repeated_abandon_abandoned_is_bounded() {
    run_helper_with_watchdog("h21_repeated_abandoned", Duration::from_secs(12));
}

#[test]
fn h21_abandon_racing_reclamation_is_bounded() {
    run_helper_with_watchdog("h21_racing_reclamation", Duration::from_secs(25));
}

#[test]
fn h22_quarantine_publish_race_is_serialized() {
    run_helper_with_watchdog("h22_terminal_overwrite", Duration::from_secs(20));
}

#[test]
fn h22_eviction_during_quarantine_handoff() {
    run_helper_with_watchdog("h22_eviction_during_handoff", Duration::from_secs(20));
}

#[test]
fn h22_concurrent_direct_abandon_ack_eviction() {
    run_helper_with_watchdog("h22_direct_abandon_ack_eviction", Duration::from_secs(20));
}
