//! SE2-H3b-M — macOS descriptor inheritance safety (production
//! paths).
//!
//! Exercise the production child-table bound, marking sweep and shared
//! launch gate. FD_LOCK protects process-wide sentinels and injected
//! faults. Hard-limit cases run only in isolated subprocesses.
#![cfg(target_os = "macos")]

use gev_ai::exec::unix::{execute_process, test_hooks, CustodyRegistry, UnixProcessSpec};
use gev_ai::exec::{
    CleanupStatus, CustodyPhase, DispatchId, ExecControl, ExecOutcome, ExecutionId, ShutdownOutcome,
};
use std::ffi::{CString, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static FD_LOCK: Mutex<()> = Mutex::new(());

struct TempDir {
    guard: gev_ai::temp::TestDir,
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let guard = gev_ai::temp::TestDir::new(&format!("gev-se2h3bm-{tag}"));
        let path = guard.path().to_path_buf();
        TempDir { guard, path }
    }

    fn path(&self) -> &Path {
        let _ = &self.guard;
        &self.path
    }
}

fn s(text: &str) -> OsString {
    OsString::from(text)
}

fn minimal_env() -> Vec<(OsString, OsString)> {
    vec![(s("PATH"), s("/usr/bin:/bin"))]
}

fn spec(executable: &str, args: Vec<OsString>, cwd: &Path, timeout: Duration) -> UnixProcessSpec {
    UnixProcessSpec::new(
        ExecutionId(1),
        executable,
        args,
        cwd,
        minimal_env(),
        timeout,
    )
}

fn run(spec: UnixProcessSpec, cap: &mut Vec<u8>) -> gev_ai::exec::ExecResult {
    execute_process(spec, ExecControl::new(), |bytes| {
        cap.extend_from_slice(bytes)
    })
}

/// Ask the executed program itself which of `fds` it can see via
/// `/dev/fd`. Prints one `OPEN <fd>` / `CLOSED <fd>` line per
/// descriptor.
fn report_fds(cwd: &Path, fds: &[i32]) -> String {
    let mut args = vec![
        s("-c"),
        s("for f in \"$@\"; do if [ -e /dev/fd/$f ]; then echo \"OPEN $f\"; else echo \"CLOSED $f\"; fi; done"),
        s("sh"),
    ];
    for fd in fds {
        args.push(s(&fd.to_string()));
    }
    let mut cap = Vec::new();
    let result = run(
        spec("/bin/sh", args, cwd, Duration::from_secs(10)),
        &mut cap,
    );
    assert_eq!(
        result.outcome,
        ExecOutcome::Exited(0),
        "fd reporter failed: {:?}",
        result.outcome
    );
    String::from_utf8_lossy(&cap).into_owned()
}

/// Open a file descriptor the raw way, with no CLOEXEC: the
/// hazardous host state the sweep exists to defeat. (Rust's
/// `std::fs::File` sets O_CLOEXEC and would not be a valid
/// sentinel.)
fn open_sentinel_file(dir: &Path) -> i32 {
    let path = CString::new(dir.join("sentinel").as_os_str().as_encoded_bytes()).unwrap();
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_CREAT, 0o600) };
    assert!(fd >= 3, "sentinel open failed: fd {fd}");
    assert!(!fd_has_cloexec(fd), "sentinel must start non-CLOEXEC");
    fd
}

/// Open a socket descriptor with no CLOEXEC (no SOCK_CLOEXEC).
fn open_sentinel_socket() -> i32 {
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
    assert!(fd >= 3, "sentinel socket failed: fd {fd}");
    assert!(!fd_has_cloexec(fd), "sentinel must start non-CLOEXEC");
    fd
}

fn fd_is_open(fd: i32) -> bool {
    let rc = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    rc != -1
}

fn fd_has_cloexec(fd: i32) -> bool {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    assert!(flags != -1, "F_GETFD failed for fd {fd}");
    flags & libc::FD_CLOEXEC != 0
}

fn close_fd(fd: i32) {
    unsafe {
        libc::close(fd);
    }
}

/// Test 1: deliberately opened non-CLOEXEC file and socket
/// descriptors do not survive shell exec.
#[test]
fn non_cloexec_file_and_socket_do_not_survive_exec() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("survive");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let file_fd = open_sentinel_file(&cwd);
    let sock_fd = open_sentinel_socket();
    assert!(fd_is_open(file_fd) && fd_is_open(sock_fd));

    let report = report_fds(&cwd, &[file_fd, sock_fd]);
    assert!(
        report.contains(&format!("CLOSED {file_fd}")),
        "file sentinel survived exec: {report}"
    );
    assert!(
        report.contains(&format!("CLOSED {sock_fd}")),
        "socket sentinel survived exec: {report}"
    );
    close_fd(file_fd);
    close_fd(sock_fd);
}

/// Test 2: standard descriptors remain usable after the sweep —
/// stdout and stderr both reach the merged capture, and stdin is
/// a readable EOF (the executor's pre-closed stdin pipe).
#[test]
fn standard_descriptors_remain_usable() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("stdio");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let mut cap = Vec::new();
    let result = run(
        spec(
            "/bin/sh",
            vec![s("-c"), s("printf out; printf err >&2; cat; echo done")],
            &cwd,
            Duration::from_secs(10),
        ),
        &mut cap,
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    let text = String::from_utf8_lossy(&cap);
    assert!(text.contains("out"), "stdout lost: {text}");
    assert!(text.contains("err"), "stderr lost: {text}");
    assert!(text.contains("done"), "stdin EOF not observed: {text}");
}

/// Test 3: successful exec closes the handshake writer. The
/// parent's success classification *is* the handshake EOF — the
/// CLOEXEC writer closing at execve — so a clean success with a
/// command that provably ran is the direct evidence.
#[test]
fn successful_exec_closes_handshake_writer() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("handshake");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let marker = cwd.join("ran");
    let mut cap = Vec::new();
    let result = run(
        spec(
            "/usr/bin/touch",
            vec![marker.as_os_str().to_os_string()],
            &cwd,
            Duration::from_secs(10),
        ),
        &mut cap,
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(marker.exists(), "command did not actually run");
}

/// Test 4 (setup half): pre-existing setup failures are still
/// reported through the handshake with their own stages — the
/// sweep stage did not disturb them. (The closure-failure half is
/// covered as documented in the file header.)
#[test]
fn setup_failure_remains_correctly_reported() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("setupfail");
    let cwd = fs::canonicalize(temp.path()).unwrap();

    let missing_dir = cwd.join("no-such-dir");
    let mut cap = Vec::new();
    let result = run(
        spec(
            "/usr/bin/true",
            Vec::new(),
            &missing_dir,
            Duration::from_secs(10),
        ),
        &mut cap,
    );
    match &result.outcome {
        ExecOutcome::SpawnFailed(reason) => {
            assert!(reason.contains("chdir"), "unexpected stage: {reason}")
        }
        other => panic!("expected SpawnFailed, got {other:?}"),
    }
    assert_eq!(result.cleanup, CleanupStatus::Complete);

    let mut cap = Vec::new();
    let result = run(
        spec(
            "/no/such/executable",
            Vec::new(),
            &cwd,
            Duration::from_secs(10),
        ),
        &mut cap,
    );
    match &result.outcome {
        ExecOutcome::SpawnFailed(reason) => {
            assert!(reason.contains("execve"), "unexpected stage: {reason}")
        }
        other => panic!("expected SpawnFailed, got {other:?}"),
    }
    assert_eq!(result.cleanup, CleanupStatus::Complete);
}

/// Test 5: high-numbered descriptors are excluded. `dup2` targets
/// never carry CLOEXEC, so 300 and 1023 are genuine hazards.
#[test]
fn high_numbered_descriptors_are_excluded() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("high");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let base = open_sentinel_file(&cwd);
    for target in [300, 1023] {
        let rc = unsafe { libc::dup2(base, target) };
        assert_eq!(rc, target, "dup2 to {target} failed");
        assert!(fd_is_open(target) && !fd_has_cloexec(target));
    }
    let report = report_fds(&cwd, &[300, 1023]);
    assert!(report.contains("CLOSED 300"), "fd 300 survived: {report}");
    assert!(report.contains("CLOSED 1023"), "fd 1023 survived: {report}");
    close_fd(300);
    close_fd(1023);
    close_fd(base);
}

/// Tests 3 (limits half) fixture body: runs only inside the
/// re-exec'd child process (env marker set), where lowering this
/// process's limits cannot affect the shared test runner.
fn limit_fixture(mode: &str) {
    let temp = TempDir::new("limitfix");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let base = open_sentinel_file(&cwd);
    let high = 200;
    let rc = unsafe { libc::dup2(base, high) };
    assert_eq!(rc, high);
    // Positive control inside the fixture: the hazard exists
    // before the limit is lowered and survives the lowering
    // (H3a-M M2, natively confirmed on both runners).
    assert!(fd_is_open(high), "fixture sentinel not open pre-limit");
    let mut limits: libc::rlimit = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) },
        0
    );
    limits.rlim_cur = 64;
    if mode == "hard" {
        limits.rlim_max = 64;
    }
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limits) }, 0);
    assert!(
        fd_is_open(high),
        "fixture premise broken: sentinel must survive the lowering"
    );
    let report = report_fds(&cwd, &[high]);
    assert!(
        report.contains(&format!("CLOSED {high}")),
        "sentinel above lowered {mode} limit survived exec: {report}"
    );
}

#[test]
fn descriptors_above_lowered_soft_limit_are_excluded() {
    if std::env::var("GEV_H3BM_LIMIT_MODE").as_deref() == Ok("soft") {
        limit_fixture("soft");
        return;
    }
    let _lock = FD_LOCK.lock().unwrap();
    let exe = std::env::current_exe().unwrap();
    let status = Command::new(exe)
        .args([
            "--exact",
            "descriptors_above_lowered_soft_limit_are_excluded",
            "--nocapture",
        ])
        .env("GEV_H3BM_LIMIT_MODE", "soft")
        .status()
        .expect("limit fixture spawn failed");
    assert!(status.success(), "soft-limit fixture failed: {status}");
}

#[test]
fn descriptors_above_lowered_hard_limit_are_excluded() {
    if std::env::var("GEV_H3BM_LIMIT_MODE").as_deref() == Ok("hard") {
        limit_fixture("hard");
        return;
    }
    let _lock = FD_LOCK.lock().unwrap();
    let exe = std::env::current_exe().unwrap();
    let status = Command::new(exe)
        .args([
            "--exact",
            "descriptors_above_lowered_hard_limit_are_excluded",
            "--nocapture",
        ])
        .env("GEV_H3BM_LIMIT_MODE", "hard")
        .status()
        .expect("limit fixture spawn failed");
    assert!(status.success(), "hard-limit fixture failed: {status}");
}

// Use raw fork/exec, not a spawn API that may close descriptors for us.
// No allocations in the fork child. The parent releases the gate before wait.
fn stranger_sees(fd: i32, gate: Option<std::sync::MutexGuard<'static, ()>>) -> bool {
    let prog = CString::new("/bin/sh").unwrap();
    let opt = CString::new("-c").unwrap();
    let script = CString::new(format!("test -e /dev/fd/{fd}")).unwrap();
    let args = [
        prog.as_ptr(),
        opt.as_ptr(),
        script.as_ptr(),
        std::ptr::null(),
    ];
    let env = [std::ptr::null::<libc::c_char>()];
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe {
            libc::execve(prog.as_ptr(), args.as_ptr(), env.as_ptr());
            libc::_exit(127);
        }
    }
    drop(gate);
    assert!(pid > 0);
    let mut status = 0;
    assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
    assert!(libc::WIFEXITED(status));
    match libc::WEXITSTATUS(status) {
        0 => true,
        1 => false,
        code => panic!("stranger failed: {code}"),
    }
}

#[test]
fn gate_excludes_stranger_at_pipe_creation_but_releases_before_wait() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("strangers");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let release = cwd.join("release");
    let (send, recv) = std::sync::mpsc::channel();
    let (entered, blocked) = std::sync::mpsc::channel();
    let competitor = std::thread::spawn(move || {
        let fd = recv.recv_timeout(Duration::from_secs(10)).unwrap();
        // A real failed try_lock on this thread in the unmarked window.
        assert!(gev_ai::spawn_gate::contended());
        entered.send(()).unwrap();
        let gate = gev_ai::spawn_gate::acquire();
        assert!(
            !stranger_sees(fd, Some(gate)),
            "gated stranger captured writer"
        );
        fs::write(release, b"ok").unwrap();
    });
    test_hooks::on_pipe(move |fd| {
        assert!(!fd_has_cloexec(fd));
        send.send(fd).unwrap();
        blocked.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(
            stranger_sees(fd, None),
            "ungated control missed the actual writer"
        );
    });
    test_hooks::on_prepared(|| assert!(gev_ai::spawn_gate::contended()));
    // The command can finish only after the competing spawn completes.
    let result = run(
        spec(
            "/bin/sh",
            vec![s("-c"), s("until [ -f release ]; do sleep 0.05; done")],
            &cwd,
            Duration::from_secs(15),
        ),
        &mut Vec::new(),
    );
    competitor.join().unwrap();
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
}

/// Test 6a (unsafe positive control): a raw fork/exec with NO
/// sweep — the pre-H3b child shape — must show the sentinel OPEN,
/// proving the reporter detects the hazard it claims to exclude.
#[test]
fn positive_control_without_sweep_inherits_sentinel() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("control");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let sentinel = open_sentinel_file(&cwd);

    // Build every CString before fork (malloc-lock discipline in
    // a multithreaded harness).
    let prog = CString::new("/bin/sh").unwrap();
    let script = CString::new(format!(
        "if [ -e /dev/fd/{sentinel} ]; then echo INHERITED; else echo NOT-INHERITED; fi"
    ))
    .unwrap();
    let dash_c = CString::new("-c").unwrap();
    let env_path = CString::new("PATH=/usr/bin:/bin").unwrap();
    let mut fds: [i32; 2] = [0; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let (out_r, out_w) = (fds[0], fds[1]);

    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork failed");
    if pid == 0 {
        unsafe {
            libc::close(out_r);
            libc::dup2(out_w, 1);
            if out_w > 2 {
                libc::close(out_w);
            }
            let argv: [*const libc::c_char; 4] = [
                prog.as_ptr(),
                dash_c.as_ptr(),
                script.as_ptr(),
                std::ptr::null(),
            ];
            let envp: [*const libc::c_char; 2] = [env_path.as_ptr(), std::ptr::null()];
            libc::execve(prog.as_ptr(), argv.as_ptr(), envp.as_ptr());
            libc::_exit(127);
        }
    }
    close_fd(out_w);
    let mut out = String::new();
    let mut chunk: [u8; 256] = [0; 256];
    loop {
        let n = unsafe { libc::read(out_r, chunk.as_mut_ptr() as *mut libc::c_void, chunk.len()) };
        if n <= 0 {
            break;
        }
        out.push_str(&String::from_utf8_lossy(&chunk[..n as usize]));
    }
    close_fd(out_r);
    let mut status: i32 = 0;
    assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
    assert!(
        out.trim() == "INHERITED",
        "positive control failed: uncontrolled child did not inherit: {out}"
    );
    close_fd(sentinel);
}

/// Test 6b (unsafe positive control): an unrelated process that
/// inherits a non-CLOEXEC pipe writer delays the reader's EOF by
/// its whole lifetime; with CLOEXEC the EOF is prompt. This is
/// the concrete harm reverse inheritance causes.
#[test]
fn positive_control_inherited_writer_delays_eof() {
    let _lock = FD_LOCK.lock().unwrap();
    fn eof_delay(cloexec: bool) -> Duration {
        let mut fds: [i32; 2] = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (r, w) = (fds[0], fds[1]);
        if cloexec {
            for fd in [r, w] {
                let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
                assert_eq!(
                    unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) },
                    0
                );
            }
        }
        let t0 = Instant::now();
        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn /bin/sh failed");
        close_fd(w);
        let deadline = Duration::from_secs(5);
        let eof_at = loop {
            let mut pfd: libc::pollfd = unsafe { std::mem::zeroed() };
            pfd.fd = r;
            pfd.events = libc::POLLIN;
            let rc = unsafe { libc::poll(&mut pfd, 1, 100) };
            if rc > 0 {
                let mut b: [u8; 1] = [0];
                let n = unsafe { libc::read(r, b.as_mut_ptr() as *mut libc::c_void, 1) };
                if n == 0 {
                    break t0.elapsed();
                }
            }
            if t0.elapsed() > deadline {
                break t0.elapsed();
            }
        };
        let _ = child.wait();
        close_fd(r);
        eof_at
    }
    let slow = eof_delay(false);
    let fast = eof_delay(true);
    assert!(
        slow >= Duration::from_millis(900),
        "inherited writer must delay EOF ~1s: {slow:?}"
    );
    assert!(
        fast < Duration::from_millis(500),
        "CLOEXEC writer must give prompt EOF: {fast:?}"
    );
}

/// Test 7/8 (gate, production level): a participant panicking
/// while holding the gate must not block later execution.
#[test]
fn poisoned_gate_is_reusable() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("gate");
    let cwd = fs::canonicalize(temp.path()).unwrap();

    let holder = std::thread::spawn(|| {
        let _gate = gev_ai::spawn_gate::acquire();
        panic!("test: panic while holding the launch gate");
    });
    assert!(holder.join().is_err(), "gate holder must have panicked");

    // Execution still works after the poisoned release.
    let mut cap = Vec::new();
    let result = run(
        spec("/usr/bin/true", Vec::new(), &cwd, Duration::from_secs(10)),
        &mut cap,
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
}

/// Production sweep overhead: with ~2,000 extra descriptors open
/// in the host, a trivial execution must still complete quickly.
/// The printed figures record the actual per-run cost on the
/// runner. The sweep now scales with the copied child table.
#[test]
fn production_sweep_overhead_is_bounded() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("overhead");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let devnull = CString::new("/dev/null").unwrap();
    let mut fds: Vec<i32> = Vec::new();
    for _ in 0..2000 {
        let fd = unsafe { libc::open(devnull.as_ptr(), libc::O_RDONLY) };
        if fd < 0 {
            break;
        }
        fds.push(fd);
    }
    let highest = fds.iter().max().copied().unwrap_or(0);
    let mut times: Vec<Duration> = Vec::new();
    for _ in 0..3 {
        let t0 = Instant::now();
        let mut cap = Vec::new();
        let result = run(
            spec("/usr/bin/true", Vec::new(), &cwd, Duration::from_secs(10)),
            &mut cap,
        );
        assert_eq!(result.outcome, ExecOutcome::Exited(0));
        times.push(t0.elapsed());
    }
    println!(
        "H3BM overhead: extra_fds={} highest_fd={highest} exec_times={times:?}",
        fds.len()
    );
    assert!(
        times.iter().all(|t| *t < Duration::from_secs(2)),
        "execution with a populated fd table must stay fast: {times:?}"
    );
    for fd in fds {
        close_fd(fd);
    }
}

fn touch_spec(cwd: &Path, marker: &Path) -> UnixProcessSpec {
    spec(
        "/usr/bin/touch",
        vec![marker.as_os_str().to_os_string()],
        cwd,
        Duration::from_secs(10),
    )
}

// Use a one-slot registry to detect both stale reports and hidden charges.
// A pre-fork return rolls back the reservation. A post-fork error must
// produce a real terminal report and permit another reservation.
fn registered(spec: UnixProcessSpec, control: ExecControl, forked: bool) -> ExecOutcome {
    let registry = CustodyRegistry::with_capacity(1);
    let reservation = registry
        .reserve(DispatchId(1), spec.execution_id, control.clone())
        .unwrap();
    let id = reservation.id();
    let before = test_hooks::forks();
    let result = test_hooks::registered(spec, control, reservation);
    test_hooks::disarm_all();
    assert_eq!(test_hooks::forks() - before, usize::from(forked));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert_eq!(result.custody_id, None);
    if forked {
        let report = registry.status(id).unwrap();
        assert_eq!(report.phase, CustodyPhase::Reclaimed);
        assert!(report.leader_exit_known);
        assert_eq!(report.live_members, Some(0));
        registry.acknowledge(id);
    } else {
        assert!(registry.status(id).is_none());
        assert!(registry.status_for_dispatch(DispatchId(1)).is_none());
    }
    assert!(registry.outstanding().is_empty());
    let next = registry
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .unwrap();
    next.cancel_no_spawn();
    assert!(matches!(
        registry.shutdown(Duration::from_secs(2)),
        ShutdownOutcome::Drained
    ));
    result.outcome
}

#[test]
fn short_child_table_response_fails_closed_and_reclaims() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("short");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let marker = cwd.join("ran");
    test_hooks::arm_short_query();
    let outcome = registered(touch_spec(&cwd, &marker), ExecControl::new(), true);
    assert!(
        matches!(&outcome, ExecOutcome::SpawnFailed(reason)
        if reason.contains("close unrelated descriptors")),
        "{outcome:?}"
    );
    assert!(!marker.exists());
    assert_eq!(
        registered(touch_spec(&cwd, &marker), ExecControl::new(), true),
        ExecOutcome::Exited(0)
    );
    assert!(marker.exists());
}

/// An EINTR on a mark attempt must retry the same descriptor,
/// never skip it: the spawn succeeds and the sentinel is still
/// excluded.
#[test]
fn mark_eintr_is_retried_and_spawn_succeeds() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("eintr");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let sentinel = open_sentinel_file(&cwd);

    test_hooks::arm_mark_eintr_once(sentinel);
    let report = report_fds(&cwd, &[sentinel]);
    test_hooks::disarm_all();
    assert!(
        report.contains(&format!("CLOSED {sentinel}")),
        "sentinel survived despite EINTR retry: {report}"
    );
    close_fd(sentinel);
}

/// An unexpected marking errno must surface through the
/// handshake as stage 8: SpawnFailed naming the closure stage,
/// no command execution, cleanup complete.
#[test]
fn mark_failure_is_stage8_spawnfailed_without_exec() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("markfail");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let marker = cwd.join("ran");

    test_hooks::arm_mark_failure();
    let outcome = registered(touch_spec(&cwd, &marker), ExecControl::new(), true);
    match &outcome {
        ExecOutcome::SpawnFailed(reason) => {
            assert!(
                reason.contains("close unrelated descriptors"),
                "expected the stage-8 closure stage, got: {reason}"
            )
        }
        other => panic!("expected SpawnFailed, got {other:?}"),
    }
    assert!(!marker.exists(), "command ran despite marking failure");

    let mut cap = Vec::new();
    let result = run(touch_spec(&cwd, &marker), &mut cap);
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert!(marker.exists(), "executor unusable after stage-8 failure");
}

#[test]
fn prepared_cancellation_expiry_and_precedence_roll_back_without_fork() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("preflight");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let marker = cwd.join("ran");
    for (cancel, expire) in [(true, false), (false, true), (true, true)] {
        let mut command = touch_spec(&cwd, &marker);
        let control = ExecControl::new();
        let signal = control.clone();
        if expire {
            command.timeout = Duration::from_millis(20);
        }
        let timeout = command.timeout;
        let (entered, observed) = std::sync::mpsc::channel();
        test_hooks::on_prepared(move || {
            if expire {
                // The monotonic command clock began before this callback.
                std::thread::sleep(timeout + Duration::from_millis(5));
            }
            if cancel {
                signal.cancel();
            }
            entered.send(()).unwrap();
        });
        let outcome = registered(command, control, false);
        observed.try_recv().unwrap();
        assert_eq!(
            outcome,
            if cancel {
                ExecOutcome::Cancelled
            } else {
                ExecOutcome::TimedOut
            }
        );
        assert!(!marker.exists());
    }
}

#[test]
fn stop_during_child_table_query_withholds_exec_and_reclaims() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("withheld");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let marker = cwd.join("ran");
    for (cancel, expire) in [(true, false), (false, true), (true, true)] {
        let mut command = touch_spec(&cwd, &marker);
        if expire {
            command.timeout = Duration::from_millis(500);
        }
        test_hooks::stop_during_query(cancel, expire);
        let outcome = registered(command, ExecControl::new(), true);
        assert_eq!(
            outcome,
            if cancel {
                ExecOutcome::Cancelled
            } else {
                ExecOutcome::TimedOut
            }
        );
        assert!(!marker.exists());
    }
}

// Force E2's targeted duplication and subsequent lowering *after* pipe
// preparation. A fresh process isolates both hard limits and table growth.
#[test]
fn final_window_duplication_above_lowered_hard_limit() {
    if std::env::var_os("GEV_C3_DUP_FIXTURE").is_none() {
        let _lock = FD_LOCK.lock().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "final_window_duplication_above_lowered_hard_limit",
                "--nocapture",
            ])
            .env("GEV_C3_DUP_FIXTURE", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("C3-verified-200"));
        return;
    }
    let temp = TempDir::new("latefd");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let base = open_sentinel_file(&cwd);
    let high = 200;
    test_hooks::on_prepared(move || {
        assert!(!fd_is_open(high));
        std::thread::spawn(move || {
            assert_eq!(unsafe { libc::dup2(base, high) }, high);
            let limits = libc::rlimit {
                rlim_cur: 64,
                rlim_max: 64,
            };
            assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limits) }, 0);
            assert!(!fd_has_cloexec(high));
        })
        .join()
        .unwrap();
    });
    let report = report_fds(&cwd, &[high]);
    assert!(!fd_has_cloexec(high));
    assert!(
        stranger_sees(high, None),
        "positive control missed the high fd"
    );
    assert_eq!(report.trim(), "CLOSED 200");
    close_fd(high);
    close_fd(base);
    println!("C3-verified-200");
}
