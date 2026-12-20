//! Unix-native process supervision foundation (SE2a.1).
//!
//! This module owns one explicitly supplied executable/args/cwd/env
//! as a new session and process group created with `setsid`, and
//! supervises it to a terminal outcome:
//!
//! - Pre-exec work after `fork` is limited to async-signal-safe
//!   `libc` calls (`setsid`, `dup2`, `close`, `chdir`, `execve`,
//!   `write`, `_exit`); the executable path, argv, environment and
//!   cwd are prepared before the fork.
//! - The prepared environment is passed exactly through `execve`;
//!   there is no implicit parent environment inheritance.
//! - stdin is a pipe whose write end is closed before the fork, so
//!   the child observes EOF. stdout and stderr are merged into one
//!   nonblocking output pipe. No PTY or persistent shell state is
//!   created.
//! - The leader is observed with `waitid(P_PID, ..., WEXITED |
//!   WNOWAIT | WNOHANG)` so its exit is known without prematurely
//!   reaping it. While the leader remains unreaped, its process
//!   group id cannot be recycled; all group signaling happens before
//!   the final `waitpid` reap.
//! - Remaining owned descendants are detected by enumerating live
//!   members of the owned process group (Linux `/proc`; macOS
//!   `proc_listpgrppids` + `proc_pidinfo(PROC_PIDTBSDINFO)`),
//!   excluding zombies. This is deliberately not inferred from pipe
//!   EOF or leader exit alone. Live members get `SIGTERM`, up to the
//!   bounded two-second grace, then `SIGKILL` if still present.
//!   Stopped processes are counted as live; `SIGTERM` may remain
//!   pending on them until `SIGTERM`'s grace expires (or may terminate
//!   them immediately where the platform delivers TERM to stopped
//!   processes), and `SIGKILL` terminates them directly. Cleanup
//!   observes the leader before signaling, and on Darwin (where a
//!   process group whose only member is the unreaped zombie leader
//!   reports `EPERM` rather than Linux's success) a failed group signal
//!   is accepted only after confirming that no live owned member
//!   remains; a real signal failure with a live target is still
//!   reported.
//! - The output reader is the supervisor thread itself using a
//!   nonblocking descriptor and bounded `poll` slices. There is no
//!   detached reader thread. Cleanup is followed by a bounded final
//!   drain; an escaped process retaining the pipe cannot keep the
//!   executor from returning and all owned descriptors are closed
//!   before return.
//! - Descriptor creation is close-on-exec from the moment each
//!   descriptor exists (SE2a.1-C1/B1): `pipe2(O_CLOEXEC)` and
//!   `F_DUPFD_CLOEXEC` on Linux/Android; on platforms without an
//!   atomic form (macOS), descriptor creation through the fork is
//!   serialised by a parent-side mutex held only by
//!   `execute_process` callers. Nonblocking mode is applied only
//!   to the supervisor's read ends; the child's stdout/stderr
//!   write end stays blocking. This isolation covers this
//!   module's own concurrency. It is NOT host-wide isolation: a
//!   fork performed by unrelated host code can still capture a
//!   not-yet-CLOEXEC descriptor on non-atomic platforms, and the
//!   child still inherits any unrelated host descriptors the host
//!   created without CLOEXEC. The residual host-wide descriptor
//!   window must be resolved or explicitly accepted before host
//!   enablement. (Signal state is handled separately: since
//!   SE2a.2 the pre-exec child resets its signal mask to empty
//!   and inherited `SIG_IGN` dispositions to the default — see
//!   `reset_child_signal_state`.)
//! - Unwind custody (SE2a.1-C1/B2, unified in SE2a.1-C2):
//!   supervision runs under `catch_unwind`; a panic (including in
//!   the output consumer) triggers emergency cleanup with a
//!   discarding sink — the panicking consumer is never invoked
//!   again — and then resumes. Every path (ordinary, emergency,
//!   destructor, transferred) runs the same cleanup sequence:
//!   observe the leader without reaping, signal the owned group,
//!   escalate, confirm, reap the leader last. An `OwnedProcess`
//!   dropped unreaped makes a bounded attempt with that sequence
//!   and otherwise hands the still-unreaped leader to a
//!   best-effort reclamation thread (not guaranteed custody; see
//!   `OwnedProcess::drop_custody`). No path signals an identity
//!   after the leader was reaped or ownership was lost
//!   (`ECHILD`).
//! - Output bytes are handed only to the supplied callback. This
//!   slice does not retain, sanitise or redact output; the accepted
//!   bounded collector is integrated in SE2a.3.
//!
//! Terminal observation precedence (deterministic):
//! 1. Cancellation already set before any spawn preparation or
//!    fork returns `Cancelled` without starting a process.
//! 2. A fork/pre-exec spawn failure is resolved from the child's
//!    handshake record before an observed leader exit is classified as
//!    natural, even if the record arrived between the periodic
//!    handshake read and the leader observation; it returns
//!    `SpawnFailed` (provably never ran).
//! 3. A leader exit observed in the supervision loop
//!    (`Exited`/`Signalled`) wins over cancellation and timeout
//!    noticed in the same iteration.
//! 4. Explicit cancellation wins over timeout when both are pending
//!    in the same iteration for a still-running leader.
//! 5. A monotonic deadline expiry returns `TimedOut` when the leader
//!    is still running and cancellation was not observed first.
//! 6. A malformed spawn handshake, `waitid` failure, `poll` failure
//!    or other inability to establish process state returns
//!    `Uncertain`.
//! 7. Cleanup initiated by timeout/cancellation never changes that
//!    outcome to `Signalled`; the signal reported for a natural
//!    leader exit is the leader's own terminating signal.
//!
//! Established Unix limitations: deliberately escaped descendants
//! (for example a descendant that calls `setsid`) may survive;
//! abrupt host death may leave orphaned processes; this supervision
//! is not filesystem or security sandboxing.
//!
//! Bounds and rationale (pinned constants below):
//! - [`SUPERVISOR_POLL_SLICE`] = 10 ms: maximum `poll` wait between
//!   cancellation/deadline/leader-state checks, so supervision stays
//!   responsive even with no output or an endless output source.
//! - [`TERM_GRACE`] = 2 s: agreed bounded grace between `SIGTERM` and
//!   `SIGKILL` for owned descendants.
//! - [`KILL_SETTLE_BOUND`] = 500 ms: bound for confirming the group
//!   disappeared after `SIGKILL` (its delivery is immediate; the
//!   bound only accommodates kernel scheduling/reaping).
//! - [`FINAL_DRAIN_BOUND`] = 100 ms and [`FINAL_DRAIN_MAX_BYTES`] =
//!   1 MiB: after process cleanup, bytes already buffered or arriving
//!   briefly are drained within a fixed time and byte cap. A pipe
//!   buffer is typically 64 KiB, so 1 MiB covers buffered owned
//!   output with headroom while an escaped writer cannot extend the
//!   drain indefinitely.
//! - [`OUTPUT_READ_CHUNK`] = 8 KiB and at most 16 reads per loop turn
//!   (128 KiB): keeps the loop checking cancellation, deadline and
//!   leader exit even when a writer keeps the pipe continuously
//!   readable.

use std::ffi::{CString, OsString};
use std::io;
use std::mem;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::{
    CleanupFailure, CleanupStatus, CustodyId, CustodyPhase, CustodyReport, DispatchId, ExecControl,
    ExecOutcome, ExecResult, ExecutionId, OutputExcerpt, ShutdownOutcome,
};

/// Maximum `poll` wait between supervision checks (10 ms).
pub const SUPERVISOR_POLL_SLICE: Duration = Duration::from_millis(10);
/// Agreed bounded grace between `SIGTERM` and `SIGKILL` (2 seconds).
pub const TERM_GRACE: Duration = Duration::from_secs(2);
/// Bound for confirming owned-group disappearance after `SIGKILL`.
pub const KILL_SETTLE_BOUND: Duration = Duration::from_millis(500);
/// Bounded final drain window after process cleanup.
pub const FINAL_DRAIN_BOUND: Duration = Duration::from_millis(100);
/// Bounded final drain byte cap after process cleanup.
pub const FINAL_DRAIN_MAX_BYTES: usize = 1024 * 1024;
/// Output pipe read chunk size.
pub const OUTPUT_READ_CHUNK: usize = 8192;

const READ_CHUNKS_PER_TURN: usize = 16;

/// Serialises pipe creation through fork on platforms without
/// atomic close-on-exec pipe creation (SE2a.1-C1/B1). Parent-side
/// only; never acquired after `fork` in the child.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
static SPAWN_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Deterministic fault seams for SE2a.3 tests. Each flag is
/// inert in production: nothing outside tests sets them, and
/// each one simulates exactly one hard-to-reach failure, named
/// at its use site. They exist so custody/failure behaviour can
/// be regression-tested without staging kernel-level faults
/// (an unenumerable process group, a thread-spawn failure)
/// that a test process cannot produce on demand.
pub mod test_seams {
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    pub use super::super::custody::test_seams::{
        arm_quarantine_before_publish, release_quarantine_before_publish, FAIL_LEASE_TRANSFER,
        FAIL_RECLAIMER_START, PANIC_IN_RECLAIM_ATTEMPT, QUARANTINE_BEFORE_PUBLISH_ENTERED,
        QUARANTINE_BEFORE_PUBLISH_RELEASED,
    };

    /// When set, process-group liveness enumeration fails with
    /// an error. Simulates an enumeration failure at settlement
    /// (e.g. a hidepid `/proc`, a platform enumeration error) —
    /// the condition under which custody must stay unresolved
    /// and the leader must stay unreaped.
    pub static FAIL_GROUP_ENUMERATION: AtomicBool = AtomicBool::new(false);

    /// When set, the next `final_drain` entry delivers
    /// [`super::FINAL_DRAIN_HOOK_MARKER`] to the output consumer
    /// once, immediately after entry. Simulates a consumer whose
    /// panic is staged *inside* the final drain (the older
    /// pipe-holder staging could not distinguish the cleanup
    /// drain from the final drain — obligations debt 10).
    pub static PANIC_IN_FINAL_DRAIN: AtomicBool = AtomicBool::new(false);

    /// When set, the next registered supervisor unwinds once inside
    /// the post-fork catch_unwind region (after fork, before
    /// settlement), simulating a supervisor panic whose custody must
    /// be preserved via emergency settlement / deposit quarantine.
    pub static PANIC_IN_SUPERVISOR_AFTER_FORK: AtomicBool = AtomicBool::new(false);

    /// Test-observable count of progress snapshots that passed the
    /// executor's throttle decision and were published (or attempted)
    /// to the bounded mailbox. Inert in production; lets tests assert
    /// throttling without depending on mailbox coalescing timing.
    pub static PROGRESS_SNAPSHOTS_PUBLISHED: AtomicUsize = AtomicUsize::new(0);
}

/// Marker bytes delivered to the output consumer by the
/// final-drain test hook (see `test_seams::PANIC_IN_FINAL_DRAIN`).
pub const FINAL_DRAIN_HOOK_MARKER: &[u8] = b"\x00gev-se2a3-final-drain-hook\x00";

const STAGE_SIGNAL: i32 = 7;
const STAGE_SETSID: i32 = 1;
const STAGE_DUP_STDOUT: i32 = 2;
const STAGE_DUP_STDERR: i32 = 3;
const STAGE_DUP_STDIN: i32 = 4;
const STAGE_CHDIR: i32 = 5;
const STAGE_EXEC: i32 = 6;

/// Explicit specification for one supervised Unix process.
///
/// `executable` is both the path passed to `execve` and `argv[0]`;
/// `args` are supplied after it. `env` is the complete child
/// environment (no implicit parent entries are added).
#[derive(Debug, Clone)]
pub struct UnixProcessSpec {
    pub execution_id: ExecutionId,
    pub executable: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub timeout: Duration,
    pub timeout_clamped: bool,
}

impl UnixProcessSpec {
    pub fn new(
        execution_id: ExecutionId,
        executable: impl Into<PathBuf>,
        args: Vec<OsString>,
        cwd: impl Into<PathBuf>,
        env: Vec<(OsString, OsString)>,
        timeout: Duration,
    ) -> UnixProcessSpec {
        UnixProcessSpec {
            execution_id,
            executable: executable.into(),
            args,
            cwd: cwd.into(),
            env,
            timeout,
            timeout_clamped: false,
        }
    }

    pub fn with_timeout_clamped(mut self, clamped: bool) -> UnixProcessSpec {
        self.timeout_clamped = clamped;
        self
    }
}

/// Execute one explicit Unix process under supervision.
///
/// `on_output` receives merged stdout/stderr bytes as they are
/// drained. **Consumer requirement:** the callback runs on the
/// supervisor thread and must be bounded and nonblocking — the
/// documented timeout and cleanup bounds assume it returns
/// promptly, and time spent inside the callback is time the
/// supervisor cannot check the deadline or cancellation (a
/// blocking callback delays the outcome by at least its own
/// duration; the bounds do not silently cover arbitrary callback
/// behaviour). If the callback panics, emergency custody cleanup
/// runs with a discarding sink and the panic resumes (see module
/// docs, unwind custody). This function owns no reader thread: it
/// polls the nonblocking output descriptor itself, and closes
/// every descriptor it opened before returning. Output
/// retention/redaction is the caller's responsibility (the
/// accepted bounded collector is wired in SE2a.3); the returned
/// [`ExecResult::output`] is the empty excerpt in this foundation
/// slice.
pub fn execute_process<F>(
    spec: UnixProcessSpec,
    control: ExecControl,
    on_output: F,
) -> ExecResult
where
    F: FnMut(&[u8]),
{
    execute_process_inner(spec, control, on_output, None).0
}

/// Like [`execute_process`], but also returns the final drain's
/// accounting (SE2a.3, obligation 7) when a drain ran.
pub fn execute_process_full<F>(
    spec: UnixProcessSpec,
    control: ExecControl,
    on_output: F,
) -> (ExecResult, Option<DrainReport>)
where
    F: FnMut(&[u8]),
{
    execute_process_inner(spec, control, on_output, None)
}

/// Execute with a custody reservation (SE2a.3): the caller has
/// reserved registry capacity and reclaimer availability
/// *before* this call (hence before fork). If cleanup cannot
/// confirm settlement, the unreaped lease is transferred to
/// the registry's reclaimer instead of dropping through the
/// `OwnedProcess` destructor, and the result carries the
/// custody token. Used by the integrating executor
/// (`super::unix_shell::UnixShellExecutor`).
pub(crate) fn execute_process_registered<F>(
    spec: UnixProcessSpec,
    control: ExecControl,
    on_output: F,
    reservation: CustodyReservation,
) -> (ExecResult, Option<DrainReport>)
where
    F: FnMut(&[u8]),
{
    execute_process_inner(spec, control, on_output, Some(reservation))
}

/// Host SIGCHLD prerequisite check (SE2a.3, obligation 3): the
/// executor establishes ownership by observing the leader as
/// its own unreaped child, which a host destroys by ignoring
/// SIGCHLD or setting `SA_NOCLDWAIT` (children are auto-reaped
/// and can never be observed). Such a host is refused before
/// fork with a proven pre-spawn failure; a foreign reaper that
/// acts *later* is handled by the ownership-loss path, not
/// here. Content-free: the reason names the disposition class,
/// never any host data.
fn sigchld_disposition_supported() -> Result<(), String> {
    unsafe {
        let mut old: libc::sigaction = mem::zeroed();
        if libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut old) != 0 {
            return Err(format!(
                "host SIGCHLD disposition could not be established: {}",
                errno_text(last_errno())
            ));
        }
        if old.sa_sigaction == libc::SIG_IGN {
            return Err(
                "host SIGCHLD disposition is unsupported: SIGCHLD is ignored, so executed \
                 children would be auto-reaped and ownership could never be established"
                    .to_string(),
            );
        }
        if old.sa_flags & libc::SA_NOCLDWAIT != 0 {
            return Err(
                "host SIGCHLD disposition is unsupported: SA_NOCLDWAIT is set, so executed \
                 children would be auto-reaped and ownership could never be established"
                    .to_string(),
            );
        }
    }
    Ok(())
}

fn execute_process_inner<F>(
    spec: UnixProcessSpec,
    control: ExecControl,
    mut on_output: F,
    reservation: Option<CustodyReservation>,
) -> (ExecResult, Option<DrainReport>)
where
    F: FnMut(&[u8]),
{
    let started = Instant::now();
    let result = |outcome: ExecOutcome, cleanup: CleanupStatus, duration: Duration| ExecResult {
        execution_id: spec.execution_id,
        outcome,
        duration,
        timeout_clamped: spec.timeout_clamped,
        output: OutputExcerpt::empty(),
        redactions: 0,
        cleanup,
        custody_id: None,
        stream: None,
    };
    let finish = |outcome: ExecOutcome, cleanup: CleanupStatus| {
        (result(outcome, cleanup, started.elapsed()), None)
    };
    // A reservation is released without creating custody on any
    // pre-fork return (the guard's Drop cancels it); once the
    // fork succeeds the guard is disarmed and custody is settled
    // explicitly at the end of supervision.
    let mut reservation_guard = ReservationGuard { reservation };

    // Cancellation before any spawn work prevents execution entirely.
    if control.is_cancelled() {
        return finish(ExecOutcome::Cancelled, CleanupStatus::Complete);
    }

    // SE2a.3 (obligation 3): refuse a host SIGCHLD disposition
    // that would make ownership unestablishable, before fork.
    if let Err(reason) = sigchld_disposition_supported() {
        return finish(ExecOutcome::SpawnFailed(reason), CleanupStatus::Complete);
    }

    // SE2a.1-C1: reject a timeout that cannot be represented as a
    // deadline. The previous behaviour silently treated an
    // overflowing checked_add as "no deadline at all", disabling
    // the timeout entirely; an out-of-range timeout is a spec
    // error, reported like other pre-spawn preparation failures,
    // and nothing is started.
    if started.checked_add(spec.timeout).is_none() {
        return finish(
            ExecOutcome::SpawnFailed(format!(
                "timeout {:?} is out of range and cannot be represented as a deadline",
                spec.timeout
            )),
            CleanupStatus::Complete,
        );
    }

    let prepared = match PreparedExec::new(&spec) {
        Ok(prepared) => prepared,
        Err(reason) => return finish(ExecOutcome::SpawnFailed(reason), CleanupStatus::Complete),
    };
    if control.is_cancelled() {
        return finish(ExecOutcome::Cancelled, CleanupStatus::Complete);
    }

    // SE2a.1-C1 (B1): platforms without atomic close-on-exec pipe
    // creation (macOS has no pipe2) serialise descriptor creation
    // through the fork and the parent's closing of the child's ends,
    // so two execute_process calls in this process can never capture
    // each other's not-yet-CLOEXEC descriptors. The guard is held
    // only by the parent thread; the forked child never acquires it
    // (exec_child does not touch it, and execve replaces the image).
    // This covers executor-internal concurrency only: a fork by an
    // unrelated host subsystem that creates its own descriptors
    // non-atomically can still interleave on such platforms, and an
    // execute_process fork can still inherit unrelated host
    // descriptors that the host itself created without CLOEXEC.
    // Host-wide descriptor isolation is therefore NOT claimed; the
    // residual window must be resolved or explicitly accepted
    // before host enablement (see module docs).
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _spawn_guard = SPAWN_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let pipes = match SpawnPipes::new() {
        Ok(pipes) => pipes,
        Err(reason) => return finish(ExecOutcome::SpawnFailed(reason), CleanupStatus::Complete),
    };
    if control.is_cancelled() {
        return finish(ExecOutcome::Cancelled, CleanupStatus::Complete);
    }

    let out_read_raw = pipes.out_read.raw();
    let err_read_raw = pipes.err_read.raw();
    let out_write_raw = pipes.out_write.raw();
    let err_write_raw = pipes.err_write.raw();
    let stdin_read_raw = pipes.stdin_read.raw();
    let executable_ptr = prepared.executable.as_ptr();
    let argv_ptr = prepared.argv_ptrs.as_ptr();
    let envp_ptr = prepared.env_ptrs.as_ptr();
    let cwd_ptr = prepared.cwd.as_ptr();

    let leader_pid = unsafe { libc::fork() };
    if leader_pid < 0 {
        let errno = last_errno();
        return finish(
            ExecOutcome::SpawnFailed(format!("fork failed: {}", errno_text(errno))),
            CleanupStatus::Complete,
        );
    }
    let mut reservation: Option<CustodyReservation> = None;
    if leader_pid > 0 {
        // The fork succeeded: custody is now settled explicitly,
        // never by the reservation guard's release path.
        reservation = reservation_guard.disarm_after_fork();
    }
    if leader_pid == 0 {
        // Child: only async-signal-safe libc calls until execve/_exit.
        unsafe {
            exec_child(
                executable_ptr,
                argv_ptr,
                envp_ptr,
                cwd_ptr,
                err_write_raw,
                err_read_raw,
                out_read_raw,
                out_write_raw,
                stdin_read_raw,
            )
        }
    }

    // Parent: close the child's ends immediately.
    drop(pipes.out_write);
    drop(pipes.err_write);
    drop(pipes.stdin_read);
    // The child's ends are closed in the parent and every pipe end
    // is now CLOEXEC in both processes: the serialised creation
    // window (non-atomic platforms) is over.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    drop(_spawn_guard);

    // Identity recorded for the owned process: after setsid succeeds,
    // leader_pid is pid, process-group id and session id. The leader
    // remains unreaped while its group identity is used.
    let mut owned = OwnedProcess::new(leader_pid);
    owned.deposit = reservation.as_ref().map(|r| r.deposit_handle());
    let mut error_read = Some(pipes.err_read);
    let mut handshake = Handshake::Pending;
    let mut error_record = [0u8; 8];
    let mut error_record_len = 0usize;
    let mut output = OutputReader {
        fd: Some(pipes.out_read),
        eof: false,
        capture_failed: false,
        error: None,
        consumer: &mut on_output,
        drain_report: None,
    };
    let deadline = started.checked_add(spec.timeout);
    let mut observed_exit: Option<LeaderExit> = None;

    // SE2a.1-C1 (B2): everything from here to the final drain runs
    // under catch_unwind. A panic — in the output consumer, which is
    // caller code invoked on this thread, or anywhere else in the
    // supervision path — must not abandon the owned process group:
    // on unwind, emergency custody cleanup runs with a discarding
    // sink (the panicking consumer is never invoked again) and the
    // original panic then resumes. The OwnedProcess Drop guard is
    // the backstop for panics inside the emergency path itself.
    let supervised = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
    if test_seams::PANIC_IN_SUPERVISOR_AFTER_FORK.swap(false, Ordering::SeqCst) {
        panic!("supervisor panicked after fork (test seam)");
    }
    let cause = loop {
        if matches!(handshake, Handshake::Pending) {
            step_handshake(
                &mut error_read,
                &mut handshake,
                &mut error_record,
                &mut error_record_len,
            );
        }
        if let Some(cause) = handshake_terminal_cause(&handshake) {
            break cause;
        }

        match observe_leader(owned.leader_pid) {
            Ok(Some(exit)) => {
                // The leader can write its pre-exec failure record and
                // exit between the handshake check above and this
                // observation. Re-check the now-quiescent handshake
                // before accepting a natural exit so a spawn failure
                // is never misreported as `Exited(127)`.
                if let Some(cause) = resolve_handshake_after_exit(
                    &mut error_read,
                    &mut handshake,
                    &mut error_record,
                    &mut error_record_len,
                ) {
                    break cause;
                }
                observed_exit = Some(exit);
                owned.leader_exit_known = true;
                break TerminalCause::Natural(exit);
            }
            Ok(None) => {}
            Err(reason) => {
                break TerminalCause::Uncertain(format!("leader state uncertain: {reason}"));
            }
        }

        if control.is_cancelled() {
            break TerminalCause::Cancelled;
        }
        if let Some(deadline) = deadline {
            if Instant::now() >= deadline {
                break TerminalCause::TimedOut;
            }
        }

        output.drain_bounded();
        if let Some(reason) = output.take_error() {
            break TerminalCause::Uncertain(reason);
        }

        let wait = poll_wait_time(deadline);
        let out_fd = if output.eof {
            None
        } else {
            output.fd.as_ref().map(Fd::raw)
        };
        let err_fd = if matches!(handshake, Handshake::Pending) {
            error_read.as_ref().map(Fd::raw)
        } else {
            None
        };
        if let Err(reason) = poll_readable(out_fd, err_fd, wait) {
            break TerminalCause::Uncertain(reason);
        }
    };

    let outcome = match &cause {
        TerminalCause::Natural(exit) => exit.outcome(),
        TerminalCause::Cancelled => ExecOutcome::Cancelled,
        TerminalCause::TimedOut => ExecOutcome::TimedOut,
        TerminalCause::SpawnFailed(reason) => ExecOutcome::SpawnFailed(reason.clone()),
        TerminalCause::Uncertain(reason) => ExecOutcome::Uncertain(reason.clone()),
    };

    if let Some(reservation) = &reservation {
        reservation.begin_cleanup_attempt(observed_exit.is_some());
    }
    if observed_exit.is_some() {
        owned.leader_exit_known = true;
    }
    let cleanup = cleanup_owned(&mut owned, observed_exit, &mut output);

    // After process cleanup, permit only a bounded final drain. This
    // covers buffered bytes and blocks an escaped pipe holder from
    // extending the execution indefinitely.
    output.final_drain();
    (outcome, cleanup)
    }));
    let (outcome, cleanup) = match supervised {
        Ok(pair) => pair,
        Err(payload) => {
            // Emergency custody on unwind: full cleanup with a
            // discarding sink. The consumer that panicked is never
            // invoked again, output is dropped, and the original
            // panic resumes afterwards so the caller observes the
            // failure honestly (no fabricated ExecResult).
            output.close();
            let mut discard = |_: &[u8]| {};
            let mut discard_reader = OutputReader {
                fd: None,
                eof: true,
                capture_failed: false,
                error: None,
                consumer: &mut discard,
                drain_report: None,
            };
            let emergency = if !owned.reaped {
                if let Some(reservation) = &reservation {
                    reservation.begin_cleanup_attempt(owned.leader_exit_known);
                }
                Some(cleanup_owned(&mut owned, None, &mut discard_reader))
            } else {
                None
            };
            // SE2a.3: even on the unwind path, a registered
            // lease is settled explicitly — transferred to the
            // registry if still unresolved, never left to the
            // destructor as the primary custody story.
            if let Some(reservation) = reservation.take() {
                let (last_error, live_members) = match &emergency {
                    Some(CleanupStatus::Failed(failure)) => {
                        (Some(failure.reason.clone()), failure.live_members)
                    }
                    Some(_) => (None, None),
                    None => (None, None),
                };
                settle_reservation(reservation, owned, last_error, live_members);
            }
            drop(error_read);
            drop(prepared);
            std::panic::resume_unwind(payload);
        }
    };
    let drain_report = output.drain_report;
    output.close();
    drop(error_read);
    drop(prepared);

    let mut final_result = result(outcome, cleanup, started.elapsed());
    if let Some(reservation) = reservation.take() {
        let (last_error, live_members) = match &final_result.cleanup {
            CleanupStatus::Failed(failure) => {
                (Some(failure.reason.clone()), failure.live_members)
            }
            _ => (None, None),
        };
        let custody_id = settle_reservation(
            reservation,
            owned,
            last_error,
            live_members,
        );
        final_result.custody_id = custody_id;
    }
    (final_result, drain_report)
}

/// Settle a custody reservation against the final owned-process
/// state through the neutral custody core and the Unix backend.
/// Returns the custody token to publish in the result when custody
/// remains observable after delivery (or `None` when confirmed
/// reclaimed). The actual lease is moved into the core, never copied:
/// confirmed reclamation is released explicitly, lost ownership is
/// published terminally, and residual ownership is disarmed and
/// transferred to the registry reclaimer (or quarantined on transfer
/// failure) so no hidden Drop cleanup or untracked thread runs.
fn settle_reservation(
    reservation: CustodyReservation,
    owned: OwnedProcess,
    last_error: Option<String>,
    live_members: Option<usize>,
) -> Option<CustodyId> {
    reservation.settle(owned, last_error, live_members)
}

pub(crate) struct OwnedProcess {
    /// After `setsid` succeeds this pid is also the process-group id
    /// and session id. It is never signaled after `waitpid` reaps it.
    leader_pid: i32,
    /// Set once `waitpid` has reaped the leader (in the cleanup
    /// sequence). After reaping, the identity may be recycled and
    /// must never be signaled again.
    reaped: bool,
    /// Set when leader ownership was lost (the leader could not be
    /// observed as our unreaped child, e.g. a foreign reaper took
    /// it). Once set, no path signals the identity again
    /// (SE2a.1-C2 ownership-loss ruling).
    ownership_lost: bool,
    /// Set when custody has been handed to a reclamation thread.
    /// The receiving owner has `transferred` clear and
    /// `transfer_allowed` unset, so custody chains cannot form.
    transferred: bool,
    /// Whether the Drop path may transfer custody to a thread.
    /// Cleared on the instance handed to the reclamation thread.
    transfer_allowed: bool,
    /// Set only when the leader's exit was actually observed via
    /// `waitid` (never assumed for transfer/failure reports).
    leader_exit_known: bool,
    /// Post-fork registry deposit guard. When present, an unwind
    /// before explicit settlement deposits the lease in the registry
    /// quarantine instead of running the hidden Drop cleanup.
    deposit: Option<CustodyDeposit>,
    /// Non-fatal errors observed during cleanup, preserved separately
    /// from the final status when settlement is nevertheless confirmed
    /// (the leader was reaped after the group was confirmed empty).
    historical_error: Option<String>,
}

impl OwnedProcess {
    fn pid(&self) -> i32 {
        self.leader_pid
    }

    fn new(leader_pid: i32) -> Self {
        OwnedProcess {
            leader_pid,
            reaped: false,
            ownership_lost: false,
            transferred: false,
            transfer_allowed: true,
            leader_exit_known: false,
            deposit: None,
            historical_error: None,
        }
    }

    /// Make destructive Drop behaviour inert (registry/reclaimer
    /// ownership, where cleanup is driven explicitly by the holder).
    fn make_inert(&mut self) {
        self.transferred = true;
        self.transfer_allowed = false;
        self.deposit = None;
    }
}

/// Bounded budget for the cleanup attempt inside `Drop`
/// (SE2a.1-C2): long enough for a TERM-responsive group to be
/// fully cleaned up by the unified sequence, short enough for a
/// destructor.
pub const DROP_CLEANUP_BUDGET: Duration = Duration::from_millis(750);

/// Outcome of the Drop custody path, returned for tests and
/// instrumentation; `Drop` itself ignores it (a destructor has no
/// reporting channel — see the contract note in `drop_custody`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustodyOutcome {
    /// The unified cleanup sequence ran to a settled end
    /// state — *including failed settlement* (SE2a.3, debt 9:
    /// the previous name `Finished` was documented as a
    /// "confirmed end state" although it also covers sequences
    /// that ended `Failed`, e.g. ownership lost). "Settled"
    /// means the sequence is over, not that it succeeded; the
    /// sequence's `CleanupStatus` carries the outcome.
    Settled,
    /// The bounded attempt could not finish; custody was handed to
    /// a best-effort reclamation thread running the same sequence.
    Transferred,
    /// The bounded attempt could not finish and the transfer
    /// failed; a final ownership-checked KILL was attempted and
    /// the leader was deliberately left unreaped.
    Unresolved,
}

/// Backstop custody (SE2a.1-C1/B2, unified in SE2a.1-C2). If an
/// `OwnedProcess` is dropped while its leader was never reaped —
/// a panic that escaped the emergency cleanup in `execute_process`,
/// or a cleanup that could not confirm reclamation — the group
/// must not be silently abandoned. The guard never blocks
/// unconditionally and never panics.
impl Drop for OwnedProcess {
    fn drop(&mut self) {
        if let Some(deposit) = self.deposit.take() {
            let replacement = OwnedProcess {
                leader_pid: self.leader_pid,
                reaped: true,
                ownership_lost: false,
                transferred: true,
                transfer_allowed: false,
                leader_exit_known: self.leader_exit_known,
                deposit: None,
                historical_error: self.historical_error.clone(),
            };
            let old = std::mem::replace(self, replacement);
            deposit.on_owned_drop(old);
            return;
        }
        if self.reaped || self.transferred || self.ownership_lost {
            return;
        }
        let _ = self.drop_custody(&spawn_custody_thread);
    }
}

impl OwnedProcess {
    /// The Drop custody path, factored out so tests can drive it
    /// with fault-injecting spawners.
    ///
    /// Contract note (SE2a.1-C2 §3): the accepted executor contract
    /// gives a destructor no way to *return* an unresolved owned
    /// process to the caller — `ExecResult`/`CleanupStatus` can
    /// report failure but cannot transfer ownership of a live
    /// process. Guaranteed custody transfer would require changing
    /// that contract (e.g. an unresolved-process handle adopted by
    /// the Session custody joiner). Within the current contract
    /// the honest options are exactly the three outcomes below;
    /// the reclamation thread is a best-effort attempt, not
    /// guaranteed custody, and an `Unresolved` result leaves the
    /// leader unreaped (identity retained while this process
    /// lives) rather than silently discarding it.
    fn drop_custody(
        &mut self,
        spawner: &dyn Fn(OwnedProcess) -> io::Result<std::thread::JoinHandle<()>>,
    ) -> CustodyOutcome {
        if self.reaped || self.transferred || self.ownership_lost {
            return CustodyOutcome::Settled;
        }
        // Bounded attempt with the same unified cleanup sequence
        // every other path uses: leader observed without reaping,
        // group signaled and confirmed, leader reaped last.
        let budget = Instant::now() + DROP_CLEANUP_BUDGET;
        let mut discard = |_: &[u8]| {};
        let mut reader = OutputReader {
            fd: None,
            eof: true,
            capture_failed: false,
            error: None,
            consumer: &mut discard,
            drain_report: None,
        };
        let (_status, finished) =
            cleanup_owned_with_budget(self, None, &mut reader, Some(budget));
        if finished {
            return CustodyOutcome::Settled;
        }
        if !self.transfer_allowed {
            return CustodyOutcome::Unresolved;
        }
        // Transfer: hand a fresh owner to a best-effort
        // reclamation thread. The leader is still unreaped at this
        // point, so the group identity the thread works with is
        // the same one this owner held — custody is transferred
        // before any reap, never after.
        let custody = OwnedProcess {
            leader_pid: self.leader_pid,
            reaped: false,
            ownership_lost: false,
            transferred: false,
            transfer_allowed: false,
            leader_exit_known: self.leader_exit_known,
            deposit: None,
            historical_error: self.historical_error.clone(),
        };
        match spawner(custody) {
            Ok(_handle) => {
                self.transferred = true;
                CustodyOutcome::Transferred
            }
            Err(_) => {
                // Transfer failed. One last ownership-checked KILL
                // (the leader is provably still our unreaped child
                // if it can be observed at all), then stop: the
                // leader is left unreaped and the outcome is
                // reported as unresolved, never as reclaimed.
                if observe_leader(self.leader_pid).is_ok() {
                    let _ = send_group_or_leader_signal(self.leader_pid, libc::SIGKILL);
                }
                CustodyOutcome::Unresolved
            }
        }
    }
}

/// Spawn the best-effort reclamation thread used by the Drop
/// custody transfer. Detached: completion is not signalled back,
/// which is precisely why the transfer is described as
/// best-effort rather than guaranteed custody.
fn spawn_custody_thread(
    owned: OwnedProcess,
) -> io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("gev-exec-custody".to_string())
        .spawn(move || custody_thread_main(owned))
}

/// Reclamation-thread body: the full unified cleanup sequence
/// with a discarding sink. The leader arrives unreaped (custody
/// was transferred before any reap), so the sequence's ownership
/// invariant holds on this thread exactly as on the supervisor.
fn custody_thread_main(mut owned: OwnedProcess) {
    owned.make_inert();
    let mut discard = |_: &[u8]| {};
    let mut reader = OutputReader {
        fd: None,
        eof: true,
        capture_failed: false,
        error: None,
        consumer: &mut discard,
        drain_report: None,
    };
    let _ = cleanup_owned(&mut owned, None, &mut reader);
}


// -----------------------------------------------------
// Custody registry adapter (SE2b.0 extraction)
// -----------------------------------------------------
//
// The platform-neutral custody state machine lives in
// `super::custody`. This module keeps the Unix ownership and
// cleanup proof backend (`UnixBackend` over `OwnedProcess`) and
// source-compatible public Unix paths (`CustodyRegistry`,
// `CustodyReservation`, `CUSTODY_REGISTRY_CAPACITY`).

pub use super::custody::CUSTODY_REGISTRY_CAPACITY;

/// Zero-sized stateless adapter placing the accepted Unix cleanup
/// sequence behind the neutral [`super::custody::CustodyBackend`]
/// boundary.
pub(crate) struct UnixBackend;

impl super::custody::CustodyBackend for UnixBackend {
    type Lease = OwnedProcess;

    fn attempt(
        &self,
        lease: &mut OwnedProcess,
        budget: Duration,
    ) -> super::custody::BackendAttempt {
        use super::custody::{BackendAttempt, BackendDisposition};
        let mut discard = |_: &[u8]| {};
        let mut reader = OutputReader {
            fd: None,
            eof: true,
            capture_failed: false,
            error: None,
            consumer: &mut discard,
            drain_report: None,
        };
        let deadline = Instant::now() + budget;
        let (status, _finished) =
            cleanup_owned_with_budget(lease, None, &mut reader, Some(deadline));
        if lease.reaped {
            BackendAttempt {
                disposition: BackendDisposition::Reclaimed,
                leader_exit_known: true,
                live_members: Some(0),
                last_error: None,
                historical_error: lease.historical_error.clone(),
                residual_ownership: false,
            }
        } else if lease.ownership_lost {
            BackendAttempt {
                disposition: BackendDisposition::OwnershipLost,
                leader_exit_known: lease.leader_exit_known,
                live_members: None,
                last_error: status.detail().map(str::to_string).or_else(|| {
                    Some("leader ownership lost during reclamation".to_string())
                }),
                historical_error: None,
                residual_ownership: false,
            }
        } else {
            let live_members = status
                .failure()
                .and_then(|f| f.live_members)
                .or_else(|| {
                    group_live_members(lease.leader_pid, Some(lease.leader_pid)).ok()
                });
            BackendAttempt {
                disposition: BackendDisposition::Unresolved,
                leader_exit_known: lease.leader_exit_known,
                live_members,
                last_error: status.detail().map(str::to_string),
                historical_error: None,
                residual_ownership: true,
            }
        }
    }

    fn observe(&self, lease: &OwnedProcess) -> super::custody::BackendObservation {
        use super::custody::BackendObservation;
        if lease.reaped {
            BackendObservation::reclaimed(lease.historical_error.clone())
        } else if lease.ownership_lost {
            BackendObservation::ownership_lost(lease.leader_exit_known, false)
        } else {
            BackendObservation::residual(lease.leader_exit_known)
        }
    }

    fn disarm_drop(&self, lease: &mut OwnedProcess) {
        lease.make_inert();
    }

    fn release_reclaimed(&self, mut lease: OwnedProcess) {
        lease.make_inert();
        drop(lease);
    }

    fn release_ownership_lost(&self, mut lease: OwnedProcess) {
        lease.make_inert();
        drop(lease);
    }

    fn dispose_abandoned(&self, mut lease: OwnedProcess) {
        lease.make_inert();
        drop(lease);
    }
}

/// Source-compatible Unix custody registry wrapper over the neutral
/// registry core and [`UnixBackend`].
#[derive(Clone)]
pub struct CustodyRegistry {
    inner: super::custody::CustodyRegistry<UnixBackend>,
}

impl CustodyRegistry {
    pub fn new() -> CustodyRegistry {
        CustodyRegistry {
            inner: super::custody::CustodyRegistry::new_with_backend(UnixBackend),
        }
    }

    pub fn with_capacity(capacity: usize) -> CustodyRegistry {
        CustodyRegistry {
            inner: super::custody::CustodyRegistry::with_backend_capacity(UnixBackend, capacity),
        }
    }

    pub fn reserve(
        &self,
        dispatch_id: DispatchId,
        execution_id: ExecutionId,
        control: ExecControl,
    ) -> Result<CustodyReservation, String> {
        self.inner
            .reserve(dispatch_id, execution_id, control)
            .map(|inner| CustodyReservation { inner })
    }

    pub fn status(&self, id: CustodyId) -> Option<CustodyReport> {
        self.inner.status(id)
    }

    pub fn status_for_dispatch(&self, dispatch_id: DispatchId) -> Option<CustodyReport> {
        self.inner.status_for_dispatch(dispatch_id)
    }

    pub fn outstanding(&self) -> Vec<CustodyReport> {
        self.inner.outstanding()
    }

    pub fn shutdown(&self, deadline: Duration) -> ShutdownOutcome {
        self.inner.shutdown(deadline)
    }

    pub fn abandon(&self, id: CustodyId) -> Option<CustodyReport> {
        self.inner.abandon(id)
    }

    pub fn acknowledge(&self, id: CustodyId) {
        self.inner.acknowledge(id);
    }
}

/// Source-compatible Unix custody reservation wrapper.
pub struct CustodyReservation {
    inner: super::custody::CustodyReservation<UnixBackend>,
}

impl CustodyReservation {
    pub fn id(&self) -> CustodyId {
        self.inner.id()
    }

    pub fn cancel_no_spawn(self) {
        self.inner.cancel_no_spawn();
    }

    pub(crate) fn mark_post_fork(&self) {
        self.inner.mark_post_fork();
    }

    pub(crate) fn deposit_handle(&self) -> CustodyDeposit {
        self.inner.deposit_handle()
    }

    pub(crate) fn begin_cleanup_attempt(&self, leader_exit_known: bool) {
        self.inner.begin_cleanup_attempt(leader_exit_known);
    }

    pub(crate) fn settle(
        self,
        owned: OwnedProcess,
        last_error: Option<String>,
        live_members: Option<usize>,
    ) -> Option<CustodyId> {
        self.inner.settle(owned, last_error, live_members)
    }
}

type CustodyDeposit = super::custody::CustodyDeposit<UnixBackend>;

/// Guard used inside the registered execution path: pre-resource
/// returns drop the guard, releasing the reservation; after a
/// successful fork the guard is disarmed and custody is settled
/// explicitly through the neutral reservation state machine.
struct ReservationGuard {
    reservation: Option<CustodyReservation>,
}

impl ReservationGuard {
    fn disarm_after_fork(&mut self) -> Option<CustodyReservation> {
        if let Some(reservation) = &self.reservation {
            reservation.mark_post_fork();
        }
        self.reservation.take()
    }
}

impl Drop for ReservationGuard {
    fn drop(&mut self) {
        if let Some(reservation) = self.reservation.take() {
            reservation.cancel_no_spawn();
        }
    }
}

enum Handshake {
    Pending,
    Succeeded,
    Failed { stage: i32, errno: i32 },
    Malformed(String),
}

fn handshake_terminal_cause(handshake: &Handshake) -> Option<TerminalCause> {
    match handshake {
        Handshake::Failed { stage, errno } => Some(TerminalCause::SpawnFailed(format!(
            "{} failed: {}",
            stage_name(*stage),
            errno_text(*errno)
        ))),
        Handshake::Malformed(reason) => Some(TerminalCause::Uncertain(reason.clone())),
        Handshake::Pending | Handshake::Succeeded => None,
    }
}

fn resolve_handshake_after_exit(
    error_read: &mut Option<Fd>,
    handshake: &mut Handshake,
    record: &mut [u8; 8],
    record_len: &mut usize,
) -> Option<TerminalCause> {
    if matches!(handshake, Handshake::Pending) {
        step_handshake(error_read, handshake, record, record_len);
    }
    if let Some(cause) = handshake_terminal_cause(handshake) {
        return Some(cause);
    }
    if matches!(handshake, Handshake::Pending) {
        // SE2a.1-C1, terminology corrected in SE2a.1-C2: EOF is
        // not the completion condition here. The handshake pipe is
        // separate from the merged output pipe: its write end is
        // held as a standalone descriptor by the pre-exec child
        // (it is NOT duplicated onto stderr — the output pipe is
        // what is dup2'd onto stdout/stderr), and sibling children
        // of this process caught between fork and execve can hold
        // an inherited copy, so EOF timing is not a reliable
        // signal. What the leader's exit establishes is narrower:
        // the child delivers its failure record (one atomic 8-byte
        // write) strictly before exiting, so once the leader is
        // observed exited, any record it sent is already in the
        // pipe and was drained by the step above. Zero drained
        // record bytes therefore establish that *no failure record
        // was delivered* — and with no failure reported through
        // the only pre-exec failure channel, the exit is
        // classified naturally (by its exit code or signal). This
        // does not by itself prove execve succeeded. A partial
        // record means the leader died mid-write: genuinely
        // unresolved, reported Uncertain.
        if *record_len == 0 {
            *handshake = Handshake::Succeeded;
            return None;
        }
        return Some(TerminalCause::Uncertain(format!(
            "partial spawn handshake record after leader exit ({record_len} of 8 bytes)"
        )));
    }
    None
}

#[derive(Debug, Clone, Copy)]
enum LeaderExit {
    Exited(i32),
    Signalled(i32),
}

impl LeaderExit {
    fn outcome(self) -> ExecOutcome {
        match self {
            LeaderExit::Exited(code) => ExecOutcome::Exited(code),
            LeaderExit::Signalled(sig) => ExecOutcome::Signalled(sig),
        }
    }
}

#[derive(Debug)]
enum TerminalCause {
    Natural(LeaderExit),
    Cancelled,
    TimedOut,
    SpawnFailed(String),
    Uncertain(String),
}

fn stage_name(stage: i32) -> &'static str {
    match stage {
        STAGE_SIGNAL => "signal state setup",
        STAGE_SETSID => "setsid",
        STAGE_DUP_STDOUT => "dup2 stdout",
        STAGE_DUP_STDERR => "dup2 stderr",
        STAGE_DUP_STDIN => "dup2 stdin",
        STAGE_CHDIR => "chdir",
        STAGE_EXEC => "execve",
        _ => "pre-exec setup",
    }
}

fn last_errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn errno_text(errno: i32) -> String {
    format!("{} (errno {})", io::Error::from_raw_os_error(errno), errno)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
unsafe fn child_errno() -> i32 {
    *libc::__errno_location()
}

#[cfg(target_os = "macos")]
unsafe fn child_errno() -> i32 {
    *libc::__error()
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
unsafe fn child_errno() -> i32 {
    0
}

struct Fd(i32);

impl Fd {
    fn raw(&self) -> i32 {
        self.0
    }
}

impl Drop for Fd {
    fn drop(&mut self) {
        if self.0 >= 0 {
            unsafe {
                libc::close(self.0);
            }
        }
    }
}

fn set_cloexec(fd: i32) -> Result<(), String> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(format!(
            "fcntl(F_GETFD) failed: {}",
            errno_text(last_errno())
        ));
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(format!(
            "fcntl(F_SETFD) failed: {}",
            errno_text(last_errno())
        ));
    }
    Ok(())
}

fn set_nonblock(fd: i32) -> Result<(), String> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(format!(
            "fcntl(F_GETFL) failed: {}",
            errno_text(last_errno())
        ));
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(format!(
            "fcntl(F_SETFL) failed: {}",
            errno_text(last_errno())
        ));
    }
    Ok(())
}

fn lift_fd(fd: Fd) -> Result<Fd, String> {
    if fd.raw() > 2 {
        set_cloexec(fd.raw())?;
        return Ok(fd);
    }
    // F_DUPFD_CLOEXEC: the lifted descriptor is close-on-exec from
    // the moment it exists (SE2a.1-C1/B1); the previous F_DUPFD +
    // separate fcntl had the same capture window as pipe().
    let new_fd = unsafe { libc::fcntl(fd.raw(), libc::F_DUPFD_CLOEXEC, 3) };
    if new_fd < 0 {
        return Err(format!(
            "fcntl(F_DUPFD_CLOEXEC) failed: {}",
            errno_text(last_errno())
        ));
    }
    let lifted = Fd(new_fd);
    // `fd` drops here, closing the original low descriptor.
    Ok(lifted)
}

struct SpawnPipes {
    out_read: Fd,
    out_write: Fd,
    err_read: Fd,
    err_write: Fd,
    stdin_read: Fd,
}

impl SpawnPipes {
    fn new() -> Result<SpawnPipes, String> {
        let (out_read, out_write) = make_pipe()?;
        set_nonblock(out_read.raw())?;
        let (err_read, err_write) = make_pipe()?;
        set_nonblock(err_read.raw())?;
        let (stdin_read, stdin_write) = make_pipe()?;
        // Closing the write end immediately makes the read end EOF.
        drop(stdin_write);
        Ok(SpawnPipes {
            out_read,
            out_write,
            err_read,
            err_write,
            stdin_read,
        })
    }
}

fn make_pipe() -> Result<(Fd, Fd), String> {
    let mut raw = [0 as libc::c_int; 2];
    // SE2a.1-C1 (B1): create both ends close-on-exec *atomically*
    // where the platform supports it. The previous sequence —
    // pipe() followed by a separate fcntl(F_SETFD, FD_CLOEXEC) —
    // left a window in which a concurrent fork in another thread
    // captured the descriptor without CLOEXEC; the creator's later
    // fcntl does not affect the forked copy, so the descriptor
    // survived that child's execve into an unrelated program
    // (measured: foreign descriptors visible in executed children,
    // and a handshake write end held open by a foreign child,
    // misclassifying a clean exit as Uncertain).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let result = unsafe { libc::pipe2(raw.as_mut_ptr(), libc::O_CLOEXEC) };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let result = unsafe { libc::pipe(raw.as_mut_ptr()) };
    if result != 0 {
        return Err(format!("pipe failed: {}", errno_text(last_errno())));
    }
    let read = Fd(raw[0]);
    let write = Fd(raw[1]);
    let read = lift_fd(read)?;
    let write = lift_fd(write)?;
    Ok((read, write))
}

/// Per-string transport limit, **including** the NUL terminator:
/// Linux `MAX_ARG_STRLEN`, defined by the kernel as 32 pages —
/// 131,072 bytes on the 4 KiB-page platforms this code runs on.
/// What this module *measures* is each string's byte length plus
/// one terminator byte; the limit it is compared against is that
/// derived constant. It is applied on every Unix platform as a
/// conservative policy bound (other platforms' own per-string
/// kernel limits differ — e.g. macOS has no identical constant —
/// so this is a deliberate conservative choice, not a claim that
/// every platform's kernel enforces exactly this value).
pub(crate) const MAX_ARG_STRING_BYTES: usize = 131_072;

/// The compiled-in aggregate figure: on Linux the kernel's
/// hard cap for argv+environment (2 MiB), used as the **cap** on
/// derived limits — never as a fallback value in its own right
/// (SE2a.2-C1 correction B2-R: the original B2 code fell back to
/// this constant when `sysconf` failed, which overstates
/// capacity whenever `RLIMIT_STACK` is reduced, since the real
/// kernel limit is one quarter of the stack limit). On other
/// Unix platforms this is the platform's fixed figure (macOS
/// `ARG_MAX` is a genuine fixed 256 KiB limit, not a fallback).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) const TRANSPORT_AGGREGATE_LIMIT: usize = 2_097_152;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(crate) const TRANSPORT_AGGREGATE_LIMIT: usize = 262_144;

/// Where the aggregate transport limit came from. Reported
/// honestly in refusal messages: a derived or fixed value is
/// never presented as a runtime-queried one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransportLimitSource {
    /// `sysconf(_SC_ARG_MAX)` returned a positive value.
    Sysconf,
    /// Derived from `getrlimit(RLIMIT_STACK)` after the sysconf
    /// query failed (B2-R).
    StackDerived,
    /// The platform's fixed compiled-in figure (non-Linux Unix).
    /// Constructed only on non-Linux Unix; on Linux the variant
    /// exists so the source reporting in `transport_size_error`
    /// is exhaustive across platforms.
    #[allow(dead_code)]
    FixedPlatform,
    /// No source could establish a capacity; the request must
    /// be refused before spawn.
    Unavailable,
}

/// Derive the aggregate limit from a stack rlimit (B2-R): the
/// Linux kernel allows argv+environment up to one quarter of
/// the stack limit. `RLIM_INFINITY` is substituted with the
/// kernel's default stack bound (`_STK_LIM`, 8 MiB), matching
/// the kernel's own substitution, and the result is capped at
/// the kernel's 2 MiB hard cap. A zero rlimit establishes
/// nothing and yields `None`.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn stack_derived_aggregate_limit(rlim_cur: libc::rlim_t) -> Option<usize> {
    if rlim_cur == 0 {
        return None;
    }
    let stack = if rlim_cur == libc::RLIM_INFINITY {
        8 * 1024 * 1024
    } else {
        rlim_cur
    };
    let derived = (stack / 4).min(TRANSPORT_AGGREGATE_LIMIT as libc::rlim_t);
    usize::try_from(derived).ok()
}

/// The aggregate argv+environment transport limit in force and
/// its source. On Linux the kernel's limit is coupled to
/// `RLIMIT_STACK` (one quarter of the stack limit, capped), so
/// the limit is obtained at runtime via `sysconf(_SC_ARG_MAX)`
/// (SE2a.2 correction B2). If that query fails or returns an
/// indeterminate/non-positive value, the limit is **derived**
/// from `getrlimit(RLIMIT_STACK)` (correction B2-R) — the flat
/// 2 MiB constant is not a safe fallback under a reduced stack
/// limit, as a forced sysconf failure under a 1 MiB stack
/// demonstrated (the request was spawned and died at `execve`
/// with E2BIG instead of being refused before fork). If neither
/// source yields a value above the overhead reserve, the source
/// is `Unavailable` and the caller must refuse before spawn:
/// capacity that cannot be established is not capacity. Other
/// Unix platforms use their fixed platform figure directly.
pub(crate) fn aggregate_transport_limit() -> (Option<usize>, TransportLimitSource) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let value = unsafe { libc::sysconf(libc::_SC_ARG_MAX) };
        if value > 0 {
            return (Some(value as usize), TransportLimitSource::Sysconf);
        }
        let mut rl: libc::rlimit = unsafe { mem::zeroed() };
        if unsafe { libc::getrlimit(libc::RLIMIT_STACK, &mut rl) } == 0 {
            if let Some(derived) = stack_derived_aggregate_limit(rl.rlim_cur) {
                if derived > TRANSPORT_OVERHEAD_RESERVE {
                    return (Some(derived), TransportLimitSource::StackDerived);
                }
            }
        }
        (None, TransportLimitSource::Unavailable)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        (
            Some(TRANSPORT_AGGREGATE_LIMIT),
            TransportLimitSource::FixedPlatform,
        )
    }
}

/// Bytes of the aggregate limit reserved for invocation and
/// kernel overhead (argv/env pointer vectors, auxiliary vector
/// and stack headroom), never offered to caller data.
pub(crate) const TRANSPORT_OVERHEAD_RESERVE: usize = 32_768;

/// Validate the transport representation sizes before spawn
/// (SE2a.2). `argv` and `env` are the exact byte strings that will
/// be handed to `execve` (environment entries already joined as
/// `name=value`), without their terminators. Returns a
/// content-free description of the violated limit (sizes only —
/// never argument or environment content) or `None` when the
/// representation fits. This capacity is a property of the
/// transport, distinct from the 128 KiB proposal ceiling on the
/// model-facing command source (`MAX_SHELL_COMMAND_BYTES`).
pub(crate) fn transport_size_error(argv: &[&[u8]], env: &[&[u8]]) -> Option<String> {
    for bytes in argv.iter().chain(env.iter()) {
        if bytes.len() + 1 > MAX_ARG_STRING_BYTES {
            return Some(format!(
                "transport size: one argument/environment string is {} bytes including its terminator, exceeding the per-string limit of {} bytes",
                bytes.len() + 1,
                MAX_ARG_STRING_BYTES
            ));
        }
    }
    let strings: usize = argv
        .iter()
        .chain(env.iter())
        .map(|b| b.len() + 1)
        .sum();
    let pointers = (argv.len() + env.len() + 2) * std::mem::size_of::<*const libc::c_char>();
    let total = strings + pointers;
    let (aggregate_limit, source) = aggregate_transport_limit();
    let Some(aggregate_limit) = aggregate_limit else {
        // B2-R: capacity could not be established from any
        // source — refuse before spawn rather than guess.
        return Some(
            "transport size: aggregate argv+environment capacity could not be established \
             (sysconf(_SC_ARG_MAX) failed and no valid limit could be derived from \
             getrlimit(RLIMIT_STACK)); refusing before spawn"
                .to_string(),
        );
    };
    let usable = aggregate_limit.saturating_sub(TRANSPORT_OVERHEAD_RESERVE);
    if total > usable {
        let limit_source = match source {
            TransportLimitSource::Sysconf => {
                "runtime aggregate limit from sysconf(_SC_ARG_MAX)"
            }
            TransportLimitSource::StackDerived => {
                "aggregate limit derived from getrlimit(RLIMIT_STACK) \
                 (one quarter of the stack limit, capped)"
            }
            TransportLimitSource::FixedPlatform => "platform aggregate limit",
            TransportLimitSource::Unavailable => {
                unreachable!("Unavailable carries no limit value")
            }
        };
        return Some(format!(
            "transport size: argv+environment occupy {total} bytes (strings, terminators and pointer vectors), exceeding the usable transport capacity of {usable} bytes ({limit_source} {aggregate_limit} minus {} bytes reserved for invocation overhead)",
            TRANSPORT_OVERHEAD_RESERVE
        ));
    }
    None
}

struct PreparedExec {
    executable: CString,
    _argv_strings: Vec<CString>,
    argv_ptrs: Vec<*const libc::c_char>,
    _env_strings: Vec<CString>,
    env_ptrs: Vec<*const libc::c_char>,
    cwd: CString,
}

impl PreparedExec {
    fn new(spec: &UnixProcessSpec) -> Result<PreparedExec, String> {
        let executable = CString::new(spec.executable.as_os_str().as_bytes())
            .map_err(|_| "executable path contains NUL".to_string())?;

        let mut argv_strings = Vec::with_capacity(1 + spec.args.len());
        argv_strings.push(executable.clone());
        for (index, arg) in spec.args.iter().enumerate() {
            let c = CString::new(arg.as_bytes())
                .map_err(|_| format!("argument {index} contains NUL"))?;
            argv_strings.push(c);
        }
        let mut argv_ptrs: Vec<*const libc::c_char> =
            argv_strings.iter().map(|c| c.as_ptr()).collect();
        argv_ptrs.push(std::ptr::null());

        let mut env_strings = Vec::with_capacity(spec.env.len());
        for (index, (key, value)) in spec.env.iter().enumerate() {
            let key_bytes = key.as_bytes();
            let value_bytes = value.as_bytes();
            if key_bytes.is_empty() {
                return Err(format!("environment entry {index} has an empty name"));
            }
            if key_bytes.contains(&b'=') {
                return Err(format!("environment entry {index} name contains '='"));
            }
            if key_bytes.contains(&0) || value_bytes.contains(&0) {
                return Err(format!("environment entry {index} contains NUL"));
            }
            let mut joined = Vec::with_capacity(key_bytes.len() + 1 + value_bytes.len());
            joined.extend_from_slice(key_bytes);
            joined.push(b'=');
            joined.extend_from_slice(value_bytes);
            env_strings.push(
                CString::new(joined)
                    .map_err(|_| format!("environment entry {index} contains NUL"))?,
            );
        }
        let mut env_ptrs: Vec<*const libc::c_char> =
            env_strings.iter().map(|c| c.as_ptr()).collect();
        env_ptrs.push(std::ptr::null());

        let cwd = CString::new(spec.cwd.as_os_str().as_bytes())
            .map_err(|_| "working directory path contains NUL".to_string())?;

        // SE2a.2: enforce representable transport sizes before any
        // spawn work, so an oversized representation is a proven
        // pre-exec failure (`SpawnFailed`), never an execve E2BIG
        // discovered after the fork.
        {
            let argv_refs: Vec<&[u8]> =
                argv_strings.iter().map(|c| c.as_bytes()).collect();
            let env_refs: Vec<&[u8]> =
                env_strings.iter().map(|c| c.as_bytes()).collect();
            if let Some(reason) = transport_size_error(&argv_refs, &env_refs) {
                return Err(reason);
            }
        }

        Ok(PreparedExec {
            executable,
            _argv_strings: argv_strings,
            argv_ptrs,
            _env_strings: env_strings,
            env_ptrs,
            cwd,
        })
    }
}

#[repr(C)]
struct ChildErrorRecord {
    stage: i32,
    errno: i32,
}

unsafe fn write_child_error(error_fd: i32, stage: i32, errno: i32) -> ! {
    let record = ChildErrorRecord { stage, errno };
    let bytes = std::slice::from_raw_parts(
        &record as *const ChildErrorRecord as *const u8,
        mem::size_of::<ChildErrorRecord>(),
    );
    let mut written = 0usize;
    while written < bytes.len() {
        let n = libc::write(
            error_fd,
            bytes[written..].as_ptr() as *const libc::c_void,
            bytes.len() - written,
        );
        if n > 0 {
            written += n as usize;
        } else if n < 0 && child_errno() == libc::EINTR {
            continue;
        } else {
            break;
        }
    }
    libc::_exit(127)
}

/// The highest signal number sanitised in the child: on Linux
/// the full range through `SIGRTMAX` (64), covering the realtime
/// signals; elsewhere the portable range through 31.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn max_signal_number() -> i32 {
    libc::SIGRTMAX()
}
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn max_signal_number() -> i32 {
    31
}

/// Child signal-state policy (SE2a.2, integration obligation 1;
/// correction B3): the executed program starts with an **empty
/// signal mask** and with every signal that the host process was
/// *ignoring* reset to its default disposition, across the full
/// supported signal range — on Linux including the realtime
/// signals `SIGRTMIN..=SIGRTMAX`. Dispositions the host set to a
/// handler cannot survive `execve` anyway (the kernel resets
/// caught signals to the default), so the only inherited state
/// that can leak into the child is the mask and `SIG_IGN`
/// dispositions — both are sanitised here.
///
/// Ordering: dispositions are restored **first**, while the
/// inherited mask still blocks any signal whose disposition is
/// being changed; the mask is cleared **last**, so no sanitised
/// signal is ever observable in a half-restored state. This runs
/// after `setsid` (see `exec_child`): the child's independent
/// session is established before the sanitised state can be
/// exposed to anything.
///
/// Reserved-signal query failures are handled explicitly and
/// narrowly (SE2a.2-C1 correction B3-R): a query failure is
/// **skipped** only when it is the recognised reserved-signal
/// failure — on Linux/glibc, signals 32 and 33 (reserved by
/// glibc for NPTL; the kernel rejects disposition queries for
/// them) failing with `EINVAL`. Those two are never claimed as
/// covered. **Any other** query failure is an unexpected setup
/// failure and is reported through the validated pre-exec
/// handshake (stage `STAGE_SIGNAL`) carrying the actual error
/// number, exactly like a signal that was successfully queried
/// as ignored but cannot be reset. `pthread_sigmask`
/// returns its error number directly (it does not set `errno`);
/// that returned value is what is reported. Only
/// async-signal-safe calls are used (`sigaction`, `sigemptyset`,
/// `pthread_sigmask`). The parent's own mask and dispositions are
/// never touched: this runs in the forked child only.
/// Whether a `sigaction` query failure is the recognised
/// reserved-signal failure that may be skipped (B3-R): on
/// Linux/glibc exactly signals 32 and 33 — the pair glibc
/// reserves for NPTL, below `SIGRTMIN` (34) — failing with
/// `EINVAL`. No reserved pair is known on other Unix platforms,
/// so there no query failure is recognised and every failure is
/// reported. Matching is on the signal number **and** the error
/// number: an `EIO` (or any other error) on those signals, or an
/// `EINVAL` on any other signal, is unexpected and must not be
/// silently skipped.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn is_recognised_reserved_signal_failure(sig: i32, err: i32) -> bool {
    (sig == 32 || sig == 33) && err == libc::EINVAL
}
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn is_recognised_reserved_signal_failure(_sig: i32, _err: i32) -> bool {
    false
}

unsafe fn reset_child_signal_state(error_write: i32) {
    let max_sig = max_signal_number();
    let mut sig = 1;
    while sig <= max_sig {
        if sig != libc::SIGKILL && sig != libc::SIGSTOP {
            let mut old: libc::sigaction = mem::zeroed();
            if libc::sigaction(sig, std::ptr::null(), &mut old) != 0 {
                // Query failed. Only the recognised reserved
                // signals may be skipped (see the policy above);
                // anything else is a proven setup failure and is
                // reported with its actual error number.
                let err = child_errno();
                if !is_recognised_reserved_signal_failure(sig, err) {
                    write_child_error(error_write, STAGE_SIGNAL, err);
                }
            } else if old.sa_sigaction == libc::SIG_IGN {
                let mut act: libc::sigaction = mem::zeroed();
                act.sa_sigaction = libc::SIG_DFL;
                libc::sigemptyset(&mut act.sa_mask);
                if libc::sigaction(sig, &act, std::ptr::null_mut()) != 0 {
                    write_child_error(error_write, STAGE_SIGNAL, child_errno());
                }
            }
        }
        sig += 1;
    }
    // Unblock last: restore dispositions before exposing the
    // child to delivery under the sanitised state.
    let mut empty: libc::sigset_t = mem::zeroed();
    libc::sigemptyset(&mut empty);
    let rc = libc::pthread_sigmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut());
    if rc != 0 {
        write_child_error(error_write, STAGE_SIGNAL, rc);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn exec_child(
    executable: *const libc::c_char,
    argv: *const *const libc::c_char,
    envp: *const *const libc::c_char,
    cwd: *const libc::c_char,
    error_write: i32,
    error_read: i32,
    output_read: i32,
    output_write: i32,
    stdin_read: i32,
) -> ! {
    libc::close(error_read);
    libc::close(output_read);

    // The child's independent session is established first
    // (correction B3): only then is the signal state sanitised,
    // so the sanitised behaviour is never exposed before the
    // session exists.
    if libc::setsid() < 0 {
        write_child_error(error_write, STAGE_SETSID, child_errno());
    }
    reset_child_signal_state(error_write);
    if libc::dup2(output_write, libc::STDOUT_FILENO) < 0 {
        write_child_error(error_write, STAGE_DUP_STDOUT, child_errno());
    }
    if libc::dup2(output_write, libc::STDERR_FILENO) < 0 {
        write_child_error(error_write, STAGE_DUP_STDERR, child_errno());
    }
    if output_write > 2 {
        libc::close(output_write);
    }
    if libc::dup2(stdin_read, libc::STDIN_FILENO) < 0 {
        write_child_error(error_write, STAGE_DUP_STDIN, child_errno());
    }
    if stdin_read > 2 {
        libc::close(stdin_read);
    }
    if libc::chdir(cwd) < 0 {
        write_child_error(error_write, STAGE_CHDIR, child_errno());
    }
    libc::execve(executable, argv, envp);
    write_child_error(error_write, STAGE_EXEC, child_errno())
}

fn step_handshake(
    error_read: &mut Option<Fd>,
    handshake: &mut Handshake,
    record: &mut [u8; 8],
    record_len: &mut usize,
) {
    let Some(fd) = error_read.as_ref() else {
        *handshake = Handshake::Malformed("spawn handshake descriptor missing".to_string());
        return;
    };
    let fd_raw = fd.raw();
    loop {
        if *record_len == record.len() {
            break;
        }
        let need = record.len() - *record_len;
        let n = unsafe {
            libc::read(
                fd_raw,
                record[*record_len..].as_mut_ptr() as *mut libc::c_void,
                need,
            )
        };
        if n > 0 {
            *record_len += n as usize;
            if *record_len == record.len() {
                let stage = i32::from_ne_bytes([record[0], record[1], record[2], record[3]]);
                let errno = i32::from_ne_bytes([record[4], record[5], record[6], record[7]]);
                // SE2a.1-C1: validate the complete record before
                // classifying it as a spawn failure. A record whose
                // stage is not one the child can send, or whose
                // errno is not a plausible errno value, is not
                // evidence of a pre-exec failure — it is a
                // malformed handshake and the outcome is Uncertain,
                // never a fabricated SpawnFailed.
                let valid_stage = matches!(
                    stage,
                    STAGE_SIGNAL
                        | STAGE_SETSID
                        | STAGE_DUP_STDOUT
                        | STAGE_DUP_STDERR
                        | STAGE_DUP_STDIN
                        | STAGE_CHDIR
                        | STAGE_EXEC
                );
                let valid_errno = errno > 0 && errno < 4096;
                *handshake = if valid_stage && valid_errno {
                    Handshake::Failed { stage, errno }
                } else {
                    Handshake::Malformed(format!(
                        "invalid spawn handshake record (stage {stage}, errno {errno})"
                    ))
                };
                *error_read = None;
                return;
            }
        } else if n == 0 {
            if *record_len == 0 {
                *handshake = Handshake::Succeeded;
            } else {
                *handshake = Handshake::Malformed(format!(
                    "incomplete spawn handshake record ({}/8 bytes)",
                    *record_len
                ));
            }
            *error_read = None;
            return;
        } else {
            let errno = last_errno();
            if errno == libc::EINTR {
                continue;
            }
            if errno == libc::EAGAIN || errno == libc::EWOULDBLOCK {
                return;
            }
            *handshake = Handshake::Malformed(format!(
                "spawn handshake read failed: {}",
                errno_text(errno)
            ));
            *error_read = None;
            return;
        }
    }
}

/// Why a final drain stopped (SE2a.3, obligation 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainStop {
    /// The pipe reached EOF: capture is complete.
    Eof,
    /// The final-drain byte cap stopped capture.
    Cap,
    /// The final-drain time bound stopped capture.
    Deadline,
    /// A read error stopped capture.
    ReadError,
}

/// Accounting for one final drain (SE2a.3, obligation 7).
/// Counts are exact for what the drain itself observed; when
/// `unobserved_remaining_possible` is true the byte counts are
/// lower bounds on the stream, never totals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrainReport {
    /// Bytes handed to the consumer during the final drain.
    pub handed_to_consumer: usize,
    /// Bytes read from the pipe during the final drain but not
    /// handed over because the cap had been reached (observed
    /// discarded tail — bytes still in the pipe are *not*
    /// counted here; they are unobserved, see below).
    pub discarded_observed: usize,
    /// Whether the pipe reached EOF during the drain.
    pub eof_reached: bool,
    /// What stopped the drain.
    pub stop: DrainStop,
    /// Whether output may remain that the drain never observed
    /// (cap/deadline/read-error stops, or an escaped pipe
    /// holder). `Complete` capture may only be claimed when
    /// this is false and `eof_reached` is true.
    pub unobserved_remaining_possible: bool,
}

impl DrainReport {
    /// Capture is complete only on EOF with no capture stop.
    pub fn is_complete(&self) -> bool {
        self.eof_reached && self.stop == DrainStop::Eof && !self.unobserved_remaining_possible
    }

    fn already_eof() -> DrainReport {
        DrainReport {
            handed_to_consumer: 0,
            discarded_observed: 0,
            eof_reached: true,
            stop: DrainStop::Eof,
            unobserved_remaining_possible: false,
        }
    }
}

struct OutputReader<'a, F: FnMut(&[u8])> {
    fd: Option<Fd>,
    eof: bool,
    /// A read failure ended capture before (or during) the final drain.
    /// Kept separate from `eof` and from the takeable `error` text so
    /// reporting or taking the diagnostic never erases the terminal
    /// capture state: final drain must report `ReadError`, never EOF.
    capture_failed: bool,
    error: Option<String>,
    consumer: &'a mut F,
    /// Report of the most recent final drain, if one ran.
    drain_report: Option<DrainReport>,
}

impl<'a, F: FnMut(&[u8])> OutputReader<'a, F> {
    fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    fn drain_bounded(&mut self) {
        if self.eof {
            return;
        }
        let Some(fd) = self.fd.as_ref() else {
            self.eof = true;
            return;
        };
        let fd = fd.raw();
        let mut buf = [0u8; OUTPUT_READ_CHUNK];
        for _ in 0..READ_CHUNKS_PER_TURN {
            match read_once(fd, &mut buf) {
                ReadOnce::Data(n) => (self.consumer)(&buf[..n]),
                ReadOnce::WouldBlock => break,
                ReadOnce::Eof => {
                    self.eof = true;
                    break;
                }
                ReadOnce::Error(errno) => {
                    self.eof = true;
                    self.capture_failed = true;
                    self.error = Some(format!("output pipe read failed: {}", errno_text(errno)));
                    break;
                }
            }
        }
    }

    fn final_drain(&mut self) {
        // Test hook (obligations debt 10): when armed, deliver
        // the marker immediately after entry so a consumer can
        // stage a panic that is provably inside the final drain,
        // not the cleanup drain.
        if test_seams::PANIC_IN_FINAL_DRAIN.swap(false, Ordering::SeqCst) {
            (self.consumer)(FINAL_DRAIN_HOOK_MARKER);
        }
        if self.capture_failed {
            self.drain_report = Some(DrainReport {
                handed_to_consumer: 0,
                discarded_observed: 0,
                eof_reached: false,
                stop: DrainStop::ReadError,
                unobserved_remaining_possible: true,
            });
            return;
        }
        if self.eof {
            self.drain_report = Some(DrainReport::already_eof());
            return;
        }
        let mut report = DrainReport {
            handed_to_consumer: 0,
            discarded_observed: 0,
            eof_reached: false,
            stop: DrainStop::Deadline,
            unobserved_remaining_possible: true,
        };
        let deadline = Instant::now() + FINAL_DRAIN_BOUND;
        let mut buf = [0u8; OUTPUT_READ_CHUNK];
        'outer: loop {
            let Some(fd) = self.fd.as_ref() else {
                self.eof = true;
                report.eof_reached = true;
                report.stop = DrainStop::Eof;
                report.unobserved_remaining_possible = false;
                break 'outer;
            };
            let fd = fd.raw();
            while report.handed_to_consumer < FINAL_DRAIN_MAX_BYTES {
                match read_once(fd, &mut buf) {
                    ReadOnce::Data(n) => {
                        let take = n.min(FINAL_DRAIN_MAX_BYTES - report.handed_to_consumer);
                        if take > 0 {
                            (self.consumer)(&buf[..take]);
                            report.handed_to_consumer += take;
                        }
                        if take < n {
                            // The remainder of this chunk was
                            // read but cannot be handed over:
                            // observed discarded tail. Anything
                            // still in the pipe is unobserved.
                            report.discarded_observed += n - take;
                            report.stop = DrainStop::Cap;
                            break 'outer;
                        }
                    }
                    ReadOnce::WouldBlock => break,
                    ReadOnce::Eof => {
                        self.eof = true;
                        report.eof_reached = true;
                        report.stop = DrainStop::Eof;
                        report.unobserved_remaining_possible = false;
                        break 'outer;
                    }
                    ReadOnce::Error(_) => {
                        self.capture_failed = true;
                        report.stop = DrainStop::ReadError;
                        report.unobserved_remaining_possible = true;
                        break 'outer;
                    }
                }
            }
            if report.handed_to_consumer >= FINAL_DRAIN_MAX_BYTES {
                report.stop = DrainStop::Cap;
                break 'outer;
            }
            let now = Instant::now();
            if now >= deadline {
                report.stop = DrainStop::Deadline;
                break 'outer;
            }
            let wait = (deadline - now).min(SUPERVISOR_POLL_SLICE);
            if poll_readable(Some(fd), None, wait).is_err() {
                self.capture_failed = true;
                report.stop = DrainStop::ReadError;
                report.unobserved_remaining_possible = true;
                break 'outer;
            }
        }
        self.drain_report = Some(report);
    }

    fn close(&mut self) {
        self.fd = None;
        self.eof = true;
    }
}

enum ReadOnce {
    Data(usize),
    WouldBlock,
    Eof,
    Error(i32),
}

fn read_once(fd: i32, buf: &mut [u8]) -> ReadOnce {
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n > 0 {
            return ReadOnce::Data(n as usize);
        }
        if n == 0 {
            return ReadOnce::Eof;
        }
        let errno = last_errno();
        if errno == libc::EINTR {
            continue;
        }
        if errno == libc::EAGAIN || errno == libc::EWOULDBLOCK {
            return ReadOnce::WouldBlock;
        }
        return ReadOnce::Error(errno);
    }
}

fn poll_readable(
    output_fd: Option<i32>,
    error_fd: Option<i32>,
    timeout: Duration,
) -> Result<(), String> {
    if output_fd.is_none() && error_fd.is_none() {
        if !timeout.is_zero() {
            std::thread::sleep(timeout);
        }
        return Ok(());
    }
    let mut fds = [
        libc::pollfd {
            fd: output_fd.unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: error_fd.unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let timeout_ms = timeout.as_millis().min(i32::MAX as u128) as libc::c_int;
    loop {
        let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
        if result >= 0 {
            return Ok(());
        }
        let errno = last_errno();
        if errno == libc::EINTR {
            return Ok(());
        }
        return Err(format!("poll failed: {}", errno_text(errno)));
    }
}

fn poll_wait_time(deadline: Option<Instant>) -> Duration {
    match deadline {
        Some(deadline) => {
            let now = Instant::now();
            if now >= deadline {
                Duration::ZERO
            } else {
                (deadline - now).min(SUPERVISOR_POLL_SLICE)
            }
        }
        None => SUPERVISOR_POLL_SLICE,
    }
}

fn observe_leader(pid: i32) -> Result<Option<LeaderExit>, String> {
    loop {
        let mut info: libc::siginfo_t = unsafe { mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        if result == 0 {
            let reported_pid = unsafe { info.si_pid() };
            if reported_pid == 0 {
                return Ok(None);
            }
            if reported_pid != pid {
                return Err("waitid reported an unexpected child identity".to_string());
            }
            let status = unsafe { info.si_status() };
            return match info.si_code {
                libc::CLD_EXITED => Ok(Some(LeaderExit::Exited(status))),
                libc::CLD_KILLED | libc::CLD_DUMPED => Ok(Some(LeaderExit::Signalled(status))),
                // Darwin was observed in CI returning a pending stop event
                // through waitid even when only WEXITED was requested.
                // Stop/continue notifications are non-terminal: the owned
                // leader is still running (or stopped) and must not be
                // mistaken for an exit.
                libc::CLD_STOPPED | libc::CLD_CONTINUED => Ok(None),
                other => Err(format!("waitid returned unexpected code {other}")),
            };
        }
        let errno = last_errno();
        if errno == libc::EINTR {
            continue;
        }
        if errno == libc::ECHILD {
            return Err("waitid reported ECHILD while the owned leader was unreaped".to_string());
        }
        return Err(format!("waitid failed: {}", errno_text(errno)));
    }
}

/// Revalidate that `pid` is still our unreaped child before signalling.
/// If an exit was already cached, a fresh observation must still report
/// the exited child; `ECHILD` (or any loss of observability) means a
/// foreign reaper took ownership and no signal may be sent.
fn revalidate_ownership(pid: i32, exit: &mut Option<LeaderExit>) -> Result<(), String> {
    match observe_leader(pid) {
        Ok(Some(observed)) => {
            if exit.is_none() {
                *exit = Some(observed);
            }
            Ok(())
        }
        Ok(None) => {
            if exit.is_some() {
                Err("leader is no longer observable as our unreaped exited child".to_string())
            } else {
                // Still our live child.
                Ok(())
            }
        }
        Err(reason) => Err(reason),
    }
}

enum ReapOutcome {
    Reaped,
    OwnershipLost(String),
    Failed(String),
}

fn reap_leader(pid: i32) -> ReapOutcome {
    loop {
        let mut status = 0 as libc::c_int;
        let result = unsafe { libc::waitpid(pid, &mut status, 0) };
        if result == pid {
            return ReapOutcome::Reaped;
        }
        if result < 0 {
            let errno = last_errno();
            if errno == libc::EINTR {
                continue;
            }
            if errno == libc::ECHILD {
                return ReapOutcome::OwnershipLost(
                    "waitpid reported ECHILD: leader is no longer our unreaped child".to_string(),
                );
            }
            return ReapOutcome::Failed(format!("waitpid failed: {}", errno_text(errno)));
        }
        return ReapOutcome::Failed("waitpid returned an unexpected pid".to_string());
    }
}

fn send_group_or_leader_signal(pid: i32, signal: i32) -> Result<(), String> {
    let group_result = unsafe { libc::kill(-pid, signal) };
    if group_result == 0 {
        return Ok(());
    }
    let group_errno = last_errno();
    if group_errno == libc::ESRCH || group_errno == libc::EPERM {
        // On Darwin a process group whose only member is an unreaped
        // zombie leader reports EPERM for a group signal; fall back to
        // the direct leader and let the caller confirm whether any
        // live owned target remains.
        let leader_result = unsafe { libc::kill(pid, signal) };
        if leader_result == 0 {
            return Ok(());
        }
        let leader_errno = last_errno();
        if leader_errno == libc::ESRCH {
            return Ok(());
        }
        return Err(format!(
            "group signal {signal} failed: {}; leader signal failed: {}",
            errno_text(group_errno),
            errno_text(leader_errno)
        ));
    }
    Err(format!(
        "group signal {signal} failed: {}",
        errno_text(group_errno)
    ))
}

enum SignalFailure {
    /// Ownership of the leader identity was lost before signalled.
    OwnershipLost(String),
    Failed(String),
}

/// Send a signal to the owned group/leader, distinguishing a real
/// signal failure from a no-live-target race (for example Darwin's
/// EPERM for a zombie-only group after the leader exited between the
/// liveness check and the kill). Ownership is revalidated immediately
/// before every signal (including KILL escalation after a cached exit);
/// no signal is sent after ownership loss. This narrows the reuse race
/// but does not eliminate the host-wide foreign-reaper prerequisite.
fn signal_with_confirmation(
    pid: i32,
    signal: i32,
    exit: &mut Option<LeaderExit>,
) -> Result<(), SignalFailure> {
    if let Err(reason) = revalidate_ownership(pid, exit) {
        return Err(SignalFailure::OwnershipLost(reason));
    }
    match send_group_or_leader_signal(pid, signal) {
        Ok(()) => Ok(()),
        Err(signal_error) => {
            match observe_leader(pid) {
                Ok(Some(observed)) => {
                    if exit.is_none() {
                        *exit = Some(observed);
                    }
                }
                Ok(None) => {
                    if exit.is_some() {
                        return Err(SignalFailure::OwnershipLost(
                            "leader is no longer observable as our unreaped exited child"
                                .to_string(),
                        ));
                    }
                }
                Err(observe_error) => {
                    return Err(SignalFailure::OwnershipLost(observe_error));
                }
            }
            match group_live_members(pid, exit.map(|_| pid)) {
                Ok(0) if exit.is_some() => Ok(()),
                Ok(_) => Err(SignalFailure::Failed(signal_error)),
                Err(member_error) => Err(SignalFailure::Failed(format!(
                    "{signal_error}; process-group liveness check failed: {member_error}"
                ))),
            }
        }
    }
}

/// Count live (non-zombie) members of `pgid`. When the leader's exit
/// has been observed with `WNOWAIT`, its pid is explicitly excluded
/// so the unreaped zombie leader is never mistaken for a live member.
///
/// Fail-closed (SE2a.3-C1 B11/N3): only established disappearance
/// during enumeration (`ENOENT`/`ESRCH`) is skippable. Any unreadable
/// entry, unexpected read error or malformed `/proc/<pid>/stat` record
/// returns an error so settlement treats the group as unresolved
/// rather than falsely confirming it empty. `/proc/<pid>/stat` is read
/// and parsed as bytes: the process name (`comm`) is arbitrary bytes
/// and is never required to be UTF-8.
#[cfg(target_os = "linux")]
fn group_live_members_in(
    proc_root: &std::path::Path,
    pgid: i32,
    exclude_leader: Option<i32>,
) -> Result<usize, String> {
    use std::io::ErrorKind;
    fn is_disappearance(error: &std::io::Error) -> bool {
        error.kind() == ErrorKind::NotFound
            || matches!(
                error.raw_os_error(),
                Some(code) if code == libc::ENOENT || code == libc::ESRCH
            )
    }
    fn parse_stat_i32(field: &[u8], what: &str) -> Result<i32, String> {
        std::str::from_utf8(field)
            .ok()
            .and_then(|text| text.parse::<i32>().ok())
            .ok_or_else(|| format!("malformed process stat: invalid {what}"))
    }
    let entries = std::fs::read_dir(proc_root)
        .map_err(|e| format!("read process root failed: {e}"))?;
    let mut live = 0usize;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if is_disappearance(&error) => continue,
            Err(error) => return Err(format!("read process entry failed: {error}")),
        };
        let name = entry.file_name();
        let name_bytes = name.as_bytes();
        if name_bytes.is_empty() || !name_bytes.iter().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let entry_pid = std::str::from_utf8(name_bytes)
            .ok()
            .and_then(|s| s.parse::<i32>().ok())
            .ok_or_else(|| "unparseable numeric process entry".to_string())?;
        if exclude_leader == Some(entry_pid) {
            continue;
        }
        let path = entry.path().join("stat");
        let stat = match std::fs::read(&path) {
            Ok(stat) => stat,
            Err(error) if is_disappearance(&error) => continue,
            Err(error) => return Err(format!("read process stat failed: {error}")),
        };
        let Some(close) = stat.iter().rposition(|&byte| byte == b')') else {
            return Err("malformed process stat: missing command terminator".to_string());
        };
        let rest = &stat[close + 1..];
        let mut fields = rest
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|field| !field.is_empty());
        let Some(state) = fields.next() else {
            return Err("malformed process stat: missing state".to_string());
        };
        if state.len() != 1 || !state[0].is_ascii() {
            return Err("malformed process stat: invalid state".to_string());
        }
        let ppid = fields
            .next()
            .ok_or_else(|| "malformed process stat: missing parent".to_string())?;
        parse_stat_i32(ppid, "parent")?;
        let pgrp = fields.next().ok_or_else(|| {
            "malformed process stat: missing process group".to_string()
        })?;
        let pgrp = parse_stat_i32(pgrp, "process group")?;
        let zombie = matches!(state, b"Z" | b"X" | b"x");
        if pgrp == pgid && !zombie {
            live += 1;
        }
    }
    Ok(live)
}

#[cfg(target_os = "linux")]
fn group_live_members_impl(pgid: i32, exclude_leader: Option<i32>) -> Result<usize, String> {
    group_live_members_in(std::path::Path::new("/proc"), pgid, exclude_leader)
}

#[cfg(target_os = "macos")]
fn group_live_members_impl(pgid: i32, exclude_leader: Option<i32>) -> Result<usize, String> {
    unsafe {
        let mut slots = 512usize;
        loop {
            let mut pids: Vec<libc::pid_t> = vec![0; slots];
            let bytes_len = slots
                .checked_mul(mem::size_of::<libc::pid_t>())
                .ok_or_else(|| "process-group enumeration size overflow".to_string())?;
            let buffer_len = bytes_len.min(i32::MAX as usize) as libc::c_int;
            let result =
                libc::proc_listpgrppids(pgid, pids.as_mut_ptr() as *mut libc::c_void, buffer_len);
            if result < 0 {
                return Err(format!(
                    "proc_listpgrppids failed: {}",
                    errno_text(last_errno())
                ));
            }
            let returned = result as usize;
            let filled_bytes = returned >= bytes_len;
            let filled_count = returned >= slots;
            if (filled_bytes || filled_count) && slots < 65536 {
                slots *= 2;
                continue;
            }
            let mut live = 0usize;
            for &pid in &pids {
                if pid <= 0 || exclude_leader == Some(pid) {
                    continue;
                }
                let mut info: libc::proc_bsdinfo = mem::zeroed();
                let size = mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
                let got = libc::proc_pidinfo(
                    pid as libc::c_int,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    &mut info as *mut libc::proc_bsdinfo as *mut libc::c_void,
                    size,
                );
                if got == size {
                    if info.pbi_status != libc::SZOMB && info.pbi_pgid == pgid as u32 {
                        live += 1;
                    }
                } else {
                    let errno = last_errno();
                    if errno == libc::ESRCH {
                        continue;
                    }
                    let alive = libc::kill(pid, 0);
                    if alive == 0 || last_errno() == libc::EPERM {
                        live += 1;
                    }
                }
            }
            return Ok(live);
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn group_live_members_impl(_pgid: i32, _exclude_leader: Option<i32>) -> Result<usize, String> {
    Err("process-group liveness enumeration is unsupported on this Unix platform".to_string())
}

/// Group liveness enumeration, with the SE2a.3 test seam
/// applied uniformly (see `test_seams::FAIL_GROUP_ENUMERATION`).
fn group_live_members(pgid: i32, exclude_leader: Option<i32>) -> Result<usize, String> {
    if test_seams::FAIL_GROUP_ENUMERATION.load(Ordering::SeqCst) {
        return Err(
            "process-group enumeration unavailable (test seam: FAIL_GROUP_ENUMERATION)"
                .to_string(),
        );
    }
    group_live_members_impl(pgid, exclude_leader)
}

fn cleanup_owned<F: FnMut(&[u8])>(
    owned: &mut OwnedProcess,
    exit: Option<LeaderExit>,
    output: &mut OutputReader<'_, F>,
) -> CleanupStatus {
    cleanup_owned_with_budget(owned, exit, output, None).0
}

fn cleanup_failure(
    reason: impl Into<String>,
    phase: CustodyPhase,
    leader_exit_known: bool,
    live_members: Option<usize>,
) -> CleanupStatus {
    CleanupStatus::Failed(CleanupFailure {
        reason: reason.into(),
        phase,
        leader_exit_known,
        live_members,
        attempts: 1,
        resources_not_reclaimed: true,
    })
}

/// The one cleanup sequence used by every path (ordinary,
/// emergency-unwind, Drop custody, transferred custody), so the
/// ownership invariant — observe the leader without reaping,
/// establish group state, signal members, escalate, confirm, reap
/// the leader last — holds identically everywhere (SE2a.1-C2).
///
/// With `budget` set, the sequence's waits are capped at that
/// instant and the returned flag is `false` if the budget cut the
/// sequence short (cleanup unresolved, custody may be transferred);
/// it is `true` when the sequence ran to its natural end, whatever
/// the status. Ownership loss (the leader cannot be observed as
/// our unreaped child, e.g. `ECHILD` from a foreign reaper) stops
/// all signaling immediately and reports `Failed` (C2 ruling: an
/// enumeration does not restore the lost identity guarantee).
fn cleanup_owned_with_budget<F: FnMut(&[u8])>(
    owned: &mut OwnedProcess,
    mut exit: Option<LeaderExit>,
    output: &mut OutputReader<'_, F>,
    budget: Option<Instant>,
) -> (CleanupStatus, bool) {
    if owned.reaped {
        return (CleanupStatus::Complete, true);
    }
    if owned.ownership_lost {
        return (
            cleanup_failure(
                "leader ownership was already lost; not signaling a possibly recycled identity",
                CustodyPhase::OwnershipLost,
                owned.leader_exit_known,
                None,
            ),
            true,
        );
    }
    let pid = owned.pid();
    let mut error: Option<String> = None;
    let mut last_members: Option<usize> = None;
    let mut counted_members_remaining: Option<usize> = None;
    let mut settle_enumeration_failed = false;

    if exit.is_some() {
        owned.leader_exit_known = true;
    }
    if exit.is_none() {
        match observe_leader(pid) {
            Ok(Some(observed)) => {
                exit = Some(observed);
                owned.leader_exit_known = true;
            }
            Ok(None) => {}
            Err(reason) => {
                owned.ownership_lost = true;
                return (
                    cleanup_failure(
                        format!("leader ownership cannot be established: {reason}"),
                        CustodyPhase::OwnershipLost,
                        owned.leader_exit_known,
                        None,
                    ),
                    true,
                );
            }
        }
    }
    if exit.is_some() {
        // Revalidate an already-cached exit before any potentially
        // signalling/cleanup step (a foreign reap may have occurred).
        if let Err(reason) = revalidate_ownership(pid, &mut exit) {
            owned.ownership_lost = true;
            return (
                cleanup_failure(
                    format!("leader ownership cannot be established: {reason}"),
                    CustodyPhase::OwnershipLost,
                    owned.leader_exit_known,
                    None,
                ),
                true,
            );
        }
    }

    let mut needs_signals = exit.is_none();
    if !needs_signals {
        match group_live_members(pid, exit.map(|_| pid)) {
            Ok(0) => {}
            Ok(n) => {
                last_members = Some(n);
                needs_signals = true;
            }
            Err(reason) => {
                needs_signals = true;
                error.get_or_insert(format!("process-group liveness check failed: {reason}"));
            }
        }
    }

    if needs_signals {
        match signal_with_confirmation(pid, libc::SIGTERM, &mut exit) {
            Ok(()) => {
                if exit.is_some() {
                    owned.leader_exit_known = true;
                }
            }
            Err(SignalFailure::OwnershipLost(reason)) => {
                owned.ownership_lost = true;
                return (
                    cleanup_failure(
                        reason,
                        CustodyPhase::OwnershipLost,
                        owned.leader_exit_known,
                        last_members,
                    ),
                    true,
                );
            }
            Err(SignalFailure::Failed(reason)) => {
                error.get_or_insert(reason);
                if exit.is_some() {
                    owned.leader_exit_known = true;
                }
            }
        }
        let grace_deadline = match budget {
            Some(b) => (Instant::now() + TERM_GRACE).min(b),
            None => Instant::now() + TERM_GRACE,
        };
        loop {
            output.drain_bounded();
            // Always re-observe, even when an exit is cached, so a
            // foreign reap during the TERM grace is detected before
            // KILL escalation.
            match observe_leader(pid) {
                Ok(Some(observed)) => {
                    if exit.is_none() {
                        exit = Some(observed);
                    }
                    owned.leader_exit_known = true;
                }
                Ok(None) => {
                    if exit.is_some() {
                        owned.ownership_lost = true;
                        error.get_or_insert(
                            "leader is no longer observable as our unreaped exited child"
                                .to_string(),
                        );
                    }
                }
                Err(reason) => {
                    owned.ownership_lost = true;
                    error.get_or_insert(reason);
                }
            }
            if owned.ownership_lost {
                break;
            }
            let members = group_live_members(pid, exit.map(|_| pid));
            match &members {
                Ok(0) if exit.is_some() => break,
                Ok(n) => last_members = Some(*n),
                Err(reason) => {
                    error.get_or_insert(format!("process-group liveness check failed: {reason}"));
                }
            }
            let now = Instant::now();
            if now >= grace_deadline {
                break;
            }
            let wait = (grace_deadline - now).min(SUPERVISOR_POLL_SLICE);
            let out_fd = if output.eof {
                None
            } else {
                output.fd.as_ref().map(Fd::raw)
            };
            if let Err(reason) = poll_readable(out_fd, None, wait) {
                error.get_or_insert(reason);
            }
        }

        if owned.ownership_lost {
            return (
                cleanup_failure(
                    error.unwrap_or_else(|| "leader ownership lost during cleanup".to_string()),
                    CustodyPhase::OwnershipLost,
                    owned.leader_exit_known,
                    last_members,
                ),
                true,
            );
        }
        let members_after_grace = group_live_members(pid, exit.map(|_| pid));
        if let Ok(n) = &members_after_grace {
            last_members = Some(*n);
        }
        let all_gone = exit.is_some() && matches!(members_after_grace, Ok(0));
        if !all_gone && budget.is_some_and(|b| Instant::now() >= b) {
            return (
                cleanup_failure(
                    "cleanup budget exhausted before owned-group cleanup completed",
                    CustodyPhase::Unresolved,
                    owned.leader_exit_known,
                    last_members,
                ),
                false,
            );
        }
        if !all_gone {
            match signal_with_confirmation(pid, libc::SIGKILL, &mut exit) {
                Ok(()) => {
                    if exit.is_some() {
                        owned.leader_exit_known = true;
                    }
                }
                Err(SignalFailure::OwnershipLost(reason)) => {
                    owned.ownership_lost = true;
                    return (
                        cleanup_failure(
                            reason,
                            CustodyPhase::OwnershipLost,
                            owned.leader_exit_known,
                            last_members,
                        ),
                        true,
                    );
                }
                Err(SignalFailure::Failed(reason)) => {
                    error.get_or_insert(reason);
                    if exit.is_some() {
                        owned.leader_exit_known = true;
                    }
                }
            }
            let settle_deadline = match budget {
                Some(b) => (Instant::now() + KILL_SETTLE_BOUND).min(b),
                None => Instant::now() + KILL_SETTLE_BOUND,
            };
            loop {
                output.drain_bounded();
                match observe_leader(pid) {
                    Ok(Some(observed)) => {
                        if exit.is_none() {
                            exit = Some(observed);
                        }
                        owned.leader_exit_known = true;
                    }
                    Ok(None) => {
                        if exit.is_some() {
                            owned.ownership_lost = true;
                            error.get_or_insert(
                                "leader is no longer observable as our unreaped exited child"
                                    .to_string(),
                            );
                        }
                    }
                    Err(reason) => {
                        owned.ownership_lost = true;
                        error.get_or_insert(reason);
                    }
                }
                if owned.ownership_lost {
                    break;
                }
                let members = group_live_members(pid, exit.map(|_| pid));
                if let Ok(n) = &members {
                    last_members = Some(*n);
                }
                if exit.is_some() && matches!(members, Ok(0)) {
                    break;
                }
                let now = Instant::now();
                if now >= settle_deadline {
                    match members {
                        Ok(0) => {}
                        Ok(n) => {
                            counted_members_remaining = Some(n);
                            last_members = Some(n);
                        }
                        Err(reason) => {
                            settle_enumeration_failed = true;
                            last_members = None;
                            error.get_or_insert(format!(
                                "process-group liveness check failed: {reason}"
                            ));
                        }
                    }
                    if exit.is_none() {
                        error.get_or_insert("owned leader did not exit after SIGKILL".to_string());
                    }
                    break;
                }
                let wait = (settle_deadline - now).min(SUPERVISOR_POLL_SLICE);
                let out_fd = if output.eof {
                    None
                } else {
                    output.fd.as_ref().map(Fd::raw)
                };
                if let Err(reason) = poll_readable(out_fd, None, wait) {
                    error.get_or_insert(reason);
                }
            }
            if owned.ownership_lost {
                return (
                    cleanup_failure(
                        error.unwrap_or_else(|| "leader ownership lost during cleanup".to_string()),
                        CustodyPhase::OwnershipLost,
                        owned.leader_exit_known,
                        last_members,
                    ),
                    true,
                );
            }
            if budget.is_some_and(|b| Instant::now() >= b)
                && !(exit.is_some()
                    && matches!(group_live_members(pid, exit.map(|_| pid)), Ok(0)))
            {
                return (
                    cleanup_failure(
                        "cleanup budget exhausted during kill settlement",
                        CustodyPhase::Unresolved,
                        owned.leader_exit_known,
                        last_members,
                    ),
                    false,
                );
            }
        }
    }

    if owned.ownership_lost {
        return (
            cleanup_failure(
                error.unwrap_or_else(|| "leader ownership lost during cleanup".to_string()),
                CustodyPhase::OwnershipLost,
                owned.leader_exit_known,
                last_members,
            ),
            true,
        );
    }

    if let Some(n) = counted_members_remaining {
        return (
            cleanup_failure(
                format!(
                    "owned group still has {n} counted live member(s) after SIGKILL settlement; \
                     leader retained unreaped as unresolved custody"
                ),
                CustodyPhase::Unresolved,
                owned.leader_exit_known,
                Some(n),
            ),
            false,
        );
    }
    if settle_enumeration_failed {
        return (
            cleanup_failure(
                error.unwrap_or_else(|| {
                    "process-group liveness could not be established at settlement; \
                     leader retained unreaped as unresolved custody"
                        .to_string()
                }),
                CustodyPhase::Unresolved,
                owned.leader_exit_known,
                None,
            ),
            false,
        );
    }

    if exit.is_none() {
        match observe_leader(pid) {
            Ok(Some(observed)) => {
                exit = Some(observed);
                owned.leader_exit_known = true;
            }
            Ok(None) => {}
            Err(reason) => {
                owned.ownership_lost = true;
                return (
                    cleanup_failure(
                        format!("leader ownership cannot be established: {reason}"),
                        CustodyPhase::OwnershipLost,
                        owned.leader_exit_known,
                        last_members,
                    ),
                    true,
                );
            }
        }
    }

    if exit.is_none() && budget.is_some_and(|b| Instant::now() >= b) {
        return (
            cleanup_failure(
                "cleanup budget exhausted before owned leader exit was confirmed",
                CustodyPhase::Unresolved,
                owned.leader_exit_known,
                last_members,
            ),
            false,
        );
    }

    // Reap the leader last: only now, with the group confirmed
    // handled, is its identity released.
    if exit.is_some() {
        match reap_leader(pid) {
            ReapOutcome::Reaped => owned.reaped = true,
            ReapOutcome::OwnershipLost(reason) => {
                owned.ownership_lost = true;
                error.get_or_insert(reason);
            }
            ReapOutcome::Failed(reason) => {
                error.get_or_insert(reason);
            }
        }
        if owned.ownership_lost {
            return (
                cleanup_failure(
                    error.unwrap_or_else(|| "leader ownership lost at reap".to_string()),
                    CustodyPhase::OwnershipLost,
                    owned.leader_exit_known,
                    last_members,
                ),
                true,
            );
        }
        if owned.reaped {
            // The group was confirmed empty and the leader is reaped:
            // `Complete`. `SurvivorsPossible` is never produced here
            // any more (SE2a.3): it is reserved for a group confirmed
            // empty where escapees outside it cannot be excluded.
            // Earlier transient cleanup errors (for example an
            // enumeration glitch while the group settled) are
            // historical information, not a claim that resources
            // remain unreclaimed: preserve them separately on the
            // owner so the custody report can carry them while the
            // final resource status is truthful.
            if error.is_some() {
                owned.historical_error = error;
            }
            (CleanupStatus::Complete, true)
        } else if let Some(reason) = error {
            return (
                cleanup_failure(
                    reason,
                    CustodyPhase::Unresolved,
                    owned.leader_exit_known,
                    last_members,
                ),
                true,
            );
        } else {
            (
                cleanup_failure(
                    "owned leader could not be reaped",
                    CustodyPhase::Unresolved,
                    owned.leader_exit_known,
                    last_members,
                ),
                true,
            )
        }
    } else {
        let reason =
            error.unwrap_or_else(|| "owned leader state could not be confirmed".to_string());
        (
            cleanup_failure(
                reason,
                CustodyPhase::Unresolved,
                owned.leader_exit_known,
                last_members,
            ),
            true,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- SE2a.3 final-drain accounting (direct, prefilled pipes) ----

    /// The drain tests share pipe/descriptor state only with
    /// each other; serialise them among themselves so fd-number
    /// reuse can never cross-contaminate two drains.
    fn drain_serial() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn drain_collect(read: Fd) -> (Vec<u8>, DrainReport) {
        drain_collect_inner(read, true)
    }

    fn drain_collect_inner(read: Fd, nonblock: bool) -> (Vec<u8>, DrainReport) {
        // Production invariant: the supervisor's read ends are
        // nonblocking (SpawnPipes applies set_nonblock); the
        // drain's bounded-wait logic relies on it. Mirror it
        // here — a blocking fd would hang the drain's first
        // read past its deadline. (The read-error test passes
        // nonblock=false: its descriptor is already closed, so
        // setting flags on it would fail before the drain's
        // own read error can be observed.)
        if nonblock {
            set_nonblock(read.raw()).expect("read end nonblocking");
        }
        let mut got: Vec<u8> = Vec::new();
        let mut consumer = |chunk: &[u8]| got.extend_from_slice(chunk);
        let mut reader = OutputReader {
            fd: Some(read),
            eof: false,
            capture_failed: false,
            error: None,
            consumer: &mut consumer,
            drain_report: None,
        };
        reader.final_drain();
        let report = reader.drain_report.expect("drain report recorded");
        drop(reader);
        (got, report)
    }

    #[test]
    fn final_drain_reports_complete_on_clean_eof() {
        let _g = drain_serial();
        let (read, write) = make_pipe().expect("pipe");
        let bytes = b"drain-eof-bytes";
        let n = unsafe { libc::write(write.raw(), bytes.as_ptr().cast(), bytes.len()) };
        assert_eq!(n, bytes.len() as isize);
        drop(write);
        let (got, report) = drain_collect(read);
        assert_eq!(got, bytes);
        assert_eq!(report.handed_to_consumer, bytes.len());
        assert_eq!(report.discarded_observed, 0);
        assert!(report.eof_reached);
        assert_eq!(report.stop, DrainStop::Eof);
        assert!(!report.unobserved_remaining_possible);
        assert!(report.is_complete());
    }

    #[test]
    fn final_drain_reports_deadline_when_writer_holds_pipe_open() {
        let _g = drain_serial();
        let (read, write) = make_pipe().expect("pipe");
        let started = Instant::now();
        let (got, report) = drain_collect(read);
        let elapsed = started.elapsed();
        drop(write);
        assert!(got.is_empty());
        assert_eq!(report.stop, DrainStop::Deadline);
        assert!(!report.eof_reached);
        assert!(report.unobserved_remaining_possible);
        assert!(!report.is_complete());
        // The drain is bounded by FINAL_DRAIN_BOUND (100 ms);
        // allow generous scheduling slack, but it must terminate.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
    }

    #[test]
    fn final_drain_cap_counts_handed_and_observed_discarded() {
        let _g = drain_serial();
        let (read, write) = make_pipe().expect("pipe");
        // A writer thread keeps the pipe full well past the cap.
        // It starts before the drain and fills the pipe first
        // (the written counter reaching the pipe's capacity
        // means the writer is blocked on a full pipe), so the
        // drain's 100 ms bound is spent transferring, not
        // waiting for a cold writer thread to be scheduled.
        let written_counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let writer = {
            let written_counter = written_counter.clone();
            std::thread::spawn(move || {
                let chunk = [b'x'; 65536];
                let mut written = 0usize;
                while written < FINAL_DRAIN_MAX_BYTES * 2 {
                    let n = unsafe {
                        libc::write(write.raw(), chunk.as_ptr().cast(), chunk.len())
                    };
                    if n <= 0 {
                        break;
                    }
                    written += n as usize;
                    written_counter.store(written, std::sync::atomic::Ordering::SeqCst);
                }
                drop(write);
            })
        };
        let fill_deadline = Instant::now() + Duration::from_secs(10);
        while written_counter.load(std::sync::atomic::Ordering::SeqCst) < 65536 {
            assert!(Instant::now() < fill_deadline, "writer fills the pipe");
            std::thread::sleep(Duration::from_millis(1));
        }
        let (got, report) = drain_collect(read);
        let _ = writer.join();
        assert_eq!(got.len(), FINAL_DRAIN_MAX_BYTES);
        assert_eq!(report.handed_to_consumer, FINAL_DRAIN_MAX_BYTES);
        assert_eq!(report.stop, DrainStop::Cap);
        // The writer still had ~1 MiB to write when the cap
        // stopped the drain: unobserved output remains possible.
        // (discarded_observed counts only a chunk remainder that
        // straddles the cap; with a chunk-aligned cap it is 0 —
        // the counts are lower bounds, never totals.)
        assert!(report.unobserved_remaining_possible);
        assert!(!report.is_complete());
    }

    #[test]
    fn final_drain_reports_read_error() {
        let _g = drain_serial();
        // A directory descriptor: read() on it fails (EISDIR)
        // deterministically, with no closed-fd-number reuse
        // hazard against parallel tests.
        let raw = unsafe {
            libc::open(c"/tmp".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC)
        };
        assert!(raw >= 0, "open /tmp");
        let (got, report) = drain_collect_inner(Fd(raw), false);
        assert!(got.is_empty());
        assert_eq!(report.stop, DrainStop::ReadError);
        assert!(!report.eof_reached);
        assert!(report.unobserved_remaining_possible);
        assert!(!report.is_complete());
    }

    #[test]
    fn read_error_before_final_drain_is_not_reported_as_eof() {
        let _g = drain_serial();
        // Deterministic error-before-final-drain staging: a directory
        // descriptor fails read() with EISDIR during a bounded drain.
        // Taking/reporting the diagnostic must not erase the terminal
        // capture state, so the later final drain reports ReadError
        // (incomplete, lower-bound accounting), never Eof/complete.
        let raw = unsafe {
            libc::open(c"/tmp".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC)
        };
        assert!(raw >= 0, "open /tmp");
        let mut got: Vec<u8> = Vec::new();
        let mut consumer = |chunk: &[u8]| got.extend_from_slice(chunk);
        let mut reader = OutputReader {
            fd: Some(Fd(raw)),
            eof: false,
            capture_failed: false,
            error: None,
            consumer: &mut consumer,
            drain_report: None,
        };
        reader.drain_bounded();
        assert!(reader.take_error().is_some(), "initial read error reported once");
        assert!(reader.take_error().is_none(), "diagnostic was consumed");
        reader.final_drain();
        let report = reader.drain_report.expect("final drain report");
        assert!(got.is_empty());
        assert_eq!(report.stop, DrainStop::ReadError, "{report:?}");
        assert!(!report.eof_reached, "{report:?}");
        assert_eq!(report.handed_to_consumer, 0);
        assert_eq!(report.discarded_observed, 0);
        assert!(report.unobserved_remaining_possible, "{report:?}");
        assert!(!report.is_complete(), "{report:?}");
    }

    fn write_bytes(fd: &Fd, bytes: &[u8]) {
        let mut written = 0usize;
        while written < bytes.len() {
            let n = unsafe {
                libc::write(
                    fd.raw(),
                    bytes[written..].as_ptr() as *const libc::c_void,
                    bytes.len() - written,
                )
            };
            assert!(n > 0, "handshake fixture write failed");
            written += n as usize;
        }
    }

    fn write_record(fd: &Fd, record: ChildErrorRecord) {
        let bytes = unsafe {
            std::slice::from_raw_parts(
                &record as *const ChildErrorRecord as *const u8,
                mem::size_of::<ChildErrorRecord>(),
            )
        };
        write_bytes(fd, bytes);
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn stack_derived_aggregate_limit_matches_kernel_rule() {
        // B2-R: one quarter of the stack limit, capped at the
        // kernel's 2 MiB hard cap; RLIM_INFINITY substitutes the
        // 8 MiB default stack bound; zero establishes nothing.
        assert_eq!(stack_derived_aggregate_limit(1024 * 1024), Some(262_144));
        assert_eq!(
            stack_derived_aggregate_limit(8 * 1024 * 1024),
            Some(2_097_152)
        );
        assert_eq!(
            stack_derived_aggregate_limit(1024 * 1024 * 1024),
            Some(2_097_152)
        );
        assert_eq!(
            stack_derived_aggregate_limit(libc::RLIM_INFINITY),
            Some(2_097_152)
        );
        assert_eq!(stack_derived_aggregate_limit(0), None);
    }

    #[test]
    fn reserved_signal_failure_recognition_is_exact() {
        // B3-R: only the recognised reserved-signal failure may
        // be skipped — signal number AND error number must both
        // match. (On non-Linux Unix nothing is recognised.)
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            assert!(is_recognised_reserved_signal_failure(32, libc::EINVAL));
            assert!(is_recognised_reserved_signal_failure(33, libc::EINVAL));
            assert!(!is_recognised_reserved_signal_failure(32, libc::EIO));
            assert!(!is_recognised_reserved_signal_failure(
                libc::SIGTERM,
                libc::EINVAL
            ));
            assert!(!is_recognised_reserved_signal_failure(
                libc::SIGTERM,
                libc::EIO
            ));
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            assert!(!is_recognised_reserved_signal_failure(32, libc::EINVAL));
            assert!(!is_recognised_reserved_signal_failure(
                libc::SIGTERM,
                libc::EIO
            ));
        }
    }

    #[test]
    fn leader_exit_rechecks_pending_spawn_failure_handshake() {
        let (read, write) = make_pipe().expect("pipe");
        set_nonblock(read.raw()).expect("nonblocking handshake read");
        write_record(
            &write,
            ChildErrorRecord {
                stage: STAGE_CHDIR,
                errno: libc::ENOENT,
            },
        );
        drop(write);

        let mut error_read = Some(read);
        let mut handshake = Handshake::Pending;
        let mut record = [0u8; 8];
        let mut record_len = 0usize;
        let cause = resolve_handshake_after_exit(
            &mut error_read,
            &mut handshake,
            &mut record,
            &mut record_len,
        )
        .expect("pending failed handshake must override a natural exit");
        match cause {
            TerminalCause::SpawnFailed(reason) => {
                assert!(reason.contains("chdir failed"), "reason {reason}");
            }
            other => panic!("expected SpawnFailed cause, got {other:?}"),
        }
        assert!(matches!(handshake, Handshake::Failed { .. }));
    }

    #[test]
    fn leader_exit_keeps_natural_exit_after_empty_handshake_eof() {
        let (read, write) = make_pipe().expect("pipe");
        set_nonblock(read.raw()).expect("nonblocking handshake read");
        drop(write);

        let mut error_read = Some(read);
        let mut handshake = Handshake::Pending;
        let mut record = [0u8; 8];
        let mut record_len = 0usize;
        let cause = resolve_handshake_after_exit(
            &mut error_read,
            &mut handshake,
            &mut record,
            &mut record_len,
        );
        assert!(cause.is_none());
        assert!(matches!(handshake, Handshake::Succeeded));
    }

    #[test]
    fn leader_exit_marks_incomplete_handshake_uncertain() {
        let (read, write) = make_pipe().expect("pipe");
        set_nonblock(read.raw()).expect("nonblocking handshake read");
        write_bytes(&write, &[1, 2, 3]);
        drop(write);

        let mut error_read = Some(read);
        let mut handshake = Handshake::Pending;
        let mut record = [0u8; 8];
        let mut record_len = 0usize;
        let cause = resolve_handshake_after_exit(
            &mut error_read,
            &mut handshake,
            &mut record,
            &mut record_len,
        )
        .expect("incomplete handshake must be uncertain");
        match cause {
            TerminalCause::Uncertain(reason) => {
                assert!(
                    reason.contains("incomplete spawn handshake record"),
                    "reason {reason}"
                );
            }
            other => panic!("expected Uncertain cause, got {other:?}"),
        }
        assert!(matches!(handshake, Handshake::Malformed(_)));
    }

    #[test]
    fn invalid_handshake_records_are_malformed_not_spawn_failed() {
        for (stage, errno) in [(99, libc::ENOENT), (STAGE_CHDIR, 0), (STAGE_EXEC, -1)] {
            let (read, write) = make_pipe().expect("pipe");
            set_nonblock(read.raw()).expect("nonblocking handshake read");
            write_record(&write, ChildErrorRecord { stage, errno });
            drop(write);

            let mut error_read = Some(read);
            let mut handshake = Handshake::Pending;
            let mut record = [0u8; 8];
            let mut record_len = 0usize;
            let cause = resolve_handshake_after_exit(
                &mut error_read,
                &mut handshake,
                &mut record,
                &mut record_len,
            )
            .expect("invalid record must be uncertain, not spawn-failed");
            match cause {
                TerminalCause::Uncertain(reason) => {
                    assert!(
                        reason.contains("invalid spawn handshake record"),
                        "reason {reason}"
                    );
                }
                other => panic!("expected Uncertain for stage {stage}/errno {errno}, got {other:?}"),
            }
            assert!(matches!(handshake, Handshake::Malformed(_)));
        }
    }

    #[test]
    fn pipe_ends_are_cloexec_and_only_read_ends_nonblocking() {
        // B1: every pipe end must be close-on-exec from creation,
        // and nonblocking mode must be confined to the supervisor
        // read ends — the child's stdout/stderr write end stays
        // blocking.
        let pipes = SpawnPipes::new().expect("pipes");
        for fd in [
            pipes.out_read.raw(),
            pipes.out_write.raw(),
            pipes.err_read.raw(),
            pipes.err_write.raw(),
            pipes.stdin_read.raw(),
        ] {
            let fd_flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            assert!(fd_flags >= 0 && fd_flags & libc::FD_CLOEXEC != 0, "fd {fd} not CLOEXEC");
            assert!(fd > 2, "fd {fd} not lifted above the standard range");
        }
        for fd in [pipes.out_read.raw(), pipes.err_read.raw()] {
            let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            assert!(fl >= 0 && fl & libc::O_NONBLOCK != 0, "read fd {fd} must be nonblocking");
        }
        let fl = unsafe { libc::fcntl(pipes.out_write.raw(), libc::F_GETFL) };
        assert!(fl >= 0 && fl & libc::O_NONBLOCK == 0, "child output write end must stay blocking");
    }

    #[test]
    fn leader_exit_with_no_record_delivered_classifies_naturally() {
        // SE2a.1-C1, wording corrected in C2: the write end is
        // still held open here (by this test), so EOF never
        // arrives — but a pre-exec failure record is delivered
        // strictly before the child exits, so zero drained record
        // bytes after the exit establish that no failure record
        // was delivered, and the exit classifies naturally.
        let (read, write) = make_pipe().expect("pipe");
        set_nonblock(read.raw()).expect("nonblocking handshake read");

        let mut error_read = Some(read);
        let mut handshake = Handshake::Pending;
        let mut record = [0u8; 8];
        let mut record_len = 0usize;
        let cause = resolve_handshake_after_exit(
            &mut error_read,
            &mut handshake,
            &mut record,
            &mut record_len,
        );
        assert!(cause.is_none(), "expected natural exit, got {cause:?}");
        assert!(matches!(handshake, Handshake::Succeeded));
        drop(write);
    }

    #[test]
    fn leader_exit_with_partial_record_is_uncertain() {
        let (read, write) = make_pipe().expect("pipe");
        set_nonblock(read.raw()).expect("nonblocking handshake read");
        // Half a record: the leader died mid-write.
        let partial = [3u8, 0, 0, 0];
        let n = unsafe {
            libc::write(
                write.raw(),
                partial.as_ptr() as *const libc::c_void,
                partial.len(),
            )
        };
        assert_eq!(n, 4);
        drop(write);

        let mut error_read = Some(read);
        let mut handshake = Handshake::Pending;
        let mut record = [0u8; 8];
        let mut record_len = 0usize;
        let cause = resolve_handshake_after_exit(
            &mut error_read,
            &mut handshake,
            &mut record,
            &mut record_len,
        )
        .expect("partial record must be uncertain");
        match cause {
            TerminalCause::Uncertain(reason) => {
                assert!(
                    reason.contains("incomplete spawn handshake record"),
                    "reason {reason}"
                );
            }
            other => panic!("expected Uncertain, got {other:?}"),
        }
    }

    // ---- SE2a.1-C2 custody fixtures and regression tests ----
    //
    // These drive the actual production cleanup mechanism
    // (cleanup_owned_with_budget via OwnedProcess::drop_custody,
    // and custody_thread_main via the real spawner) against real
    // forked process groups — not replicas of the control flow.

    struct GroupFixture {
        leader: i32,
        descendant: i32,
    }

    /// Fork a session leader with one descendant in its group.
    /// The leader reports the descendant pid over a pipe. With
    /// `leader_exits`, the leader exits immediately after the
    /// report; otherwise it pauses (default TERM disposition).
    /// The descendant pauses, optionally ignoring TERM.
    fn spawn_group_fixture(leader_exits: bool, descendant_ignores_term: bool) -> GroupFixture {
        let mut fds = [0 as libc::c_int; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0, "fixture pipe");
        // Separate readiness pipe: the descendant's byte must not
        // interleave with the leader's pid report on the same pipe
        // (observed flake: the byte landed inside the 4-byte pid
        // and the parsed "descendant pid" was garbage).
        let mut ready_fds = [0 as libc::c_int; 2];
        assert_eq!(unsafe { libc::pipe(ready_fds.as_mut_ptr()) }, 0, "fixture ready pipe");
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fixture fork");
        if pid == 0 {
            // Leader (async-signal-safe calls only).
            unsafe {
                libc::close(fds[0]);
                libc::close(ready_fds[0]);
                libc::setsid();
                let d = libc::fork();
                if d == 0 {
                    // Descendant. Install the TERM disposition
                    // first, then report readiness on the separate
                    // pipe, so the parent cannot signal the group
                    // before the fixture state is established.
                    libc::close(fds[1]);
                    if descendant_ignores_term {
                        libc::signal(libc::SIGTERM, libc::SIG_IGN);
                    }
                    let ready = [1u8; 1];
                    libc::write(ready_fds[1], ready.as_ptr() as *const libc::c_void, 1);
                    loop {
                        libc::pause();
                    }
                }
                let bytes = d.to_ne_bytes();
                let mut off = 0usize;
                while off < bytes.len() {
                    let n = libc::write(
                        fds[1],
                        bytes[off..].as_ptr() as *const libc::c_void,
                        bytes.len() - off,
                    );
                    if n <= 0 {
                        break;
                    }
                    off += n as usize;
                }
                libc::close(fds[1]);
                if leader_exits {
                    libc::_exit(0);
                }
                loop {
                    libc::pause();
                }
            }
        }
        unsafe { libc::close(fds[1]) };
        let mut buf = [0u8; 4];
        let mut off = 0usize;
        while off < buf.len() {
            let n = unsafe {
                libc::read(fds[0], buf[off..].as_mut_ptr() as *mut libc::c_void, buf.len() - off)
            };
            assert!(n > 0, "fixture leader must report descendant pid");
            off += n as usize;
        }
        // One readiness byte from the descendant (its TERM
        // disposition is installed before it is written).
        unsafe { libc::close(ready_fds[1]) };
        let mut ready = [0u8; 1];
        let n = unsafe { libc::read(ready_fds[0], ready.as_mut_ptr() as *mut libc::c_void, 1) };
        assert_eq!(n, 1, "fixture descendant must report readiness");
        unsafe { libc::close(ready_fds[0]) };
        unsafe { libc::close(fds[0]) };
        GroupFixture {
            leader: pid,
            descendant: i32::from_ne_bytes(buf),
        }
    }

    fn fixture_pid_alive(pid: i32) -> bool {
        let rc = unsafe { libc::kill(pid, 0) };
        rc == 0 || last_errno() == libc::EPERM
    }

    fn fixture_wait_dead(pid: i32, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if !fixture_pid_alive(pid) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Test-side reap probe: AlreadyReaped (ECHILD — the library
    /// reaped it), WeReapedIt (it was left as a zombie), or
    /// StillRunning.
    #[derive(Debug, PartialEq, Eq)]
    enum ReapProbe {
        AlreadyReaped,
        WeReapedIt,
        StillRunning,
    }

    fn fixture_reap_probe(pid: i32) -> ReapProbe {
        let mut status = 0 as libc::c_int;
        let r = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if r == pid {
            ReapProbe::WeReapedIt
        } else if r < 0 && last_errno() == libc::ECHILD {
            ReapProbe::AlreadyReaped
        } else {
            ReapProbe::StillRunning
        }
    }

    fn fixture_cleanup(fx: &GroupFixture) {
        unsafe {
            libc::kill(fx.descendant, libc::SIGKILL);
            libc::kill(fx.leader, libc::SIGKILL);
        }
        let _ = fixture_wait_dead(fx.descendant, Duration::from_secs(2));
        // Reap the leader if it is still our zombie.
        let mut status = 0 as libc::c_int;
        unsafe { libc::waitpid(fx.leader, &mut status, libc::WNOHANG) };
    }

    /// A spawner that runs the real custody thread and signals its
    /// completion over a channel.
    fn channel_spawner() -> (
        impl Fn(OwnedProcess) -> io::Result<std::thread::JoinHandle<()>>,
        std::sync::mpsc::Receiver<()>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let spawner = move |owned: OwnedProcess| {
            let tx = tx.clone();
            std::thread::Builder::new()
                .name("gev-exec-custody-test".to_string())
                .spawn(move || {
                    custody_thread_main(owned);
                    let _ = tx.send(());
                })
        };
        (spawner, rx)
    }

    #[test]
    fn drop_custody_exited_leader_with_term_ignoring_descendant() {
        // The C1 defect case: the leader has already exited and a
        // TERM-ignoring descendant is alive. The bounded attempt
        // must NOT reap the leader and return (abandoning the
        // descendant); it must transfer with the leader still
        // unreaped, and the transferred sequence must terminate
        // the descendant and reap the leader last.
        let fx = spawn_group_fixture(true, true);
        // The leader is a zombie (exited, unreaped): still "alive"
        // to kill(pid, 0); wait until it has actually exited by
        // observing via the production observer.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match observe_leader(fx.leader) {
                Ok(Some(_)) => break,
                Ok(None) => {
                    assert!(Instant::now() < deadline, "fixture leader must exit");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("fixture leader observation failed: {e}"),
            }
        }
        let mut owned = OwnedProcess::new(fx.leader);
        let (spawner, done) = channel_spawner();
        let outcome = owned.drop_custody(&spawner);
        assert_eq!(outcome, CustodyOutcome::Transferred, "bounded attempt must transfer, not abandon");
        assert!(!owned.reaped, "leader must not be reaped before transfer");
        done.recv_timeout(Duration::from_secs(10))
            .expect("custody thread must finish");
        assert!(
            fixture_wait_dead(fx.descendant, Duration::from_secs(2)),
            "transferred cleanup must terminate the TERM-ignoring descendant"
        );
        assert_eq!(
            fixture_reap_probe(fx.leader),
            ReapProbe::AlreadyReaped,
            "custody thread must reap the leader last"
        );
        fixture_cleanup(&fx);
    }

    #[test]
    fn drop_custody_leader_dies_on_term_before_descendant() {
        // Transferred cleanup with leader-first termination: the
        // leader dies on TERM, the TERM-ignoring descendant needs
        // the KILL escalation from the transferred sequence.
        let fx = spawn_group_fixture(false, true);
        let mut owned = OwnedProcess::new(fx.leader);
        let (spawner, done) = channel_spawner();
        let outcome = owned.drop_custody(&spawner);
        assert_eq!(outcome, CustodyOutcome::Transferred);
        done.recv_timeout(Duration::from_secs(10))
            .expect("custody thread must finish");
        assert!(fixture_wait_dead(fx.descendant, Duration::from_secs(2)));
        assert_eq!(fixture_reap_probe(fx.leader), ReapProbe::AlreadyReaped);
        fixture_cleanup(&fx);
    }

    #[test]
    fn drop_custody_completes_when_group_dies_on_term() {
        let fx = spawn_group_fixture(false, false);
        let mut owned = OwnedProcess::new(fx.leader);
        let (spawner, _done) = channel_spawner();
        let outcome = owned.drop_custody(&spawner);
        assert_eq!(outcome, CustodyOutcome::Settled);
        assert!(owned.reaped, "bounded attempt must reap the leader last");
        assert!(fixture_wait_dead(fx.descendant, Duration::from_secs(2)));
        assert_eq!(fixture_reap_probe(fx.leader), ReapProbe::AlreadyReaped);
        fixture_cleanup(&fx);
    }

    #[test]
    fn drop_custody_ownership_loss_never_signals() {
        // Foreign reaper: the test kills and reaps the leader
        // itself before custody runs. Ownership can no longer be
        // established, so no signal may be attempted against the
        // (possibly recycled) identity: the descendant must still
        // be alive afterwards.
        let fx = spawn_group_fixture(false, false);
        unsafe { libc::kill(fx.leader, libc::SIGKILL) };
        // Reap the leader exactly once, here in the wait loop: a
        // WNOHANG probe before this loop is destructive (it reaps
        // the leader when the leader has already exited) and races
        // the leader's exit after SIGKILL.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let mut status = 0 as libc::c_int;
            let r = unsafe { libc::waitpid(fx.leader, &mut status, libc::WNOHANG) };
            if r == fx.leader {
                assert!(
                    libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGKILL,
                    "leader must have terminated by SIGKILL, status={status}"
                );
                break;
            }
            assert!(Instant::now() < deadline, "test must reap the leader itself");
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut owned = OwnedProcess::new(fx.leader);
        let (spawner, _done) = channel_spawner();
        let outcome = owned.drop_custody(&spawner);
        assert_eq!(outcome, CustodyOutcome::Settled);
        assert!(owned.ownership_lost, "ownership loss must be recorded");
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            fixture_pid_alive(fx.descendant),
            "no signal may be attempted after ownership loss"
        );
        fixture_cleanup(&fx);
    }

    #[test]
    fn drop_custody_transfer_failure_is_unresolved() {
        // Fault injection: the spawner always fails. The bounded
        // attempt cannot finish (TERM-ignoring descendant), the
        // transfer fails, and the path must end Unresolved: one
        // final ownership-checked KILL, leader left unreaped —
        // never a claim of reclamation.
        let fx = spawn_group_fixture(false, true);
        let mut owned = OwnedProcess::new(fx.leader);
        let failing_spawner = |_owned: OwnedProcess| -> io::Result<std::thread::JoinHandle<()>> {
            Err(io::Error::new(io::ErrorKind::Other, "injected spawn failure"))
        };
        let outcome = owned.drop_custody(&failing_spawner);
        assert_eq!(outcome, CustodyOutcome::Unresolved);
        assert!(!owned.reaped && !owned.transferred);
        assert!(
            fixture_wait_dead(fx.descendant, Duration::from_secs(2)),
            "final KILL must terminate the descendant"
        );
        assert_eq!(
            fixture_reap_probe(fx.leader),
            ReapProbe::WeReapedIt,
            "leader must be left unreaped (dead but still our zombie), not silently discarded"
        );
        fixture_cleanup(&fx);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn group_enumeration_fails_closed_on_unreadable_or_malformed_entries() {
        let dir = crate::temp::TestDir::new("se2a3-proc-enum");
        let root = dir.path();
        // A numeric entry whose stat file disappeared (ENOENT) is the
        // only skippable case: it may simply have exited mid-scan.
        std::fs::create_dir(root.join("4242")).unwrap();
        assert_eq!(group_live_members_in(root, 4242, None).unwrap(), 0);
        // A malformed stat record fails closed rather than being
        // silently counted as zero live members.
        std::fs::create_dir(root.join("4244")).unwrap();
        std::fs::write(root.join("4244/stat"), "malformed").unwrap();
        assert!(group_live_members_in(root, 4242, None).is_err());
        // A non-ENOENT read error (here a directory where stat is
        // expected) also fails closed.
        let dir2 = crate::temp::TestDir::new("se2a3-proc-enum-io");
        std::fs::create_dir(dir2.path().join("555")).unwrap();
        std::fs::create_dir(dir2.path().join("555/stat")).unwrap();
        assert!(group_live_members_in(dir2.path(), 555, None).is_err());
        // A valid live member of the requested group is counted; the
        // excluded leader is skipped.
        let dir3 = crate::temp::TestDir::new("se2a3-proc-enum-live");
        std::fs::create_dir(dir3.path().join("777")).unwrap();
        std::fs::write(
            dir3.path().join("777/stat"),
            "777 (comm) S 1 777 777 0 0 0",
        )
        .unwrap();
        assert_eq!(group_live_members_in(dir3.path(), 777, None).unwrap(), 1);
        assert_eq!(
            group_live_members_in(dir3.path(), 777, Some(777)).unwrap(),
            0
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn group_enumeration_parses_stat_bytes_with_arbitrary_comm_bytes() {
        // N3: /proc/<pid>/stat is parsed as bytes; a non-UTF-8
        // process name (including embedded whitespace/parentheses)
        // neither poisons enumeration nor changes field positions
        // after the last `)`.
        let dir = crate::temp::TestDir::new("se2a3-proc-enum-bytes");
        let root = dir.path();
        std::fs::create_dir(root.join("888")).unwrap();
        std::fs::write(
            root.join("888/stat"),
            b"888 (\xff\xfe\xfd) S 1 888 888 0 0 0".as_slice(),
        )
        .unwrap();
        assert_eq!(group_live_members_in(root, 888, None).unwrap(), 1);
        assert_eq!(
            group_live_members_in(root, 888, Some(888)).unwrap(),
            0
        );
        // A comm containing an inner `)` is legal; fields are taken
        // after the last `)`.
        std::fs::create_dir(root.join("889")).unwrap();
        std::fs::write(
            root.join("889/stat"),
            b"889 (a)\xff) S 1 889 889 0 0 0".as_slice(),
        )
        .unwrap();
        assert_eq!(group_live_members_in(root, 889, None).unwrap(), 1);
        // A zombie member is not counted even with non-UTF-8 comm.
        std::fs::create_dir(root.join("890")).unwrap();
        std::fs::write(
            root.join("890/stat"),
            b"890 (\xff) Z 1 890 890 0 0 0".as_slice(),
        )
        .unwrap();
        assert_eq!(group_live_members_in(root, 890, None).unwrap(), 0);
        // Required numeric fields are still validated (fail-closed).
        std::fs::create_dir(root.join("891")).unwrap();
        std::fs::write(
            root.join("891/stat"),
            b"891 (\xff) S not-a-pid 891 891".as_slice(),
        )
        .unwrap();
        assert!(group_live_members_in(root, 891, None).is_err());
    }

    #[test]
    fn post_fork_reservation_drop_preserves_entry_and_is_abandonable() {
        let registry = CustodyRegistry::new();
        let reservation = registry
            .reserve(DispatchId::mint(), ExecutionId(55), ExecControl::new())
            .expect("reserve");
        let id = reservation.id();
        reservation.mark_post_fork();
        drop(reservation);
        let report = registry.status(id).expect("post-fork entry preserved");
        assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
        assert!(!report.phase.releases_barrier());
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Outstanding(_)
        ));
        let abandoned = registry.abandon(id).expect("abandonment report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert!(abandoned.resources_not_reclaimed);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Drained
        ));
    }
}
