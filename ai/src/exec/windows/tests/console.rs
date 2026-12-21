//! SE2-H2a.2 shell compatibility and SE2-H2b production-executor coverage
//! for hidden Git Bash / PowerShell 7 launches through the Job Object path.

use super::*;
use crate::exec::windows::transport::{
    execute_prepared, prepare_shell_and_env, spec_from_prepared, PreparedShellEnv, ResourceState,
    ShellSelection,
};
use crate::exec::{
    CleanupStatus, CustodyPhase, DispatchId, ExecControl, ExecDialect, ExecOutcome, ExecResult,
    ExecutionId, PreparedExecRequest, ResolvedShell,
};
use crate::launch::{launch, Console, Environment, LaunchSpec, Stdio};
use std::ffi::{c_void, OsString};
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[link(name = "shell32")]
extern "system" {
    fn CommandLineToArgvW(command_line: *const u16, argc: *mut i32) -> *mut *mut u16;
}
#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

fn parse_command_line_to_argv(line: &[u16]) -> Vec<OsString> {
    assert_eq!(line.last(), Some(&0));
    let mut argc = 0i32;
    let argv = unsafe { CommandLineToArgvW(line.as_ptr(), &mut argc) };
    assert!(!argv.is_null(), "CommandLineToArgvW failed");
    let mut parsed = Vec::new();
    for index in 0..(argc as usize) {
        let ptr = unsafe { *argv.add(index) };
        let mut len = 0usize;
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        parsed.push(OsString::from_wide(unsafe {
            std::slice::from_raw_parts(ptr, len)
        }));
    }
    unsafe { LocalFree(argv.cast()) };
    parsed
}

fn decode_environment_block(block: &[u16]) -> Vec<(OsString, OsString)> {
    assert!(block.len() >= 2);
    assert_eq!(block[block.len() - 1], 0);
    assert_eq!(block[block.len() - 2], 0);
    let body = &block[..block.len() - 2];
    body.split(|&unit| unit == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let eq = entry
                .iter()
                .position(|&unit| unit == b'=' as u16)
                .expect("KEY=VALUE environment entry");
            (
                OsString::from_wide(&entry[..eq]),
                OsString::from_wide(&entry[eq + 1..]),
            )
        })
        .collect()
}

fn prepared_shell(dialect: ExecDialect) -> PreparedShellEnv {
    let name = match dialect {
        ExecDialect::Bash => "bash",
        ExecDialect::PowerShell7 => "pwsh",
        ExecDialect::Sh => unreachable!(),
    };
    let host_env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    prepare_shell_and_env(ShellSelection::Explicit(name), &host_env, &[], &[])
        .unwrap_or_else(|reason| panic!("resolve {name} failed: {reason}"))
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn request(
    prepared: &PreparedShellEnv,
    command: &str,
    cwd: PathBuf,
    timeout: Duration,
) -> PreparedExecRequest {
    PreparedExecRequest {
        execution_id: ExecutionId(NEXT_ID.fetch_add(1, Ordering::SeqCst)),
        dispatch_id: DispatchId::mint(),
        command: command.to_string(),
        shell: ResolvedShell {
            dialect: prepared.shell.dialect,
            executable: prepared.shell.executable.clone(),
        },
        cwd,
        env: prepared.env.clone(),
        timeout,
        timeout_clamped: false,
        output_limits: Default::default(),
        redaction: Default::default(),
    }
}

/// Launch the exact transport-shaped request through the restricted launcher
/// with the candidate hidden console policy.
fn hidden_shell_output(req: &PreparedExecRequest) -> std::process::Output {
    let spec = spec_from_prepared(req).unwrap();
    let argv = parse_command_line_to_argv(&spec.command_line);
    let env = decode_environment_block(&spec.environment_block);
    launch(LaunchSpec {
        program: spec.application,
        args: argv[1..].to_vec(),
        env: Environment::Replace(env),
        cwd: Some(spec.cwd),
        stdin: Stdio::Null,
        stdout: Stdio::Pipe,
        stderr: Stdio::Pipe,
        console: Console::Hidden,
    })
    .unwrap()
    .wait_with_output()
    .unwrap()
}

fn wait_for_file(path: &std::path::Path, bound: Duration) {
    let deadline = Instant::now() + bound;
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "marker not written: {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn candidate_hidden_git_bash_and_powershell_command_output_and_exit_status() {
    let root = crate::temp::TestDir::new("se2h2a-hidden-shells");
    let cases = [
        (
            ExecDialect::Bash,
            "git-bash",
            "printf 'bash-out'; printf 'bash-err' >&2; exit 7",
            "bash-out",
            "bash-err",
        ),
        (
            ExecDialect::PowerShell7,
            "powershell7",
            "[Console]::Out.Write('pwsh-out'); [Console]::Error.Write('pwsh-err'); exit 7",
            "pwsh-out",
            "pwsh-err",
        ),
    ];
    for (dialect, name, command, expected_out, expected_err) in cases {
        let prepared = prepared_shell(dialect);
        let cwd = root.path().join(name);
        fs::create_dir_all(&cwd).unwrap();
        let req = request(&prepared, command, cwd, Duration::from_secs(20));
        let output = hidden_shell_output(&req);
        assert_eq!(output.status.code(), Some(7), "{name}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            expected_out,
            "{name}"
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            expected_err,
            "{name}"
        );
        println!(
            "H2A hidden shell: dialect={dialect:?} code={:?} stdout={:?} stderr={:?}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn executor_timeout_and_explicit_cancellation_for_both_shells() {
    let root = crate::temp::TestDir::new("se2h2a-executor-shells");
    let cases = [
        (
            ExecDialect::Bash,
            "git-bash",
            "sleep 5",
            "printf ready > marker.txt; sleep 5",
        ),
        (
            ExecDialect::PowerShell7,
            "powershell7",
            "Start-Sleep -Seconds 5",
            "[IO.File]::WriteAllText('marker.txt','ready'); Start-Sleep -Seconds 5",
        ),
    ];
    for (dialect, name, timeout_command, cancel_command) in cases {
        let prepared = prepared_shell(dialect);
        let cwd = root.path().join(name);
        fs::create_dir_all(&cwd).unwrap();

        let mut timeout_req = request(
            &prepared,
            timeout_command,
            cwd.clone(),
            Duration::from_millis(350),
        );
        timeout_req.dispatch_id = DispatchId::mint();
        let registry = WindowsOwnershipRegistry::fixture();
        let started = Instant::now();
        let timeout_result = execute_prepared(
            &registry,
            timeout_req.dispatch_id,
            &timeout_req,
            ExecControl::new(),
        );
        let timeout_elapsed = started.elapsed();
        assert_eq!(
            timeout_result.outcome,
            ExecOutcome::TimedOut,
            "{name}: {:?}",
            timeout_result.outcome
        );
        assert_eq!(timeout_result.cleanup, CleanupStatus::Complete, "{name}");
        assert!(
            timeout_elapsed < Duration::from_secs(4),
            "{name}: elapsed={timeout_elapsed:?}"
        );

        let cancel_req = request(
            &prepared,
            cancel_command,
            cwd.clone(),
            Duration::from_secs(20),
        );
        let dispatch = cancel_req.dispatch_id;
        let control = ExecControl::new();
        let worker_control = control.clone();
        let marker = cwd.join("marker.txt");
        let started = Instant::now();
        let result = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let registry = WindowsOwnershipRegistry::fixture();
                execute_prepared(&registry, dispatch, &cancel_req, worker_control)
            });
            wait_for_file(&marker, Duration::from_secs(8));
            assert!(control.is_cancelled() == false);
            control.cancel();
            worker.join().unwrap()
        });
        let cancel_elapsed = started.elapsed();
        assert_eq!(
            result.outcome,
            ExecOutcome::Cancelled,
            "{name}: {:?}",
            result.outcome
        );
        assert_eq!(result.cleanup, CleanupStatus::Complete, "{name}");
        assert!(
            cancel_elapsed < Duration::from_secs(5),
            "{name}: elapsed={cancel_elapsed:?}"
        );
        assert!(
            marker.exists(),
            "{name}: command did not start before cancellation"
        );
        println!(
            "H2A executor shell: dialect={dialect:?} timeout={:?}/{timeout_elapsed:?} cancel={:?}/{cancel_elapsed:?} cleanup={:?}",
            timeout_result.outcome,
            result.outcome,
            result.cleanup
        );
    }
}

fn shell_quote_bash(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn shell_quote_pwsh(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn helper_invocation(dialect: ExecDialect, helper: &std::path::Path, args: &[&str]) -> String {
    let quote = |value: &str| match dialect {
        ExecDialect::Bash => shell_quote_bash(value),
        ExecDialect::PowerShell7 => shell_quote_pwsh(value),
        ExecDialect::Sh => unreachable!(),
    };
    let mut command = match dialect {
        ExecDialect::Bash => quote(&helper.to_string_lossy()),
        ExecDialect::PowerShell7 => format!("& {}", quote(&helper.to_string_lossy())),
        ExecDialect::Sh => unreachable!(),
    };
    for arg in args {
        command.push(' ');
        command.push_str(&quote(arg));
    }
    command
}

fn console_observation<'a>(text: &'a str, key: &str) -> &'a str {
    let prefix = format!("{key}=");
    text.lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("missing {key} in output:\n{text}"))
}

fn assert_stream_complete(result: &ExecResult, context: &str) {
    assert_eq!(result.cleanup, CleanupStatus::Complete, "{context}");
    assert!(
        result
            .stream
            .as_ref()
            .is_some_and(|stream| stream.complete && stream.eof_reached),
        "{context}: output stream did not reach complete EOF: {:?}",
        result.stream
    );
}

fn assert_disposed_settlement(
    registry: &WindowsOwnershipRegistry,
    dispatch: DispatchId,
    result: &ExecResult,
    context: &str,
) {
    assert_eq!(result.cleanup, CleanupStatus::Complete, "{context}");
    assert!(result.custody_id.is_none(), "{context}: custody retained");
    let report = registry
        .status_for_dispatch(dispatch)
        .unwrap_or_else(|| panic!("{context}: missing custody report"));
    assert_eq!(report.phase, CustodyPhase::Reclaimed, "{context}");
    assert_eq!(report.attempts, 1, "{context}");
    let rows = registry.resources();
    assert_eq!(rows.len(), 1, "{context}: unexpected registry rows");
    assert!(!rows[0].charged, "{context}: registry row still charged");
    assert_eq!(rows[0].owner, ResourceState::Disposed, "{context}");
}

#[test]
fn production_executor_h2b_git_bash_and_powershell7_regression() {
    let _fixture = fixture_guard();
    let root = crate::temp::TestDir::new("se2h2b-production-executor");
    let helper = helper_exe();
    for (dialect, name) in [
        (ExecDialect::Bash, "git-bash"),
        (ExecDialect::PowerShell7, "powershell7"),
    ] {
        let prepared = prepared_shell(dialect);
        let cwd = root.path().join(name);
        fs::create_dir_all(&cwd).unwrap();

        // Normal exit, separate stdout/stderr content drained into one pipe.
        let normal_command = match dialect {
            ExecDialect::Bash => {
                "printf 'h2b-normal-out'; printf 'h2b-normal-err' >&2; exit 0"
            }
            ExecDialect::PowerShell7 => {
                "[Console]::Out.Write('h2b-normal-out'); [Console]::Error.Write('h2b-normal-err'); exit 0"
            }
            ExecDialect::Sh => unreachable!(),
        };
        let req = request(
            &prepared,
            normal_command,
            cwd.clone(),
            Duration::from_secs(20),
        );
        let dispatch = req.dispatch_id;
        let registry = WindowsOwnershipRegistry::fixture();
        let result = execute_prepared(&registry, dispatch, &req, ExecControl::new());
        assert_eq!(
            result.outcome,
            ExecOutcome::Exited(0),
            "{name}: normal exit"
        );
        let text = &result.output.text;
        assert!(
            text.contains("h2b-normal-out"),
            "{name}: normal stdout: {text:?}"
        );
        assert!(
            text.contains("h2b-normal-err"),
            "{name}: normal stderr: {text:?}"
        );
        assert_stream_complete(&result, &format!("{name}: normal exit"));
        assert_disposed_settlement(
            &registry,
            dispatch,
            &result,
            &format!("{name}: normal exit"),
        );

        // Nonzero exit status and complete captured output/EOF.
        let nonzero_command = match dialect {
            ExecDialect::Bash => {
                "printf 'h2b-nonzero-out'; printf 'h2b-nonzero-err' >&2; exit 7"
            }
            ExecDialect::PowerShell7 => {
                "[Console]::Out.Write('h2b-nonzero-out'); [Console]::Error.Write('h2b-nonzero-err'); exit 7"
            }
            ExecDialect::Sh => unreachable!(),
        };
        let req = request(
            &prepared,
            nonzero_command,
            cwd.clone(),
            Duration::from_secs(20),
        );
        let dispatch = req.dispatch_id;
        let registry = WindowsOwnershipRegistry::fixture();
        let result = execute_prepared(&registry, dispatch, &req, ExecControl::new());
        assert_eq!(
            result.outcome,
            ExecOutcome::Exited(7),
            "{name}: nonzero exit"
        );
        let text = &result.output.text;
        assert!(
            text.contains("h2b-nonzero-out"),
            "{name}: nonzero stdout: {text:?}"
        );
        assert!(
            text.contains("h2b-nonzero-err"),
            "{name}: nonzero stderr: {text:?}"
        );
        assert_stream_complete(&result, &format!("{name}: nonzero exit"));
        assert_disposed_settlement(
            &registry,
            dispatch,
            &result,
            &format!("{name}: nonzero exit"),
        );

        // Hidden console behavior observed by a child of the production shell.
        let hidden_command = helper_invocation(dialect, &helper, &["console_probe"]);
        let req = request(
            &prepared,
            &hidden_command,
            cwd.clone(),
            Duration::from_secs(20),
        );
        let dispatch = req.dispatch_id;
        let registry = WindowsOwnershipRegistry::fixture();
        let result = execute_prepared(&registry, dispatch, &req, ExecControl::new());
        assert_eq!(
            result.outcome,
            ExecOutcome::Exited(0),
            "{name}: hidden probe"
        );
        assert_stream_complete(&result, &format!("{name}: hidden probe"));
        let text = &result.output.text;
        assert!(
            text.contains("CONSOLE_BEGIN"),
            "{name}: missing begin: {text:?}"
        );
        assert!(
            text.contains("CONSOLE_END"),
            "{name}: missing end: {text:?}"
        );
        assert!(
            text.contains("CONSOLE_STDERR"),
            "{name}: missing stderr marker"
        );
        assert_eq!(
            console_observation(text, "get_console_window"),
            "none",
            "{name}"
        );
        let cp_in: u32 = console_observation(text, "console_code_page_in")
            .parse()
            .unwrap_or_else(|_| panic!("{name}: invalid console input code page: {text:?}"));
        let cp_out: u32 = console_observation(text, "console_code_page_out")
            .parse()
            .unwrap_or_else(|_| panic!("{name}: invalid console output code page: {text:?}"));
        assert!(
            cp_in > 0 && cp_out > 0,
            "{name}: code pages {cp_in}/{cp_out}"
        );
        for key in ["open_conin", "open_conout"] {
            let value = console_observation(text, key);
            assert!(value.starts_with("ok:"), "{name}: {key}={value}");
        }
        for key in ["stdin", "stdout", "stderr"] {
            assert_eq!(console_observation(text, key), "type=3", "{name}: {key}");
        }
        assert_eq!(console_observation(text, "stdin_bytes"), "0", "{name}");
        assert_eq!(console_observation(text, "eof"), "yes", "{name}");
        let process_count: u32 = console_observation(text, "console_process_count")
            .parse()
            .unwrap_or_else(|_| panic!("{name}: invalid console process count: {text:?}"));
        assert!(
            process_count >= 1,
            "{name}: console process count {process_count}"
        );
        assert_disposed_settlement(
            &registry,
            dispatch,
            &result,
            &format!("{name}: hidden probe"),
        );
        println!(
            "H2B hidden console: dialect={dialect:?} window={} cp={cp_in}/{cp_out} count={process_count}",
            console_observation(text, "get_console_window")
        );

        // Timeout keeps cleanup Complete and releases all custody.
        let timeout_command = match dialect {
            ExecDialect::Bash => "sleep 5",
            ExecDialect::PowerShell7 => "Start-Sleep -Seconds 5",
            ExecDialect::Sh => unreachable!(),
        };
        let req = request(
            &prepared,
            timeout_command,
            cwd.clone(),
            Duration::from_millis(350),
        );
        let dispatch = req.dispatch_id;
        let registry = WindowsOwnershipRegistry::fixture();
        let started = Instant::now();
        let result = execute_prepared(&registry, dispatch, &req, ExecControl::new());
        let elapsed = started.elapsed();
        assert_eq!(result.outcome, ExecOutcome::TimedOut, "{name}: timeout");
        assert!(
            elapsed < Duration::from_secs(4),
            "{name}: timeout elapsed {elapsed:?}"
        );
        assert_stream_complete(&result, &format!("{name}: timeout"));
        assert_disposed_settlement(&registry, dispatch, &result, &format!("{name}: timeout"));

        // Explicit cancellation only after the shell command confirms startup.
        let cancel_command = match dialect {
            ExecDialect::Bash => "printf ready > marker.txt; sleep 5",
            ExecDialect::PowerShell7 => {
                "[IO.File]::WriteAllText('marker.txt','ready'); Start-Sleep -Seconds 5"
            }
            ExecDialect::Sh => unreachable!(),
        };
        let req = request(
            &prepared,
            cancel_command,
            cwd.clone(),
            Duration::from_secs(20),
        );
        let dispatch = req.dispatch_id;
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let worker_registry = registry.clone();
        let control = ExecControl::new();
        let worker_control = control.clone();
        let marker = cwd.join("marker.txt");
        let _ = fs::remove_file(&marker);
        let started = Instant::now();
        let result = std::thread::scope(|scope| {
            let worker =
                scope.spawn(|| execute_prepared(&worker_registry, dispatch, &req, worker_control));
            wait_for_file(&marker, Duration::from_secs(8));
            assert!(!control.is_cancelled(), "{name}: cancelled before request");
            control.cancel();
            worker.join().unwrap()
        });
        let elapsed = started.elapsed();
        assert_eq!(
            result.outcome,
            ExecOutcome::Cancelled,
            "{name}: cancellation"
        );
        assert!(marker.exists(), "{name}: command never started");
        assert!(
            elapsed < Duration::from_secs(5),
            "{name}: cancellation elapsed {elapsed:?}"
        );
        assert_stream_complete(&result, &format!("{name}: cancellation"));
        assert_disposed_settlement(
            registry.as_ref(),
            dispatch,
            &result,
            &format!("{name}: cancellation"),
        );

        // Descendant containment and registry settlement: the shell leader
        // exits while a 30s descendant remains, and settlement must kill it.
        let leader_pid = cwd.join("leader.pid");
        let desc_pid = cwd.join("desc.pid");
        let desc_ready = cwd.join("desc.ready");
        let ready = cwd.join("leader.ready");
        let trigger = cwd.join("trigger");
        for path in [&leader_pid, &desc_pid, &desc_ready, &ready, &trigger] {
            let _ = fs::remove_file(path);
        }
        let args: Vec<String> = vec![
            "leader_descendant".to_string(),
            leader_pid.to_string_lossy().into_owned(),
            desc_pid.to_string_lossy().into_owned(),
            desc_ready.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            trigger.to_string_lossy().into_owned(),
        ];
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let descendant_command = helper_invocation(dialect, &helper, &arg_refs);
        let req = request(
            &prepared,
            &descendant_command,
            cwd.clone(),
            Duration::from_secs(20),
        );
        let dispatch = req.dispatch_id;
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let worker_registry = registry.clone();
        let result = std::thread::scope(|scope| {
            let worker = scope
                .spawn(|| execute_prepared(&worker_registry, dispatch, &req, ExecControl::new()));
            wait_for_file(&ready, Duration::from_secs(8));
            let pid: u32 = fs::read_to_string(&desc_pid)
                .expect("descendant pid file")
                .trim()
                .parse()
                .expect("numeric descendant pid");
            let descendant = TestProcess::open(pid);
            assert!(
                descendant.is_alive(),
                "{name}: descendant not running before leader exit"
            );
            fs::write(&trigger, "go").expect("release shell leader exit");
            let result = worker.join().unwrap();
            assert_eq!(
                result.outcome,
                ExecOutcome::Exited(0),
                "{name}: descendant leader exit"
            );
            assert_stream_complete(&result, &format!("{name}: descendant"));
            assert_disposed_settlement(
                registry.as_ref(),
                dispatch,
                &result,
                &format!("{name}: descendant"),
            );
            assert!(
                descendant.wait_signaled(Duration::from_secs(3)),
                "{name}: job settlement did not terminate contained descendant"
            );
            result
        });
        assert_eq!(
            result.outcome,
            ExecOutcome::Exited(0),
            "{name}: descendant result"
        );
    }
}
