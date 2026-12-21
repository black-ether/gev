//! SE2-H2a.2 shell compatibility: candidate hidden launches and accepted
//! executor timeout/cancellation through the existing Job Object path.

use super::*;
use crate::exec::windows::transport::{
    execute_prepared, prepare_shell_and_env, spec_from_prepared, PreparedShellEnv, ShellSelection,
};
use crate::exec::{
    CleanupStatus, DispatchId, ExecControl, ExecDialect, ExecOutcome, ExecutionId,
    PreparedExecRequest, ResolvedShell,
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
