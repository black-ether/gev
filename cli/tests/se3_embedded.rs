//! Test-only composition of the binary's private driver and process finish.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(dead_code)]
#[path = "../src/embedded.rs"]
mod embedded;
#[path = "../src/embedded/diagnostics.rs"]
mod diagnostics;
#[path = "../src/recording.rs"]
mod recording;
#[path = "../src/render.rs"]
mod render;
#[path = "../src/sfx.rs"]
mod sfx;
#[path = "../src/session_driver.rs"]
mod session_driver;

use std::process::{Command, Stdio};
use std::path::Path;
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
fn d2_health_survives_recording_faults() {
    embedded::cases::d2_health_survives_recording_faults();
}

#[test]
fn child() {
    let Ok(case) = std::env::var("GEV_B3_CASE") else {
        return;
    };
    if case == "handler-restoration" {
        embedded::cases::interrupt_restoration();
        return;
    }
    if case == "composed" {
        std::process::exit(embedded::cases::shell_ask(&case));
    }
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

#[test]
fn interrupt_guard_restores_the_previous_handler() {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "child", "--nocapture"])
        .env("GEV_B3_CASE", "handler-restoration").stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;
        command.creation_flags(CREATE_NEW_CONSOLE);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn one_shot_composition_executes_and_records() {
    let root = gev_ai::temp::TestDir::new("c2-composition");
    let dir = root.join("composed");
    std::fs::create_dir(&dir).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture"])
        .current_dir(&dir)
        .env("GEV_B3_CASE", "composed")
        .env("GEV_D3_FIXTURE", &dir)
        .env("NO_PROXY", "127.0.0.1")
        .stdin(Stdio::null())
        .output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
}

fn check(case: &str, failed: bool, code: i32, answer: bool) -> String {
    check_inner(case, failed, code, answer, None)
}

fn check_inner(case: &str, failed: bool, code: i32, answer: bool, recording: Option<(&Path, &str)>) -> String {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "child", "--nocapture"])
        .env("GEV_B3_CASE", case)
        .env("GEV_FIXTURE_TOKEN", "fixture-key")
        .env_remove("GEV_B3_FAILED")
        .env_remove("GEV_D3_FIXTURE")
        .env_remove("GEV_D3_LOG_MODE")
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
    if let Some((root, mode)) = recording {
        cmd.current_dir(root.parent().unwrap())
            .env("GEV_D3_FIXTURE", root)
            .env("GEV_D3_LOG_MODE", mode);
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
    let mode_name = recording.map(|(_, mode)| mode).unwrap_or("");
    let hint_expected = recording.is_some()
        && !matches!(mode_name, "off" | "uncreatable" | "stall-readiness");
    let mut hint_seen = false;
    let mut bounded_err = String::new();
    for line in err.split_inclusive('\n') {
        if hint_expected && line.starts_with("gev session resume ") {
            hint_seen = true;
        } else if recording.is_none() || !line.starts_with("gev: recording: ") {
            bounded_err.push_str(line);
        } else {
            assert!(matches!(line.trim_end(),
                "gev: recording: the private research log could not be created — asking without logging" |
                "gev: recording: the research log is incomplete"
            ));
        }
    }
    if hint_expected && !matches!(case, "closed" | "full") {
        assert!(hint_seen, "{case}/{mode_name}: recorded session hint missing: {err}");
    }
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
            assert!(bounded_err.is_empty(), "{case}: {err}");
        }
    }
    err.to_owned()
}

#[test]
fn real_recording_and_writer_faults_preserve_native_execution() {
    let tmp = gev_ai::temp::TestDir::new("d3-native-recording");
    #[cfg(unix)]
    let root = tmp.canonicalize().unwrap();
    #[cfg(windows)]
    let root = tmp.path().to_path_buf();
    let marker = root.join("execution-marker");
    let mut baseline = None;
    for mode in [
        "off", "healthy", "uncreatable", "sidecar", "torn", "flush",
        "stall-readiness", "stall-request_start", "stall-execution_start",
        "stall-execution_end", "stall-session_end",
    ] {
        let fixture = root.join(mode);
        std::fs::create_dir(&fixture).unwrap();
        let err = check_inner("native", false, 0, true, Some((&fixture, mode)));
        assert_eq!(std::fs::read_to_string(&marker).unwrap().lines().collect::<Vec<_>>(), ["ran"], "{mode}");
        std::fs::remove_file(&marker).unwrap();
        let bodies = [0, 1].map(|i| {
            let bytes = std::fs::read(fixture.join(format!("request-{i}.json"))).unwrap();
            let mut request: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            if i == 1 {
                // The observation header carries no elapsed-ms field
                // (removed with the observation slimming), so request
                // bodies compare across recording modes as-is.
                let text = request["messages"][3]["content"].as_str().unwrap();
                assert!(text.contains("[gev executed:"), "{text}");
            }
            gev_ai::ailog::sha256_hex(&serde_json::to_vec(&request).unwrap())
        });
        if let Some(expected) = &baseline {
            assert_eq!(&bodies, expected, "{mode}");
        } else {
            baseline = Some(bodies);
        }
        if matches!(mode, "uncreatable" | "stall-readiness") {
            assert!(err.contains("could not be created"), "{mode}: {err}");
        }
        if mode == "off" {
            assert!(!fixture.join("logs").exists());
        }
        if mode == "healthy" {
            let (dir, rows) = real_rows(&fixture);
            let end = rows.iter().find(|row| row["kind"] == "execution_end").unwrap();
            let start = rows.iter().find(|row| row["kind"] == "execution_start").unwrap();
            assert_eq!(start["dispatch_id"], end["dispatch_id"]);
            assert_eq!(start["execution_id"], end["execution_id"]);
            assert_eq!(end["exit_code"], 7);
            assert_eq!(rows.last().unwrap()["kind"], "session_end");
            for row in &rows {
                let payload = row["payload"].as_str().or_else(|| row["response"].as_str());
                if let Some(payload) = payload {
                    let bytes = std::fs::read(dir.join(payload)).unwrap();
                    if row["kind"] == "request_start" {
                        assert_eq!(row["sha256"], gev_ai::ailog::sha256_hex(&bytes));
                    }
                    assert!(serde_json::from_slice::<serde_json::Value>(&bytes).is_ok());
                }
            }
        }
    }
}

fn real_rows(root: &Path) -> (std::path::PathBuf, Vec<serde_json::Value>) {
    let mut dirs = std::fs::read_dir(root.join("logs")).unwrap();
    let dir = dirs.next().unwrap().unwrap().path();
    assert!(dirs.next().is_none());
    let bytes = std::fs::read(dir.join("events.jsonl")).unwrap();
    assert!(bytes.ends_with(b"\n"));
    let rows = bytes.split_inclusive(|byte| *byte == b'\n')
        .map(|line| serde_json::from_slice(line).unwrap()).collect();
    (dir, rows)
}

#[test]
fn recorded_custody_and_diagnostics_share_the_final_window() {
    let tmp = gev_ai::temp::TestDir::new("d3-custody-recording");
    #[cfg(unix)]
    let root = tmp.canonicalize().unwrap();
    #[cfg(windows)]
    let root = tmp.path().to_path_buf();
    for (case, mode) in [
        ("native", "healthy"),
        ("before", "healthy"),
        ("interrupt", "stall-turn_end"),
        ("before", "stall-execution_start"),
        ("closed", "healthy"),
        ("full", "healthy"),
        ("full", "stall-session_end"),
    ] {
        let fixture = root.join(format!("{case}-{mode}"));
        std::fs::create_dir(&fixture).unwrap();
        let answer = matches!(case, "native" | "closed" | "full");
        check_inner(case, case != "before", 3, answer, Some((&fixture, mode)));
        let (_, rows) = real_rows(&fixture);
        let last = rows.iter().rfind(|row| row["kind"] == "execution_shutdown").unwrap();
        assert_eq!(last["scope"], "summary");
        assert_eq!(last["exit_status"], 3);
        assert_eq!(last["original_status"], if answer { 0 } else if case == "interrupt" { 130 } else { 1 });
        assert_eq!(rows.last().unwrap()["kind"], "session_end");
        if case == "before" {
            let hold = rows.iter().find(|row| row["hold_stage"] == "transferring").unwrap();
            assert_eq!(hold["origin_turn"], 1);
            assert_eq!(hold["origin_request"], 1);
            assert!(hold["custody_id"].is_null());
        }
        if case == "native" {
            std::fs::remove_file(root.join("execution-marker")).unwrap();
        }
    }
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
