//! SE2-H3b-L — Linux forward descriptor inheritance safety.
//!
//! Native Linux evidence for the `close_range` closure in
//! `exec_child` (see `ai/src/exec/unix.rs`): unrelated descriptors
//! the host holds open without CLOEXEC must not survive into the
//! executed program, the closure must be bound-independent (it
//! reaches descriptors above lowered soft and hard limits), any
//! `close_range` failure must fail closed as `SpawnFailed`, and
//! unrelated concurrent spawns must not capture executor pipes.
//!
//! Descriptor state is process-wide, so every test in this file
//! serialises on `FD_LOCK`. Limit changes and seccomp filters are
//! process-wide and irreversible, so those cases run in an
//! isolated re-exec of this test binary, never in the shared
//! runner.
#![cfg(target_os = "linux")]

use gev_ai::exec::unix::{execute_process, UnixProcessSpec};
use gev_ai::exec::{CleanupStatus, ExecControl, ExecOutcome, ExecutionId};
use std::ffi::{CString, OsString};
use std::fs;
use std::io::Read;
use std::os::unix::io::FromRawFd;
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
        let guard = gev_ai::temp::TestDir::new(&format!("gev-se2h3b-{tag}"));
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
/// `/proc/self/fd`. Prints one `OPEN <fd>` / `CLOSED <fd>` line per
/// descriptor.
fn report_fds(cwd: &Path, fds: &[i32]) -> String {
    let mut args = vec![
        s("-c"),
        s("for f in \"$@\"; do if [ -e /proc/self/fd/$f ]; then echo \"OPEN $f\"; else echo \"CLOSED $f\"; fi; done"),
        s("sh"),
    ];
    for fd in fds {
        args.push(s(&fd.to_string()));
    }
    let mut cap = Vec::new();
    let result = run(spec("/bin/sh", args, cwd, Duration::from_secs(5)), &mut cap);
    assert_eq!(
        result.outcome,
        ExecOutcome::Exited(0),
        "fd reporter failed: {:?}",
        result.outcome
    );
    String::from_utf8_lossy(&cap).into_owned()
}

/// Open a file descriptor the raw way, with no CLOEXEC: this is
/// the hazardous host state the closure exists to defeat. (Rust's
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

/// Test 2: standard descriptors remain usable after closure —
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
            Duration::from_secs(5),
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
            Duration::from_secs(5),
        ),
        &mut cap,
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(marker.exists(), "command did not actually run");
}

/// Test 4: pre-existing setup failures are still reported through
/// the handshake with their own stages — the closure stage did
/// not disturb them.
#[test]
fn setup_failure_remains_correctly_reported() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("setupfail");
    let cwd = fs::canonicalize(temp.path()).unwrap();

    let missing_dir = cwd.join("no-such-dir");
    let mut cap = Vec::new();
    let result = run(
        spec(
            "/bin/true",
            Vec::new(),
            &missing_dir,
            Duration::from_secs(5),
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
            Duration::from_secs(5),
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

/// Test 5: high-numbered descriptors are closed. `dup2` targets
/// never carry CLOEXEC, so 300 and 1023 are genuine hazards.
#[test]
fn high_numbered_descriptors_are_closed() {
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

/// Tests 6/7 fixture body: runs only inside the re-exec'd child
/// process (env marker set), where lowering this process's limits
/// cannot affect the shared test runner.
fn limit_fixture(mode: &str) {
    let temp = TempDir::new("limitfix");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let base = open_sentinel_file(&cwd);
    let high = 200;
    let rc = unsafe { libc::dup2(base, high) };
    assert_eq!(rc, high);
    // Positive control inside the fixture: the hazard exists
    // before the limit is lowered and survives the lowering.
    assert!(fd_is_open(high), "fixture sentinel not open pre-limit");

    let mut limits: libc::rlimit = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) },
        0
    );
    match mode {
        "soft" => limits.rlim_cur = 64,
        "hard" => {
            limits.rlim_cur = 64;
            limits.rlim_max = 64;
        }
        other => panic!("unknown limit mode {other}"),
    }
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limits) }, 0);
    assert!(
        fd_is_open(high),
        "lowering the {mode} limit revoked the descriptor — fixture premise broken"
    );

    let report = report_fds(&cwd, &[base, high]);
    assert!(
        report.contains(&format!("CLOSED {base}")),
        "base fd survived under lowered {mode} limit: {report}"
    );
    assert!(
        report.contains(&format!("CLOSED {high}")),
        "fd above lowered {mode} limit survived exec: {report}"
    );
}

fn limit_case(test_name: &str, mode: &str) {
    if std::env::var("GEV_H3B_LIMIT_MODE").as_deref() == Ok(mode) {
        limit_fixture(mode);
        return;
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env("GEV_H3B_LIMIT_MODE", mode)
        .status()
        .expect("spawn limit fixture");
    assert!(status.success(), "limit fixture ({mode}) failed: {status}");
}

/// Test 6: descriptors above a subsequently lowered soft limit
/// are closed (isolated subprocess fixture).
#[test]
fn descriptors_above_lowered_soft_limit_are_closed() {
    let _lock = FD_LOCK.lock().unwrap();
    limit_case("descriptors_above_lowered_soft_limit_are_closed", "soft");
}

/// Test 7: descriptors above a subsequently lowered hard limit
/// are closed (isolated subprocess fixture). This is the R1.1
/// case: a limit-bounded loop cannot pass it by construction.
#[test]
fn descriptors_above_lowered_hard_limit_are_closed() {
    let _lock = FD_LOCK.lock().unwrap();
    limit_case("descriptors_above_lowered_hard_limit_are_closed", "hard");
}

/// The fd numbers a stranger child (spawned from this process by
/// unrelated code, here std) can see in itself after exec.
fn stranger_fd_listing() -> Vec<String> {
    let out = Command::new("/bin/sh")
        .args(["-c", "for f in /proc/self/fd/*; do echo ${f##*/}; done"])
        .output()
        .expect("stranger spawn");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

/// Test 8: while an execution is running, concurrent unrelated
/// subprocess creation does not capture the executor's pipe
/// descriptors — a stranger's post-exec fd inventory is identical
/// before and during the execution. (Linux reverse inheritance
/// rests on the executor's atomic CLOEXEC acquisition: `pipe2` and
/// `F_DUPFD_CLOEXEC`, audited in the H3b task record; this test is
/// the behavioural check that no window remains.)
#[test]
fn concurrent_unrelated_spawns_do_not_capture_executor_pipes() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("concurrent");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let baseline = stranger_fd_listing();
    assert!(!baseline.is_empty(), "stranger listing empty");

    let exec_cwd = cwd.clone();
    let handle = std::thread::spawn(move || {
        let mut cap = Vec::new();
        run(
            spec(
                "/bin/sh",
                vec![s("-c"), s("sleep 2")],
                &exec_cwd,
                Duration::from_secs(10),
            ),
            &mut cap,
        )
    });
    std::thread::sleep(Duration::from_millis(300));
    for _ in 0..25 {
        let listing = stranger_fd_listing();
        assert_eq!(
            listing, baseline,
            "stranger captured new descriptors during execution"
        );
    }
    let result = handle.join().expect("executor thread panicked");
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
}

/// Raw fork/exec with NO closure — the unsafe positive control.
/// Returns what the exec'd reporter saw for `sentinel`.
unsafe fn uncontrolled_exec_report(sentinel: i32) -> String {
    let mut pipefd = [0i32; 2];
    assert_eq!(libc::pipe(pipefd.as_mut_ptr()), 0, "control pipe");
    let script = CString::new(format!(
        "if [ -e /proc/self/fd/{sentinel} ]; then echo OPEN; else echo CLOSED; fi"
    ))
    .unwrap();
    let exe = CString::new("/bin/sh").unwrap();
    let arg0 = CString::new("sh").unwrap();
    let arg1 = CString::new("-c").unwrap();
    let argv: [*const libc::c_char; 4] = [
        arg0.as_ptr(),
        arg1.as_ptr(),
        script.as_ptr(),
        std::ptr::null(),
    ];
    // Keep the env CString alive across the fork.
    let env0 = CString::new("PATH=/usr/bin:/bin").unwrap();
    let envp: [*const libc::c_char; 2] = [env0.as_ptr(), std::ptr::null()];
    let pid = libc::fork();
    assert!(pid >= 0, "control fork failed");
    if pid == 0 {
        libc::dup2(pipefd[1], libc::STDOUT_FILENO);
        libc::close(pipefd[0]);
        libc::close(pipefd[1]);
        libc::execve(exe.as_ptr(), argv.as_ptr(), envp.as_ptr());
        libc::_exit(127);
    }
    libc::close(pipefd[1]);
    let mut file = fs::File::from_raw_fd(pipefd[0]);
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    let mut status = 0;
    libc::waitpid(pid, &mut status, 0);
    text
}

/// Test 9: unsafe positive controls prove the detection method
/// sees the hazards when nothing closes them.
#[test]
fn positive_controls_detect_the_hazards() {
    let _lock = FD_LOCK.lock().unwrap();
    let temp = TempDir::new("control");
    let cwd = fs::canonicalize(temp.path()).unwrap();
    let sentinel = open_sentinel_file(&cwd);

    // (a) Forward inheritance: a raw fork/exec with no closure
    // delivers the sentinel to the executed program — so the
    // CLOSED results in tests 1/5/6/7 are the closure's doing,
    // not a blind reporter.
    let seen = unsafe { uncontrolled_exec_report(sentinel) };
    assert!(
        seen.contains("OPEN"),
        "positive control failed: uncontrolled child did not inherit the sentinel ({seen})"
    );

    // (b) Reverse inheritance / EOF suppression: a stranger that
    // inherits a non-CLOEXEC pipe write end and execs `sleep 1`
    // delays the reader's EOF by the sleep's lifetime; with a
    // CLOEXEC write end the EOF is immediate. This is the harm
    // the executor's atomic CLOEXEC acquisition prevents.
    for (cloexec, expect_delay) in [(false, true), (true, false)] {
        let mut pipefd = [0i32; 2];
        if cloexec {
            assert_eq!(
                unsafe { libc::pipe2(pipefd.as_mut_ptr(), libc::O_CLOEXEC) },
                0
            );
        } else {
            assert_eq!(unsafe { libc::pipe(pipefd.as_mut_ptr()) }, 0);
        }
        // All strings are built BEFORE the fork: allocating in
        // the forked child of this multithreaded harness can
        // deadlock on a malloc lock another thread held at fork
        // time, and the child must reach execve using only
        // async-signal-safe calls.
        let exe = CString::new("/bin/sleep").unwrap();
        let arg0 = CString::new("sleep").unwrap();
        let arg1 = CString::new("1").unwrap();
        let argv: [*const libc::c_char; 3] = [arg0.as_ptr(), arg1.as_ptr(), std::ptr::null()];
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            unsafe {
                libc::close(pipefd[0]);
                libc::execve(exe.as_ptr(), argv.as_ptr(), std::ptr::null());
                libc::_exit(127);
            }
        }
        unsafe { libc::close(pipefd[1]) };
        // Bounded EOF wait: poll with a deadline so a broken
        // control fails instead of hanging the suite.
        let started = Instant::now();
        let mut pfd = libc::pollfd {
            fd: pipefd[0],
            events: libc::POLLIN,
            revents: 0,
        };
        let prc = unsafe { libc::poll(&mut pfd, 1, 5_000) };
        assert!(prc > 0, "control pipe never reached EOF (poll rc {prc})");
        let mut byte = [0u8; 1];
        let n = unsafe { libc::read(pipefd[0], byte.as_mut_ptr() as *mut libc::c_void, 1) };
        let elapsed = started.elapsed();
        unsafe {
            libc::close(pipefd[0]);
            let mut status = 0;
            libc::waitpid(pid, &mut status, 0);
        }
        assert_eq!(n, 0, "expected EOF on control pipe");
        if expect_delay {
            assert!(
                elapsed >= Duration::from_millis(900),
                "non-CLOEXEC control: EOF arrived after {elapsed:?}, expected ~1s delay"
            );
        } else {
            assert!(
                elapsed < Duration::from_millis(500),
                "CLOEXEC control: EOF arrived after {elapsed:?}, expected immediate"
            );
        }
    }
    close_fd(sentinel);
}

/// Test 10 fixture body: install a seccomp filter that makes
/// `close_range` fail with the env-selected errno, then attempt
/// an execution. Runs only in the re-exec'd child process.
fn seccomp_fixture(mode: &str) {
    let errno_value: u32 = match mode {
        "eperm" => libc::EPERM as u32,
        "enosys" => libc::ENOSYS as u32,
        other => panic!("unknown seccomp mode {other}"),
    };
    let arch: u32 = if cfg!(target_arch = "x86_64") {
        0xC000_003E // AUDIT_ARCH_X86_64
    } else if cfg!(target_arch = "aarch64") {
        0xC000_00B7 // AUDIT_ARCH_AARCH64
    } else {
        // Filter construction is arch-specific; on an unsupported
        // arch the fixture is a no-op and the parent assertion is
        // vacuous. The development/CI hosts for this suite are
        // x86_64 and aarch64.
        return;
    };
    #[repr(C)]
    struct SockFilter {
        code: u16,
        jt: u8,
        jf: u8,
        k: u32,
    }
    const BPF_LD_W_ABS: u16 = 0x20;
    const BPF_JMP_JEQ_K: u16 = 0x15;
    const BPF_RET_K: u16 = 0x06; // BPF_RET | BPF_K (0x16 would be BPF_RET | BPF_A: return the accumulator)
    const SECCMP_RET_ERRNO: u32 = 0x0005_0000;
    const SECCMP_RET_ALLOW: u32 = 0x7fff_0000;
    let mut filter = [
        // 0: load arch; mismatch -> ALLOW (fixture inactive)
        SockFilter {
            code: BPF_LD_W_ABS,
            jt: 0,
            jf: 0,
            k: 4,
        },
        SockFilter {
            code: BPF_JMP_JEQ_K,
            jt: 0,
            jf: 3,
            k: arch,
        },
        // 2: load syscall nr
        SockFilter {
            code: BPF_LD_W_ABS,
            jt: 0,
            jf: 0,
            k: 0,
        },
        // 3: nr == SYS_close_range -> deny, else ALLOW
        SockFilter {
            code: BPF_JMP_JEQ_K,
            jt: 0,
            jf: 1,
            k: libc::SYS_close_range as u32,
        },
        SockFilter {
            code: BPF_RET_K,
            jt: 0,
            jf: 0,
            k: SECCMP_RET_ERRNO | errno_value,
        },
        SockFilter {
            code: BPF_RET_K,
            jt: 0,
            jf: 0,
            k: SECCMP_RET_ALLOW,
        },
    ];
    #[repr(C)]
    struct SockFprog {
        len: u16,
        filter: *mut SockFilter,
    }
    unsafe {
        assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
        let prog = SockFprog {
            len: filter.len() as u16,
            filter: filter.as_mut_ptr(),
        };
        assert_eq!(
            libc::prctl(
                libc::PR_SET_SECCOMP,
                2, // SECCMP_MODE_FILTER
                &prog as *const SockFprog as usize,
                0,
                0,
            ),
            0,
            "seccomp filter install failed"
        );
        // Premise check: the syscall really is denied now.
        let rc = libc::syscall(
            libc::SYS_close_range,
            3 as libc::c_long,
            3 as libc::c_long,
            0 as libc::c_long,
        );
        assert_eq!(rc, -1, "seccomp premise: close_range not denied");
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(errno_value as i32),
            "seccomp premise: unexpected errno"
        );
    }

    let marker = PathBuf::from(std::env::var("GEV_H3B_MARKER").expect("marker env"));
    let cwd = marker.parent().unwrap().to_path_buf();
    let mut cap = Vec::new();
    let result = run(
        spec(
            "/usr/bin/touch",
            vec![marker.as_os_str().to_os_string()],
            &cwd,
            Duration::from_secs(5),
        ),
        &mut cap,
    );
    match &result.outcome {
        ExecOutcome::SpawnFailed(reason) => assert!(
            reason.contains("close unrelated descriptors"),
            "failure not attributed to the closure stage: {reason}"
        ),
        other => panic!("expected SpawnFailed, got {other:?}"),
    }
    assert!(
        !marker.exists(),
        "command executed despite close_range failure"
    );
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(
        result.custody_id.is_none(),
        "outstanding custody after injected failure"
    );
}

fn seccomp_case(test_name: &str, mode: &str) {
    if std::env::var("GEV_H3B_SECCOMP_MODE").as_deref() == Ok(mode) {
        seccomp_fixture(mode);
        return;
    }
    let temp = TempDir::new("seccomp");
    let marker = temp.path().join(format!("marker-{mode}"));
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env("GEV_H3B_SECCOMP_MODE", mode)
        .env("GEV_H3B_MARKER", &marker)
        .status()
        .expect("spawn seccomp fixture");
    assert!(
        status.success(),
        "seccomp fixture ({mode}) failed: {status}"
    );
    assert!(!marker.exists(), "marker created by fixture parent run");
}

/// Test 10 (EPERM form): an injected close_range failure produces
/// SpawnFailed, never executes the command, and leaves no
/// outstanding resources.
#[test]
fn injected_close_range_eperm_fails_closed() {
    let _lock = FD_LOCK.lock().unwrap();
    seccomp_case("injected_close_range_eperm_fails_closed", "eperm");
}

/// Test 10 (ENOSYS form): the pre-5.9-kernel shape of the same
/// failure — equally fail-closed.
#[test]
fn injected_close_range_enosys_fails_closed() {
    let _lock = FD_LOCK.lock().unwrap();
    seccomp_case("injected_close_range_enosys_fails_closed", "enosys");
}
