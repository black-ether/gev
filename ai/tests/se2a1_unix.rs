#![cfg(unix)]

use gev_ai::exec::unix::{execute_process, UnixProcessSpec, FINAL_DRAIN_BOUND, TERM_GRACE};
use gev_ai::exec::{CleanupStatus, ExecControl, ExecOutcome, ExecutionId};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let n = NEXT_TEMP.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("gev-se2a1-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&path).expect("create test temp dir");
        TempDir { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn s(text: &str) -> OsString {
    OsString::from(text)
}

fn minimal_env() -> Vec<(OsString, OsString)> {
    vec![(s("PATH"), s("/usr/bin:/bin"))]
}

fn spec(
    executable: &str,
    args: Vec<OsString>,
    cwd: &Path,
    env: Vec<(OsString, OsString)>,
    timeout: Duration,
) -> UnixProcessSpec {
    UnixProcessSpec::new(ExecutionId(1), executable, args, cwd, env, timeout)
}

struct BoundedCapture {
    bytes: Vec<u8>,
    total: usize,
    limit: usize,
}

impl BoundedCapture {
    fn new(limit: usize) -> BoundedCapture {
        BoundedCapture {
            bytes: Vec::new(),
            total: 0,
            limit,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        self.total += chunk.len();
        let remaining = self.limit.saturating_sub(self.bytes.len());
        if remaining > 0 {
            let take = chunk.len().min(remaining);
            self.bytes.extend_from_slice(&chunk[..take]);
        }
    }

    fn contains(&self, needle: &[u8]) -> bool {
        self.bytes.windows(needle.len()).any(|w| w == needle)
    }
}

struct PidGuard {
    pid: Option<i32>,
}

impl PidGuard {
    fn new(pid: i32) -> PidGuard {
        PidGuard { pid: Some(pid) }
    }

    fn kill_and_wait(mut self) {
        if let Some(pid) = self.pid.take() {
            kill_and_wait_pid(pid);
        }
    }
}

impl Drop for PidGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.take() {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
            let _ = wait_until_pid_gone(pid, Duration::from_secs(2));
        }
    }
}

fn kill_and_wait_pid(pid: i32) {
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
    assert!(
        wait_until_pid_gone(pid, Duration::from_secs(3)),
        "fixture process {pid} was not cleaned up"
    );
}

fn pid_is_alive(pid: i32) -> bool {
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn wait_until_pid_gone(pid: i32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !pid_is_alive(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn read_pid(path: &Path) -> i32 {
    let text = fs::read_to_string(path).expect("pid file readable");
    text.trim().parse::<i32>().expect("pid file contains pid")
}

fn run_with_capture(
    spec: UnixProcessSpec,
    control: ExecControl,
    cap: &mut BoundedCapture,
) -> gev_ai::exec::ExecResult {
    execute_process(spec, control, |bytes| cap.push(bytes))
}

#[test]
fn successful_execution_exit_codes_signals_and_explicit_io() {
    let temp = TempDir::new("basic");
    let cwd = fs::canonicalize(temp.path()).unwrap();

    // Exact prepared environment: no implicit parent entries.
    let env = vec![
        (s("PATH"), s("/usr/bin:/bin")),
        (s("SE2A1_EXPLICIT"), s("alpha")),
        (s("LC_ALL"), s("C")),
    ];
    let mut cap = BoundedCapture::new(16 * 1024);
    let result = run_with_capture(
        spec(
            "/usr/bin/env",
            Vec::new(),
            &cwd,
            env,
            Duration::from_secs(2),
        ),
        ExecControl::new(),
        &mut cap,
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    let mut lines: Vec<String> = String::from_utf8_lossy(&cap.bytes)
        .lines()
        .map(str::to_string)
        .collect();
    lines.sort();
    let mut expected = vec![
        "PATH=/usr/bin:/bin".to_string(),
        "SE2A1_EXPLICIT=alpha".to_string(),
        "LC_ALL=C".to_string(),
    ];
    expected.sort();
    assert_eq!(lines, expected, "child environment must be applied exactly");

    // Merged stdout/stderr and native nonzero exit code.
    let mut cap = BoundedCapture::new(16 * 1024);
    let result = run_with_capture(
        spec(
            "/bin/sh",
            vec![s("-c"), s("printf out; printf err >&2; exit 7")],
            &cwd,
            minimal_env(),
            Duration::from_secs(2),
        ),
        ExecControl::new(),
        &mut cap,
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(7));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(cap.contains(b"out"), "stdout missing");
    assert!(cap.contains(b"err"), "stderr missing");

    // Native signal termination.
    let result = execute_process(
        spec(
            "/bin/sh",
            vec![s("-c"), s("kill -TERM $$")],
            &cwd,
            minimal_env(),
            Duration::from_secs(2),
        ),
        ExecControl::new(),
        |_| {},
    );
    assert_eq!(result.outcome, ExecOutcome::Signalled(libc::SIGTERM));
    assert_eq!(result.cleanup, CleanupStatus::Complete);

    // Working directory.
    let mut cap = BoundedCapture::new(16 * 1024);
    let result = run_with_capture(
        spec(
            "/bin/sh",
            vec![s("-c"), s("pwd -P")],
            &cwd,
            minimal_env(),
            Duration::from_secs(2),
        ),
        ExecControl::new(),
        &mut cap,
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(
        String::from_utf8_lossy(&cap.bytes).trim(),
        cwd.to_string_lossy()
    );

    // stdin is connected to EOF.
    let mut cap = BoundedCapture::new(16 * 1024);
    let result = run_with_capture(
        spec(
            "/bin/cat",
            Vec::new(),
            &cwd,
            minimal_env(),
            Duration::from_secs(2),
        ),
        ExecControl::new(),
        &mut cap,
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert_eq!(cap.total, 0, "cat must see EOF immediately");
}

#[test]
fn invalid_executable_and_working_directory_are_spawn_failures() {
    let temp = TempDir::new("invalid");
    let cwd = temp.path();
    let missing_exe = temp.path().join("no-such-executable");
    let result = execute_process(
        UnixProcessSpec::new(
            ExecutionId(2),
            missing_exe,
            Vec::new(),
            cwd,
            minimal_env(),
            Duration::from_secs(2),
        ),
        ExecControl::new(),
        |_| {},
    );
    assert!(
        matches!(result.outcome, ExecOutcome::SpawnFailed(_)),
        "unexpected outcome {:?} with cleanup {:?}",
        result.outcome,
        result.cleanup
    );
    assert_eq!(result.cleanup, CleanupStatus::Complete);

    let marker = temp.path().join("must-not-exist");
    let missing_cwd = temp.path().join("no-such-directory");
    let result = execute_process(
        spec(
            "/bin/sh",
            vec![
                s("-c"),
                s("printf ran > \"$1\""),
                s("sh"),
                marker.as_os_str().to_os_string(),
            ],
            &missing_cwd,
            minimal_env(),
            Duration::from_secs(2),
        ),
        ExecControl::new(),
        |_| {},
    );
    assert!(
        matches!(result.outcome, ExecOutcome::SpawnFailed(_)),
        "unexpected outcome {:?} with cleanup {:?}",
        result.outcome,
        result.cleanup
    );
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(!marker.exists(), "invalid cwd must prevent execution");
}

#[test]
fn spawn_failure_handshake_survives_leader_exit_race() {
    let temp = TempDir::new("spawn-race");
    let missing_exe = temp.path().join("no-such-executable");
    let missing_cwd = temp.path().join("no-such-directory");
    for iteration in 0..64 {
        let result = execute_process(
            UnixProcessSpec::new(
                ExecutionId(3),
                missing_exe.clone(),
                Vec::new(),
                temp.path(),
                minimal_env(),
                Duration::from_secs(2),
            ),
            ExecControl::new(),
            |_| {},
        );
        assert!(
            matches!(result.outcome, ExecOutcome::SpawnFailed(_))
                && result.cleanup == CleanupStatus::Complete,
            "missing executable iteration {iteration} misreported as {:?} ({:?})",
            result.outcome,
            result.cleanup
        );

        let result = execute_process(
            spec(
                "/bin/sh",
                vec![s("-c"), s("exit 0")],
                &missing_cwd,
                minimal_env(),
                Duration::from_secs(2),
            ),
            ExecControl::new(),
            |_| {},
        );
        assert!(
            matches!(result.outcome, ExecOutcome::SpawnFailed(_))
                && result.cleanup == CleanupStatus::Complete,
            "missing cwd iteration {iteration} misreported as {:?} ({:?})",
            result.outcome,
            result.cleanup
        );
    }
}

#[test]
fn cancellation_before_spawn_prevents_execution() {
    let temp = TempDir::new("precancel");
    let marker = temp.path().join("ran");
    let control = ExecControl::new();
    control.cancel();
    let result = execute_process(
        spec(
            "/bin/sh",
            vec![
                s("-c"),
                s("printf ran > \"$1\""),
                s("sh"),
                marker.as_os_str().to_os_string(),
            ],
            temp.path(),
            minimal_env(),
            Duration::from_secs(2),
        ),
        control,
        |_| {},
    );
    assert_eq!(result.outcome, ExecOutcome::Cancelled);
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(!marker.exists(), "pre-canceled execution must not run");
}

#[test]
fn cancellation_during_execution_reports_cancelled_after_process_ran() {
    let temp = TempDir::new("cancel");
    let marker = temp.path().join("ran");
    let script = r#": > "$1"; printf READY; /bin/sleep 30"#;
    let control = ExecControl::new();
    let trigger = control.clone();
    let mut cap = BoundedCapture::new(16 * 1024);
    let started = Instant::now();
    let result = execute_process(
        spec(
            "/bin/sh",
            vec![
                s("-c"),
                s(script),
                s("sh"),
                marker.as_os_str().to_os_string(),
            ],
            temp.path(),
            minimal_env(),
            Duration::from_secs(30),
        ),
        control,
        |bytes| {
            cap.push(bytes);
            if cap.contains(b"READY") {
                trigger.cancel();
            }
        },
    );
    assert_eq!(result.outcome, ExecOutcome::Cancelled);
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(cap.contains(b"READY"));
    assert!(
        marker.exists(),
        "a Cancelled result after spawn must not claim nothing ran"
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn timeout_uses_monotonic_deadline_and_is_bounded() {
    let temp = TempDir::new("timeout");
    let timeout = Duration::from_millis(150);
    let started = Instant::now();
    let result = execute_process(
        spec(
            "/bin/sleep",
            vec![s("30")],
            temp.path(),
            minimal_env(),
            timeout,
        ),
        ExecControl::new(),
        |_| {},
    );
    let elapsed = started.elapsed();
    assert_eq!(result.outcome, ExecOutcome::TimedOut);
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(elapsed >= Duration::from_millis(100), "elapsed {elapsed:?}");
    assert!(elapsed < Duration::from_secs(3), "elapsed {elapsed:?}");
}

#[test]
fn silent_long_running_command_completes_without_output() {
    let temp = TempDir::new("silent");
    let mut cap = BoundedCapture::new(1024);
    let started = Instant::now();
    let result = run_with_capture(
        spec(
            "/bin/sleep",
            vec![s("0.2")],
            temp.path(),
            minimal_env(),
            Duration::from_secs(3),
        ),
        ExecControl::new(),
        &mut cap,
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert_eq!(cap.total, 0);
    assert!(started.elapsed() >= Duration::from_millis(100));
}

fn run_background_fixture(
    tag: &str,
    inner_script: &str,
    wait_stopped: bool,
    timeout: Duration,
) -> (TempDir, i32, Duration, ExecOutcome, CleanupStatus) {
    let temp = TempDir::new(tag);
    let helper = compile_helper(&temp);
    let helper_text = helper.to_string_lossy().into_owned();
    let pidfile = temp.path().join("descendant.pid");
    let ready = temp.path().join("descendant.ready");
    let mut args = vec![
        s("background"),
        pidfile.as_os_str().to_os_string(),
        ready.as_os_str().to_os_string(),
        s(inner_script),
    ];
    if wait_stopped {
        args.push(s("stopped"));
    }
    let started = Instant::now();
    let result = execute_process(
        spec(&helper_text, args, temp.path(), minimal_env(), timeout),
        ExecControl::new(),
        |_| {},
    );
    let elapsed = started.elapsed();
    let pid = read_pid(&pidfile);
    (temp, pid, elapsed, result.outcome, result.cleanup)
}

#[test]
fn normal_leader_exit_terminates_background_descendant_with_closed_pipe() {
    let (_temp, pid, elapsed, outcome, cleanup) = run_background_fixture(
        "bg-closed",
        r#"printf ready > "$1"; exec /bin/sleep 30 >/dev/null 2>&1"#,
        false,
        Duration::from_secs(5),
    );
    let guard = PidGuard::new(pid);
    assert_eq!(outcome, ExecOutcome::Exited(0));
    assert_eq!(cleanup, CleanupStatus::Complete);
    assert!(
        wait_until_pid_gone(pid, Duration::from_secs(2)),
        "owned descendant {pid} survived"
    );
    guard.kill_and_wait();
    assert!(elapsed < Duration::from_secs(3), "elapsed {elapsed:?}");
}

#[test]
fn descendant_retaining_output_pipe_is_terminated() {
    let (_temp, pid, elapsed, outcome, cleanup) = run_background_fixture(
        "bg-pipe",
        r#"printf ready > "$1"; exec /bin/sleep 30"#,
        false,
        Duration::from_secs(5),
    );
    let guard = PidGuard::new(pid);
    assert_eq!(outcome, ExecOutcome::Exited(0));
    assert_eq!(cleanup, CleanupStatus::Complete);
    assert!(
        wait_until_pid_gone(pid, Duration::from_secs(2)),
        "pipe-retaining descendant {pid} survived"
    );
    guard.kill_and_wait();
    assert!(elapsed < Duration::from_secs(3), "elapsed {elapsed:?}");
}

#[test]
fn descendant_ignoring_term_is_killed_after_bounded_grace() {
    let (_temp, pid, elapsed, outcome, cleanup) = run_background_fixture(
        "bg-ignore",
        r#"trap "" HUP TERM; printf ready > "$1"; while :; do /bin/sleep 1; done"#,
        false,
        Duration::from_secs(8),
    );
    let guard = PidGuard::new(pid);
    assert_eq!(outcome, ExecOutcome::Exited(0));
    assert_eq!(cleanup, CleanupStatus::Complete);
    assert!(
        wait_until_pid_gone(pid, Duration::from_secs(2)),
        "TERM-ignoring descendant {pid} survived"
    );
    guard.kill_and_wait();
    assert!(
        elapsed >= TERM_GRACE.saturating_sub(Duration::from_millis(300)),
        "grace was not observed: elapsed {elapsed:?}"
    );
    assert!(elapsed < Duration::from_secs(6), "elapsed {elapsed:?}");
}

#[test]
fn stopped_descendant_is_killed_after_bounded_grace() {
    let (_temp, pid, elapsed, outcome, cleanup) = run_background_fixture(
        "bg-stopped",
        r#"trap "" HUP TERM; printf ready > "$1"; kill -STOP $$"#,
        true,
        Duration::from_secs(8),
    );
    let guard = PidGuard::new(pid);
    assert_eq!(outcome, ExecOutcome::Exited(0));
    assert_eq!(cleanup, CleanupStatus::Complete);
    assert!(
        wait_until_pid_gone(pid, Duration::from_secs(2)),
        "stopped descendant {pid} survived"
    );
    guard.kill_and_wait();
    assert!(
        elapsed >= TERM_GRACE.saturating_sub(Duration::from_millis(300)),
        "grace was not observed: elapsed {elapsed:?}"
    );
    assert!(elapsed < Duration::from_secs(6), "elapsed {elapsed:?}");
}

#[test]
fn stopped_leader_is_killed_after_bounded_grace() {
    let temp = TempDir::new("leader-stopped");
    let ready = temp.path().join("leader.ready");
    let started = Instant::now();
    let result = execute_process(
        spec(
            "/bin/sh",
            vec![
                s("-c"),
                s(r#"trap "" HUP TERM; printf ready > "$1"; kill -STOP $$"#),
                s("sh"),
                ready.as_os_str().to_os_string(),
            ],
            temp.path(),
            minimal_env(),
            Duration::from_millis(250),
        ),
        ExecControl::new(),
        |_| {},
    );
    let elapsed = started.elapsed();
    assert!(
        ready.exists(),
        "leader did not reach the stop point before the deadline"
    );
    assert_eq!(result.outcome, ExecOutcome::TimedOut);
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(
        elapsed >= TERM_GRACE.saturating_sub(Duration::from_millis(300)),
        "grace was not observed: elapsed {elapsed:?}"
    );
    assert!(elapsed < Duration::from_secs(6), "elapsed {elapsed:?}");
}

#[test]
fn timeout_and_cancellation_terminate_owned_descendants() {
    let temp = TempDir::new("desc-timeout");
    let pidfile = temp.path().join("desc.pid");
    let script = r#"/bin/sleep 30 & printf '%s\n' "$!" > "$1"; /bin/sleep 30"#;
    let result = execute_process(
        spec(
            "/bin/sh",
            vec![
                s("-c"),
                s(script),
                s("sh"),
                pidfile.as_os_str().to_os_string(),
            ],
            temp.path(),
            minimal_env(),
            Duration::from_millis(150),
        ),
        ExecControl::new(),
        |_| {},
    );
    let pid = read_pid(&pidfile);
    let guard = PidGuard::new(pid);
    assert_eq!(result.outcome, ExecOutcome::TimedOut);
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(
        wait_until_pid_gone(pid, Duration::from_secs(2)),
        "descendant {pid} survived timeout cleanup"
    );
    guard.kill_and_wait();

    let temp = TempDir::new("desc-cancel");
    let pidfile = temp.path().join("desc.pid");
    let script = r#"/bin/sleep 30 & printf '%s\n' "$!" > "$1"; printf READY; /bin/sleep 30"#;
    let control = ExecControl::new();
    let trigger = control.clone();
    let mut cap = BoundedCapture::new(16 * 1024);
    let result = execute_process(
        spec(
            "/bin/sh",
            vec![
                s("-c"),
                s(script),
                s("sh"),
                pidfile.as_os_str().to_os_string(),
            ],
            temp.path(),
            minimal_env(),
            Duration::from_secs(30),
        ),
        control,
        |bytes| {
            cap.push(bytes);
            if cap.contains(b"READY") {
                trigger.cancel();
            }
        },
    );
    let pid = read_pid(&pidfile);
    let guard = PidGuard::new(pid);
    assert_eq!(result.outcome, ExecOutcome::Cancelled);
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(
        wait_until_pid_gone(pid, Duration::from_secs(2)),
        "descendant {pid} survived cancellation cleanup"
    );
    guard.kill_and_wait();
}

#[test]
fn output_saturation_does_not_deadlock_and_consumer_stays_bounded() {
    let temp = TempDir::new("saturation");
    let script = "/bin/dd if=/dev/zero bs=65536 count=128 2>/dev/null";
    let mut total = 0usize;
    let mut sample = Vec::new();
    let allow = 64usize;
    let started = Instant::now();
    let result = execute_process(
        spec(
            "/bin/sh",
            vec![s("-c"), s(script)],
            temp.path(),
            minimal_env(),
            Duration::from_secs(10),
        ),
        ExecControl::new(),
        |bytes| {
            total += bytes.len();
            let remaining = allow.saturating_sub(sample.len());
            if remaining > 0 {
                sample.extend_from_slice(&bytes[..bytes.len().min(remaining)]);
            }
        },
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert_eq!(total, 8 * 1024 * 1024);
    assert!(sample.len() <= allow, "test consumer must stay bounded");
    assert!(started.elapsed() < Duration::from_secs(8));
}

fn compile_helper(temp: &TempDir) -> PathBuf {
    let source = temp.path().join("se2a1_helper.rs");
    let binary = temp.path().join("se2a1_helper");
    fs::write(
        &source,
        r#"
use std::process::Command;
use std::time::{Duration, Instant};

extern "C" {
    fn setsid() -> i32;
    fn getpid() -> i32;
    fn signal(signum: i32, handler: usize) -> usize;
    fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
}

const SIGHUP: i32 = 1;
const SIG_IGN: usize = 1;
const WNOHANG: i32 = 1;
const WUNTRACED: i32 = 2;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("background") => {
            let pidfile = &args[2];
            let readyfile = &args[3];
            let script = &args[4];
            let wait_stopped = args.get(5).map(|s| s == "stopped").unwrap_or(false);
            let child = Command::new("/bin/sh")
                .arg("-c")
                .arg(script)
                .arg("sh")
                .arg(readyfile)
                .spawn()
                .expect("spawn background fixture");
            let pid = child.id();
            let tmp = format!("{pidfile}.tmp");
            std::fs::write(&tmp, pid.to_string()).expect("write pid file");
            std::fs::rename(&tmp, pidfile).expect("publish pid file");
            let deadline = Instant::now() + Duration::from_secs(5);
            while !std::path::Path::new(readyfile).exists() {
                if Instant::now() >= deadline {
                    std::process::exit(6);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            if wait_stopped {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let mut status = 0i32;
                    let r = unsafe {
                        waitpid(pid as i32, &mut status, WNOHANG | WUNTRACED)
                    };
                    if r == pid as i32 {
                        break;
                    }
                    if Instant::now() >= deadline {
                        std::process::exit(7);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            std::process::exit(0);
        }
        Some("escape") => {
            unsafe {
                signal(SIGHUP, SIG_IGN);
                if setsid() < 0 {
                    std::process::exit(3);
                }
            }
            let pid = unsafe { getpid() };
            let ready = &args[2];
            let tmp = format!("{ready}.tmp");
            if std::fs::write(&tmp, pid.to_string()).is_err() {
                std::process::exit(4);
            }
            if std::fs::rename(&tmp, ready).is_err() {
                std::process::exit(5);
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::process::exit(0);
        }
        _ => std::process::exit(2),
    }
}
"#,
    )
    .expect("write helper source");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let output = Command::new(rustc)
        .arg("--edition=2021")
        .arg("-O")
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("run rustc for helper");
    assert!(
        output.status.success(),
        "rustc failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    binary
}

#[test]
fn escaped_process_retaining_output_pipe_does_not_block_return() {
    let temp = TempDir::new("escaped");
    let helper = compile_helper(&temp);
    let ready = temp.path().join("escaped.ready");
    let script = r#""$1" escape "$2" & while [ ! -s "$2" ]; do /bin/sleep 0.01; done; exit 0"#;
    let started = Instant::now();
    let result = execute_process(
        spec(
            "/bin/sh",
            vec![
                s("-c"),
                s(script),
                s("sh"),
                helper.as_os_str().to_os_string(),
                ready.as_os_str().to_os_string(),
            ],
            temp.path(),
            minimal_env(),
            Duration::from_secs(5),
        ),
        ExecControl::new(),
        |_| {},
    );
    let elapsed = started.elapsed();
    let escaped_pid = read_pid(&ready);
    let guard = PidGuard::new(escaped_pid);
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(
        pid_is_alive(escaped_pid),
        "deliberately escaped process is outside owned group"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "escaped pipe holder blocked return: elapsed {elapsed:?} (final drain bound {:?})",
        FINAL_DRAIN_BOUND
    );
    guard.kill_and_wait();
    assert!(
        !pid_is_alive(escaped_pid),
        "independent fixture cleanup must remove escaped process"
    );
}

// ---- SE2a.1-C1 regression coverage ----

/// Directory whose entries enumerate the calling process's open
/// descriptors.
#[cfg(target_os = "macos")]
const SELF_FD_DIR: &str = "/dev/fd";
#[cfg(not(target_os = "macos"))]
const SELF_FD_DIR: &str = "/proc/self/fd";

/// Snapshot this test process's own descriptor numbers (the host
/// set). Any descriptor an executed child shows beyond its stdio
/// and this set was created after the snapshot — in this test the
/// only such creator is the executor itself, so a leaked executor
/// descriptor is caught, while pre-existing host descriptors
/// (the documented residual category: harness/runner descriptors
/// created without CLOEXEC before the test started) are correctly
/// not attributed to the executor.
fn host_fd_snapshot() -> std::collections::BTreeSet<i32> {
    list_self_fds()
}

/// List the calling process's descriptor numbers via opendir,
/// excluding the enumeration descriptor itself.
fn list_self_fds() -> std::collections::BTreeSet<i32> {
    let cstr = std::ffi::CString::new(SELF_FD_DIR).expect("fd dir path");
    let dir = unsafe { libc::opendir(cstr.as_ptr()) };
    assert!(!dir.is_null(), "opendir {SELF_FD_DIR}");
    let own = unsafe { libc::dirfd(dir) };
    let mut out = std::collections::BTreeSet::new();
    loop {
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
        if let Ok(n) = name.to_string_lossy().parse::<i32>() {
            if n != own {
                out.insert(n);
            }
        }
    }
    unsafe { libc::closedir(dir) };
    out
}

/// Compile (once) the fd-listing helper: it enumerates its own
/// descriptors, excluding the enumeration descriptor itself, so
/// the printed set is exactly the descriptor set it inherited.
fn fdlist_helper() -> &'static PathBuf {
    static HELPER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    HELPER.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("gev-se2a1-fdlist-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create fdlist helper dir");
        let source = dir.join("fdlist.rs");
        let binary = dir.join("fdlist");
        fs::write(
            &source,
            r#"
fn main() {
    let dir = if cfg!(target_os = "macos") { "/dev/fd" } else { "/proc/self/fd" };
    let cstr = std::ffi::CString::new(dir).expect("fd dir path");
    let d = unsafe { opendir(cstr.as_ptr()) };
    assert!(!d.is_null(), "opendir");
    let own = unsafe { dirfd(d) };
    let mut fds: Vec<i32> = Vec::new();
    loop {
        let entry = unsafe { readdir(d) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
        if let Ok(n) = name.to_string_lossy().parse::<i32>() {
            if n != own {
                fds.push(n);
            }
        }
    }
    unsafe { closedir(d) };
    fds.sort_unstable();
    for f in fds {
        println!("{f}");
    }
}

type DIR = std::ffi::c_void;
#[cfg(not(target_os = "macos"))]
#[repr(C)]
struct Dirent {
    d_ino: u64,
    d_off: u64,
    d_reclen: u16,
    d_type: u8,
    d_name: [std::ffi::c_char; 256],
}
#[cfg(target_os = "macos")]
#[repr(C)]
struct Dirent {
    d_ino: u64,
    d_seekoff: u64,
    d_reclen: u16,
    d_namlen: u16,
    d_type: u8,
    d_name: [std::ffi::c_char; 1024],
}
extern "C" {
    fn opendir(name: *const std::ffi::c_char) -> *mut DIR;
    fn readdir(dir: *mut DIR) -> *mut Dirent;
    fn dirfd(dir: *mut DIR) -> i32;
    fn closedir(dir: *mut DIR) -> i32;
}
"#,
        )
        .expect("write fdlist helper source");
        let status = std::process::Command::new("rustc")
            .arg("-O")
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .status()
            .expect("run rustc for fdlist helper");
        assert!(status.success(), "fdlist helper must compile");
        binary
    })
}

#[test]
fn concurrent_executions_are_descriptor_isolated() {
    // B1 regression (adapted from both evaluators' reproductions):
    // many concurrent executions whose children enumerate their own
    // descriptors. Every outcome must be a clean Exited(0) (a
    // foreign child holding this execution's handshake write end
    // previously misclassified it as Uncertain), no child may show
    // a descriptor beyond its stdio and the pre-existing host set
    // (an executor descriptor leaked through a sibling's fork/exec
    // window), and no execution may observe another's marker.
    let host_fds = host_fd_snapshot();
    let helper = fdlist_helper().clone();
    let mut handles = Vec::new();
    for thread in 0..6u32 {
        let helper = helper.clone();
        let host_fds = host_fds.clone();
        handles.push(std::thread::spawn(move || {
            for iteration in 0..60u32 {
                let marker = format!("EVL-MARKER-{thread}-{iteration}");
                let script = format!("printf '{marker}\\n'; exec {} fdlist", helper.display());
                let mut out = Vec::new();
                let result = execute_process(
                    spec(
                        "/bin/sh",
                        vec![s("-c"), s(&script)],
                        &std::env::temp_dir(),
                        minimal_env(),
                        Duration::from_secs(10),
                    ),
                    ExecControl::new(),
                    |bytes| out.extend_from_slice(bytes),
                );
                assert_eq!(
                    result.outcome,
                    ExecOutcome::Exited(0),
                    "thread {thread} iteration {iteration}: outcome {:?} cleanup {:?}",
                    result.outcome,
                    result.cleanup
                );
                assert_eq!(result.cleanup, CleanupStatus::Complete);
                let text = String::from_utf8_lossy(&out).into_owned();
                let mut lines = text.lines();
                assert_eq!(lines.next(), Some(marker.as_str()), "own marker missing: {text}");
                for line in lines {
                    let fd: i32 = line.parse().expect("fd number");
                    assert!(
                        fd <= 2 || host_fds.contains(&fd),
                        "thread {thread} iteration {iteration}: executor descriptor {fd} leaked into child (host set {host_fds:?}): {text}"
                    );
                }
            }
        }));
    }
    for handle in handles {
        handle.join().expect("concurrent execution thread panicked");
    }
}

#[test]
fn overflowing_timeout_is_rejected_without_spawning() {
    let temp = TempDir::new("timeout-overflow");
    let marker = temp.path().join("ran");
    let result = execute_process(
        spec(
            "/bin/sh",
            vec![
                s("-c"),
                s("printf ran > \"$1\""),
                s("sh"),
                marker.as_os_str().to_os_string(),
            ],
            temp.path(),
            minimal_env(),
            Duration::MAX,
        ),
        ExecControl::new(),
        |_| {},
    );
    assert!(
        matches!(result.outcome, ExecOutcome::SpawnFailed(_)),
        "overflowing timeout must be rejected as a spawn failure, got {:?}",
        result.outcome
    );
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(!marker.exists(), "rejected timeout must not start a process");
}
