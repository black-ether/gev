//! Test-only composition of the binary's private driver and process finish.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(dead_code)]
#[path = "../src/embedded.rs"]
mod embedded;
#[path = "../src/embedded/diagnostics.rs"]
mod diagnostics;
#[path = "../src/recording.rs"]
mod recording;
#[path = "../src/session_driver.rs"]
mod session_driver;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
type Store = std::sync::Arc<dyn gev_ai::client::CredentialStore>;

fn refusal_text(_: gev_ai::session::Refusal) -> String {
    "refused".into()
}
use recording::attach_cli_logger;

#[cfg(unix)]
fn fill_stderr() {
    use std::io::Write;
    let fd = libc::STDERR_FILENO;
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    assert_eq!(
        unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) },
        0
    );
    let mut stream = std::io::stderr().lock();
    for buf in [&[0; 4096][..], &[0][..]] {
        loop {
            match stream.write(buf) {
                Ok(n) => assert_ne!(n, 0),
                Err(e) => {
                    assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock);
                    break;
                }
            }
        }
    }
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFL, flags) }, 0);
}
#[cfg(windows)]
fn fill_stderr() {
    use std::io::Write;
    use std::os::windows::io::AsRawHandle;
    use std::ptr::null_mut;
    use windows_sys::Win32::System::Pipes::GetNamedPipeInfo;
    let mut size = 0;
    let pipe = std::io::stderr();
    assert_ne!(
        unsafe {
            GetNamedPipeInfo(
                pipe.as_raw_handle(),
                null_mut(),
                null_mut(),
                &mut size,
                null_mut(),
            )
        },
        0
    );
    assert!(size > 0);
    pipe.lock().write_all(&vec![0; size as usize]).unwrap();
}

#[test]
fn child() {
    let Ok(case) = std::env::var("GEV_B3_CASE") else {
        return;
    };
    if matches!(
        case.as_str(),
        "panic" | "delegation" | "no-row" | "full" | "closed"
    ) {
        std::panic::set_hook(Box::new(|_| {}));
    }
    if case == "full" {
        fill_stderr();
    }
    if matches!(
        case.as_str(),
        "zero" | "pending" | "late" | "released" | "none"
    ) {
        embedded::cases::arithmetic(&case);
        std::process::exit(0);
    }
    let code = embedded::cases::child(&case, std::env::var_os("GEV_B3_FAILED").is_some());
    std::process::exit(code);
}

fn check(case: &str, failed: bool, code: i32, answer: bool) -> String {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "child", "--nocapture"])
        .env("GEV_B3_CASE", case)
        .env("GEV_FIXTURE_TOKEN", "fixture-key")
        .env_remove("GEV_B3_FAILED")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in [
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
    ] {
        cmd.env_remove(key);
    }
    if failed {
        cmd.env("GEV_B3_FAILED", "1");
    }
    let start = Instant::now();
    let mut child = cmd.spawn().unwrap();
    if case == "closed" {
        drop(child.stderr.take());
    }
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("watchdog: {case} outstanding={failed}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    let err = if case == "logger" && !failed {
        err.strip_prefix("gev: --log: no log directory could be resolved (set log_dir in ai.toml, GEV_AI_LOG_DIR, or a home directory for ~/.gev/sessions) — asking without logging\n")
            .expect("safe warning on the diagnostic channel")
    } else {
        &err
    };
    assert_eq!(
        out.status.code(),
        Some(code),
        "{case} outstanding={failed}: {}",
        err.trim_matches('\0')
    );
    // The helper exits before libtest's footer. Its sole prefix precedes
    // the exact bytes written by Completion::deliver.
    let bytes = out
        .stdout
        .strip_prefix(b"\nrunning 1 test\n")
        .expect("libtest header");
    assert_eq!(bytes, if answer { &b"answer\n"[..] } else { &[] }, "{case}");
    if !matches!(case, "closed" | "full") {
        if code == 3 {
            assert_eq!(
                err.matches("unresolved shell custody").count(),
                1,
                "{case}: {err}"
            );
            assert!(err.len() <= 4096 && !err.contains("canary") && !err.contains("/secret"));
            if failed {
                assert!(err.contains("phase=failed") && err.contains("total=1"));
            }
        } else {
            assert!(err.is_empty(), "{case}: {err}");
        }
    }
    err.to_owned()
}

#[test]
fn native_status_answer_and_unwind_matrix() {
    for (case, status, answer) in [
        ("native", 0, true),
        ("interrupt", 130, false),
        ("emitter", 1, true),
        ("panic", 1, true),
    ] {
        check(case, false, status, answer);
        check(case, true, 3, answer);
    }
}

#[test]
fn post_bind_returns_and_repeated_stop() {
    for case in [
        "setup",
        "send",
        "retry",
        "provider",
        "disconnect",
        "timeout",
        "stop",
        "late-stop",
        "logger",
    ] {
        let status = match case {
            "stop" | "late-stop" => 130,
            "logger" => 0,
            _ => 1,
        };
        let answer = matches!(case, "late-stop" | "logger");
        check(case, false, status, answer);
        check(case, true, 3, answer);
    }
}

#[test]
fn worker_and_registry_deadlines() {
    assert!(check("before", false, 3, false).contains("Transferring"));
    check("queued", false, 1, false);
    assert!(check("running", false, 3, false).contains("phase=running"));
}

#[test]
fn negative_evidence_even_without_a_registry_report() {
    for (case, detail) in [
        ("partial", "worker="),
        ("no-row", "unconfirmed(0)"),
        ("missing", "custody=92"),
        ("fault", "accounting-fault"),
        ("evicted", "evicted=true"),
        ("disposing", "Disposing"),
        ("delegation", "shutdown=unknown"),
    ] {
        let text = check(case, false, 3, false);
        assert!(text.contains(detail), "{case}: {text}");
    }
}

#[test]
fn shared_budget_and_publication() {
    for case in ["zero", "pending", "late", "released", "none"] {
        check(case, false, 0, false);
    }
}

#[test]
fn lost_diagnostic_never_loses_answer_or_status() {
    for case in ["closed", "full"] {
        check(case, true, 3, true);
    }
}
