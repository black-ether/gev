#![cfg(unix)]

//! SE2a.2 Unix shell transport integration tests: resolver →
//! prepared request → `UnixProcessSpec` → SE2a.1 supervisor.
//!
//! All fixtures live in owned `gev_ai::temp::TestDir` directories
//! and all secrets are synthetic. The signal-policy tests run in
//! an isolated helper parent (this same test binary re-invoked
//! with `GEV_SE2A2_SIGNAL_HELPER` set) so the harness process's
//! own signal mask and dispositions are never modified.

use gev_ai::exec::unix_shell::{
    execute_prepared, resolve_unix_shell, spec_from_prepared, ShellSelection,
};
use gev_ai::exec::{
    build_child_environment, CleanupStatus, ExecControl, ExecDialect, ExecOutcome, ExecutionId,
    OutputLimits, PreparedExecRequest, RedactionConfig, ResolvedShell,
    DETERMINISTIC_ENV_ADDITIONS, MAX_SHELL_TIMEOUT_S,
};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn s(text: &str) -> OsString {
    OsString::from(text)
}

fn capture(spec_req: &PreparedExecRequest, control: ExecControl) -> (gev_ai::exec::ExecResult, Vec<u8>) {
    let mut out: Vec<u8> = Vec::new();
    let result = execute_prepared(spec_req, control, |bytes| out.extend_from_slice(bytes));
    (result, out)
}

fn resolved_bash() -> ResolvedShell {
    let env = vec![(s("PATH"), s("/usr/bin:/bin"))];
    resolve_unix_shell(ShellSelection::Explicit("bash"), &env)
        .or_else(|_| resolve_unix_shell(ShellSelection::Auto, &env))
        .expect("a bash or sh must be resolvable on the test host")
}

fn request(command: &str, cwd: &Path, env: Vec<(OsString, OsString)>) -> PreparedExecRequest {
    PreparedExecRequest {
        execution_id: ExecutionId(1001),
        command: command.to_string(),
        shell: resolved_bash(),
        cwd: cwd.to_path_buf(),
        env,
        timeout: Duration::from_secs(10),
        timeout_clamped: false,
        output_limits: OutputLimits::default(),
        redaction: RedactionConfig::default(),
    }
}

fn base_env() -> Vec<(OsString, OsString)> {
    vec![(s("PATH"), s("/usr/bin:/bin"))]
}

#[test]
fn command_fidelity_quotes_dollars_hyphens_multiline_unicode_whitespace() {
    let dir = gev_ai::temp::TestDir::new("se2a2-fidelity");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();

    // Quotes and dollar signs reach the shell unaltered (one
    // argument, no extra interpolation layer in the transport).
    let req = request(
        "printf '%s|%s|%s' \"a 'b' c\" '$HOME literal' \"$((6 * 7))\"",
        &cwd,
        base_env(),
    );
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0), "out: {}", String::from_utf8_lossy(&out));
    assert_eq!(String::from_utf8_lossy(&out), "a 'b' c|$HOME literal|42");

    // Leading hyphens in the produced text and in the command's
    // own operands are data, not invocation options.
    let req = request("printf '%s' '-n --not-an-option -c'", &cwd, base_env());
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(String::from_utf8_lossy(&out), "-n --not-an-option -c");

    // Multiline, Unicode and significant whitespace survive.
    let req = request(
        "printf 'líne öné ✓\\n  spaced  \\nend'",
        &cwd,
        base_env(),
    );
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(String::from_utf8_lossy(&out), "líne öné ✓\n  spaced  \nend");

    // The working directory is the pinned cwd.
    let req = request("pwd", &cwd, base_env());
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(
        PathBuf::from(String::from_utf8_lossy(&out).trim()),
        cwd,
        "child must run in the pinned cwd"
    );
}

#[test]
fn native_exit_codes_including_genuine_127_and_signal_termination() {
    let dir = gev_ai::temp::TestDir::new("se2a2-exits");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();

    for (command, expected) in [
        ("exit 0", ExecOutcome::Exited(0)),
        ("exit 7", ExecOutcome::Exited(7)),
        // A genuine 127 produced by the shell itself (command not
        // found inside the command text) is an exit, NOT a
        // SpawnFailed: the transport distinguishes the two.
        ("definitely-not-a-command-gev-se2a2", ExecOutcome::Exited(127)),
        ("exit 127", ExecOutcome::Exited(127)),
    ] {
        let req = request(command, &cwd, base_env());
        let (result, _out) = capture(&req, ExecControl::new());
        assert_eq!(result.outcome, expected, "command: {command}");
        assert_eq!(result.cleanup, CleanupStatus::Complete);
        assert_eq!(result.execution_id, ExecutionId(1001));
    }

    // Signal termination of the shell itself is reported as such.
    let req = request("kill -TERM $$", &cwd, base_env());
    let (result, _out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Signalled(libc::SIGTERM));

    // A missing pinned executable is a proven pre-exec failure,
    // never an exit and never a substitution.
    let mut req = request("exit 0", &cwd, base_env());
    req.shell = ResolvedShell {
        dialect: ExecDialect::Bash,
        executable: PathBuf::from("/definitely/not/here/bash"),
    };
    let (result, _out) = capture(&req, ExecControl::new());
    assert!(
        matches!(result.outcome, ExecOutcome::SpawnFailed(_)),
        "missing pinned executable must be SpawnFailed, got {:?}",
        result.outcome
    );
}

#[test]
fn failing_command_with_side_effect_runs_exactly_once() {
    let dir = gev_ai::temp::TestDir::new("se2a2-once");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let marker = cwd.join("runs.txt");
    let command = format!(
        "printf 'ran\\n' >> {}; exit 3",
        marker.display()
    );
    let req = request(&command, &cwd, base_env());
    let (result, _out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(3));
    let contents = std::fs::read_to_string(&marker).unwrap();
    assert_eq!(contents, "ran\n", "side effect must happen exactly once (no retry, no second shell)");
}

#[test]
fn prepared_environment_is_passed_exactly_with_policy_applied_above() {
    let dir = gev_ai::temp::TestDir::new("se2a2-env");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let source: Vec<(OsString, OsString)> = vec![
        (s("PATH"), s("/opt/tool/bin:/usr/bin:/bin")),
        (s("VIRTUAL_ENV"), s("/home/tester/.venv")),
        (s("CONDA_PREFIX"), s("/opt/conda/envs/demo")),
        (s("PYTHONHOME"), s("/opt/python")),
        (s("MY_TOOL_HOME"), s("/opt/tool")),
        (s("BASH_ENV"), s("/tmp/should-not-run.sh")),
        (s("ENV"), s("/tmp/should-not-run.sh")),
        (s("GEV_AI_LOG_DIR"), s("/tmp/supervisor-internal")),
        (s("SYNTHETIC_API_KEY"), s("synthetic-secret-value")),
        (OsString::from_vec(vec![b'G', b'E', b'V', b'_', b'N', b'U']), OsString::from_vec(vec![0xff, 0xfe])),
        (s("GEV_TMP_DIR"), s("/tmp/gev-tmp-observed")),
    ];
    let env = build_child_environment(
        &source,
        &[s("SYNTHETIC_API_KEY")],
        DETERMINISTIC_ENV_ADDITIONS,
    );
    // Policy assertions on the prepared map itself.
    let names: Vec<&OsStr> = env.iter().map(|(k, _)| k.as_os_str()).collect();
    assert!(!names.contains(&OsStr::new("BASH_ENV")), "BASH_ENV removed by policy");
    assert!(!names.contains(&OsStr::new("ENV")), "ENV removed by policy");
    assert!(!names.contains(&OsStr::new("GEV_AI_LOG_DIR")), "supervisor internal removed by name");
    assert!(!names.contains(&OsStr::new("SYNTHETIC_API_KEY")), "credential excluded last");
    // GEV_TMP_DIR observed behaviour (SE2a.2 records, SE2a.3
    // decides): the J-1 policy does NOT remove it today, so it is
    // carried into the child environment unchanged.
    assert!(names.contains(&OsStr::new("GEV_TMP_DIR")), "GEV_TMP_DIR currently passes through (pending SE2a.3 decision)");

    let req = request("exec /usr/bin/env", &cwd, env);
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    let text = String::from_utf8_lossy(&out).into_owned();
    for expected in [
        "PATH=/opt/tool/bin:/usr/bin:/bin",
        "VIRTUAL_ENV=/home/tester/.venv",
        "CONDA_PREFIX=/opt/conda/envs/demo",
        "PYTHONHOME=/opt/python",
        "MY_TOOL_HOME=/opt/tool",
        "GIT_PAGER=cat",
        "GEV_TMP_DIR=/tmp/gev-tmp-observed",
    ] {
        assert!(text.lines().any(|l| l == expected), "missing exact env line {expected:?} in:\n{text}");
    }
    for absent in ["BASH_ENV", "GEV_AI_LOG_DIR", "SYNTHETIC_API_KEY", "synthetic-secret-value"] {
        assert!(!text.contains(absent), "child env must not contain {absent:?}");
    }
    assert!(
        !text.lines().any(|l| l.starts_with("ENV=")),
        "child env must not contain an ENV entry:\n{text}"
    );
    // No ambient inheritance: a variable set only in this test
    // process (not in the prepared map) must not appear.
    assert!(!text.contains("CARGO="), "ambient parent env leaked into child:\n{text}");
    // Native non-UTF-8 value bytes survive byte-exactly.
    assert!(
        out.windows(9).any(|w| w == b"GEV_NU=\xff\xfe"),
        "non-UTF-8 env value must pass through byte-exactly"
    );
}

#[test]
fn bash_env_and_env_cannot_trigger_startup_code() {
    let dir = gev_ai::temp::TestDir::new("se2a2-startup");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let marker = cwd.join("startup-ran");
    let script = cwd.join("startup.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf ran > {}\n", marker.display()),
    )
    .unwrap();

    // Through the preparation policy: BASH_ENV/ENV are removed
    // before the request is pinned, so the startup file cannot run.
    let source = vec![
        (s("PATH"), s("/usr/bin:/bin")),
        (s("BASH_ENV"), s(&script.to_string_lossy())),
        (s("ENV"), s(&script.to_string_lossy())),
    ];
    let env = build_child_environment(&source, &[], DETERMINISTIC_ENV_ADDITIONS);
    let req = request("printf ok", &cwd, env);
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(String::from_utf8_lossy(&out), "ok");
    assert!(!marker.exists(), "startup file must not run (bash dialect)");

    // For sh, even a hand-built prepared env carrying ENV cannot
    // trigger startup code: non-interactive sh does not read ENV.
    let sh = resolve_unix_shell(
        ShellSelection::Explicit("sh"),
        &[ (s("PATH"), s("/usr/bin:/bin")) ],
    )
    .expect("sh resolvable");
    let mut req = request("printf ok", &cwd, vec![
        (s("PATH"), s("/usr/bin:/bin")),
        (s("ENV"), s(&script.to_string_lossy())),
    ]);
    req.shell = sh;
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(String::from_utf8_lossy(&out), "ok");
    assert!(!marker.exists(), "ENV must not run under non-interactive sh");
}

#[test]
fn oversized_transport_and_invalid_input_fail_before_spawn_without_leaks() {
    let dir = gev_ai::temp::TestDir::new("se2a2-limits");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let marker = cwd.join("should-not-exist");

    // Oversized environment: many in-limit entries whose aggregate
    // exceeds transport capacity. The failure is SpawnFailed
    // (provably never ran — the side-effect marker proves it) and
    // the reason carries sizes, never env content.
    let mut env = base_env();
    for i in 0..80 {
        env.push((s(&format!("GEV_BIG_{i}")), s(&"x".repeat(64 * 1024))));
    }
    env.push((s("GEV_CANARY"), s("canary-secret-value")));
    let command = format!("printf ran > {}", marker.display());
    let req = request(&command, &cwd, env);
    let (result, _out) = capture(&req, ExecControl::new());
    match &result.outcome {
        ExecOutcome::SpawnFailed(reason) => {
            assert!(!reason.contains("canary-secret-value"), "reason leaks env content: {reason}");
            assert!(!reason.contains("GEV_CANARY"), "reason leaks env name: {reason}");
        }
        other => panic!("oversized env must be SpawnFailed, got {other:?}"),
    }
    assert!(!marker.exists(), "oversized request must never run");

    // Embedded NUL in the command refuses before spawn, content-free.
    let mut req = request("printf ran", &cwd, base_env());
    req.command = "printf a\0b CANARY".to_string();
    let err = spec_from_prepared(&req).expect_err("NUL command must refuse");
    assert!(err.contains("NUL"), "{err}");
    assert!(!err.contains("CANARY"), "{err}");

    // A command at the 128 KiB proposal ceiling but beyond the
    // per-string transport limit is a transport SpawnFailed —
    // the two bounds are distinct.
    let mut req = request("", &cwd, base_env());
    req.command = format!("printf {}", "a".repeat(128 * 1024));
    let (result, _out) = capture(&req, ExecControl::new());
    assert!(
        matches!(result.outcome, ExecOutcome::SpawnFailed(_)),
        "over-transport-limit command must be SpawnFailed, got {:?}",
        result.outcome
    );
}

#[test]
fn timeout_domain_and_pre_spawn_cancellation() {
    let dir = gev_ai::temp::TestDir::new("se2a2-timeout");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();

    // Over-ceiling and zero timeouts are refused at translation.
    let mut req = request("exit 0", &cwd, base_env());
    req.timeout = Duration::from_secs(MAX_SHELL_TIMEOUT_S + 1);
    assert!(spec_from_prepared(&req).is_err());
    req.timeout = Duration::ZERO;
    assert!(spec_from_prepared(&req).is_err());
    // The clamped ceiling value passes and keeps its clamp flag.
    req.timeout = Duration::from_secs(MAX_SHELL_TIMEOUT_S);
    req.timeout_clamped = true;
    let spec = spec_from_prepared(&req).unwrap();
    assert!(spec.timeout_clamped, "clamp metadata carried unchanged");

    // Pre-spawn cancellation: nothing runs.
    let marker = cwd.join("cancelled-ran");
    let command = format!("printf ran > {}", marker.display());
    let req = request(&command, &cwd, base_env());
    let control = ExecControl::new();
    control.cancel();
    let (result, _out) = capture(&req, control);
    assert_eq!(result.outcome, ExecOutcome::Cancelled);
    assert!(!marker.exists(), "cancelled-before-spawn request must not run");

    // A short prepared timeout still times out through the
    // supervisor (low-level behaviour unchanged).
    let mut req = request("sleep 5", &cwd, base_env());
    req.timeout = Duration::from_millis(300);
    let (result, _out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::TimedOut);
    assert_eq!(result.cleanup, CleanupStatus::Complete);
}

// ----------------------------------------------------------------
// Signal policy: isolated helper parent
// ----------------------------------------------------------------

/// Helper-parent body. Runs only when re-invoked by
/// `child_signal_state_is_sanitised_and_parent_state_preserved`
/// with `GEV_SE2A2_SIGNAL_HELPER=<mode>`; in a normal test run it
/// returns immediately.
#[test]
fn signal_helper_parent() {
    let Ok(mode) = std::env::var("GEV_SE2A2_SIGNAL_HELPER") else {
        return;
    };
    let dir = gev_ai::temp::TestDir::new("se2a2-signal-helper");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();

    unsafe {
        match mode.as_str() {
            "ignore" => {
                libc::signal(libc::SIGTERM, libc::SIG_IGN);
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            }
            "block" => {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, libc::SIGTERM);
                libc::sigaddset(&mut set, libc::SIGPIPE);
                assert_eq!(
                    libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()),
                    0
                );
            }
            other => panic!("unknown helper mode {other}"),
        }
    }

    // The child must observe sanitised state regardless of the
    // parent's mask/dispositions set above.
    #[cfg(target_os = "linux")]
    {
        let req = request(
            "grep -E '^(SigBlk|SigIgn):' /proc/self/status",
            &cwd,
            base_env(),
        );
        let (result, out) = capture(&req, ExecControl::new());
        assert_eq!(result.outcome, ExecOutcome::Exited(0), "mode {mode}");
        let text = String::from_utf8_lossy(&out).into_owned();
        let field = |name: &str| -> u64 {
            let line = text
                .lines()
                .find(|l| l.starts_with(name))
                .unwrap_or_else(|| panic!("missing {name} in:\n{text}"));
            u64::from_str_radix(line.split_whitespace().nth(1).unwrap(), 16).unwrap()
        };
        assert_eq!(field("SigBlk:"), 0, "child signal mask must be empty (mode {mode}):\n{text}");
        let ign = field("SigIgn:");
        assert_eq!(ign & (1u64 << (libc::SIGTERM as u64 - 1)), 0, "SIGTERM must not be ignored in child:\n{text}");
        assert_eq!(ign & (1u64 << (libc::SIGPIPE as u64 - 1)), 0, "SIGPIPE must not be ignored in child:\n{text}");
    }

    // Behavioural, portable: a SIGTERM the parent ignores/blocks
    // must terminate the child shell (default disposition, empty
    // mask), not be swallowed.
    let req = request("kill -TERM $$; printf survived", &cwd, base_env());
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(
        result.outcome,
        ExecOutcome::Signalled(libc::SIGTERM),
        "mode {mode}: child must die on SIGTERM, out: {}",
        String::from_utf8_lossy(&out)
    );

    // Parent state is preserved after the executions.
    unsafe {
        match mode.as_str() {
            "ignore" => {
                let mut old: libc::sigaction = std::mem::zeroed();
                assert_eq!(libc::sigaction(libc::SIGTERM, std::ptr::null(), &mut old), 0);
                assert_eq!(old.sa_sigaction, libc::SIG_IGN, "parent SIGTERM disposition changed");
            }
            "block" => {
                let mut current: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut current);
                assert_eq!(
                    libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut current),
                    0
                );
                assert_eq!(libc::sigismember(&current, libc::SIGTERM), 1, "parent mask changed");
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn child_signal_state_is_sanitised_and_parent_state_preserved() {
    // Guard against recursive re-invocation.
    if std::env::var_os("GEV_SE2A2_SIGNAL_HELPER").is_some() {
        return;
    }
    let exe = std::env::current_exe().expect("test binary path");
    for mode in ["ignore", "block"] {
        let output = std::process::Command::new(&exe)
            .args([
                "--exact",
                "signal_helper_parent",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("GEV_SE2A2_SIGNAL_HELPER", mode)
            .output()
            .expect("helper parent spawns");
        assert!(
            output.status.success(),
            "signal helper (mode {mode}) failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
