#![cfg(unix)]

use gev_ai::exec::unix::{execute_process, UnixProcessSpec};
use gev_ai::exec::{CleanupStatus, ExecControl, ExecOutcome, ExecutionId};
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

fn s(text: &str) -> OsString {
    OsString::from(text)
}

fn minimal_env() -> Vec<(OsString, OsString)> {
    vec![(s("PATH"), s("/usr/bin:/bin"))]
}

#[cfg(target_os = "linux")]
fn fd_count() -> usize {
    fs::read_dir("/proc/self/fd")
        .expect("read /proc/self/fd")
        .count()
}

#[cfg(target_os = "macos")]
fn fd_count() -> usize {
    fs::read_dir("/dev/fd").expect("read /dev/fd").count()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn fd_count() -> usize {
    0
}

#[cfg(target_os = "linux")]
fn thread_count() -> usize {
    let status = fs::read_to_string("/proc/self/status").expect("read /proc/self/status");
    status
        .lines()
        .find_map(|line| {
            line.strip_prefix("Threads:")
                .and_then(|value| value.trim().parse::<usize>().ok())
        })
        .expect("Threads line in /proc/self/status")
}

#[cfg(target_os = "macos")]
fn thread_count() -> usize {
    unsafe {
        let mut info: libc::proc_taskinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        let got = libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            &mut info as *mut libc::proc_taskinfo as *mut libc::c_void,
            size,
        );
        assert_eq!(
            got,
            size,
            "proc_pidinfo(PROC_PIDTASKINFO) failed: {}",
            std::io::Error::last_os_error()
        );
        info.pti_threadnum.max(0) as usize
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn thread_count() -> usize {
    0
}

fn temp_cwd() -> PathBuf {
    std::env::temp_dir()
}

fn run_ok(id: u64) {
    let result = execute_process(
        UnixProcessSpec::new(
            ExecutionId(id),
            "/bin/sh",
            vec![s("-c"), s("printf ok")],
            temp_cwd(),
            minimal_env(),
            Duration::from_secs(2),
        ),
        ExecControl::new(),
        |_| {},
    );
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(result.cleanup, CleanupStatus::Complete);
}

// Descriptor/thread counts are process-wide, so every test in this
// binary that asserts them runs under one serial lock.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn repeated_executions_return_descriptors_and_threads_to_baseline() {
    let _serial = serial();
    // Warm up any lazy runtime state before taking the baseline.
    run_ok(0);
    let timeout_result = execute_process(
        UnixProcessSpec::new(
            ExecutionId(100),
            "/bin/sleep",
            vec![s("30")],
            temp_cwd(),
            minimal_env(),
            Duration::from_millis(20),
        ),
        ExecControl::new(),
        |_| {},
    );
    assert_eq!(timeout_result.outcome, ExecOutcome::TimedOut);
    assert_eq!(timeout_result.cleanup, CleanupStatus::Complete);

    let fds_before = fd_count();
    let threads_before = thread_count();

    for index in 1..=12u64 {
        run_ok(index);

        let spawn_failure = execute_process(
            UnixProcessSpec::new(
                ExecutionId(1000 + index),
                temp_cwd().join("gev-se2a1-missing-executable"),
                Vec::new(),
                temp_cwd(),
                minimal_env(),
                Duration::from_secs(2),
            ),
            ExecControl::new(),
            |_| {},
        );
        assert!(matches!(spawn_failure.outcome, ExecOutcome::SpawnFailed(_)));
        assert_eq!(spawn_failure.cleanup, CleanupStatus::Complete);

        let timed_out = execute_process(
            UnixProcessSpec::new(
                ExecutionId(2000 + index),
                "/bin/sleep",
                vec![s("30")],
                temp_cwd(),
                minimal_env(),
                Duration::from_millis(20),
            ),
            ExecControl::new(),
            |_| {},
        );
        assert_eq!(timed_out.outcome, ExecOutcome::TimedOut);
        assert_eq!(timed_out.cleanup, CleanupStatus::Complete);

        let control = ExecControl::new();
        control.cancel();
        let pre_cancelled = execute_process(
            UnixProcessSpec::new(
                ExecutionId(3000 + index),
                "/bin/sleep",
                vec![s("30")],
                temp_cwd(),
                minimal_env(),
                Duration::from_secs(2),
            ),
            control,
            |_| {},
        );
        assert_eq!(pre_cancelled.outcome, ExecOutcome::Cancelled);
        assert_eq!(pre_cancelled.cleanup, CleanupStatus::Complete);
    }

    let fds_after = fd_count();
    let threads_after = thread_count();
    println!(
        "SE2a.1 reclamation: fds before={fds_before} after={fds_after}; threads before={threads_before} after={threads_after}"
    );
    assert_eq!(
        fds_after, fds_before,
        "descriptor count returned to baseline"
    );
    assert_eq!(
        threads_after, threads_before,
        "thread count returned to baseline"
    );
}

// ---- SE2a.1-C1 (B2) unwind-custody coverage ----

/// Poll until descriptor/thread counts return to the expected
/// baseline (a just-finished harness or worker thread may take a
/// few milliseconds to disappear from /proc/self/task).
fn wait_counts_baseline(fds: usize, threads: usize) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        if fd_count() == fds && thread_count() == threads {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn pid_alive(pid: i32) -> bool {
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn wait_pid_gone(pid: i32, timeout: Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if !pid_alive(pid) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The leader was our test process's child (execute_process ran on
/// this thread). If the library reaped it, a test-side waitpid gets
/// ECHILD; if it was abandoned as a zombie, waitpid returns the pid.
fn assert_leader_reaped_by_library(pid: i32) {
    let mut status = 0 as libc::c_int;
    let r = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
    if r == pid {
        panic!("leader {pid} was left as an unreaped zombie");
    }
    assert_eq!(r, -1, "unexpected waitpid result {r} for leader {pid}");
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD),
        "leader {pid} was not reaped by the library"
    );
}

fn read_pid_file(path: &PathBuf) -> i32 {
    fs::read_to_string(path)
        .expect("pid file readable")
        .trim()
        .parse::<i32>()
        .expect("pid file contains a pid")
}

/// Fixture directory in the gev-owned test hierarchy (SE2
/// storage correction B3): the returned RAII guard removes the
/// directory on drop, including during unwinding. Previously
/// these artifacts were created in the shared OS temp dir and
/// left behind.
fn unwind_temp(tag: &str) -> gev_ai::temp::TestDir {
    gev_ai::temp::TestDir::new(&format!("gev-se2a1-unwind-{tag}"))
}

#[test]
fn panicking_consumer_during_collection_does_not_abandon_process() {
    let _serial = serial();
    run_ok(0);
    let fds_before = fd_count();
    let threads_before = thread_count();

    let guard = unwind_temp("panic-collect");
    let dir = guard.path().to_path_buf();
    let leader_file = dir.join("leader.pid");
    let desc_file = dir.join("desc.pid");
    let script = format!(
        "printf '%s' $$ > '{}'; /bin/sleep 30 & printf '%s' $! > '{}'; printf READY; wait",
        leader_file.display(),
        desc_file.display()
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute_process(
            UnixProcessSpec::new(
                ExecutionId(500),
                "/bin/sh",
                vec![s("-c"), s(&script)],
                temp_cwd(),
                minimal_env(),
                Duration::from_secs(30),
            ),
            ExecControl::new(),
            |bytes| {
                if bytes.windows(5).any(|w| w == b"READY") {
                    panic!("consumer boom during collection");
                }
            },
        )
    }));
    assert!(result.is_err(), "the consumer panic must propagate");

    let leader = read_pid_file(&leader_file);
    let descendant = read_pid_file(&desc_file);
    // Independent cleanup first so a failure cannot leak fixtures.
    let leader_gone = wait_pid_gone(leader, Duration::from_secs(5));
    let desc_gone = wait_pid_gone(descendant, Duration::from_secs(5));
    if !leader_gone {
        unsafe { libc::kill(leader, libc::SIGKILL) };
    }
    if !desc_gone {
        unsafe { libc::kill(descendant, libc::SIGKILL) };
    }
    assert!(leader_gone, "owned leader {leader} survived a consumer panic");
    assert!(desc_gone, "owned descendant {descendant} survived a consumer panic");
    assert_leader_reaped_by_library(leader);
    assert!(
        wait_counts_baseline(fds_before, threads_before),
        "descriptors/threads reclaimed after panic: fds {} (want {fds_before}), threads {} (want {threads_before})",
        fd_count(),
        thread_count()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn panicking_consumer_during_cleanup_does_not_abandon_descendants() {
    let _serial = serial();
    run_ok(0);
    let fds_before = fd_count();
    let threads_before = thread_count();

    let guard = unwind_temp("panic-cleanup");
    let dir = guard.path().to_path_buf();
    let leader_file = dir.join("leader.pid");
    let desc_file = dir.join("desc.pid");
    // The descendant ignores TERM and starts printing only after
    // the supervisor's 250 ms timeout has already fired, so the
    // first marker chunk can only reach the consumer from a
    // cleanup-phase drain (TERM grace), never from the main loop.
    let inner = "trap \"\" TERM; /bin/sleep 0.6; while :; do printf CLEANUPMARK; /bin/sleep 0.05; done";
    let script = format!(
        "printf '%s' $$ > '{lf}'; /bin/sh -c '{inner}' & printf '%s' $! > '{df}'; printf READY; /bin/sleep 30",
        lf = leader_file.display(),
        df = desc_file.display(),
        inner = inner
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute_process(
            UnixProcessSpec::new(
                ExecutionId(501),
                "/bin/sh",
                vec![s("-c"), s(&script)],
                temp_cwd(),
                minimal_env(),
                Duration::from_millis(250),
            ),
            ExecControl::new(),
            |bytes| {
                if bytes.windows(b"CLEANUPMARK".len()).any(|w| w == b"CLEANUPMARK") {
                    panic!("consumer boom during cleanup");
                }
            },
        )
    }));
    assert!(result.is_err(), "the consumer panic must propagate");

    let leader = read_pid_file(&leader_file);
    let descendant = read_pid_file(&desc_file);
    let leader_gone = wait_pid_gone(leader, Duration::from_secs(8));
    let desc_gone = wait_pid_gone(descendant, Duration::from_secs(8));
    if !leader_gone {
        unsafe { libc::kill(leader, libc::SIGKILL) };
    }
    if !desc_gone {
        unsafe { libc::kill(descendant, libc::SIGKILL) };
    }
    assert!(leader_gone, "owned leader {leader} survived a cleanup-phase panic");
    assert!(
        desc_gone,
        "TERM-ignoring descendant {descendant} survived a cleanup-phase panic"
    );
    assert_leader_reaped_by_library(leader);
    assert!(
        wait_counts_baseline(fds_before, threads_before),
        "descriptors/threads reclaimed after panic: fds {} (want {fds_before}), threads {} (want {threads_before})",
        fd_count(),
        thread_count()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_executions_return_descriptors_and_threads_to_baseline() {
    let _serial = serial();
    run_ok(0);
    let fds_before = fd_count();
    let threads_before = thread_count();

    let mut handles = Vec::new();
    for thread in 0..6u64 {
        handles.push(std::thread::spawn(move || {
            for iteration in 0..30u64 {
                let result = execute_process(
                    UnixProcessSpec::new(
                        ExecutionId(600 + thread * 100 + iteration),
                        "/bin/sh",
                        vec![s("-c"), s("printf ok")],
                        temp_cwd(),
                        minimal_env(),
                        Duration::from_secs(5),
                    ),
                    ExecControl::new(),
                    |_| {},
                );
                assert_eq!(result.outcome, ExecOutcome::Exited(0));
                assert_eq!(result.cleanup, CleanupStatus::Complete);
            }
        }));
    }
    for handle in handles {
        handle.join().expect("concurrent execution thread panicked");
    }
    assert!(
        wait_counts_baseline(fds_before, threads_before),
        "descriptors/threads reclaimed after concurrency: fds {} (want {fds_before}), threads {} (want {threads_before})",
        fd_count(),
        thread_count()
    );
}

// ---- SE2a.1-C2: final-drain panic regression ----

/// Compile (once) the escapee helper: it setsids itself out of the
/// leader's group, retains the inherited output pipe, sleeps
/// briefly, prints FINALMARK and exits. Because it escaped the
/// group, process cleanup completes while it still holds the
/// pipe, so its bytes can only be delivered by a post-cleanup
/// drain (the bounded final drain) — or, under scheduling delay,
/// by a cleanup drain; both run inside the same unwind-custody
/// region this test exercises.
/// Compile the escapee helper into the calling test's owned
/// fixture directory (B3), instead of a process-lifetime
/// directory in the shared OS temp dir.
fn compile_escapee_helper(dir: &std::path::Path) -> PathBuf {
    {
        let source = dir.join("escapee.rs");
        let binary = dir.join("escapee");
        fs::write(
            &source,
            r#"
extern "C" {
    fn setsid() -> i32;
}
fn main() {
    let pidfile = std::env::args().nth(1).expect("pidfile arg");
    unsafe { setsid() };
    std::fs::write(&pidfile, std::process::id().to_string()).expect("write pidfile");
    // Write repeatedly: the marker must land inside whichever
    // drain is active when it arrives, independent of exec and
    // scheduling delays on slower runners (observed on macOS CI:
    // a single write at +50 ms missed the final-drain window
    // entirely). The consumer panics on the first copy it sees.
    std::thread::sleep(std::time::Duration::from_millis(30));
    for _ in 0..40 {
        println!("FINALMARK");
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}
"#,
        )
        .expect("write escapee source");
        let status = std::process::Command::new("rustc")
            .arg("-O")
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .status()
            .expect("run rustc for escapee helper");
        assert!(status.success(), "escapee helper must compile");
        binary
    }
}

/// SE2a.3 debt-10 rename: this test was previously named
/// `panicking_consumer_in_final_drain_keeps_custody`, claiming
/// the panic occurred in final drain. It cannot prove that —
/// the marker bytes may reach the consumer during the main
/// read loop, before cleanup and drain begin (the test is
/// phase-blind). What it does prove: a panicking output
/// consumer, at whatever phase, leaves custody settled with no
/// descriptor or thread leak. The deterministic
/// panic-after-final-drain-entry staging lives in
/// `se2a3_unix::panic_after_final_drain_entry_preserves_reaped_custody`.
#[test]
fn panicking_consumer_keeps_custody_settled() {
    let _serial = serial();
    run_ok(0);
    let fds_before = fd_count();
    let threads_before = thread_count();

    let guard = unwind_temp("panic-final-drain");
    let dir = guard.path().to_path_buf();
    let leader_file = dir.join("leader.pid");
    let escapee_file = dir.join("escapee.pid");
    // The leader lingers 150 ms before exiting so the escapee is
    // fully started (setsid done, write loop running) before
    // cleanup and the final drain begin.
    let escapee = compile_escapee_helper(&dir);
    let script = format!(
        "printf '%s' $$ > '{}'; {} '{}' & /bin/sleep 0.15; exit 0",
        leader_file.display(),
        escapee.display(),
        escapee_file.display()
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute_process(
            UnixProcessSpec::new(
                ExecutionId(502),
                "/bin/sh",
                vec![s("-c"), s(&script)],
                temp_cwd(),
                minimal_env(),
                Duration::from_secs(10),
            ),
            ExecControl::new(),
            |bytes| {
                if bytes.windows(b"FINALMARK".len()).any(|w| w == b"FINALMARK") {
                    panic!("consumer boom in final drain");
                }
            },
        )
    }));
    assert!(result.is_err(), "the final-drain consumer panic must propagate");

    let leader = read_pid_file(&leader_file);
    assert_leader_reaped_by_library(leader);
    // The escapee is not owned; it exits on its own. Wait for it so
    // its pipe descriptor is gone before the baseline check.
    let escapee = read_pid_file(&escapee_file);
    assert!(
        wait_pid_gone(escapee, Duration::from_secs(3)),
        "escapee {escapee} must exit on its own"
    );
    assert!(
        wait_counts_baseline(fds_before, threads_before),
        "descriptors/threads reclaimed after final-drain panic: fds {} (want {fds_before}), threads {} (want {threads_before})",
        fd_count(),
        thread_count()
    );
    let _ = fs::remove_dir_all(&dir);
}
