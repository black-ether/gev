//! Test-only console-subsystem probe helper for SE2-H2a.
//!
//! Modes:
//! - `--observe`: report native console API/stdio observations, optionally
//!   reading stdin to EOF, emitting bulk stdout/stderr, delaying, or
//!   self-testing console control-event delivery.
//! - `--spawn <parent|hidden>`: act as a console-subsystem parent and launch
//!   the same probe through `gev_ai::launch` with explicit pipes.
//! - `--echo-stdin`: interactive stdio check; echoes one stdin line to stdout
//!   and stderr and reports console observations.
//! - `--wait-control <ms>`: interactive Ctrl+C/Ctrl+Break observation.

use std::ffi::OsString;
use std::io::BufRead;
use std::path::PathBuf;

include!("probe_common.rs");

use gev_ai::launch::{launch, Console, Environment, LaunchSpec, Stdio};

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|arg| arg == name)
}

fn run_observe(args: &[String], parent_kind: &str, policy: &str) {
    let tag = arg_value(args, "--tag").unwrap_or_else(|| "probe".into());
    let control = arg_value(args, "--control").unwrap_or_else(|| "skip-shared".into());
    let sleep_ms: u64 = arg_value(args, "--sleep-ms")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let bulk: usize = arg_value(args, "--bulk")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);

    println!("PROBE_BEGIN tag={tag}");
    emit_observations("OBS", &observations(parent_kind, policy, &tag));
    if has_flag(args, "--read-stdin") {
        let (bytes, eof) = read_stdin_report();
        println!("OBS stdin_bytes={bytes}");
        println!("OBS eof={}", if eof { "yes" } else { "no" });
    }
    emit_observations("OBS", &control_self(&control));
    if sleep_ms > 0 {
        unsafe { Sleep(sleep_ms as Dword) };
    }
    println!("PROBE_STDOUT_MARKER tag={tag}");
    if bulk > 0 {
        write_bulk(bulk, 1, 2);
    }
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "PROBE_STDERR_MARKER tag={tag}");
    let _ = err.flush();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "PROBE_END tag={tag}");
    let _ = out.flush();
}

fn run_echo_stdin(args: &[String]) {
    let tag = arg_value(args, "--tag").unwrap_or_else(|| "echo".into());
    emit_observations("OBS", &observations("console", "parent", &tag));
    println!("PROBE_READY tag={tag}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let mut stdin = std::io::stdin().lock();
    let read = stdin.read_line(&mut line).unwrap_or(0);
    let trimmed = line.trim_end_matches(['\r', '\n']);
    println!("STDIN_LINE={trimmed} bytes={read}");
    eprintln!("STDERR_LINE={trimmed}");
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
}

fn run_wait_control(args: &[String]) {
    let tag = arg_value(args, "--tag").unwrap_or_else(|| "control".into());
    let wait_ms: u64 = arg_value(args, "--wait-control")
        .and_then(|value| value.parse().ok())
        .unwrap_or(60_000);
    emit_observations("OBS", &observations("console", "parent", &tag));
    CONTROL_EVENT.store(-1, Ordering::SeqCst);
    unsafe { SetLastError(0) };
    let handler = unsafe { SetConsoleCtrlHandler(Some(control_handler), 1) };
    println!("PROBE_READY tag={tag} wait_ms={wait_ms}");
    let _ = std::io::stdout().flush();
    let deadline = Instant::now() + Duration::from_millis(wait_ms);
    while CONTROL_EVENT.load(Ordering::SeqCst) < 0 && Instant::now() < deadline {
        unsafe { Sleep(10) };
    }
    let event = CONTROL_EVENT.load(Ordering::SeqCst);
    unsafe { SetConsoleCtrlHandler(Some(control_handler), 0) };
    println!(
        "OBS control_handler={} control_event={}",
        if handler != 0 { "ok" } else { "err" },
        if event < 0 {
            "none".to_string()
        } else {
            control_event_name(event)
        }
    );
    println!("PROBE_END tag={tag}");
    let _ = std::io::stdout().flush();
}

fn run_spawn(args: &[String]) {
    let mode = arg_value(args, "--spawn").unwrap_or_else(|| "parent".into());
    let tag = arg_value(args, "--tag").unwrap_or_else(|| "console-parent".into());
    let child = arg_value(args, "--child").expect("--child is required");
    let report = arg_value(args, "--report");
    let inherit = has_flag(args, "--inherit-stdio");
    let policy = if mode == "hidden" { "hidden" } else { "parent" };
    let console = if mode == "hidden" {
        Console::Hidden
    } else {
        Console::Parent
    };
    let mut child_args: Vec<OsString> =
        vec!["--observe".into(), "--tag".into(), tag.clone().into()];
    for name in ["--control", "--sleep-ms", "--bulk"] {
        if let Some(value) = arg_value(args, name) {
            child_args.push(name.into());
            child_args.push(value.into());
        }
    }
    if has_flag(args, "--read-stdin") {
        child_args.push("--read-stdin".into());
    }
    if has_flag(args, "--echo-child") {
        child_args = vec!["--echo-stdin".into(), "--tag".into(), tag.clone().into()];
    }
    let spec = LaunchSpec {
        program: PathBuf::from(&child),
        args: child_args,
        env: Environment::Inherit,
        cwd: None,
        stdin: if inherit { Stdio::Inherit } else { Stdio::Pipe },
        stdout: if inherit { Stdio::Inherit } else { Stdio::Pipe },
        stderr: if inherit { Stdio::Inherit } else { Stdio::Pipe },
        console,
    };

    let mut report_text = String::new();
    let mut push_rows = |prefix: &str, rows: &[(String, String)]| {
        for (key, value) in rows {
            report_text.push_str(&format!("{prefix} {key}={value}\n"));
        }
    };
    push_rows("PARENT_OBS", &observations("console", policy, &tag));
    report_text.push_str(&format!("PARENT_BEGIN tag={tag} policy={policy}\n"));
    match launch(spec) {
        Ok(child) => match child.wait_with_output() {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                report_text.push_str(&format!(
                    "CHILD_STDOUT_BEGIN bytes={}\n{}CHILD_STDOUT_END\n",
                    output.stdout.len(),
                    stdout
                ));
                report_text.push_str(&format!(
                    "CHILD_STDERR_BEGIN bytes={}\n{}CHILD_STDERR_END\n",
                    output.stderr.len(),
                    stderr
                ));
                report_text.push_str(&format!(
                    "CHILD_STATUS code={:?}\nPARENT_DONE tag={tag}\n",
                    output.status.code()
                ));
            }
            Err(error) => report_text.push_str(&format!("PARENT_ERROR wait={error}\n")),
        },
        Err(error) => report_text.push_str(&format!("PARENT_ERROR launch={error}\n")),
    }
    if let Some(path) = report {
        std::fs::write(path, report_text).unwrap();
    } else {
        print!("{report_text}");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--spawn") {
        run_spawn(&args);
    } else if args.iter().any(|arg| arg == "--echo-stdin") {
        run_echo_stdin(&args);
    } else if args.iter().any(|arg| arg == "--wait-control") {
        run_wait_control(&args);
    } else {
        run_observe(&args, "console", "direct");
    }
}
