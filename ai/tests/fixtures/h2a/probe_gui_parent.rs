//! Test-only GUI-subsystem parent probe helper for SE2-H2a.
//!
//! This executable has no console subsystem and launches the console probe
//! through `gev_ai::launch` with explicit pipes, writing a structured report
//! to a file (GUI processes have no reliable standard output).

#![windows_subsystem = "windows"]

use std::ffi::OsString;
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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = arg_value(&args, "--mode").unwrap_or_else(|| "parent".into());
    let tag = arg_value(&args, "--tag").unwrap_or_else(|| "gui-parent".into());
    let child = arg_value(&args, "--child").expect("--child is required");
    let report = arg_value(&args, "--report").expect("--report is required");
    let policy = if mode == "hidden" { "hidden" } else { "parent" };
    let console = if mode == "hidden" {
        Console::Hidden
    } else {
        Console::Parent
    };
    let mut child_args: Vec<OsString> =
        vec!["--observe".into(), "--tag".into(), tag.clone().into()];
    for name in ["--control", "--sleep-ms", "--bulk"] {
        if let Some(value) = arg_value(&args, name) {
            child_args.push(name.into());
            child_args.push(value.into());
        }
    }
    if has_flag(&args, "--read-stdin") {
        child_args.push("--read-stdin".into());
    }
    let spec = LaunchSpec {
        program: PathBuf::from(&child),
        args: child_args,
        env: Environment::Inherit,
        cwd: None,
        stdin: Stdio::Pipe,
        stdout: Stdio::Pipe,
        stderr: Stdio::Pipe,
        console,
    };

    let mut report_text = String::new();
    for (key, value) in observations("gui", policy, &tag) {
        report_text.push_str(&format!("PARENT_OBS {key}={value}\n"));
    }
    report_text.push_str(&format!("PARENT_BEGIN tag={tag} policy={policy}\n"));
    match launch(spec) {
        Ok(child) => match child.wait_with_output() {
            Ok(output) => {
                report_text.push_str(&format!(
                    "CHILD_STDOUT_BEGIN bytes={}\n{}CHILD_STDOUT_END\n",
                    output.stdout.len(),
                    String::from_utf8_lossy(&output.stdout)
                ));
                report_text.push_str(&format!(
                    "CHILD_STDERR_BEGIN bytes={}\n{}CHILD_STDERR_END\n",
                    output.stderr.len(),
                    String::from_utf8_lossy(&output.stderr)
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
    std::fs::write(report, report_text).unwrap();
}
