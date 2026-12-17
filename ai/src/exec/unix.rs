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
use std::time::{Duration, Instant};

use super::{CleanupStatus, ExecControl, ExecOutcome, ExecResult, ExecutionId, OutputExcerpt};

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
/// drained. This function owns no reader thread: it polls the
/// nonblocking output descriptor itself, and closes every descriptor
/// it opened before returning. Output retention/redaction is the
/// caller's responsibility (the accepted bounded collector is wired
/// in SE2a.3); the returned [`ExecResult::output`] is the empty
/// excerpt in this foundation slice.
pub fn execute_process<F>(
    spec: UnixProcessSpec,
    control: ExecControl,
    mut on_output: F,
) -> ExecResult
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
    };
    let finish =
        |outcome: ExecOutcome, cleanup: CleanupStatus| result(outcome, cleanup, started.elapsed());

    // Cancellation before any spawn work prevents execution entirely.
    if control.is_cancelled() {
        return finish(ExecOutcome::Cancelled, CleanupStatus::Complete);
    }

    let prepared = match PreparedExec::new(&spec) {
        Ok(prepared) => prepared,
        Err(reason) => return finish(ExecOutcome::SpawnFailed(reason), CleanupStatus::Complete),
    };
    if control.is_cancelled() {
        return finish(ExecOutcome::Cancelled, CleanupStatus::Complete);
    }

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

    // Identity recorded for the owned process: after setsid succeeds,
    // leader_pid is pid, process-group id and session id. The leader
    // remains unreaped while its group identity is used.
    let owned = OwnedProcess { leader_pid };
    let mut error_read = Some(pipes.err_read);
    let mut handshake = Handshake::Pending;
    let mut error_record = [0u8; 8];
    let mut error_record_len = 0usize;
    let mut output = OutputReader {
        fd: Some(pipes.out_read),
        eof: false,
        error: None,
        consumer: &mut on_output,
    };
    let deadline = started.checked_add(spec.timeout);
    let mut observed_exit: Option<LeaderExit> = None;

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

    let cleanup = cleanup_owned(owned, observed_exit, &mut output);

    // After process cleanup, permit only a bounded final drain. This
    // covers buffered bytes and blocks an escaped pipe holder from
    // extending the execution indefinitely.
    output.final_drain();
    output.close();
    drop(error_read);
    drop(prepared);

    result(outcome, cleanup, started.elapsed())
}

struct OwnedProcess {
    /// After `setsid` succeeds this pid is also the process-group id
    /// and session id. It is never signaled after `waitpid` reaps it.
    leader_pid: i32,
}

impl OwnedProcess {
    fn pid(&self) -> i32 {
        self.leader_pid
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
        return Some(TerminalCause::Uncertain(
            "spawn handshake unresolved after leader exit".to_string(),
        ));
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
    let new_fd = unsafe { libc::fcntl(fd.raw(), libc::F_DUPFD, 3) };
    if new_fd < 0 {
        return Err(format!(
            "fcntl(F_DUPFD) failed: {}",
            errno_text(last_errno())
        ));
    }
    let lifted = Fd(new_fd);
    set_cloexec(lifted.raw())?;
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
    if unsafe { libc::pipe(raw.as_mut_ptr()) } != 0 {
        return Err(format!("pipe failed: {}", errno_text(last_errno())));
    }
    let read = Fd(raw[0]);
    let write = Fd(raw[1]);
    let read = lift_fd(read)?;
    let write = lift_fd(write)?;
    Ok((read, write))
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

    if libc::setsid() < 0 {
        write_child_error(error_write, STAGE_SETSID, child_errno());
    }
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
                *handshake = Handshake::Failed { stage, errno };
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

struct OutputReader<'a, F: FnMut(&[u8])> {
    fd: Option<Fd>,
    eof: bool,
    error: Option<String>,
    consumer: &'a mut F,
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
                    self.error = Some(format!("output pipe read failed: {}", errno_text(errno)));
                    break;
                }
            }
        }
    }

    fn final_drain(&mut self) {
        if self.eof {
            return;
        }
        let deadline = Instant::now() + FINAL_DRAIN_BOUND;
        let mut delivered = 0usize;
        let mut buf = [0u8; OUTPUT_READ_CHUNK];
        loop {
            let Some(fd) = self.fd.as_ref() else {
                self.eof = true;
                return;
            };
            let fd = fd.raw();
            while delivered < FINAL_DRAIN_MAX_BYTES {
                match read_once(fd, &mut buf) {
                    ReadOnce::Data(n) => {
                        let take = n.min(FINAL_DRAIN_MAX_BYTES - delivered);
                        if take > 0 {
                            (self.consumer)(&buf[..take]);
                            delivered += take;
                        }
                        if take < n {
                            return;
                        }
                    }
                    ReadOnce::WouldBlock => break,
                    ReadOnce::Eof => {
                        self.eof = true;
                        return;
                    }
                    ReadOnce::Error(_) => {
                        self.eof = true;
                        return;
                    }
                }
            }
            if delivered >= FINAL_DRAIN_MAX_BYTES {
                return;
            }
            let now = Instant::now();
            if now >= deadline {
                return;
            }
            let wait = (deadline - now).min(SUPERVISOR_POLL_SLICE);
            if poll_readable(Some(fd), None, wait).is_err() {
                return;
            }
        }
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
                return Err(format!(
                    "waitid reported unexpected pid {reported_pid} for {pid}"
                ));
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

fn reap_leader(pid: i32) -> Result<(), String> {
    loop {
        let mut status = 0 as libc::c_int;
        let result = unsafe { libc::waitpid(pid, &mut status, 0) };
        if result == pid {
            return Ok(());
        }
        if result < 0 {
            let errno = last_errno();
            if errno == libc::EINTR {
                continue;
            }
            return Err(format!("waitpid({pid}) failed: {}", errno_text(errno)));
        }
        return Err(format!("waitpid({pid}) returned unexpected pid {result}"));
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
            "kill(-{pid}, signal {signal}) failed: {}; kill({pid}, signal {signal}) failed: {}",
            errno_text(group_errno),
            errno_text(leader_errno)
        ));
    }
    Err(format!(
        "kill(-{pid}, signal {signal}) failed: {}",
        errno_text(group_errno)
    ))
}

/// Send a signal to the owned group/leader, distinguishing a real
/// signal failure from a no-live-target race (for example Darwin's
/// EPERM for a zombie-only group after the leader exited between the
/// liveness check and the kill).
fn signal_with_confirmation(
    pid: i32,
    signal: i32,
    exit: &mut Option<LeaderExit>,
) -> Result<(), String> {
    match send_group_or_leader_signal(pid, signal) {
        Ok(()) => Ok(()),
        Err(signal_error) => {
            if exit.is_none() {
                match observe_leader(pid) {
                    Ok(Some(observed)) => *exit = Some(observed),
                    Ok(None) => {}
                    Err(observe_error) => {
                        return Err(format!("{signal_error}; {observe_error}"));
                    }
                }
            }
            match group_live_members(pid, exit.map(|_| pid)) {
                Ok(0) if exit.is_some() => Ok(()),
                Ok(_) => Err(signal_error),
                Err(member_error) => Err(format!(
                    "{signal_error}; process-group liveness check failed: {member_error}"
                )),
            }
        }
    }
}

/// Count live (non-zombie) members of `pgid`. When the leader's exit
/// has been observed with `WNOWAIT`, its pid is explicitly excluded
/// so the unreaped zombie leader is never mistaken for a live member.
#[cfg(target_os = "linux")]
fn group_live_members(pgid: i32, exclude_leader: Option<i32>) -> Result<usize, String> {
    use std::fs;
    let entries = fs::read_dir("/proc").map_err(|e| format!("read /proc failed: {e}"))?;
    let mut live = 0usize;
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let name_bytes = name.as_bytes();
        if name_bytes.is_empty() || !name_bytes.iter().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(entry_pid) = name.to_string_lossy().parse::<i32>() else {
            continue;
        };
        if exclude_leader == Some(entry_pid) {
            continue;
        }
        let path = entry.path().join("stat");
        let Ok(stat) = fs::read_to_string(path) else {
            continue;
        };
        let Some(close) = stat.rfind(')') else {
            continue;
        };
        let rest = &stat[close + 1..];
        let mut fields = rest.split_whitespace();
        let Some(state) = fields.next() else { continue };
        let _ppid = fields.next();
        let Some(pgrp) = fields.next() else { continue };
        let Ok(pgrp) = pgrp.parse::<i32>() else {
            continue;
        };
        if pgrp == pgid && state != "Z" && state != "X" && state != "x" {
            live += 1;
        }
    }
    Ok(live)
}

#[cfg(target_os = "macos")]
fn group_live_members(pgid: i32, exclude_leader: Option<i32>) -> Result<usize, String> {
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
fn group_live_members(_pgid: i32, _exclude_leader: Option<i32>) -> Result<usize, String> {
    Err("process-group liveness enumeration is unsupported on this Unix platform".to_string())
}

fn cleanup_owned<F: FnMut(&[u8])>(
    owned: OwnedProcess,
    mut exit: Option<LeaderExit>,
    output: &mut OutputReader<'_, F>,
) -> CleanupStatus {
    let pid = owned.pid();
    let mut error: Option<String> = None;
    let mut survivors_possible = false;
    // Observe a leader that exited after the main loop chose a cause
    // (notably a spawn-failure child that wrote its handshake record
    // and exited before cleanup started) so cleanup does not signal an
    // already-zombie-only group.
    if exit.is_none() {
        match observe_leader(pid) {
            Ok(Some(observed)) => exit = Some(observed),
            Ok(None) => {}
            Err(reason) => {
                error.get_or_insert(reason);
            }
        }
    }
    let mut needs_signals = exit.is_none();
    if !needs_signals {
        match group_live_members(pid, exit.map(|_| pid)) {
            Ok(0) => {}
            Ok(_) => needs_signals = true,
            Err(reason) => {
                needs_signals = true;
                error.get_or_insert(format!("process-group liveness check failed: {reason}"));
            }
        }
    }

    if needs_signals {
        if let Err(reason) = signal_with_confirmation(pid, libc::SIGTERM, &mut exit) {
            error.get_or_insert(reason);
        }
        let grace_deadline = Instant::now() + TERM_GRACE;
        loop {
            output.drain_bounded();
            if exit.is_none() {
                match observe_leader(pid) {
                    Ok(Some(observed)) => exit = Some(observed),
                    Ok(None) => {}
                    Err(reason) => {
                        error.get_or_insert(reason);
                    }
                }
            }
            let members = group_live_members(pid, exit.map(|_| pid));
            match &members {
                Ok(0) if exit.is_some() => break,
                Err(reason) => {
                    error.get_or_insert(format!("process-group liveness check failed: {reason}"));
                }
                _ => {}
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

        let members_after_grace = group_live_members(pid, exit.map(|_| pid));
        let all_gone = exit.is_some() && matches!(members_after_grace, Ok(0));
        if !all_gone {
            if let Err(reason) = signal_with_confirmation(pid, libc::SIGKILL, &mut exit) {
                error.get_or_insert(reason);
            }
            let settle_deadline = Instant::now() + KILL_SETTLE_BOUND;
            loop {
                output.drain_bounded();
                if exit.is_none() {
                    match observe_leader(pid) {
                        Ok(Some(observed)) => exit = Some(observed),
                        Ok(None) => {}
                        Err(reason) => {
                            error.get_or_insert(reason);
                        }
                    }
                }
                let members = group_live_members(pid, exit.map(|_| pid));
                if exit.is_some() && matches!(members, Ok(0)) {
                    break;
                }
                let now = Instant::now();
                if now >= settle_deadline {
                    match members {
                        Ok(0) => {}
                        Ok(_) => survivors_possible = true,
                        Err(reason) => {
                            error.get_or_insert(format!(
                                "process-group liveness check failed: {reason}"
                            ));
                        }
                    }
                    if exit.is_none() {
                        error.get_or_insert(format!(
                            "owned leader pid {pid} did not exit after SIGKILL"
                        ));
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
        }
    }

    if exit.is_none() {
        match observe_leader(pid) {
            Ok(Some(observed)) => exit = Some(observed),
            Ok(None) => {}
            Err(reason) => {
                error.get_or_insert(reason);
            }
        }
    }

    if exit.is_some() {
        if let Err(reason) = reap_leader(pid) {
            error.get_or_insert(reason);
        }
        if let Some(reason) = error {
            CleanupStatus::Failed(reason)
        } else if survivors_possible {
            CleanupStatus::SurvivorsPossible
        } else {
            CleanupStatus::Complete
        }
    } else {
        let reason =
            error.unwrap_or_else(|| format!("owned leader pid {pid} state could not be confirmed"));
        CleanupStatus::Failed(reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn leader_exit_marks_unresolved_handshake_uncertain() {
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
        )
        .expect("unresolved handshake must be uncertain");
        match cause {
            TerminalCause::Uncertain(reason) => {
                assert!(
                    reason.contains("unresolved after leader exit"),
                    "reason {reason}"
                );
            }
            other => panic!("expected Uncertain cause, got {other:?}"),
        }
        assert!(matches!(handshake, Handshake::Pending));
        drop(write);
    }
}
