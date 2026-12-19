#![cfg(unix)]

//! SE2a.3 Unix execution integration and custody tests:
//! `UnixShellExecutor` (SE2a.2 transport + SE2a.1 supervisor +
//! BoundedCollector + custody registry) and the Session
//! custody barrier, against real processes.
//!
//! Fault injection uses the documented test-only seams in
//! `gev_ai::exec::unix::test_seams` (inert in production):
//! - `FAIL_GROUP_ENUMERATION` simulates a failing owned-group
//!   enumeration (as if the platform membership query errored
//!   on every call) so the unresolved-custody path is reached
//!   deterministically without an unkillable process.
//! - `FAIL_RECLAIMER_START` simulates reclaimer thread spawn
//!   failure, which must refuse the dispatch before fork.
//! - `PANIC_IN_FINAL_DRAIN` + `FINAL_DRAIN_HOOK_MARKER` stage a
//!   panic *after* entry into final drain.
//!
//! Because the seams are process-global, every test in this
//! binary takes the `serial` lock. The SIGCHLD tests run in an
//! isolated helper parent (this binary re-invoked with
//! `GEV_SE2A3_SIGCHLD_HELPER` set) so the harness process's own
//! SIGCHLD disposition is never modified.

use gev_ai::exec::mock::MockExecutor;
use gev_ai::exec::unix::test_seams;
use gev_ai::exec::unix::{execute_process, UnixProcessSpec};
use gev_ai::exec::unix_shell::{
    prepare_shell_and_env, resolve_unix_shell, ShellSelection, UnixShellExecutor,
};
use gev_ai::exec::{
    CleanupStatus, CustodyId, CustodyPhase, CustodyReport, DispatchId, ExecControl, ExecOutcome,
    ExecResult, ExecutionId, ExecutionSink, NullSink, OutputLimits, OutputSnapshot,
    PreparedExecRequest, RedactionConfig, ResolvedShell, ShellExecutor, ShutdownOutcome,
    StreamCaptureReport, StreamStop,
};
use gev_ai::session::LoggerAttachRefusal;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// RAII seam control: a failing assertion must never leak an
/// enabled fault seam into the next test in this binary.
struct SeamGuard(&'static std::sync::atomic::AtomicBool);

impl SeamGuard {
    fn enumeration_failure() -> SeamGuard {
        test_seams::FAIL_GROUP_ENUMERATION.store(true, std::sync::atomic::Ordering::SeqCst);
        SeamGuard(&test_seams::FAIL_GROUP_ENUMERATION)
    }
    fn reclaimer_start_failure() -> SeamGuard {
        test_seams::FAIL_RECLAIMER_START.store(true, std::sync::atomic::Ordering::SeqCst);
        SeamGuard(&test_seams::FAIL_RECLAIMER_START)
    }
    fn panic_in_final_drain() -> SeamGuard {
        test_seams::PANIC_IN_FINAL_DRAIN.store(true, std::sync::atomic::Ordering::SeqCst);
        SeamGuard(&test_seams::PANIC_IN_FINAL_DRAIN)
    }
    fn panic_in_reclaim() -> SeamGuard {
        test_seams::PANIC_IN_RECLAIM_ATTEMPT.store(true, std::sync::atomic::Ordering::SeqCst);
        SeamGuard(&test_seams::PANIC_IN_RECLAIM_ATTEMPT)
    }
    fn panic_in_supervisor() -> SeamGuard {
        test_seams::PANIC_IN_SUPERVISOR_AFTER_FORK
            .store(true, std::sync::atomic::Ordering::SeqCst);
        SeamGuard(&test_seams::PANIC_IN_SUPERVISOR_AFTER_FORK)
    }
    fn fail_lease_transfer() -> SeamGuard {
        test_seams::FAIL_LEASE_TRANSFER.store(true, std::sync::atomic::Ordering::SeqCst);
        SeamGuard(&test_seams::FAIL_LEASE_TRANSFER)
    }
    fn off(&self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for SeamGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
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
        dispatch_id: gev_ai::exec::DispatchId::mint(),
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

fn run(
    executor: &UnixShellExecutor,
    req: &PreparedExecRequest,
) -> gev_ai::exec::ExecResult {
    executor.execute(req.clone(), ExecControl::new(), Arc::new(NullSink))
}

fn wait_phase(
    executor: &UnixShellExecutor,
    id: gev_ai::exec::CustodyId,
    want: CustodyPhase,
    budget: Duration,
) -> gev_ai::exec::CustodyReport {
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

// ---------------------------------------------------------------------
// Basic integration: collector output, complete stream, no custody
// ---------------------------------------------------------------------

#[test]
fn executor_runs_command_with_collector_output_and_complete_stream() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-basic");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let result = run(
        &executor,
        &request(1, "printf 'hello-se2a3'", &cwd, base_env()),
    );
    assert!(matches!(result.outcome, ExecOutcome::Exited(0)), "{result:?}");
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert_eq!(result.custody_id, None, "settled inline: no custody token");
    let output = &result.output;
    assert!(output.text.contains("hello-se2a3"), "{output:?}");
    let stream = result.stream.expect("stream report present");
    assert!(stream.complete, "clean EOF: {stream:?}");
    assert!(executor.outstanding_custody().is_empty());
    assert!(matches!(
        executor.shutdown(Duration::from_secs(5)),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn term_ignoring_descendant_is_killed_and_reclaimed_inline() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-termignore");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    // The descendant subshell ignores TERM (the disposition is
    // inherited across its exec of sleep); the leader exits at
    // once. Cleanup must escalate TERM → grace → KILL and reap
    // everything inline: no unresolved custody.
    let started = Instant::now();
    let result = run(
        &executor,
        &request(
            2,
            "(trap '' TERM; exec sleep 30) & exit 0",
            &cwd,
            base_env(),
        ),
    );
    assert!(matches!(result.outcome, ExecOutcome::Exited(0)), "{result:?}");
    assert_eq!(result.cleanup, CleanupStatus::Complete, "{result:?}");
    assert_eq!(result.custody_id, None);
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "cleanup bounded: {:?}",
        started.elapsed()
    );
}

// ---------------------------------------------------------------------
// Unresolved custody: failed enumeration, then library-side reclaim
// ---------------------------------------------------------------------

#[test]
fn failed_enumeration_leaves_unresolved_custody_then_reclaimer_reclaims() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-unresolved");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();

    let seam = SeamGuard::enumeration_failure();
    let result = run(&executor, &request(3, "exit 0", &cwd, base_env()));
    // The command exited, but settlement could not be confirmed:
    // the leader is deliberately NOT reaped, the result reports
    // Failed (never SurvivorsPossible), and custody is visible.
    assert!(matches!(result.outcome, ExecOutcome::Exited(0)), "{result:?}");
    assert!(
        matches!(result.cleanup, CleanupStatus::Failed(_)),
        "{result:?}"
    );
    let custody_id = result.custody_id.expect("unresolved custody token");
    // The reclaimer may be mid-attempt (Cleaning) at any given
    // instant; between attempts the entry must read Unresolved.
    let report = wait_phase(
        &executor,
        custody_id,
        CustodyPhase::Unresolved,
        Duration::from_secs(15),
    );
    assert!(report.leader_exit_known, "{report:?}");
    assert_eq!(report.live_members, None, "enumeration failing: {report:?}");
    assert!(!executor.outstanding_custody().is_empty());

    // Enumeration recovers: the registry's reclaimer — not a
    // second attempt hidden inside the first call — settles and
    // reaps the leader, and the entry reaches Reclaimed.
    seam.off();
    let report = wait_phase(&executor, custody_id, CustodyPhase::Reclaimed, Duration::from_secs(15));
    assert!(report.attempts >= 1, "{report:?}");
    assert!(matches!(
        executor.shutdown(Duration::from_secs(5)),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn abandon_records_not_reclaimed_and_is_terminal() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-abandon");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let seam = SeamGuard::enumeration_failure();
    let result = run(&executor, &request(4, "exit 0", &cwd, base_env()));
    let custody_id = result.custody_id.expect("unresolved custody token");
    // Abandonment performs one final budgeted attempt (which
    // also fails here) and then records Abandoned — explicitly
    // NOT reclaimed. The leader stays unreaped (this test
    // process's zombie child is reaped when the test binary
    // exits); nothing pretends otherwise.
    let report = executor
        .abandon_custody(custody_id)
        .expect("abandonment report");
    assert_eq!(report.phase, CustodyPhase::Abandoned, "{report:?}");
    assert!(report.resources_not_reclaimed, "{report:?}");
    assert!(report.last_error.is_some(), "{report:?}");
    seam.off();
    // Terminal: shutdown drains (abandoned is a recorded
    // terminal state, not outstanding custody).
    assert!(matches!(
        executor.shutdown(Duration::from_secs(5)),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn capacity_exhaustion_refuses_before_fork() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-capacity");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::with_registry(gev_ai::exec::unix::CustodyRegistry::with_capacity(1));
    let seam = SeamGuard::enumeration_failure();
    let first = run(&executor, &request(5, "exit 0", &cwd, base_env()));
    let custody_id = first.custody_id.expect("first entry occupies the registry");
    // The single slot is held by unresolved custody: the next
    // dispatch is refused *before fork* — its marker never runs.
    let marker = dir.path().join("second-ran");
    let second = run(
        &executor,
        &request(
            6,
            &format!("touch {}", marker.display()),
            &cwd,
            base_env(),
        ),
    );
    assert!(
        matches!(second.outcome, ExecOutcome::SpawnFailed(_)),
        "{second:?}"
    );
    assert!(!marker.exists(), "refused dispatch must not fork");
    // Clean up the held entry so the registry thread can exit.
    seam.off();
    wait_phase(&executor, custody_id, CustodyPhase::Reclaimed, Duration::from_secs(15));
}

#[test]
fn reclaimer_start_failure_refuses_before_fork() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-reclaimer-fail");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let marker = dir.path().join("must-not-run");
    let _seam = SeamGuard::reclaimer_start_failure();
    let result = run(
        &executor,
        &request(
            7,
            &format!("touch {}", marker.display()),
            &cwd,
            base_env(),
        ),
    );
    match &result.outcome {
        ExecOutcome::SpawnFailed(message) => {
            assert!(message.contains("reclaimer"), "{message}")
        }
        other => panic!("expected pre-fork reclaimer refusal, got {other:?}"),
    }
    assert!(!marker.exists(), "refused dispatch must not fork");
}

#[test]
fn shutdown_reports_outstanding_within_deadline_and_closes_admission() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-shutdown");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let seam = SeamGuard::enumeration_failure();
    let result = run(&executor, &request(8, "exit 0", &cwd, base_env()));
    let custody_id = result.custody_id.expect("unresolved custody token");

    let started = Instant::now();
    let outcome = executor.shutdown(Duration::from_millis(400));
    let elapsed = started.elapsed();
    match outcome {
        ShutdownOutcome::Outstanding(reports) => {
            assert_eq!(reports.len(), 1, "{reports:?}");
            assert_eq!(reports[0].custody_id, custody_id);
        }
        ShutdownOutcome::Drained => panic!("unresolved custody cannot report Drained"),
    }
    assert!(
        elapsed < Duration::from_millis(1500),
        "shutdown must respect its deadline: {elapsed:?}"
    );
    // Admission is closed: a later dispatch refuses pre-fork.
    let marker = dir.path().join("after-shutdown");
    let late = run(
        &executor,
        &request(9, &format!("touch {}", marker.display()), &cwd, base_env()),
    );
    assert!(matches!(late.outcome, ExecOutcome::SpawnFailed(_)), "{late:?}");
    assert!(!marker.exists());
    seam.off();
}

#[test]
fn registry_outlives_facade_drop_while_entries_remain() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-outlive");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let keeper = UnixShellExecutor::with_registry(executor.registry());
    let seam = SeamGuard::enumeration_failure();
    let result = run(&executor, &request(11, "exit 0", &cwd, base_env()));
    let custody_id = result.custody_id.expect("unresolved custody token");
    drop(executor);
    // The dropped facade was the dispatching value; the
    // registry (shared by clones) still owns the lease and the
    // entry stays queryable and reclaimable.
    let report = wait_phase(
        &keeper,
        custody_id,
        CustodyPhase::Unresolved,
        Duration::from_secs(15),
    );
    assert_eq!(report.phase, CustodyPhase::Unresolved);
    seam.off();
    wait_phase(&keeper, custody_id, CustodyPhase::Reclaimed, Duration::from_secs(15));
}

// ---------------------------------------------------------------------
// Ownership loss: a foreign reap ends signalling forever
// ---------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn children_of(pid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Ok(child) = name.parse::<u32>() else { continue };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{child}/stat")) else {
            continue;
        };
        // comm may contain spaces/parens; ppid follows the last ')'.
        let Some(close) = stat.rfind(')') else { continue };
        let rest: Vec<&str> = stat[close + 2..].split(' ').collect();
        if rest.len() > 1 && rest[1].parse::<u32>() == Ok(pid) {
            out.push(child);
        }
    }
    out
}

#[cfg(target_os = "linux")]
#[test]
fn foreign_reap_is_ownership_loss_and_stops_signalling() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-foreign-reap");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let member_file = dir.path().join("member.pid");
    // The leader starts a TERM-ignoring member and exits at
    // once, leaving a zombie for the supervisor to reap. The
    // member ignores TERM so the cleanup's TERM phase cannot
    // kill it; ownership loss is detected at the reap attempt
    // that precedes any KILL, so the member must still be
    // alive afterwards — proving no KILL was signalled after
    // the loss.
    let command = format!(
        "(trap '' TERM; exec sleep 60) & echo $! > {}",
        member_file.display()
    );
    let executor = Arc::new(UnixShellExecutor::new());
    let req = request(20, &command, &cwd, base_env());
    let runner = {
        let executor = executor.clone();
        std::thread::spawn(move || run(&executor, &req))
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let member_pid: u32 = loop {
        if let Ok(text) = std::fs::read_to_string(&member_file) {
            if let Ok(pid) = text.trim().parse() {
                break pid;
            }
        }
        assert!(Instant::now() < deadline, "member never started");
        std::thread::sleep(Duration::from_millis(5));
    };
    // Foreign reap: poll this process's children with WNOHANG
    // and reap the (exited) leader ourselves. The supervisor
    // only ever observes with WNOWAIT, so it never reaps; the
    // test's reap is the foreign one.
    let me = std::process::id();
    let mut status: libc::c_int = 0;
    loop {
        let mut reaped_any = false;
        for kid in children_of(me) {
            let reaped = unsafe { libc::waitpid(kid as i32, &mut status, libc::WNOHANG) };
            if reaped == kid as i32 {
                reaped_any = true;
            }
        }
        if reaped_any {
            break;
        }
        assert!(Instant::now() < deadline, "leader never became reapable");
        std::thread::sleep(Duration::from_millis(2));
    }

    let result = runner.join().expect("execution thread");
    assert!(
        matches!(result.cleanup, CleanupStatus::Failed(_)),
        "{result:?}"
    );
    let custody_id = result.custody_id.expect("ownership-loss custody token");
    let report = executor.custody_status(custody_id).expect("queryable");
    assert_eq!(report.phase, CustodyPhase::OwnershipLost, "{report:?}");
    assert!(
        !report.resources_not_reclaimed,
        "ownership loss is not an abandonment record: {report:?}"
    );
    assert!(
        report
            .last_error
            .as_deref()
            .is_some_and(|reason| reason.to_ascii_lowercase().contains("ownership")),
        "structured ownership-loss detail required: {report:?}"
    );
    // The member was NEVER signalled after ownership loss: it
    // is still alive. (Had cleanup signalled the group, the
    // sleep would be dead.)
    assert_eq!(
        unsafe { libc::kill(member_pid as i32, 0) },
        0,
        "member must survive: no signalling after ownership loss"
    );
    // OwnershipLost is a terminal failure, not a successful
    // reclamation: shutdown reports it outstanding, and only an
    // explicit recorded abandonment releases it.
    match executor.shutdown(Duration::from_secs(5)) {
        ShutdownOutcome::Outstanding(reports) => {
            assert!(reports.iter().any(|r| r.custody_id == custody_id), "{reports:?}");
        }
        ShutdownOutcome::Drained => panic!("OwnershipLost cannot report Drained"),
    }
    let abandoned = executor
        .abandon_custody(custody_id)
        .expect("abandonment report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert!(matches!(
        executor.shutdown(Duration::from_secs(5)),
        ShutdownOutcome::Drained
    ));
    // Test-side cleanup of the deliberately orphaned member.
    unsafe {
        libc::kill(member_pid as i32, libc::SIGKILL);
    }
}

// ---------------------------------------------------------------------
// Panic behaviour: supervisor consumer panic, final-drain panic
// ---------------------------------------------------------------------

fn direct_spec(command: &str, cwd: &Path) -> UnixProcessSpec {
    UnixProcessSpec::new(
        ExecutionId(77),
        "/bin/bash",
        vec![s("-c"), s(command)],
        cwd.to_path_buf(),
        base_env(),
        Duration::from_secs(30),
    )
}

#[test]
fn panicking_consumer_still_cleans_up_the_group() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-consumer-panic");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let pgid_file = dir.path().join("pgid");
    let command = format!(
        "printf '%s' $$ > {}; printf 'PANIC-MARKER\\n'; sleep 60",
        pgid_file.display()
    );
    let spec = direct_spec(&command, &cwd);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute_process(spec, ExecControl::new(), |chunk: &[u8]| {
            if chunk.windows(12).any(|w| w == b"PANIC-MARKER") {
                panic!("consumer panics on marker");
            }
        })
    }));
    assert!(outcome.is_err(), "the consumer panic must propagate");
    let pgid: i32 = std::fs::read_to_string(&pgid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // Emergency cleanup ran despite the panic: the process
    // group (including the 60 s sleep) is gone.
    let probe = unsafe { libc::kill(-pgid, 0) };
    assert_eq!(probe, -1, "group must be cleaned up after panic");
    assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
}

#[test]
fn panic_after_final_drain_entry_preserves_reaped_custody() {
    // Debt item 10: this test deterministically stages the
    // panic *after* entry into final drain (the drain hook
    // fires a marker chunk into the consumer, which panics) —
    // unlike the older phase-blind supervisor-panic test, it
    // proves the panic occurred in the drain phase.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-drain-panic");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let pid_file = dir.path().join("leader.pid");
    let command = format!("printf '%s' $$ > {}; exit 0", pid_file.display());
    let spec = direct_spec(&command, &cwd);
    let _seam = SeamGuard::panic_in_final_drain();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute_process(spec, ExecControl::new(), |chunk: &[u8]| {
            if chunk
                .windows(gev_ai::exec::unix::FINAL_DRAIN_HOOK_MARKER.len())
                .any(|w| w == gev_ai::exec::unix::FINAL_DRAIN_HOOK_MARKER)
            {
                panic!("consumer panics inside final drain");
            }
        })
    }));
    assert!(outcome.is_err(), "the drain-phase panic must propagate");
    // Custody was settled before the drain: the leader was
    // already reaped by the supervisor, so a test-side waitpid
    // finds nothing (ECHILD) and no zombie remains.
    let leader: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut status: libc::c_int = 0;
    let reaped = unsafe { libc::waitpid(leader, &mut status, libc::WNOHANG) };
    assert_eq!(reaped, -1, "leader already reaped by the supervisor");
    assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
    assert_eq!(unsafe { libc::kill(leader, 0) }, -1, "no zombie leader");
}

// ---------------------------------------------------------------------
// Collector / mailbox: progress never invokes the host sink from the
// supervisor; secrets split across chunks stay withheld
// ---------------------------------------------------------------------

struct RecordingSink {
    snapshots: Mutex<Vec<String>>,
}

impl gev_ai::exec::ExecutionSink for RecordingSink {
    fn progress(&self, snapshot: &gev_ai::exec::OutputSnapshot) {
        self.snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(snapshot.text.clone());
    }
}

#[test]
fn mailbox_progress_is_pulled_not_pushed_and_sink_untouched_during_execute() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-mailbox");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = Arc::new(UnixShellExecutor::new());
    let sink = Arc::new(RecordingSink {
        snapshots: Mutex::new(Vec::new()),
    });
    let req = request(
        30,
        "printf 'line1\\n'; printf '%*s' 4096 '' | tr ' ' x; sleep 0.15; printf '%*s' 4096 '' | tr ' ' y; printf '\\nline3\\n'",
        &cwd,
        base_env(),
    );
    let dispatch = req.dispatch_id;
    let runner = {
        let executor = executor.clone();
        let sink = sink.clone();
        std::thread::spawn(move || {
            executor.execute(req, ExecControl::new(), sink)
        })
    };
    // While execution runs, pull progress snapshots.
    let mut pulled: Vec<String> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !runner.is_finished() {
        if let Some(snap) = executor.take_progress(dispatch) {
            pulled.push(snap.text);
        }
        assert!(Instant::now() < deadline, "execution bounded");
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = runner.join().expect("execution thread");
    assert!(matches!(result.outcome, ExecOutcome::Exited(0)), "{result:?}");
    // The host sink was NEVER invoked by the executor: progress
    // only moved when this thread pulled the mailbox.
    assert!(
        sink.snapshots.lock().unwrap().is_empty(),
        "executor must not call the host sink"
    );
    assert!(
        pulled.iter().any(|t| t.contains("line1")),
        "mailbox delivered progress: {pulled:?}"
    );
    let output = &result.output;
    assert!(output.text.contains("line3"), "{output:?}");
}

#[test]
fn secret_split_across_chunks_never_appears_in_snapshots_or_output() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-secret-split");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = Arc::new(UnixShellExecutor::new());
    let mut req = request(
        31,
        "printf '%*s' 4096 '' | tr ' ' x; printf 'topsecret'; sleep 0.1; printf 'value\\n'; sleep 0.1; printf '%*s' 4096 '' | tr ' ' z; printf 'after\\n'",
        &cwd,
        base_env(),
    );
    req.redaction = RedactionConfig::new(vec!["topsecretvalue".to_string()]);
    let dispatch = req.dispatch_id;
    let runner = {
        let executor = executor.clone();
        std::thread::spawn(move || {
            executor.execute(req, ExecControl::new(), Arc::new(NullSink))
        })
    };
    let mut pulled: Vec<String> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !runner.is_finished() {
        if let Some(snap) = executor.take_progress(dispatch) {
            pulled.push(snap.text);
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let result = runner.join().expect("execution thread");
    for snap in &pulled {
        assert!(!snap.contains("topsecretvalue"), "secret in snapshot: {snap}");
        assert!(!snap.contains("topsecret"), "secret prefix in snapshot: {snap}");
    }
    let output = &result.output;
    assert!(!output.text.contains("topsecretvalue"), "{output:?}");
    assert!(!output.text.contains("topsecret"), "{output:?}");
    assert!(output.text.contains("after"), "{output:?}");
}

#[test]
fn blocked_progress_consumer_does_not_delay_cancellation() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-blocked-consumer");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = Arc::new(UnixShellExecutor::new());
    let req = request(
        32,
        "printf 'ready\\n'; printf '%*s' 4096 '' | tr ' ' x; sleep 60",
        &cwd,
        base_env(),
    );
    let dispatch = req.dispatch_id;
    let control = ExecControl::new();
    let runner = {
        let executor = executor.clone();
        let control = control.clone();
        std::thread::spawn(move || executor.execute(req, control, Arc::new(NullSink)))
    };
    // A host consumer that pulls one snapshot and then blocks
    // for ~3 s (the slow-host case). It holds no executor lock
    // while blocked: take_progress returns an owned snapshot.
    let consumer = {
        let executor = executor.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if executor.take_progress(dispatch).is_some() {
                    break;
                }
                assert!(Instant::now() < deadline, "first snapshot arrives");
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_secs(3));
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    let cancel_at = Instant::now();
    control.cancel();
    let result = runner.join().expect("execution thread");
    let cancel_to_outcome = cancel_at.elapsed();
    // Measured (printed for the record): cancellation completed
    // while the consumer was still blocked.
    println!("blocked-consumer cancel-to-outcome: {cancel_to_outcome:?}");
    assert!(matches!(result.outcome, ExecOutcome::Cancelled), "{result:?}");
    assert!(
        cancel_to_outcome < Duration::from_millis(2500),
        "cancel must not wait for the blocked consumer: {cancel_to_outcome:?}"
    );
    let _ = consumer.join();
}

// ---------------------------------------------------------------------
// Environment: decision-6 observable effects, invalid prepared env,
// preparation helper
// ---------------------------------------------------------------------

#[test]
fn decision6_exclusions_have_observable_shell_effects() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-env-effects");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();

    // The prepared environment is what a host builds through
    // build_child_environment (policy lives there; the
    // executor transports the prepared env exactly, SE2a.2).
    let prepare = |extra: Vec<(OsString, OsString)>| {
        let mut source = base_env();
        source.extend(extra);
        gev_ai::exec::build_child_environment(
            &source,
            &[],
            gev_ai::exec::DETERMINISTIC_ENV_ADDITIONS,
        )
    };
    // BASH_FUNC_hello%%: with the exported function present the
    // shell would define `hello`; the prepared policy removes
    // it, so the call must fail (127) instead of printing.
    let env = prepare(vec![(s("BASH_FUNC_hello%%"), s("() { printf 'PWNED'; }"))]);
    let result = run(&executor, &request(40, "hello", &cwd, env));
    assert!(matches!(result.outcome, ExecOutcome::Exited(127)), "{result:?}");

    // CDPATH: with CDPATH=<dir> `cd sub` would resolve into
    // <dir>/sub from anywhere; removed, the same cd fails.
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("target-dir")).unwrap();
    let env = prepare(vec![(s("CDPATH"), s(elsewhere.to_str().unwrap()))]);
    let result = run(
        &executor,
        &request(41, "cd target-dir", &cwd, env),
    );
    assert!(
        !matches!(result.outcome, ExecOutcome::Exited(0)),
        "CDPATH must not resolve the cd: {result:?}"
    );

    // GEV_TMP_DIR / SHELLOPTS / PROMPT_COMMAND / PS4: absent
    // from the child's own environment dump.
    let env = prepare(vec![
        (s("GEV_TMP_DIR"), s("/tmp/gev-tmp-should-not-appear")),
        (s("SHELLOPTS"), s("xtrace")),
        (s("PROMPT_COMMAND"), s("evil")),
        (s("PS4"), s("evil")),
        (s("KEEP_THIS"), s("kept")),
    ]);
    let result = run(
        &executor,
        &request(42, "exec /usr/bin/env", &cwd, env),
    );
    let output = &result.output;
    for name in ["GEV_TMP_DIR", "SHELLOPTS", "PROMPT_COMMAND", "PS4"] {
        assert!(
            !output.text.lines().any(|l| l.starts_with(&format!("{name}="))),
            "{name} reached the child: {}",
            output.text
        );
    }
    assert!(output.text.contains("KEEP_THIS=kept"), "{}", output.text);
    assert!(output.text.contains("PATH=/usr/bin:/bin"), "{}", output.text);
}

#[test]
fn invalid_direct_prepared_env_is_rejected_before_fork() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-invalid-env");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let marker = dir.path().join("must-not-run");
    let command = format!("touch {}", marker.display());

    let cases: Vec<Vec<(OsString, OsString)>> = vec![
        // Duplicate name.
        vec![(s("PATH"), s("/usr/bin:/bin")), (s("PATH"), s("/bin"))],
        // Name containing '='.
        vec![(s("BAD=NAME"), s("x"))],
        // Empty name.
        vec![(s(""), s("x"))],
        // Value containing NUL.
        vec![(s("OK"), OsString::from_vec(vec![b'a', 0, b'b']))],
    ];
    for (i, env) in cases.into_iter().enumerate() {
        let result = run(
            &executor,
            &request(50 + i as u64, &command, &cwd, env),
        );
        match &result.outcome {
            ExecOutcome::SpawnFailed(message) => {
                assert!(
                    message.contains("prepared environment"),
                    "content-free rejection: {message}"
                );
            }
            other => panic!("case {i}: expected SpawnFailed, got {other:?}"),
        }
    }
    assert!(!marker.exists(), "invalid env must never fork");
}

#[test]
fn prepare_shell_and_env_checks_resolution_against_prepared_env() {
    let _g = serial();
    // A fixture tool dir with a `bash` that is a tiny script
    // printer is not needed: use the real bash found through a
    // prepared PATH that excludes the default locations' order.
    let source = vec![
        (s("PATH"), s("/usr/bin:/bin")),
        (s("BASH_ENV"), s("/evil.sh")),
        (s("GEV_TMP_DIR"), s("/tmp/gev")),
        (s("MY_CREDENTIAL"), s("secret")),
    ];
    let prepared = prepare_shell_and_env(
        ShellSelection::Explicit("bash"),
        &source,
        &[s("MY_CREDENTIAL")],
        gev_ai::exec::DETERMINISTIC_ENV_ADDITIONS,
    )
    .expect("preparation succeeds");
    // The resolved shell is a real bash reached via the prepared
    // PATH, and the prepared env is exactly what a child would
    // receive: exclusions applied, PATH preserved verbatim.
    assert!(prepared.shell.executable.ends_with("bash"));
    let names: Vec<&std::ffi::OsStr> = prepared.env.iter().map(|(k, _)| k.as_os_str()).collect();
    assert!(!names.contains(&std::ffi::OsStr::new("BASH_ENV")));
    assert!(!names.contains(&std::ffi::OsStr::new("GEV_TMP_DIR")));
    assert!(!names.contains(&std::ffi::OsStr::new("MY_CREDENTIAL")));
    assert!(prepared
        .env
        .iter()
        .any(|(k, v)| k == "PATH" && v == "/usr/bin:/bin"));
}

// ---------------------------------------------------------------------
// Pre-spawn SIGCHLD disposition check (isolated helper parent)
// ---------------------------------------------------------------------

/// Helper-parent body. Runs only when re-invoked by
/// `unsupported_sigchld_disposition_is_refused_before_fork` with
/// `GEV_SE2A3_SIGCHLD_HELPER=<mode>`; in a normal run it returns
/// immediately.
#[test]
fn sigchld_helper_parent() {
    let Ok(mode) = std::env::var("GEV_SE2A3_SIGCHLD_HELPER") else {
        return;
    };
    unsafe {
        match mode.as_str() {
            "ignore" => {
                libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            }
            "nocldwait" => {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = libc::SIG_DFL;
                action.sa_flags = libc::SA_NOCLDWAIT;
                libc::sigemptyset(&mut action.sa_mask);
                assert_eq!(
                    libc::sigaction(libc::SIGCHLD, &action, std::ptr::null_mut()),
                    0
                );
            }
            other => panic!("unknown helper mode {other}"),
        }
    }
    let dir = gev_ai::temp::TestDir::new("se2a3-sigchld-helper");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let marker = dir.path().join("must-not-run");
    let result = run(
        &executor,
        &request(
            60,
            &format!("touch {}", marker.display()),
            &cwd,
            base_env(),
        ),
    );
    match &result.outcome {
        ExecOutcome::SpawnFailed(message) => {
            assert!(message.contains("SIGCHLD"), "{message}");
        }
        other => panic!("expected SIGCHLD pre-spawn refusal, got {other:?}"),
    }
    assert!(!marker.exists(), "refused dispatch must not fork");
    println!("sigchld-helper-{mode}-ok");
}

#[test]
fn unsupported_sigchld_disposition_is_refused_before_fork() {
    let _g = serial();
    if std::env::var_os("GEV_SE2A3_SIGCHLD_HELPER").is_some() {
        return; // helper body above handles this mode
    }
    let exe = std::env::current_exe().expect("test binary path");
    for mode in ["ignore", "nocldwait"] {
        let output = std::process::Command::new(&exe)
            .args([
                "--exact",
                "sigchld_helper_parent",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("GEV_SE2A3_SIGCHLD_HELPER", mode)
            .output()
            .expect("sigchld helper spawns");
        assert!(
            output.status.success(),
            "sigchld helper ({mode}) failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

// ---------------------------------------------------------------------
// Session barrier: mock custody states and the real Unix executor
// ---------------------------------------------------------------------

use gev_ai::ailog::TargetInfo;
use gev_ai::client::{AiConfig, AiProviders, Capabilities, ChatMessage};
use gev_ai::context::system_content;
use gev_ai::exec::ExecScope;
use gev_ai::retrieval::HostDocument;
use gev_ai::session::{Outcome, Refusal, SendOutcome, Session};
use std::io::{Read, Write};
use std::net::TcpListener;

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn start_stub(script: Vec<String>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for response in script {
            let (mut stream, _) = listener.accept().expect("stub accept");
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut body_at = None;
            while body_at.is_none() {
                let n = stream.read(&mut chunk).expect("stub read head");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                    body_at = Some(pos + 4);
                }
            }
            let Some(body_at) = body_at else { continue };
            let head = String::from_utf8_lossy(&buf[..body_at]).to_string();
            let len: usize = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse().ok())
                })
                .unwrap_or(0);
            while buf.len() < body_at + len {
                let n = stream.read(&mut chunk).expect("stub read body");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
        }
    });
    format!("http://{addr}/v1")
}

fn sse_reply(text: &str) -> String {
    let event = serde_json::json!({"choices": [{"delta": {"content": text}}]});
    let usage = serde_json::json!({"choices": [], "usage": {"prompt_tokens": 10, "completion_tokens": 2}});
    let body = format!("data: {event}\n\ndata: {usage}\n\ndata: [DONE]\n\n");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn shell_reply(command: &str) -> String {
    let inner = serde_json::to_string(&serde_json::json!({"command": command})).unwrap();
    sse_reply(&format!("<:SHELL_Start:>\n{inner}\n<:SHELL_End:>"))
}

struct StubDoc;

impl HostDocument for StubDoc {
    fn source_lines(&self) -> &[String] {
        &[]
    }
    fn section_entries(&self) -> Vec<gev_ai::retrieval::SectionEntry> {
        Vec::new()
    }
    fn find_match_lines(&self, _term: &str) -> Vec<usize> {
        Vec::new()
    }
}

fn stub_config(dir: &gev_ai::temp::TestDir, base_url: &str) -> AiConfig {
    let path = dir.path().join("ai.toml");
    std::fs::write(
        &path,
        format!("base_url = \"{base_url}\"\nmodel = \"stub/model\"\napi_key_env = \"\"\n"),
    )
    .unwrap();
    let mut cfg = AiProviders::load_from(&path).resolve(None, None);
    cfg.capabilities = Capabilities {
        need: true,
        shell: true,
    };
    cfg
}

fn stub_scope(dir: &gev_ai::temp::TestDir) -> ExecScope {
    // The real resolved bash: the mock tests never execute it,
    // and the real-executor test needs a genuine shell because
    // the executor transports the scope's pinned resolution.
    ExecScope::new(
        dir.path().to_path_buf(),
        resolved_bash(),
        vec![(s("PATH"), s("/usr/bin:/bin"))],
    )
}

fn drive_until(
    session: &mut Session,
    doc: &dyn HostDocument,
    mut stop: impl FnMut(&[Outcome]) -> bool,
) -> Vec<Outcome> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut out = Vec::new();
    loop {
        out.extend(session.poll(doc));
        if stop(&out) {
            return out;
        }
        assert!(Instant::now() < deadline, "drive timed out: {out:?}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn send_question(session: &mut Session, cfg: &AiConfig, question: &str) -> SendOutcome {
    let mut messages = vec![ChatMessage::system(system_content(cfg))];
    messages.extend(session.history().iter().cloned());
    messages.push(ChatMessage::user(question.to_string()));
    let target = TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
    };
    session.send(question, messages, &target)
}

fn run_one_shell_turn(
    session: &mut Session,
    cfg: &AiConfig,
    doc: &dyn HostDocument,
    question: &str,
) {
    let outcome = send_question(session, cfg, question);
    assert!(matches!(outcome, SendOutcome::Dispatched), "send: {outcome:?}");
    let outcomes = drive_until(session, doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::ApprovalRequested { .. }))
    });
    let id = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ApprovalRequested { execution_id, .. } => Some(*execution_id),
            _ => None,
        })
        .expect("approval requested");
    assert!(session.approve(id), "approve succeeds");
    drive_until(session, doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
}

#[test]
fn session_barrier_holds_while_mock_custody_unresolved_and_releases_on_reclaim() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-session-mock");
    let stub = start_stub(vec![
        shell_reply("echo hi"),
        sse_reply("first answer"),
        sse_reply("second answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let mock = Arc::new(MockExecutor::new());
    mock.script_result(gev_ai::exec::ExecResult::new(
        ExecutionId(0),
        ExecOutcome::Exited(0),
    ));
    mock.mint_custody_in_phase(CustodyPhase::Unresolved);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("attach scope");
    session.attach_executor(mock.clone()).expect("attach mock");
    let doc = StubDoc;

    run_one_shell_turn(&mut session, &cfg, &doc, "run it");
    // The result was delivered and the turn ended — but custody
    // is unresolved, so the barrier is STILL held: a new send
    // is refused, and elapsed time alone changes nothing.
    let custody_id = mock.last_custody_id().expect("custody minted");
    std::thread::sleep(Duration::from_millis(50));
    let _ = session.poll(&doc);
    match send_question(&mut session, &cfg, "again") {
        SendOutcome::Refused(Refusal::ExecutionActive) => {}
        other => panic!("expected ExecutionActive refusal, got {other:?}"),
    }
    let report = session.custody_status().expect("held custody visible");
    assert_eq!(report.phase, CustodyPhase::Unresolved);
    // Status inspection and shutdown stay usable while held.
    assert!(!session.outstanding_custody().is_empty());
    // The registry confirms reclamation: the next poll releases
    // the barrier and a new turn runs.
    mock.set_custody_phase(custody_id, CustodyPhase::Reclaimed);
    let outcome = send_question(&mut session, &cfg, "again");
    assert!(matches!(outcome, SendOutcome::Dispatched), "{outcome:?}");
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
}

#[test]
fn session_abandon_releases_barrier_with_recorded_transition() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-session-abandon");
    let stub = start_stub(vec![
        shell_reply("echo hi"),
        sse_reply("first answer"),
        sse_reply("second answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let mock = Arc::new(MockExecutor::new());
    mock.script_result(gev_ai::exec::ExecResult::new(
        ExecutionId(0),
        ExecOutcome::Exited(0),
    ));
    mock.mint_custody_in_phase(CustodyPhase::Failed);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("attach scope");
    session.attach_executor(mock.clone()).expect("attach mock");
    let doc = StubDoc;

    run_one_shell_turn(&mut session, &cfg, &doc, "run it");
    match send_question(&mut session, &cfg, "again") {
        SendOutcome::Refused(Refusal::ExecutionActive) => {}
        other => panic!("expected ExecutionActive refusal, got {other:?}"),
    }
    // Explicit abandonment: recorded terminal transition, the
    // report states resources are NOT reclaimed, and only then
    // does the barrier release.
    let report = session.abandon_custody().expect("abandonment report");
    assert_eq!(report.phase, CustodyPhase::Abandoned);
    assert!(report.resources_not_reclaimed);
    let outcome = send_question(&mut session, &cfg, "again");
    assert!(matches!(outcome, SendOutcome::Dispatched), "{outcome:?}");
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
}

#[test]
fn session_barrier_with_real_executor_holds_until_registry_reclaims() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("se2a3-session-real");
    let stub = start_stub(vec![
        shell_reply("exit 0"),
        sse_reply("first answer"),
        sse_reply("second answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let executor = Arc::new(UnixShellExecutor::new());
    let mut session = Session::new();
    session.set_config(cfg.clone());
    // The scope's shell resolution is Session-side fixture data;
    // the real executor re-resolves from the prepared env.
    session.attach_exec_scope(stub_scope(&dir)).expect("attach scope");
    session.attach_executor(executor.clone()).expect("attach executor");
    let doc = StubDoc;

    let seam = SeamGuard::enumeration_failure();
    run_one_shell_turn(&mut session, &cfg, &doc, "run it");
    // Result delivered, turn ended, custody unresolved: held.
    match send_question(&mut session, &cfg, "again") {
        SendOutcome::Refused(Refusal::ExecutionActive) => {}
        other => panic!("expected ExecutionActive refusal, got {other:?}"),
    }
    assert!(session.custody_status().is_some());
    // Enumeration recovers; the reclaimer settles custody and
    // polling the Session releases the barrier.
    seam.off();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let _ = session.poll(&doc);
        if session.custody_status().is_none() {
            break;
        }
        assert!(Instant::now() < deadline, "custody never reclaimed");
        std::thread::sleep(Duration::from_millis(10));
    }
    let outcome = send_question(&mut session, &cfg, "again");
    assert!(matches!(outcome, SendOutcome::Dispatched), "{outcome:?}");
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
}

// =====================================================================
// SE2a.3-C1 corrections
#[test]
fn dropped_facade_without_keeper_keeps_custody_and_reclaims() {
    // Converted Probe 2: dropping the only executor facade must not
    // destroy unresolved custody. The reclaimer owns the registry core
    // until the entry resolves; no keeper clone is retained.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-b1-facade-drop");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let pid_file = dir.path().join("leader.pid");
    let command = format!("printf '%s' $$ > {}; exit 0", pid_file.display());
    let executor = UnixShellExecutor::new();
    let seam = SeamGuard::enumeration_failure();
    let result = run(&executor, &request(902, &command, &cwd, base_env()));
    assert!(matches!(result.outcome, ExecOutcome::Exited(0)), "{result:?}");
    assert!(matches!(result.cleanup, CleanupStatus::Failed(_)), "{result:?}");
    let custody_id = result.custody_id.expect("unresolved custody token");
    let before = executor.custody_status(custody_id).expect("queryable");
    assert!(!before.phase.releases_barrier(), "{before:?}");
    let leader: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    drop(executor);
    std::thread::sleep(Duration::from_millis(250));
    // Still unreaped while enumeration fails: the zombie remains our
    // child (kill(pid, 0) succeeds for a zombie).
    assert_eq!(
        unsafe { libc::kill(leader, 0) },
        0,
        "leader must remain owned while unresolved"
    );
    seam.off();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let probe = unsafe { libc::kill(leader, 0) };
        let errno = std::io::Error::last_os_error();
        if probe == -1 && errno.raw_os_error() == Some(libc::ESRCH) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "reclaimer with no keeper did not reap leader (probe={probe} errno={errno:?})"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut status: libc::c_int = 0;
    let reaped = unsafe { libc::waitpid(leader, &mut status, libc::WNOHANG) };
    assert_eq!(reaped, -1, "leader already reaped by the surviving registry");
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

#[test]
fn reserve_and_shutdown_admission_are_atomic() {
    // Converted Probe 5: a reserve that races shutdown can never insert
    // after shutdown returned Drained. Either the entry is inserted
    // before closure (shutdown reports Outstanding) or reserve refuses.
    let _g = serial();
    let mut violations = 0usize;
    for i in 0..200u64 {
        let registry = gev_ai::exec::unix::CustodyRegistry::with_capacity(8);
        let reg_a = registry.clone();
        let handle = std::thread::spawn(move || {
            reg_a.reserve(DispatchId::mint(), ExecutionId(950 + i), ExecControl::new())
        });
        std::thread::sleep(Duration::from_micros((i % 100) * 2));
        let outcome = registry.shutdown(Duration::ZERO);
        let reserved = handle.join().expect("reserve thread");
        if reserved.is_ok() && matches!(outcome, ShutdownOutcome::Drained) {
            violations += 1;
        }
        drop(reserved);
    }
    assert_eq!(
        violations, 0,
        "reserve succeeded after shutdown returned Drained"
    );
}

#[test]
fn terminal_report_retained_until_acknowledged_and_evicts_only_after() {
    // Converted Probe 4: a terminal report is not evicted under capacity
    // pressure before observation/acknowledgment.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-b8-retention");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor =
        UnixShellExecutor::with_registry(gev_ai::exec::unix::CustodyRegistry::with_capacity(1));
    let seam = SeamGuard::enumeration_failure();
    let first = run(&executor, &request(904, "exit 0", &cwd, base_env()));
    let first_id = first.custody_id.expect("unresolved token");
    seam.off();
    let reclaimed = wait_phase(
        &executor,
        first_id,
        CustodyPhase::Reclaimed,
        Duration::from_secs(15),
    );
    assert_eq!(reclaimed.phase, CustodyPhase::Reclaimed);
    assert!(executor.custody_status(first_id).is_some());

    let second_req = request(905, "exit 0", &cwd, base_env());
    let second = run(&executor, &second_req);
    assert!(matches!(second.outcome, ExecOutcome::Exited(0)), "{second:?}");
    let second_id = executor
        .custody_status_for_dispatch(second_req.dispatch_id)
        .expect("inline terminal report retained")
        .custody_id;
    assert_ne!(first_id, second_id);
    // Both reports are released but not holder-acknowledged: the
    // bounded retention cap refuses the next dispatch pre-fork rather
    // than evicting evidence (admission backpressure).
    let marker = dir.path().join("backpressure-must-not-run");
    let third = run(
        &executor,
        &request(
            906,
            &format!("touch {}", marker.display()),
            &cwd,
            base_env(),
        ),
    );
    assert!(matches!(third.outcome, ExecOutcome::SpawnFailed(_)), "{third:?}");
    assert!(!marker.exists(), "refused dispatch must not fork");
    assert!(executor.custody_status(first_id).is_some());
    assert!(executor.custody_status(second_id).is_some());
    // Acknowledging only the second report permits only that slot to be
    // evicted under capacity pressure; the unacknowledged first report
    // survives.
    executor.acknowledge_custody(second_id);
    let fourth = run(&executor, &request(907, "exit 0", &cwd, base_env()));
    assert!(matches!(fourth.outcome, ExecOutcome::Exited(0)), "{fourth:?}");
    assert!(
        executor.custody_status(first_id).is_some(),
        "unacknowledged terminal report must survive capacity pressure"
    );
    assert!(
        executor.custody_status(second_id).is_none(),
        "acknowledged released terminal report may be evicted under pressure"
    );
    // Acknowledging the first report permits its eviction on the next
    // admission.
    executor.acknowledge_custody(first_id);
    let fifth = run(&executor, &request(908, "exit 0", &cwd, base_env()));
    assert!(matches!(fifth.outcome, ExecOutcome::Exited(0)), "{fifth:?}");
    assert!(executor.custody_status(first_id).is_none());
}

#[test]
fn reclaimer_panic_quarantines_lease_and_abandon_records_not_reclaimed() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-reclaimer-panic");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let pid_file = dir.path().join("leader.pid");
    let command = format!("printf '%s' $$ > {}; exit 0", pid_file.display());
    let executor = UnixShellExecutor::new();
    let seam = SeamGuard::enumeration_failure();
    let panic_seam = SeamGuard::panic_in_reclaim();
    let result = run(&executor, &request(908, &command, &cwd, base_env()));
    assert!(matches!(result.outcome, ExecOutcome::Exited(0)), "{result:?}");
    let custody_id = result.custody_id.expect("custody token");
    let report = wait_phase(
        &executor,
        custody_id,
        CustodyPhase::Failed,
        Duration::from_secs(15),
    );
    assert!(
        report.attempts >= 2,
        "inline supervisor attempt + panicked reclaimer attempt counted: {report:?}"
    );
    assert!(report.leader_exit_known, "{report:?}");
    assert!(report.last_error.as_deref().unwrap_or("").contains("panicked"), "{report:?}");
    assert!(
        matches!(
            executor.shutdown(Duration::from_millis(50)),
            ShutdownOutcome::Outstanding(ref reports) if reports.iter().any(|r| r.custody_id == custody_id)
        ),
        "quarantined Failed entry must be Outstanding"
    );
    let leader: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(
        unsafe { libc::kill(leader, 0) },
        0,
        "quarantined lease remains unreaped/owned"
    );
    let attempts_before = report.attempts;
    let abandoned = executor
        .abandon_custody(custody_id)
        .expect("abandonment report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert_eq!(
        abandoned.attempts, attempts_before,
        "quarantined abandonment records the transition without a hidden new attempt"
    );
    assert!(matches!(
        executor.shutdown(Duration::from_secs(1)),
        ShutdownOutcome::Drained
    ));
    drop(panic_seam);
    drop(seam);
    // Test-side reap of the deliberately unreclaimed zombie child.
    let mut status: libc::c_int = 0;
    loop {
        let r = unsafe { libc::waitpid(leader, &mut status, libc::WNOHANG) };
        if r == leader || (r == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn abandon_still_supervised_entry_cancels_and_records_abandoned() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-abandon-running");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = Arc::new(UnixShellExecutor::new());
    let seam = SeamGuard::enumeration_failure();
    let req = request(909, "sleep 60", &cwd, base_env());
    let runner = {
        let executor = executor.clone();
        std::thread::spawn(move || {
            executor.execute(req, ExecControl::new(), Arc::new(NullSink))
        })
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let custody_id = loop {
        if let Some(report) = executor.outstanding_custody().into_iter().next() {
            break report.custody_id;
        }
        assert!(Instant::now() < deadline, "running entry never appeared");
        std::thread::sleep(Duration::from_millis(5));
    };
    let report = executor
        .abandon_custody(custody_id)
        .expect("abandonment report");
    assert_eq!(report.phase, CustodyPhase::Abandoned, "{report:?}");
    assert!(report.resources_not_reclaimed, "{report:?}");
    assert!(report.attempts >= 2, "{report:?}");
    let result = runner.join().expect("execution thread");
    assert!(matches!(result.cleanup, CleanupStatus::Failed(_)), "{result:?}");
    seam.off();
}

struct PanicAfterReal {
    inner: Arc<UnixShellExecutor>,
}

impl ShellExecutor for PanicAfterReal {
    fn execute(
        &self,
        req: PreparedExecRequest,
        control: ExecControl,
        sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        let result = self.inner.execute(req, control, sink);
        let custody = result.custody_id;
        panic!("injected executor panic after unresolved result (custody={custody:?})");
    }
    fn custody_status(&self, id: CustodyId) -> Option<CustodyReport> {
        self.inner.custody_status(id)
    }
    fn outstanding_custody(&self) -> Vec<CustodyReport> {
        self.inner.outstanding_custody()
    }
    fn shutdown(&self, deadline: Duration) -> ShutdownOutcome {
        self.inner.shutdown(deadline)
    }
    fn abandon_custody(&self, id: CustodyId) -> Option<CustodyReport> {
        self.inner.abandon_custody(id)
    }
}

#[test]
fn session_panic_after_unresolved_result_keeps_barrier() {
    // Converted Probe 6: a Session worker panic after the real executor
    // produced unresolved custody must recover the entry by its
    // globally unique dispatch identity and keep the barrier held.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-b5-session-panic");
    let stub = start_stub(vec![
        shell_reply("exit 0"),
        sse_reply("first answer"),
        sse_reply("second answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let inner = Arc::new(UnixShellExecutor::new());
    let keeper = inner.clone();
    let wrapper: Arc<dyn ShellExecutor> = Arc::new(PanicAfterReal { inner });
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("attach scope");
    session.attach_executor(wrapper).expect("attach wrapper");
    let doc = StubDoc;
    let seam = SeamGuard::enumeration_failure();
    run_one_shell_turn(&mut session, &cfg, &doc, "run it");
    let outstanding = keeper.outstanding_custody();
    assert!(!outstanding.is_empty(), "registry entry preserved: {outstanding:?}");
    let reported = session.custody_status().expect("Session recovered custody report");
    assert!(!reported.phase.releases_barrier(), "{reported:?}");
    assert!(session
        .outstanding_custody()
        .iter()
        .any(|r| r.custody_id == outstanding[0].custody_id));
    match send_question(&mut session, &cfg, "again") {
        SendOutcome::Refused(Refusal::ExecutionActive) => {}
        other => panic!("barrier released while registry custody unresolved: {other:?}"),
    }
    seam.off();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let _ = session.poll(&doc);
        if session.custody_status().is_none() {
            break;
        }
        assert!(Instant::now() < deadline, "custody never observed reclaimed");
        std::thread::sleep(Duration::from_millis(10));
    }
    let next = send_question(&mut session, &cfg, "again");
    assert!(matches!(next, SendOutcome::Dispatched), "{next:?}");
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
}

#[test]
fn registered_supervisor_panic_preserves_custody_and_barrier() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-supervisor-panic");
    let stub = start_stub(vec![
        shell_reply("exit 0"),
        sse_reply("first answer"),
        sse_reply("second answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let executor = Arc::new(UnixShellExecutor::new());
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("attach scope");
    session.attach_executor(executor.clone()).expect("attach executor");
    let doc = StubDoc;
    let enum_seam = SeamGuard::enumeration_failure();
    let panic_seam = SeamGuard::panic_in_supervisor();
    run_one_shell_turn(&mut session, &cfg, &doc, "run it");
    assert!(
        !executor.outstanding_custody().is_empty(),
        "supervisor panic must settle/transfer custody into the registry"
    );
    let reported = session.custody_status().expect("recovered custody report");
    assert!(!reported.phase.releases_barrier(), "{reported:?}");
    match send_question(&mut session, &cfg, "again") {
        SendOutcome::Refused(Refusal::ExecutionActive) => {}
        other => panic!("barrier released after supervisor panic: {other:?}"),
    }
    drop(panic_seam);
    enum_seam.off();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let _ = session.poll(&doc);
        if session.custody_status().is_none() {
            break;
        }
        assert!(Instant::now() < deadline, "custody never reclaimed");
        std::thread::sleep(Duration::from_millis(10));
    }
    let next = send_question(&mut session, &cfg, "again");
    assert!(matches!(next, SendOutcome::Dispatched), "{next:?}");
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
}

#[test]
fn transferred_custody_is_observable_and_abandonable_through_session() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-transferred-abandon");
    let marker = dir.path().join("started");
    let command = format!("touch {}; sleep 0.5; exit 0", marker.display());
    let stub = start_stub(vec![
        shell_reply(&command),
        sse_reply("final answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let executor = Arc::new(UnixShellExecutor::new());
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("attach scope");
    session.attach_executor(executor.clone()).expect("attach executor");
    let doc = StubDoc;
    let seam = SeamGuard::enumeration_failure();
    assert!(matches!(
        send_question(&mut session, &cfg, "run it"),
        SendOutcome::Dispatched
    ));
    let outcomes = drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::ApprovalRequested { .. }))
    });
    let id = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ApprovalRequested { execution_id, .. } => Some(*execution_id),
            _ => None,
        })
        .expect("approval");
    assert!(session.approve(id));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "command never started");
        std::thread::sleep(Duration::from_millis(5));
    }
    session.reset();
    let deadline = Instant::now() + Duration::from_secs(15);
    let report = loop {
        let _ = session.poll(&doc);
        if let Some(report) = session.custody_status() {
            break report;
        }
        assert!(Instant::now() < deadline, "transferred custody never became observable");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(!report.phase.releases_barrier(), "{report:?}");
    assert!(session
        .outstanding_custody()
        .iter()
        .any(|r| r.custody_id == report.custody_id));
    match send_question(&mut session, &cfg, "again") {
        SendOutcome::Refused(Refusal::ExecutionActive) => {}
        other => panic!("expected ExecutionActive refusal, got {other:?}"),
    }
    let abandoned = session
        .abandon_custody()
        .expect("transferred custody abandonment report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    let next = send_question(&mut session, &cfg, "again");
    assert!(matches!(next, SendOutcome::Dispatched), "{next:?}");
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
    seam.off();
}

#[cfg(target_os = "linux")]
#[test]
fn reclaimer_thread_exits_after_facade_drop_and_drain() {
    fn thread_count() -> usize {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|text| {
                text.lines()
                    .find_map(|line| line.strip_prefix("Threads:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
            })
            .unwrap_or(0)
    }
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-thread-baseline");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let baseline = thread_count();
    {
        let executor = UnixShellExecutor::new();
        let seam = SeamGuard::enumeration_failure();
        let result = run(&executor, &request(913, "exit 0", &cwd, base_env()));
        let custody_id = result.custody_id.expect("token");
        seam.off();
        wait_phase(
            &executor,
            custody_id,
            CustodyPhase::Reclaimed,
            Duration::from_secs(15),
        );
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if thread_count() <= baseline {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "reclaimer thread did not exit after facade drop and drain ({} > {})",
            thread_count(),
            baseline
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn lease_transfer_failure_quarantines_without_hidden_drop_cleanup() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-b9-transfer-fail");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let pid_file = dir.path().join("leader.pid");
    let command = format!("printf '%s' $$ > {}; exit 0", pid_file.display());
    let executor = UnixShellExecutor::new();
    let enum_seam = SeamGuard::enumeration_failure();
    let transfer_seam = SeamGuard::fail_lease_transfer();
    let result = run(&executor, &request(914, &command, &cwd, base_env()));
    assert!(matches!(result.outcome, ExecOutcome::Exited(0)), "{result:?}");
    let failure = result.cleanup.failure().expect("structured failure");
    assert_eq!(failure.phase, CustodyPhase::Unresolved, "{failure:?}");
    let custody_id = result.custody_id.expect("custody token");
    let report = executor.custody_status(custody_id).expect("queryable");
    assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
    assert!(
        report
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("transfer"),
        "{report:?}"
    );
    assert_eq!(
        report.attempts, 1,
        "transfer failure does not run a hidden second cleanup attempt: {report:?}"
    );
    let leader: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    drop(transfer_seam);
    enum_seam.off();
    // If the old hidden Drop/untracked-thread path ran, it would now
    // reap this quarantined zombie. The fixed path keeps it unreaped
    // until an explicit cleanup/abandonment.
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(
        unsafe { libc::kill(leader, 0) },
        0,
        "quarantined lease must stay unreaped: no hidden Drop cleanup/thread"
    );
    let still = executor.custody_status(custody_id).expect("still queryable");
    assert_eq!(still.phase, CustodyPhase::Failed, "{still:?}");
    assert_eq!(still.attempts, 1, "{still:?}");
    let abandoned = executor
        .abandon_custody(custody_id)
        .expect("abandonment report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed);
    assert_eq!(abandoned.attempts, 1, "abandonment is not another attempt");
    // Test-side reap of the deliberately unreclaimed zombie child.
    let mut status: libc::c_int = 0;
    loop {
        let r = unsafe { libc::waitpid(leader, &mut status, libc::WNOHANG) };
        if r == leader
            || (r == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn repeated_unresolved_transfers_do_not_leave_cleaning_phase_stuck() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-b10-transfer-order");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    for i in 0..5u64 {
        let seam = SeamGuard::enumeration_failure();
        let result = run(&executor, &request(920 + i, "exit 0", &cwd, base_env()));
        let custody_id = result.custody_id.expect("custody token");
        seam.off();
        let report = wait_phase(
            &executor,
            custody_id,
            CustodyPhase::Reclaimed,
            Duration::from_secs(15),
        );
        assert_eq!(report.phase, CustodyPhase::Reclaimed, "{report:?}");
        assert!(report.attempts >= 2, "{report:?}");
        assert!(report.leader_exit_known, "{report:?}");
    }
    assert!(matches!(
        executor.shutdown(Duration::from_secs(5)),
        ShutdownOutcome::Drained
    ));
}

// SE2a.3-C1 checkpoint C regressions

#[cfg(target_os = "linux")]
#[test]
fn grace_window_foreign_reap_stops_before_kill() {
    // Converted Probe 9: a foreign reap during the TERM grace window
    // must stop signalling before SIGKILL; the TERM-ignoring member
    // survives because ownership loss was observed at revalidation.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-b4-grace-reap");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let leader_file = dir.path().join("leader.pid");
    let member_file = dir.path().join("member.pid");
    let command = format!(
        "printf '%s' $$ > {}; (trap '' TERM; exec sleep 60) & echo $! > {}; exit 0",
        leader_file.display(),
        member_file.display()
    );
    let executor = Arc::new(UnixShellExecutor::new());
    let req = request(903, &command, &cwd, base_env());
    let runner = {
        let executor = executor.clone();
        std::thread::spawn(move || run(&executor, &req))
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let parse_pid = |path: &Path| -> Option<i32> {
        std::fs::read_to_string(path).ok()?.trim().parse().ok()
    };
    let leader_pid = loop {
        if let Some(pid) = parse_pid(&leader_file) {
            break pid;
        }
        assert!(Instant::now() < deadline, "leader pid never written");
        std::thread::sleep(Duration::from_millis(2));
    };
    let member_pid = loop {
        if let Some(pid) = parse_pid(&member_file) {
            break pid;
        }
        assert!(Instant::now() < deadline, "member pid never written");
        std::thread::sleep(Duration::from_millis(2));
    };
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                leader_pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        assert_eq!(rc, 0, "waitid observe");
        if unsafe { info.si_pid() } == leader_pid {
            break;
        }
        assert!(Instant::now() < deadline, "leader never exited");
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(300));
    let mut status: libc::c_int = 0;
    let reaped = unsafe { libc::waitpid(leader_pid, &mut status, libc::WNOHANG) };
    assert_eq!(reaped, leader_pid, "foreign reap must succeed");
    let result = runner.join().expect("execution thread");
    assert!(matches!(result.cleanup, CleanupStatus::Failed(_)), "{result:?}");
    let report = result
        .custody_id
        .and_then(|id| executor.custody_status(id))
        .expect("custody report");
    assert_eq!(report.phase, CustodyPhase::OwnershipLost, "{report:?}");
    assert!(
        report.leader_exit_known,
        "leader exit was observed before the foreign reap: {report:?}"
    );
    assert_eq!(
        unsafe { libc::kill(member_pid, 0) },
        0,
        "no SIGKILL may be sent after ownership loss during grace"
    );
    unsafe {
        libc::kill(member_pid, libc::SIGKILL);
    }
}

// SE2a.3-C1 checkpoint D regressions

#[test]
fn dispatch_keyed_progress_mailboxes_isolate_same_execution_id() {
    // Converted Probe 3: two dispatches with the same Session-local
    // ExecutionId must not collide when sharing one executor.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-b7-mailbox");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = Arc::new(UnixShellExecutor::new());
    let req_a = request(
        903,
        "printf 'A1\\n'; printf '%*s' 4096 '' | tr ' ' x; sleep 0.25; printf 'A2\\n'",
        &cwd,
        base_env(),
    );
    let req_b = request(
        903,
        "printf 'B1\\n'; printf '%*s' 4096 '' | tr ' ' y; sleep 0.4; printf '%*s' 4096 '' | tr ' ' z; printf 'B2\\n'; sleep 0.5",
        &cwd,
        base_env(),
    );
    let dispatch_a = req_a.dispatch_id;
    let dispatch_b = req_b.dispatch_id;
    assert_ne!(dispatch_a, dispatch_b);
    let ea = executor.clone();
    let a = std::thread::spawn(move || ea.execute(req_a, ExecControl::new(), Arc::new(NullSink)));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut a_snaps = Vec::new();
    while a_snaps.is_empty() {
        if let Some(snap) = executor.take_progress(dispatch_a) {
            a_snaps.push(snap.text);
        }
        assert!(Instant::now() < deadline, "A snapshot never seen");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(a_snaps.iter().any(|t| t.contains("A1")));
    assert!(!a_snaps.iter().any(|t| t.contains("B1")));

    let eb = executor.clone();
    let b = std::thread::spawn(move || eb.execute(req_b, ExecControl::new(), Arc::new(NullSink)));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut b_snaps = Vec::new();
    while b_snaps.is_empty() {
        if let Some(snap) = executor.take_progress(dispatch_b) {
            b_snaps.push(snap);
        }
        assert!(Instant::now() < deadline, "B snapshot never seen");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(b_snaps.iter().any(|s| s.text.contains("B1")));
    assert!(!b_snaps.iter().any(|s| s.text.contains("A1")));
    let b_first_observed = b_snaps[0].observed_bytes;

    let ra = a.join().unwrap();
    assert!(matches!(ra.outcome, ExecOutcome::Exited(0)), "{ra:?}");
    // A's completion must not delete B's mailbox even though both used
    // ExecutionId(903).
    std::thread::sleep(Duration::from_millis(450));
    let b_after = loop {
        if let Some(snap) = executor.take_progress(dispatch_b) {
            break Some(snap);
        }
        if b.is_finished() {
            break executor.take_progress(dispatch_b);
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let snap = b_after.expect("B mailbox survives A completion");
    assert!(
        snap.observed_bytes > b_first_observed,
        "B progressed after A completed: first={b_first_observed} after={} text={}",
        snap.observed_bytes,
        &snap.text[..snap.text.len().min(120)]
    );
    assert!(!snap.text.contains("A1"));
    let rb = b.join().unwrap();
    assert!(matches!(rb.outcome, ExecOutcome::Exited(0)), "{rb:?}");
}

#[test]
fn snapshot_emission_is_throttled() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-throttle");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = Arc::new(UnixShellExecutor::new());

    // Burst: count throttle decisions directly (not just coalesced
    // mailbox observations) so an unthrottled implementation cannot
    // pass by overwriting the single-slot mailbox between polls.
    test_seams::PROGRESS_SNAPSHOTS_PUBLISHED.store(0, std::sync::atomic::Ordering::SeqCst);
    let req_burst = request(910, "printf '%*s' 200000 '' | tr ' ' x", &cwd, base_env());
    let dispatch_burst = req_burst.dispatch_id;
    let runner = {
        let executor = executor.clone();
        std::thread::spawn(move || executor.execute(req_burst, ExecControl::new(), Arc::new(NullSink)))
    };
    let mut burst_snaps = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !runner.is_finished() {
        if let Some(snap) = executor.take_progress(dispatch_burst) {
            burst_snaps.push(snap);
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    let _ = runner.join().unwrap();
    while let Some(snap) = executor.take_progress(dispatch_burst) {
        burst_snaps.push(snap);
    }
    assert!(
        burst_snaps.len() <= 3,
        "burst output must be throttled, got {} snapshots",
        burst_snaps.len()
    );
    if let Some(first) = burst_snaps.first() {
        assert!(first.observed_bytes >= 4096, "{first:?}");
    }
    let burst_published =
        test_seams::PROGRESS_SNAPSHOTS_PUBLISHED.load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        (1..=4).contains(&burst_published),
        "200000-byte burst must publish only throttled snapshots, got {burst_published}"
    );

    // Two bursts separated by >100 ms: a first snapshot at >=4 KiB and a
    // second after the interval with >=4 KiB new output.
    test_seams::PROGRESS_SNAPSHOTS_PUBLISHED.store(0, std::sync::atomic::Ordering::SeqCst);
    let req_paced = request(
        911,
        "printf '%*s' 4096 '' | tr ' ' x; sleep 0.3; printf '%*s' 4096 '' | tr ' ' y; sleep 0.3",
        &cwd,
        base_env(),
    );
    let dispatch_paced = req_paced.dispatch_id;
    let runner = {
        let executor = executor.clone();
        std::thread::spawn(move || executor.execute(req_paced, ExecControl::new(), Arc::new(NullSink)))
    };
    let mut paced = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !runner.is_finished() {
        if let Some(snap) = executor.take_progress(dispatch_paced) {
            paced.push(snap);
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = runner.join().unwrap();
    while let Some(snap) = executor.take_progress(dispatch_paced) {
        paced.push(snap);
    }
    assert!(
        paced.len() >= 2 && paced.len() <= 3,
        "paced bursts produce one snapshot per >=100 ms / >=4 KiB step: {}",
        paced.len()
    );
    assert!(
        paced.last().is_some_and(|s| s.text.contains('y')),
        "later snapshot sees new output"
    );
    let paced_published =
        test_seams::PROGRESS_SNAPSHOTS_PUBLISHED.load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        (2..=3).contains(&paced_published),
        "paced 4 KiB bursts publish one snapshot per interval, got {paced_published}"
    );
}

#[test]
fn failed_cleanup_is_structured_attempt_counted_and_pid_free() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-structured-failure");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let pid_file = dir.path().join("leader.pid");
    let command = format!("printf '%s' $$ > {}; exit 0", pid_file.display());
    let seam = SeamGuard::enumeration_failure();
    let result = run(&executor, &request(912, &command, &cwd, base_env()));
    let failure = result
        .cleanup
        .failure()
        .expect("structured CleanupFailure payload");
    let leader_pid = std::fs::read_to_string(&pid_file)
        .expect("leader pid marker")
        .trim()
        .to_string();
    assert_eq!(failure.phase, CustodyPhase::Unresolved, "{failure:?}");
    assert!(failure.leader_exit_known, "exit was observed before cleanup: {failure:?}");
    assert_eq!(failure.live_members, None, "enumeration failed: {failure:?}");
    assert_eq!(failure.attempts, 1, "one inline cleanup attempt: {failure:?}");
    assert!(failure.resources_not_reclaimed, "{failure:?}");
    assert!(
        !failure.reason.contains(&leader_pid),
        "failure reason must not contain the OS pid {leader_pid}: {}",
        failure.reason
    );
    let lower = failure.reason.to_ascii_lowercase();
    assert!(
        !lower.contains("pid ") && !lower.contains("pid=") && !lower.contains("pid:"),
        "failure reason must stay PID-free: {}",
        failure.reason
    );
    let custody_id = result.custody_id.expect("custody token");
    let report = wait_phase(
        &executor,
        custody_id,
        CustodyPhase::Unresolved,
        Duration::from_secs(15),
    );
    assert!(report.attempts >= 2, "inline attempt plus reclaimer attempt: {report:?}");
    seam.off();
    let report = wait_phase(
        &executor,
        custody_id,
        CustodyPhase::Reclaimed,
        Duration::from_secs(15),
    );
    assert!(report.attempts >= 2, "{report:?}");
}

#[test]
fn host_summary_carries_stream_completeness_and_lower_bound_wording() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-host-stream");
    let stub = start_stub(vec![
        shell_reply("printf long"),
        sse_reply("answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let mock = Arc::new(MockExecutor::new());
    let mut result = ExecResult::new(ExecutionId(0), ExecOutcome::Exited(0));
    result.output = gev_ai::exec::OutputExcerpt {
        text: "HEAD...TAIL".to_string(),
        raw_bytes_observed: 1000,
        sanitised_bytes_produced: 100,
        retained_bytes: 11,
        omitted_bytes: 89,
        sanitised_lines_produced: 20,
        retained_lines: 1,
        omitted_lines: 19,
        capture: gev_ai::exec::CaptureStatus::Truncated,
        boundary_safe_redaction: false,
    };
    result.stream = Some(StreamCaptureReport {
        drain_handed_bytes: 12,
        drain_discarded_observed_bytes: 3,
        eof_reached: false,
        stop: StreamStop::Deadline,
        unobserved_remaining_possible: true,
        complete: false,
    });
    let expected_stream = result.stream;
    mock.script_result(result);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("attach scope");
    session.attach_executor(mock).expect("attach mock");
    let doc = StubDoc;
    assert!(matches!(
        send_question(&mut session, &cfg, "run it"),
        SendOutcome::Dispatched
    ));
    let outcomes = drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::ApprovalRequested { .. }))
    });
    let id = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ApprovalRequested { execution_id, .. } => Some(*execution_id),
            _ => None,
        })
        .expect("approval");
    assert!(session.approve(id));
    let outcomes = drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
    let summary = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ExecutionCompleted { result, .. } => Some(result),
            _ => None,
        })
        .expect("completion summary");
    assert_eq!(summary.stream, expected_stream, "{summary:?}");
    let obs: Vec<String> = session
        .history()
        .iter()
        .filter(|m| m.content.starts_with("[gev executed:"))
        .map(|m| m.content.clone())
        .collect();
    assert_eq!(obs.len(), 1, "{obs:?}");
    assert!(
        obs[0].contains("at least 1000 raw bytes observed (lower bound; stream capture incomplete)"),
        "{}",
        obs[0]
    );
    assert!(obs[0].contains("stream stop deadline"), "{}", obs[0]);
    assert!(obs[0].contains("[output capture incomplete"), "{}", obs[0]);
}

struct ThreadRecordingSink {
    thread: Mutex<Option<std::thread::ThreadId>>,
    snapshots: Mutex<Vec<String>>,
}

impl ExecutionSink for ThreadRecordingSink {
    fn progress(&self, snapshot: &OutputSnapshot) {
        *self.thread.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(std::thread::current().id());
        self.snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(snapshot.text.clone());
    }
}

#[test]
fn mock_progress_is_forwarded_on_poll_thread_not_worker_thread() {
    // Converted Probe 7: Session hands a MailboxSink to every executor
    // including the mock; host sink code runs only on poll's thread.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c1-b12-mock-mailbox");
    let stub = start_stub(vec![
        shell_reply("echo hi"),
        sse_reply("answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let mock = Arc::new(MockExecutor::new());
    mock.script_result(ExecResult::new(ExecutionId(0), ExecOutcome::Exited(0)));
    mock.script_progress(OutputSnapshot {
        text: "mock-progress".to_string(),
        observed_bytes: 13,
        observed_lines: 1,
        truncated: false,
        boundary_safe_redaction: true,
    });
    let sink = Arc::new(ThreadRecordingSink {
        thread: Mutex::new(None),
        snapshots: Mutex::new(Vec::new()),
    });
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("attach scope");
    session.attach_executor(mock).expect("attach mock");
    session
        .attach_execution_sink(sink.clone())
        .expect("attach sink");
    let doc = StubDoc;
    let main_thread = std::thread::current().id();
    run_one_shell_turn(&mut session, &cfg, &doc, "run it");
    let sink_thread = sink.thread.lock().unwrap().expect("sink called");
    let snapshots = sink.snapshots.lock().unwrap().clone();
    assert_eq!(snapshots, vec!["mock-progress".to_string()]);
    assert_eq!(
        sink_thread, main_thread,
        "host sink must run on the poll thread, never the worker thread"
    );
}

#[test]
fn attach_operations_refuse_while_active_or_custody_held() {
    let _g = serial();
    // Live execution refusal (and no mutation).
    let dir = gev_ai::temp::TestDir::new("c1-b13-live");
    let stub = start_stub(vec![
        shell_reply("echo hi"),
        sse_reply("answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let mock = Arc::new(MockExecutor::new());
    mock.set_blocking_until_cancelled();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    let scope = stub_scope(&dir);
    session.attach_exec_scope(scope.clone()).expect("attach scope");
    session.attach_executor(mock.clone()).expect("attach mock");
    let doc = StubDoc;
    assert!(matches!(
        send_question(&mut session, &cfg, "go"),
        SendOutcome::Dispatched
    ));
    let outcomes = drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::ApprovalRequested { .. }))
    });
    let id = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ApprovalRequested { execution_id, .. } => Some(*execution_id),
            _ => None,
        })
        .expect("approval");
    // While pending approval, replacement is still allowed (the
    // approved executor/scope are pinned).
    let replacement = Arc::new(MockExecutor::new());
    assert!(session.attach_executor(replacement.clone()).is_ok());
    assert!(session.attach_exec_scope(scope.clone()).is_ok());
    assert!(session
        .attach_execution_sink(Arc::new(NullSink))
        .is_ok());
    assert!(session.approve(id));
    let deadline = Instant::now() + Duration::from_secs(5);
    while mock.calls() == 0 {
        assert!(Instant::now() < deadline, "mock never entered execute");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        session.attach_executor(replacement.clone()),
        Err(LoggerAttachRefusal::ExecutionActive)
    );
    assert_eq!(
        session.attach_exec_scope(scope.clone()),
        Err(LoggerAttachRefusal::ExecutionActive)
    );
    assert_eq!(
        session.attach_execution_sink(Arc::new(NullSink)),
        Err(LoggerAttachRefusal::ExecutionActive)
    );
    assert!(session.cancel_execution(id));
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });

    // Custody-held refusal.
    let dir2 = gev_ai::temp::TestDir::new("c1-b13-custody");
    let stub2 = start_stub(vec![
        shell_reply("echo hi"),
        sse_reply("answer"),
    ]);
    let cfg2 = stub_config(&dir2, &stub2);
    let mock2 = Arc::new(MockExecutor::new());
    mock2.script_result(ExecResult::new(ExecutionId(0), ExecOutcome::Exited(0)));
    mock2.mint_custody_in_phase(CustodyPhase::Failed);
    let mut session2 = Session::new();
    session2.set_config(cfg2.clone());
    session2
        .attach_exec_scope(stub_scope(&dir2))
        .expect("attach scope");
    session2.attach_executor(mock2.clone()).expect("attach mock");
    run_one_shell_turn(&mut session2, &cfg2, &StubDoc, "run it");
    assert_eq!(
        session2.attach_executor(Arc::new(MockExecutor::new())),
        Err(LoggerAttachRefusal::CustodyOutstanding)
    );
    assert_eq!(
        session2.attach_exec_scope(stub_scope(&dir2)),
        Err(LoggerAttachRefusal::CustodyOutstanding)
    );
    assert_eq!(
        session2.attach_execution_sink(Arc::new(NullSink)),
        Err(LoggerAttachRefusal::CustodyOutstanding)
    );
    let report = session2.abandon_custody().expect("abandonment report");
    assert_eq!(report.phase, CustodyPhase::Abandoned);
    assert!(session2.attach_executor(Arc::new(MockExecutor::new())).is_ok());
}

// =====================================================================
// SE2a.3-C2 targeted corrections (Hana P1-P7, associated fixes)

#[test]
fn watch_ack_then_evict_does_not_resurrect_session_barrier() {
    // Converted P1 at capacity 1: a released custody watch whose
    // acknowledged report is later evicted must stay released.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c2-p1-watch-evict");
    let marker = dir.path().join("started");
    let command = format!("touch {}; sleep 0.5; exit 0", marker.display());
    let stub = start_stub(vec![
        shell_reply(&command),
        sse_reply("final answer"),
        sse_reply("later"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let executor = Arc::new(UnixShellExecutor::with_registry(
        gev_ai::exec::unix::CustodyRegistry::with_capacity(1),
    ));
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("scope");
    session.attach_executor(executor.clone()).expect("executor");
    let doc = StubDoc;
    let seam = SeamGuard::enumeration_failure();
    assert!(matches!(
        send_question(&mut session, &cfg, "run it"),
        SendOutcome::Dispatched
    ));
    let outcomes = drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::ApprovalRequested { .. }))
    });
    let id = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ApprovalRequested { execution_id, .. } => Some(*execution_id),
            _ => None,
        })
        .expect("approval");
    assert!(session.approve(id));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "command never started");
        std::thread::sleep(Duration::from_millis(5));
    }
    session.reset();
    let deadline = Instant::now() + Duration::from_secs(15);
    let report = loop {
        let _ = session.poll(&doc);
        if let Some(report) = session.custody_status() {
            break report;
        }
        assert!(Instant::now() < deadline, "transferred custody never observable");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(!report.phase.releases_barrier(), "{report:?}");
    let abandoned = session.abandon_custody().expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    let abandoned_id = abandoned.custody_id;
    seam.off();
    // First consultation after abandonment acknowledges the released
    // report via the watch and releases the Session barrier.
    let next = send_question(&mut session, &cfg, "again");
    assert!(matches!(next, SendOutcome::Dispatched), "{next:?}");
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
    // Capacity pressure: filler dispatches evict the acknowledged
    // abandoned report; unacknowledged fillers then hit pre-fork
    // admission backpressure (bounded retention).
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let mut refused = 0usize;
    for i in 0..4u64 {
        let r = run(&executor, &request(100 + i, "exit 0", &cwd, base_env()));
        if matches!(r.outcome, ExecOutcome::SpawnFailed(_)) {
            refused += 1;
        }
    }
    assert!(
        refused >= 1,
        "unacknowledged filler reports must hit bounded admission backpressure"
    );
    assert!(executor.custody_status(abandoned_id).is_none());
    assert!(session.custody_status().is_none());
    assert!(session.abandon_custody().is_none());
    let later = send_question(&mut session, &cfg, "later");
    assert!(
        matches!(later, SendOutcome::Dispatched),
        "barrier resurrected after ack+evict: {later:?}"
    );
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
}

#[test]
fn early_ack_while_unresolved_does_not_make_abandoned_report_evictable() {
    // Converted Hana X1: early acknowledgment while custody is not
    // barrier-releasing is ignored; only acknowledgment of the
    // recorded Abandoned report permits its slot to be evicted.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c2-x1-early-ack");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::with_registry(
        gev_ai::exec::unix::CustodyRegistry::with_capacity(1),
    );
    let seam = SeamGuard::enumeration_failure();
    let result = run(&executor, &request(301, "exit 0", &cwd, base_env()));
    let id = result.custody_id.expect("token");
    let before = executor.custody_status(id).expect("custody report");
    assert!(
        !before.phase.releases_barrier(),
        "early ack probe needs a non-releasing phase: {before:?}"
    );
    executor.acknowledge_custody(id);
    let abandoned = executor.abandon_custody(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    seam.off();
    for i in 0..4u64 {
        let req = request(310 + i, "exit 0", &cwd, base_env());
        let r = run(&executor, &req);
        assert!(matches!(r.outcome, ExecOutcome::Exited(0)), "{r:?}");
        if let Some(report) = executor.custody_status_for_dispatch(req.dispatch_id) {
            if report.phase.releases_barrier() {
                executor.acknowledge_custody(report.custody_id);
            }
        }
    }
    assert!(
        executor.custody_status(id).is_some(),
        "early acknowledgment must not make the later Abandoned report evictable"
    );
    // Acknowledging the releasing report now permits its eviction.
    executor.acknowledge_custody(id);
    let _ = run(&executor, &request(320, "exit 0", &cwd, base_env()));
    assert!(
        executor.custody_status(id).is_none(),
        "barrier-releasing acknowledgment permits eviction under pressure"
    );
}

#[test]
fn abandoned_report_retained_until_holder_acknowledges() {
    // Converted P6 at capacity 1: producer-side abandonment does not
    // mark the recovery report holder-observed.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c2-p6-abandon-retain");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::with_registry(
        gev_ai::exec::unix::CustodyRegistry::with_capacity(1),
    );
    let seam = SeamGuard::enumeration_failure();
    let result = run(&executor, &request(203, "exit 0", &cwd, base_env()));
    let id = result.custody_id.expect("token");
    let abandoned = executor.abandon_custody(id).expect("abandon");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    seam.off();
    let mut refused = 0usize;
    for i in 0..4u64 {
        let r = run(&executor, &request(210 + i, "exit 0", &cwd, base_env()));
        if matches!(r.outcome, ExecOutcome::SpawnFailed(_)) {
            refused += 1;
        }
    }
    assert!(
        refused >= 1,
        "unacknowledged abandoned report must apply admission backpressure"
    );
    assert!(
        executor.custody_status(id).is_some(),
        "abandoned report evicted before holder observation/ack"
    );
    // Explicit acknowledgment permits its slot to be evicted later.
    executor.acknowledge_custody(id);
    let _ = run(&executor, &request(220, "exit 0", &cwd, base_env()));
    assert!(executor.custody_status(id).is_none());
}

#[test]
fn panic_after_reclaimed_recovery_evidence_retained_until_ack() {
    // Converted P7 at capacity 1: inline reclamation does not mark the
    // recovery-bearing report holder-observed.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c2-p7-panic-reclaimed");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = Arc::new(UnixShellExecutor::with_registry(
        gev_ai::exec::unix::CustodyRegistry::with_capacity(1),
    ));
    let seam = SeamGuard::panic_in_supervisor();
    let req = request(221, "exit 0", &cwd, base_env());
    let dispatch = req.dispatch_id;
    let ex = executor.clone();
    let joined = std::thread::spawn(move || {
        ex.execute(req, ExecControl::new(), Arc::new(NullSink))
    })
    .join();
    drop(seam);
    assert!(joined.is_err(), "injected supervisor panic propagated");
    let report = executor
        .custody_status_for_dispatch(dispatch)
        .expect("reclaimed recovery report retained");
    assert_eq!(report.phase, CustodyPhase::Reclaimed, "{report:?}");
    assert!(!report.resources_not_reclaimed, "{report:?}");
    let report_id = report.custody_id;
    let mut refused = 0usize;
    for i in 0..4u64 {
        let r = run(&executor, &request(230 + i, "exit 0", &cwd, base_env()));
        if matches!(r.outcome, ExecOutcome::SpawnFailed(_)) {
            refused += 1;
        }
    }
    assert!(
        refused >= 1,
        "unobserved recovery evidence must apply admission backpressure"
    );
    assert!(
        executor.custody_status_for_dispatch(dispatch).is_some(),
        "recovery evidence evicted before Session could observe it"
    );
    executor.acknowledge_custody(report_id);
    let _ = run(&executor, &request(240, "exit 0", &cwd, base_env()));
    assert!(executor.custody_status_for_dispatch(dispatch).is_none());
}

#[test]
fn transient_enumeration_failure_settles_reclaimed_with_historical_error() {
    // Converted P4: once group settlement and leader reap are
    // confirmed, the final resource status is Complete/Reclaimed and
    // the transient error is kept only as historical detail.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c2-p4-transient");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let executor = UnixShellExecutor::new();
    let seam = SeamGuard::enumeration_failure();
    let disarmer = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        test_seams::FAIL_GROUP_ENUMERATION.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    let req = request(202, "(trap '' TERM; exec sleep 30) & exit 0", &cwd, base_env());
    let dispatch = req.dispatch_id;
    let result = run(&executor, &req);
    let _ = disarmer.join();
    seam.off();
    assert!(matches!(result.outcome, ExecOutcome::Exited(0)), "{result:?}");
    assert_eq!(
        result.cleanup,
        CleanupStatus::Complete,
        "confirmed settlement must not be reported unreclaimed: {result:?}"
    );
    assert!(result.custody_id.is_none());
    let report = executor
        .custody_status_for_dispatch(dispatch)
        .expect("terminal report retained");
    assert_eq!(report.phase, CustodyPhase::Reclaimed, "{report:?}");
    assert!(!report.resources_not_reclaimed, "{report:?}");
    assert_eq!(report.attempts, 1, "{report:?}");
    assert!(
        report
            .last_error
            .as_deref()
            .is_some_and(|reason| reason.contains("liveness check failed")),
        "historical transient error preserved separately: {report:?}"
    );
    executor.acknowledge_custody(report.custody_id);
}

#[test]
fn shutdown_huge_deadline_does_not_overflow_or_panic() {
    // Converted P5: an unrepresentable deadline must not panic after
    // admission closed.
    let _g = serial();
    let executor = UnixShellExecutor::new();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        executor.shutdown(Duration::MAX)
    }));
    match outcome {
        Ok(ShutdownOutcome::Drained) => {}
        other => panic!("shutdown(Duration::MAX) must not panic: {other:?}"),
    }
}

struct PanicBeforeRegistration {
    dispatch: Arc<Mutex<Option<DispatchId>>>,
    entered: Arc<std::sync::atomic::AtomicBool>,
    release: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl ShellExecutor for PanicBeforeRegistration {
    fn execute(
        &self,
        req: PreparedExecRequest,
        _control: ExecControl,
        _sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        *self.dispatch.lock().unwrap_or_else(|e| e.into_inner()) = Some(req.dispatch_id);
        self.entered
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(release) = &self.release {
            while !release.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        panic!("injected panic before registration/fork");
    }
    fn custody_status(&self, _id: CustodyId) -> Option<CustodyReport> {
        None
    }
    fn outstanding_custody(&self) -> Vec<CustodyReport> {
        Vec::new()
    }
    fn shutdown(&self, _deadline: Duration) -> ShutdownOutcome {
        ShutdownOutcome::Drained
    }
    fn abandon_custody(&self, _id: CustodyId) -> Option<CustodyReport> {
        None
    }
}

#[test]
fn panic_before_registration_has_recorded_session_abandonment_and_shutdown() {
    // Converted P2: panic before registration preserves the fail-closed
    // barrier, reports Session-wide shutdown outstanding, and records an
    // explicit Session-side abandonment identifying the dispatch.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c2-p2-panic-pre");
    let stub = start_stub(vec![
        shell_reply("exit 0"),
        sse_reply("first answer"),
        sse_reply("second answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let dispatch = Arc::new(Mutex::new(None));
    let wrapper: Arc<dyn ShellExecutor> = Arc::new(PanicBeforeRegistration {
        dispatch: dispatch.clone(),
        entered: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        release: None,
    });
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("scope");
    session.attach_executor(wrapper).expect("executor");
    let doc = StubDoc;
    run_one_shell_turn(&mut session, &cfg, &doc, "run it");
    let affected = dispatch
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .expect("dispatch recorded before panic");
    match send_question(&mut session, &cfg, "again") {
        SendOutcome::Refused(Refusal::ExecutionActive) => {}
        other => panic!("unconfirmed custody must stay fail-closed before abandonment: {other:?}"),
    }
    let status = session.custody_status().expect("unconfirmed status visible");
    assert_eq!(status.dispatch_id, affected, "{status:?}");
    assert_eq!(status.phase, CustodyPhase::Failed, "{status:?}");
    assert!(!status.phase.releases_barrier(), "{status:?}");
    assert!(
        status
            .last_error
            .as_deref()
            .is_some_and(|reason| reason.contains("does not prove")),
        "absence of registry entry must not prove absence of process: {status:?}"
    );
    assert!(session
        .outstanding_custody()
        .iter()
        .any(|r| r.dispatch_id == affected));
    match session.shutdown_executor(Duration::from_secs(2)) {
        Some(ShutdownOutcome::Outstanding(reports)) => assert!(
            reports.iter().any(|r| r.dispatch_id == affected),
            "Session-wide shutdown must report unconfirmed barrier: {reports:?}"
        ),
        other => panic!("Session shutdown must not claim Drained while unconfirmed: {other:?}"),
    }
    let abandoned = session.abandon_custody().expect("recorded abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert_eq!(abandoned.dispatch_id, affected, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert!(
        abandoned
            .last_error
            .as_deref()
            .is_some_and(|reason| reason.contains("not confirmed")),
        "abandonment must record unconfirmed reclamation: {abandoned:?}"
    );
    assert!(session.abandon_custody().is_none(), "repeated abandonment is a no-op");
    assert!(
        matches!(
            session.shutdown_executor(Duration::from_secs(2)),
            Some(ShutdownOutcome::Drained)
        ),
        "after recorded abandonment no Session barrier remains"
    );
    let next = send_question(&mut session, &cfg, "again");
    assert!(matches!(next, SendOutcome::Dispatched), "{next:?}");
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
}

#[test]
fn reset_panic_before_registration_is_abandonable() {
    // Reset during a pre-registration panic transfers an unconfirmed
    // watch: fail-closed until explicit recorded abandonment.
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c2-reset-unconfirmed");
    let stub = start_stub(vec![
        shell_reply("exit 0"),
        sse_reply("after reset"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let dispatch = Arc::new(Mutex::new(None));
    let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wrapper: Arc<dyn ShellExecutor> = Arc::new(PanicBeforeRegistration {
        dispatch: dispatch.clone(),
        entered: entered.clone(),
        release: Some(release.clone()),
    });
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("scope");
    session.attach_executor(wrapper).expect("executor");
    let doc = StubDoc;
    assert!(matches!(
        send_question(&mut session, &cfg, "run it"),
        SendOutcome::Dispatched
    ));
    let outcomes = drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::ApprovalRequested { .. }))
    });
    let id = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ApprovalRequested { execution_id, .. } => Some(*execution_id),
            _ => None,
        })
        .expect("approval");
    assert!(session.approve(id));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !entered.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "wrapper never entered execute");
        std::thread::sleep(Duration::from_millis(1));
    }
    // Transfer the live execution to custody while the wrapper is still
    // inside execute; then let the pre-registration panic happen.
    session.reset();
    release.store(true, std::sync::atomic::Ordering::SeqCst);
    let affected = dispatch
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .expect("dispatch recorded before panic");
    let deadline = Instant::now() + Duration::from_secs(10);
    let report = loop {
        let _ = session.poll(&doc);
        if let Some(report) = session.custody_status() {
            break report;
        }
        assert!(Instant::now() < deadline, "transferred unconfirmed custody never visible");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(report.dispatch_id, affected, "{report:?}");
    assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
    match session.shutdown_executor(Duration::from_secs(1)) {
        Some(ShutdownOutcome::Outstanding(reports)) => assert!(
            reports.iter().any(|r| r.dispatch_id == affected),
            "{reports:?}"
        ),
        other => panic!("reset unconfirmed barrier must be Outstanding: {other:?}"),
    }
    let abandoned = session.abandon_custody().expect("recorded abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert_eq!(abandoned.dispatch_id, affected, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    let next = send_question(&mut session, &cfg, "again");
    assert!(matches!(next, SendOutcome::Dispatched), "{next:?}");
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
}

#[test]
fn session_abandon_after_registration_panic_records_registry_abandonment() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c2-panic-after-reg");
    let stub = start_stub(vec![
        shell_reply("exit 0"),
        sse_reply("first answer"),
        sse_reply("second answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let inner = Arc::new(UnixShellExecutor::new());
    let wrapper: Arc<dyn ShellExecutor> = Arc::new(PanicAfterReal { inner });
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("scope");
    session.attach_executor(wrapper).expect("wrapper");
    let doc = StubDoc;
    let seam = SeamGuard::enumeration_failure();
    run_one_shell_turn(&mut session, &cfg, &doc, "run it");
    let report = session.custody_status().expect("recovered registry report");
    assert_ne!(report.custody_id, CustodyId(0), "{report:?}");
    assert!(!report.phase.releases_barrier(), "{report:?}");
    let abandoned = session.abandon_custody().expect("registry abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert_eq!(abandoned.dispatch_id, report.dispatch_id, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert!(session.abandon_custody().is_none(), "repeated abandonment is a no-op");
    let next = send_question(&mut session, &cfg, "again");
    assert!(matches!(next, SendOutcome::Dispatched), "{next:?}");
    drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    });
    seam.off();
}

#[test]
fn attach_logger_refreshes_settled_custody_before_refusal() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c2-logger-refresh");
    let stub = start_stub(vec![
        shell_reply("echo hi"),
        sse_reply("answer"),
    ]);
    let cfg = stub_config(&dir, &stub);
    let mock = Arc::new(MockExecutor::new());
    mock.script_result(ExecResult::new(ExecutionId(0), ExecOutcome::Exited(0)));
    mock.mint_custody_in_phase(CustodyPhase::Failed);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("scope");
    session.attach_executor(mock.clone()).expect("mock");
    let doc = StubDoc;
    run_one_shell_turn(&mut session, &cfg, &doc, "run it");
    let custody_id = mock.last_custody_id().expect("custody minted");
    assert!(matches!(
        session.attach_logger({
            let base = dir.path().join("logs");
            std::fs::create_dir_all(&base).unwrap();
            gev_ai::ailog::AiLogger::create(&base).expect("logger")
        }),
        Err(LoggerAttachRefusal::CustodyOutstanding)
    ));
    mock.set_custody_phase(custody_id, CustodyPhase::Reclaimed);
    let base = dir.path().join("logs-ok");
    std::fs::create_dir_all(&base).unwrap();
    let logger = gev_ai::ailog::AiLogger::create(&base).expect("logger");
    assert!(
        session.attach_logger(logger).is_ok(),
        "logger attach must refresh custody state before refusal"
    );
}

#[test]
fn transferred_custody_settlement_clears_stale_executor_references() {
    let _g = serial();
    let dir = gev_ai::temp::TestDir::new("c2-stale-executor");
    let marker = dir.path().join("started");
    let command = format!("touch {}; sleep 0.2; exit 0", marker.display());
    let stub = start_stub(vec![shell_reply(&command), sse_reply("unused")]);
    let cfg = stub_config(&dir, &stub);
    let old_executor = Arc::new(UnixShellExecutor::new());
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(stub_scope(&dir)).expect("scope");
    session.attach_executor(old_executor.clone()).expect("old executor");
    let doc = StubDoc;
    assert!(matches!(
        send_question(&mut session, &cfg, "run it"),
        SendOutcome::Dispatched
    ));
    let outcomes = drive_until(&mut session, &doc, |o| {
        o.iter().any(|o| matches!(o, Outcome::ApprovalRequested { .. }))
    });
    let id = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ApprovalRequested { execution_id, .. } => Some(*execution_id),
            _ => None,
        })
        .expect("approval");
    assert!(session.approve(id));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "command never started");
        std::thread::sleep(Duration::from_millis(5));
    }
    session.reset();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let _ = session.poll(&doc);
        if session.custody_status().is_none() {
            break;
        }
        assert!(Instant::now() < deadline, "transferred custody never settled");
        std::thread::sleep(Duration::from_millis(10));
    }
    let new_mock = Arc::new(MockExecutor::new());
    session.attach_executor(new_mock.clone()).expect("reattach executor");
    match session.shutdown_executor(Duration::from_secs(1)) {
        Some(ShutdownOutcome::Drained) => {}
        other => panic!("settled session should drain: {other:?}"),
    }
    assert_eq!(
        new_mock.shutdown_calls(),
        1,
        "shutdown must target the re-attached executor, not a stale live_executor"
    );
}

