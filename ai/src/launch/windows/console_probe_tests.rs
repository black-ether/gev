//! SE2-H2a test-only native console/GUI probes.
//!
//! The fixtures are standalone Rust files compiled with rustc against the
//! already-built `gev_ai` rlib so the GUI-subsystem parent exercises the
//! accepted restricted launcher from a process with no console.

use crate::launch::{launch, Console, Environment, LaunchSpec, Stdio};
use std::collections::BTreeMap;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio as StdStdio};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DETACHED_PROCESS: u32 = 0x0000_0008;

struct Fixtures {
    console: PathBuf,
    gui: PathBuf,
    dir: PathBuf,
}

static FIXTURES: OnceLock<Fixtures> = OnceLock::new();

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("gev-h2a-{tag}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn debug_build_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    for ancestor in exe.ancestors() {
        if ancestor.file_name().is_some_and(|name| name == "debug")
            && ancestor.join("build").join("gev-ai").is_dir()
        {
            return ancestor.to_path_buf();
        }
    }
    panic!("could not locate target/debug/build from {}", exe.display());
}

fn link_inputs() -> (PathBuf, Vec<PathBuf>) {
    let build = debug_build_dir().join("build");
    let mut rlibs: Vec<(SystemTime, PathBuf)> = fs::read_dir(build.join("gev-ai"))
        .unwrap()
        .filter_map(Result::ok)
        .flat_map(|entry| {
            fs::read_dir(entry.path().join("out"))
                .ok()
                .into_iter()
                .flatten()
        })
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("libgev_ai-") && name.ends_with(".rlib"))
        })
        .map(|path| (path.metadata().unwrap().modified().unwrap(), path))
        .collect();
    rlibs.sort_by(|a, b| a.0.cmp(&b.0));
    let rlib = rlibs.pop().expect("gev_ai rlib built for tests").1;
    let mut deps = Vec::new();
    for pkg in fs::read_dir(&build).unwrap().filter_map(Result::ok) {
        let Ok(hashes) = fs::read_dir(pkg.path()) else {
            continue;
        };
        for hash in hashes.filter_map(Result::ok) {
            let out = hash.path().join("out");
            let Ok(entries) = fs::read_dir(&out) else {
                continue;
            };
            if entries.filter_map(Result::ok).any(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext == "rlib" || ext == "dll")
            }) {
                deps.push(out);
            }
        }
    }
    deps.sort();
    deps.dedup();
    (rlib, deps)
}

fn compile_fixture(source: &Path, target: &Path, rlib: &Path, deps: &[PathBuf]) {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let mut args: Vec<std::ffi::OsString> = vec![
        "--edition=2021".into(),
        source.as_os_str().to_os_string(),
        "-o".into(),
        target.as_os_str().to_os_string(),
        "--extern".into(),
        format!("gev_ai={}", rlib.display()).into(),
    ];
    for dep in deps {
        args.push("-L".into());
        args.push(format!("dependency={}", dep.display()).into());
    }
    let command_line_len: usize = args
        .iter()
        .map(|arg| arg.to_string_lossy().len() + 3)
        .sum();
    let mut command = Command::new(rustc);
    // The shared repository target accumulates build-script output
    // directories from every package; passing them all on a Windows
    // command line eventually exceeds the ~32 KiB CreateProcess limit.
    // Hand rustc a response file when the command line grows large.
    if command_line_len > 24_000 {
        let rsp = target.with_extension("rsp");
        let mut text = String::new();
        for arg in &args {
            text.push_str(&arg.to_string_lossy());
            text.push('\n');
        }
        std::fs::write(&rsp, text).expect("write rustc response file");
        command.arg(format!("@{}", rsp.display()));
    } else {
        command.args(&args);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "fixture compile failed for {}: {}",
        source.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixtures() -> &'static Fixtures {
    FIXTURES.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("h2a");
        let dir = unique_dir("fixtures");
        let (rlib, deps) = link_inputs();
        let console = dir.join("probe_console.exe");
        let gui = dir.join("probe_gui_parent.exe");
        compile_fixture(&root.join("probe_console.rs"), &console, &rlib, &deps);
        compile_fixture(&root.join("probe_gui_parent.rs"), &gui, &rlib, &deps);
        Fixtures { console, gui, dir }
    })
}

fn launch_probe(program: &Path, args: &[&str], console: Console) -> Output {
    let mut spec = LaunchSpec {
        program: program.to_path_buf(),
        args: args.iter().map(std::ffi::OsString::from).collect(),
        env: Environment::Inherit,
        cwd: None,
        stdin: Stdio::Pipe,
        stdout: Stdio::Pipe,
        stderr: Stdio::Pipe,
        console,
    };
    let _ = &mut spec;
    launch(spec).unwrap().wait_with_output().unwrap()
}

#[derive(Debug, Default)]
struct ParentReport {
    parent: BTreeMap<String, String>,
    child_stdout: String,
    child_stderr: String,
    child_status: String,
    done: bool,
}

fn parse_parent_report(text: &str) -> ParentReport {
    let mut report = ParentReport::default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("PARENT_OBS ") {
            let (key, value) = rest.split_once('=').unwrap();
            report.parent.insert(key.to_string(), value.to_string());
        } else if let Some(rest) = line.strip_prefix("CHILD_STATUS ") {
            report.child_status = rest.to_string();
        } else if line.starts_with("PARENT_DONE ") {
            report.done = true;
        }
    }
    let out_start = text
        .find("CHILD_STDOUT_BEGIN bytes=")
        .expect("stdout begin marker");
    let out_line_end = text[out_start..].find('\n').unwrap() + out_start;
    let declared_out: usize = text[out_start + "CHILD_STDOUT_BEGIN bytes=".len()..out_line_end]
        .parse()
        .unwrap();
    let out_end = text[out_line_end..].find("\nCHILD_STDOUT_END").unwrap() + out_line_end;
    report.child_stdout = text[out_line_end + 1..out_end + 1].to_string();
    assert_eq!(report.child_stdout.len(), declared_out, "stdout length");

    let err_start = text
        .find("CHILD_STDERR_BEGIN bytes=")
        .expect("stderr begin marker");
    let err_line_end = text[err_start..].find('\n').unwrap() + err_start;
    let declared_err: usize = text[err_start + "CHILD_STDERR_BEGIN bytes=".len()..err_line_end]
        .parse()
        .unwrap();
    let err_end = text[err_line_end..].find("\nCHILD_STDERR_END").unwrap() + err_line_end;
    report.child_stderr = text[err_line_end + 1..err_end + 1].to_string();
    assert_eq!(report.child_stderr.len(), declared_err, "stderr length");
    report
}

fn obs<'a>(text: &'a str, prefix: &str, key: &str) -> &'a str {
    let needle = format!("{prefix} {key}=");
    text.lines()
        .find_map(|line| line.strip_prefix(&needle))
        .unwrap_or_else(|| panic!("missing {needle} in:\n{text}"))
}

fn child_obs<'a>(report: &'a ParentReport, key: &str) -> &'a str {
    obs(&report.child_stdout, "OBS", key)
}

fn parent_obs<'a>(report: &'a ParentReport, key: &str) -> &'a str {
    report
        .parent
        .get(key)
        .map(String::as_str)
        .unwrap_or_else(|| panic!("missing parent observation {key}"))
}

fn console_parent_report(mode: &str, tag: &str, extra: &[&str]) -> ParentReport {
    let f = fixtures();
    let mut args = vec![
        "--spawn",
        mode,
        "--tag",
        tag,
        "--child",
        f.console.to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    let output = launch_probe(&f.console, &args, Console::Parent);
    assert!(
        output.status.success(),
        "console parent fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    parse_parent_report(&text)
}

fn gui_parent_report(mode: &str, tag: &str, extra: &[&str]) -> ParentReport {
    let f = fixtures();
    let report_path = f.dir.join(format!("gui-{mode}-{tag}.txt"));
    let mut command = Command::new(&f.gui);
    command
        .arg("--mode")
        .arg(mode)
        .arg("--tag")
        .arg(tag)
        .arg("--child")
        .arg(&f.console)
        .arg("--report")
        .arg(&report_path);
    command.args(extra);
    command
        .stdin(StdStdio::null())
        .stdout(StdStdio::null())
        .stderr(StdStdio::null())
        .creation_flags(DETACHED_PROCESS);
    let status = command.status().unwrap();
    assert!(status.success(), "gui parent fixture failed: {status:?}");
    let text = fs::read_to_string(&report_path).unwrap();
    parse_parent_report(&text)
}

fn assert_piped_stdio_and_markers(report: &ParentReport, tag: &str) {
    for key in ["stdin", "stdout", "stderr"] {
        assert!(
            child_obs(report, key).contains("type=3"),
            "{key} is not a pipe: {}",
            child_obs(report, key)
        );
    }
    assert_eq!(child_obs(report, "stdin_bytes"), "0");
    assert_eq!(child_obs(report, "eof"), "yes");
    assert!(report
        .child_stdout
        .contains(&format!("PROBE_STDOUT_MARKER tag={tag}")));
    assert!(report
        .child_stdout
        .contains(&format!("PROBE_END tag={tag}")));
    assert!(report
        .child_stderr
        .contains(&format!("PROBE_STDERR_MARKER tag={tag}")));
    assert_eq!(report.child_status, "code=Some(0)");
    assert!(report.done);
}

#[test]
fn console_parent_shares_console_hidden_gets_private_console() {
    let parent = console_parent_report(
        "parent",
        "cp-parent",
        &["--control", "skip-shared", "--read-stdin"],
    );
    let parent_count: usize = parent_obs(&parent, "console_process_count")
        .parse()
        .unwrap();
    assert!(parent_count >= 1);
    assert!(parent_obs(&parent, "open_conin").starts_with("ok:"));
    assert!(parent_obs(&parent, "open_conout").starts_with("ok:"));
    for key in [
        "console_code_page_in",
        "console_code_page_out",
        "open_conin",
        "open_conout",
    ] {
        let value = child_obs(&parent, key);
        assert!(!value.starts_with("err:"), "parent child {key}={value}");
    }
    let shared_count: usize = child_obs(&parent, "console_process_count").parse().unwrap();
    // Console-wide count churns under parallel test processes;
    // shared means >1 (private console counts exactly 1, below).
    assert!(
        shared_count > 1,
        "parent child should share the console: parent={parent_count} child={shared_count}"
    );
    assert_eq!(child_obs(&parent, "control_event"), "skipped-shared");
    assert_piped_stdio_and_markers(&parent, "cp-parent");

    let hidden = console_parent_report(
        "hidden",
        "cp-hidden",
        &["--control", "self", "--read-stdin"],
    );
    for key in [
        "console_code_page_in",
        "console_code_page_out",
        "open_conin",
        "open_conout",
    ] {
        let value = child_obs(&hidden, key);
        assert!(!value.starts_with("err:"), "hidden child {key}={value}");
    }
    assert_eq!(child_obs(&hidden, "get_console_window"), "none");
    assert_eq!(child_obs(&hidden, "console_process_count"), "1");
    assert_eq!(child_obs(&hidden, "control_generation"), "ok");
    assert_eq!(child_obs(&hidden, "control_event"), "ctrl_break");
    assert_piped_stdio_and_markers(&hidden, "cp-hidden");
    assert!(
        shared_count > 1,
        "parent-console child must share its parent console (count={shared_count})"
    );
    println!(
        "H2A console-parent matrix: parent_count={parent_count} shared_parent_child={shared_count} hidden_private={} hidden_window={} shared_window={}",
        child_obs(&hidden, "console_process_count"),
        child_obs(&hidden, "get_console_window"),
        child_obs(&parent, "get_console_window")
    );
}

#[test]
fn gui_parent_parent_creates_console_hidden_has_no_window() {
    let parent = gui_parent_report(
        "parent",
        "gui-parent",
        &["--control", "self", "--read-stdin", "--sleep-ms", "50"],
    );
    for key in [
        "get_console_window",
        "console_code_page_in",
        "open_conin",
        "open_conout",
        "console_process_count",
    ] {
        let value = parent_obs(&parent, key);
        assert!(
            value == "none" || value.starts_with("err:"),
            "GUI parent unexpectedly has console {key}={value}"
        );
    }
    assert!(child_obs(&parent, "open_conin").starts_with("ok:"));
    assert!(child_obs(&parent, "open_conout").starts_with("ok:"));
    assert!(!child_obs(&parent, "console_code_page_in").starts_with("err:"));
    assert_eq!(child_obs(&parent, "console_process_count"), "1");
    let parent_window = child_obs(&parent, "get_console_window");
    assert_ne!(
        parent_window, "none",
        "GUI parent under parent-console policy should create a console window"
    );
    assert_eq!(child_obs(&parent, "control_generation"), "ok");
    assert_eq!(child_obs(&parent, "control_event"), "ctrl_break");
    assert_piped_stdio_and_markers(&parent, "gui-parent");

    let hidden = gui_parent_report(
        "hidden",
        "gui-hidden",
        &["--control", "self", "--read-stdin", "--sleep-ms", "50"],
    );
    assert_eq!(child_obs(&hidden, "get_console_window"), "none");
    assert!(child_obs(&hidden, "open_conin").starts_with("ok:"));
    assert!(child_obs(&hidden, "open_conout").starts_with("ok:"));
    assert!(!child_obs(&hidden, "console_code_page_in").starts_with("err:"));
    assert_eq!(child_obs(&hidden, "console_process_count"), "1");
    assert_eq!(child_obs(&hidden, "control_generation"), "ok");
    assert_eq!(child_obs(&hidden, "control_event"), "ctrl_break");
    assert_piped_stdio_and_markers(&hidden, "gui-hidden");
    println!(
        "H2A gui-parent matrix: parent_window={parent_window} hidden_window={} console_code_page_in={} mode_stdout={}",
        child_obs(&hidden, "get_console_window"),
        child_obs(&hidden, "console_code_page_in"),
        child_obs(&hidden, "console_mode_stdout")
    );
}

#[test]
fn detached_reference_has_no_console_and_hidden_bulk_pipes_complete() {
    let f = fixtures();
    let mut detached_child = Command::new(&f.console)
        .args([
            "--observe",
            "--tag",
            "detached",
            "--control",
            "self",
            "--read-stdin",
        ])
        .stdin(StdStdio::piped())
        .stdout(StdStdio::piped())
        .stderr(StdStdio::piped())
        .creation_flags(DETACHED_PROCESS)
        .spawn()
        .unwrap();
    drop(detached_child.stdin.take());
    let detached = detached_child.wait_with_output().unwrap();
    assert!(detached.status.success());
    let text = String::from_utf8(detached.stdout).unwrap();
    assert_eq!(obs(&text, "OBS", "get_console_window"), "none");
    for key in [
        "console_code_page_in",
        "console_code_page_out",
        "console_mode_stdin",
        "console_mode_stdout",
        "open_conin",
        "open_conout",
        "console_process_count",
    ] {
        assert!(
            obs(&text, "OBS", key).starts_with("err:"),
            "detached {key}={}",
            obs(&text, "OBS", key)
        );
    }
    for key in ["stdin", "stdout", "stderr"] {
        assert!(obs(&text, "OBS", key).contains("type=3"), "detached {key}");
    }
    assert_eq!(obs(&text, "OBS", "stdin_bytes"), "0");
    assert_eq!(obs(&text, "OBS", "eof"), "yes");
    assert_eq!(obs(&text, "OBS", "control_generation"), "err:6");
    assert_eq!(obs(&text, "OBS", "control_event"), "none");
    assert!(text.contains("PROBE_STDOUT_MARKER tag=detached"));
    assert!(text.contains("PROBE_END tag=detached"));
    assert_eq!(
        String::from_utf8(detached.stderr).unwrap(),
        "PROBE_STDERR_MARKER tag=detached\n"
    );

    let bulk_size = 65_536usize;
    let bulk = launch_probe(
        &f.console,
        &[
            "--observe",
            "--tag",
            "bulk",
            "--control",
            "self",
            "--read-stdin",
            "--bulk",
            &bulk_size.to_string(),
        ],
        Console::Hidden,
    );
    assert!(bulk.status.success());
    assert_eq!(
        bulk.stdout.iter().filter(|&&byte| byte == 1).count(),
        bulk_size
    );
    assert_eq!(
        bulk.stderr.iter().filter(|&&byte| byte == 2).count(),
        bulk_size
    );
    let out_text = String::from_utf8_lossy(&bulk.stdout);
    assert!(out_text.contains("PROBE_STDOUT_MARKER tag=bulk"));
    assert!(out_text.ends_with("PROBE_END tag=bulk\n"));
    let err_text = String::from_utf8_lossy(&bulk.stderr);
    assert!(err_text.ends_with("PROBE_STDERR_MARKER tag=bulk\n"));
    assert_eq!(obs(&out_text, "OBS", "stdin_bytes"), "0");
    assert_eq!(obs(&out_text, "OBS", "eof"), "yes");
    println!(
        "H2A detached/bulk matrix: detached_cp={} hidden_bulk_stdout={} hidden_bulk_stderr={}",
        obs(&text, "OBS", "console_code_page_in"),
        bulk.stdout.len(),
        bulk.stderr.len()
    );
}

// Keep the unused Duration import intentional for future bounded waits.
#[allow(dead_code)]
const _BOUND: Duration = Duration::from_secs(5);
