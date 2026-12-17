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

#[test]
fn repeated_executions_return_descriptors_and_threads_to_baseline() {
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
