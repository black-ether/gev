//! SE2b.2 Windows shell resolution and transport tests.
//!
//! Deterministic resolution/environment/limit cases use isolated fixture
//! layouts. Native transport cases use the real Git Bash and PowerShell 7
//! installations through the accepted Windows supervisor and its shared
//! ownership registry.

use super::*;
use crate::exec::custody::ResourceState;
use crate::exec::windows::transport::{
    build_windows_environment_block, execute_prepared, prepare_shell_and_env,
    resolve_windows_shell, spec_from_prepared, PreparedShellEnv,
    ShellSelection, GIT_BASH_COMMAND_ENV, WINDOWS_COMMAND_LINE_MAX_UTF16,
    WINDOWS_ENV_BLOCK_MAX_UTF16,
};
use crate::exec::{
    build_child_environment, env_names_equal, CleanupStatus, DispatchId, ExecControl, ExecDialect,
    ExecOutcome, ExecutionId, PreparedExecRequest, ResolvedShell,
};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn write_pe(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, b"MZ\x90\x00fixture").unwrap();
}

fn fake_git_root(base: &Path, name: &str) -> PathBuf {
    let root = base.join(name);
    write_pe(&root.join("bin").join("bash.exe"));
    write_pe(&root.join("usr").join("bin").join("bash.exe"));
    write_pe(&root.join("cmd").join("git.exe"));
    root
}

fn fake_pwsh_dir(base: &Path, name: &str) -> (PathBuf, PathBuf) {
    let dir = base.join(name);
    let pwsh = dir.join("pwsh.exe");
    fs::create_dir_all(&dir).unwrap();
    fs::copy(resolve_native(ShellSelection::Explicit("pwsh")).executable, &pwsh).unwrap();
    (dir, pwsh)
}

fn path_env(path: &str) -> Vec<(OsString, OsString)> {
    vec![(OsString::from("PATH"), OsString::from(path))]
}

#[test]
fn empty_environment_has_both_terminators() {
    assert_eq!(build_windows_environment_block(&[]).unwrap(), [0, 0]);
}

#[test]
fn renamed_or_unversioned_pe_is_never_powershell7() {
    let dir = crate::temp::TestDir::new("se2b3-impostor");
    let path = dir.path().join("pwsh.exe");
    let env = path_env(dir.path().to_str().unwrap());
    let req = prepared_request(
        ResolvedShell {
            dialect: ExecDialect::PowerShell7,
            executable: path.clone(),
        },
        "exit 0",
        dir.path().to_owned(),
        env.clone(),
    );
    for fake in [None, Some("System32/WindowsPowerShell/v1.0/powershell.exe")] {
        if let Some(relative) = fake {
            fs::copy(
                PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(relative),
                &path,
            )
            .unwrap();
        } else {
            write_pe(&path);
        }
        for selection in [
            ShellSelection::Auto,
            ShellSelection::Explicit("pwsh"),
            ShellSelection::Explicit(path.to_str().unwrap()),
        ] {
            assert!(resolve_windows_shell(selection, &env).is_err());
        }
        assert!(spec_from_prepared(&req).is_err());
    }
}

fn env_value<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    env.iter()
        .find(|(key, _)| env_names_equal(key, OsStr::new(name)))
        .map(|(_, value)| value.as_os_str())
}

fn decode_env_block(block: &[u16]) -> Vec<String> {
    assert!(block.len() >= 2);
    assert_eq!(block[block.len() - 1], 0);
    assert_eq!(block[block.len() - 2], 0);
    if block.len() == 2 {
        return Vec::new();
    }
    block[..block.len() - 2]
        .split(|&unit| unit == 0)
        .map(|part| String::from_utf16(part).unwrap())
        .collect()
}

fn decode_command_line(line: &[u16]) -> String {
    assert_eq!(line.last(), Some(&0));
    String::from_utf16(&line[..line.len() - 1]).unwrap()
}

// ---- Deterministic resolution tests ----

#[test]
fn resolver_precedence_explicit_names_paths_and_refusals() {
    let dir = crate::temp::TestDir::new("se2b2-resolve-precedence");
    let root_a = fake_git_root(dir.path(), "GitA");
    let root_b = fake_git_root(dir.path(), "GitB");
    let (pwsh_dir, pwsh) = fake_pwsh_dir(dir.path(), "PowerShell7");
    let bash_a = root_a.join("bin").join("bash.exe");
    let bash_b = root_b.join("bin").join("bash.exe");
    let env = path_env(&format!(
        "{};{};{}",
        root_a.join("bin").display(),
        root_b.join("bin").display(),
        pwsh_dir.display()
    ));

    // Automatic discovery prefers verified native Git Bash and preserves
    // the first verified PATH candidate.
    let auto = resolve_windows_shell(ShellSelection::Auto, &env).unwrap();
    assert_eq!(auto.dialect, ExecDialect::Bash);
    assert_eq!(auto.executable, bash_a);

    // Explicit supported selection takes precedence over discovery.
    let explicit_pwsh = resolve_windows_shell(ShellSelection::Explicit("pwsh"), &env).unwrap();
    assert_eq!(explicit_pwsh.dialect, ExecDialect::PowerShell7);
    assert_eq!(explicit_pwsh.executable, pwsh);
    let explicit_pwsh2 =
        resolve_windows_shell(ShellSelection::Explicit("PowerShell7"), &env).unwrap();
    assert_eq!(explicit_pwsh2, explicit_pwsh);

    // Explicit absolute paths are honoured exactly.
    let explicit_bash =
        resolve_windows_shell(ShellSelection::Explicit(bash_b.to_str().unwrap()), &env).unwrap();
    assert_eq!(explicit_bash.dialect, ExecDialect::Bash);
    assert_eq!(explicit_bash.executable, bash_b);
    let explicit_pwsh_path =
        resolve_windows_shell(ShellSelection::Explicit(pwsh.to_str().unwrap()), &env).unwrap();
    assert_eq!(explicit_pwsh_path.dialect, ExecDialect::PowerShell7);
    assert_eq!(explicit_pwsh_path.executable, pwsh);

    // Explicit unsupported shells and 5.1 refuse, never substitute.
    for name in ["sh", "sh.exe"] {
        let err = resolve_windows_shell(ShellSelection::Explicit(name), &env)
            .expect_err("explicit sh must refuse");
        assert!(err.contains("sh") && err.contains("refus"), "{name}: {err}");
    }
    for name in [
        "powershell",
        "powershell.exe",
        "powershell5.1",
        "powershell51",
        "windows-powershell",
    ] {
        let err = resolve_windows_shell(ShellSelection::Explicit(name), &env)
            .expect_err("5.1 must refuse");
        assert!(
            err.contains("generation-only") && err.contains("defer"),
            "{name}: {err}"
        );
    }
    for name in ["cmd", "cmd.exe", "zsh", "fish", "pwsh-missing", ""] {
        assert!(resolve_windows_shell(ShellSelection::Explicit(name), &env).is_err());
    }
    assert!(resolve_windows_shell(ShellSelection::Explicit("bin/bash"), &env).is_err());
    assert!(resolve_windows_shell(ShellSelection::Explicit(".\\bash.exe"), &env).is_err());
    assert!(resolve_windows_shell(ShellSelection::Explicit("C:relative"), &env).is_err());

    // Explicit unsupported absolute path / 5.1 executable path refuses.
    let sh = dir.path().join("sh.exe");
    write_pe(&sh);
    assert!(
        resolve_windows_shell(ShellSelection::Explicit(sh.to_str().unwrap()), &env)
            .err()
            .unwrap()
            .contains("sh")
    );
    let old_ps = dir.path().join("powershell.exe");
    write_pe(&old_ps);
    let err = resolve_windows_shell(ShellSelection::Explicit(old_ps.to_str().unwrap()), &env)
        .unwrap_err();
    assert!(
        err.contains("generation-only") && err.contains("defer"),
        "{err}"
    );
    let cmd = dir.path().join("cmd.exe");
    write_pe(&cmd);
    assert!(resolve_windows_shell(ShellSelection::Explicit(cmd.to_str().unwrap()), &env).is_err());

    // Explicit pwsh with no pwsh in PATH refuses rather than falling back
    // to the available Git Bash.
    let no_pwsh = path_env(&root_a.join("bin").display().to_string());
    assert!(resolve_windows_shell(ShellSelection::Explicit("pwsh"), &no_pwsh).is_err());
}

#[test]
fn resolver_path_ordering_skips_wsl_arbitrary_and_empty_relative_entries() {
    let dir = crate::temp::TestDir::new("se2b2-resolve-path");
    let arbitrary = dir.path().join("arbitrary");
    write_pe(&arbitrary.join("bash.exe"));
    let wsl_root = dir.path().join("System32").join("Git");
    write_pe(&wsl_root.join("bin").join("bash.exe"));
    write_pe(&wsl_root.join("usr").join("bin").join("bash.exe"));
    write_pe(&wsl_root.join("cmd").join("git.exe"));
    let good = fake_git_root(dir.path(), "GoodGit");
    let good_bash = good.join("bin").join("bash.exe");
    let path = format!(
        ";relative/entry;.\\bin;{};{};{}",
        arbitrary.display(),
        wsl_root.join("bin").display(),
        good.join("bin").display()
    );
    // Mixed-case environment name is resolved case-insensitively.
    let env = vec![(OsString::from("Path"), OsString::from(path))];
    let resolved = resolve_windows_shell(ShellSelection::Auto, &env).unwrap();
    assert_eq!(resolved.dialect, ExecDialect::Bash);
    assert_eq!(resolved.executable, good_bash);

    // WSL launchers in System32/Sysnative/WindowsApps are never selected
    // automatically and are refused explicitly.
    for component in ["System32", "Sysnative", "WindowsApps"] {
        let root = dir.path().join(component).join("Git");
        write_pe(&root.join("bin").join("bash.exe"));
        write_pe(&root.join("usr").join("bin").join("bash.exe"));
        write_pe(&root.join("cmd").join("git.exe"));
        let env = path_env(&root.join("bin").display().to_string());
        assert!(
            resolve_windows_shell(ShellSelection::Auto, &env).is_err(),
            "{component} WSL path must not be auto-selected"
        );
        let err = resolve_windows_shell(
            ShellSelection::Explicit(root.join("bin").join("bash.exe").to_str().unwrap()),
            &env,
        )
        .unwrap_err();
        assert!(err.contains("WSL") && err.contains("unsupported"), "{err}");
    }

    // Arbitrary bash.exe is not treated as native Git Bash.
    let env = path_env(&arbitrary.display().to_string());
    assert!(resolve_windows_shell(ShellSelection::Auto, &env).is_err());
    let err = resolve_windows_shell(
        ShellSelection::Explicit(arbitrary.join("bash.exe").to_str().unwrap()),
        &env,
    )
    .unwrap_err();
    assert!(err.contains("verified native Git Bash"), "{err}");

    // No Git Bash: automatic discovery falls back to PowerShell 7.
    let (pwsh_dir, pwsh) = fake_pwsh_dir(dir.path(), "pwsh");
    let env = path_env(&format!(
        "{};{}",
        dir.path().join("System32").display(),
        pwsh_dir.display()
    ));
    let resolved = resolve_windows_shell(ShellSelection::Auto, &env).unwrap();
    assert_eq!(resolved.dialect, ExecDialect::PowerShell7);
    assert_eq!(resolved.executable, pwsh);

    // PowerShell 5.1 is never an automatic substitute for pwsh 7.
    let legacy = dir.path().join("WindowsPowerShell").join("v1.0");
    write_pe(&legacy.join("powershell.exe"));
    let env = path_env(&legacy.display().to_string());
    assert!(resolve_windows_shell(ShellSelection::Auto, &env).is_err());
    // The process environment is not consulted: an empty supplied env
    // refuses even though this host has real shells installed.
    assert!(resolve_windows_shell(ShellSelection::Auto, &[]).is_err());
    assert!(resolve_windows_shell(ShellSelection::Explicit("bash"), &[]).is_err());
}

#[test]
fn resolver_known_git_roots_layout_verification_and_path_cmd_discovery() {
    let dir = crate::temp::TestDir::new("se2b2-resolve-roots");
    let program_files = dir.path().join("ProgramFiles");
    let root = program_files.join("Git");
    write_pe(&root.join("bin").join("bash.exe"));
    write_pe(&root.join("usr").join("bin").join("bash.exe"));
    write_pe(&root.join("cmd").join("git.exe"));
    let launcher = root.join("bin").join("bash.exe");

    // Known root from supplied ProgramFiles with no PATH.
    let env = vec![(
        OsString::from("ProgramFiles"),
        program_files.as_os_str().to_os_string(),
    )];
    let resolved = resolve_windows_shell(ShellSelection::Auto, &env).unwrap();
    assert_eq!(resolved.dialect, ExecDialect::Bash);
    assert_eq!(resolved.executable, launcher);

    // LOCALAPPDATA\Programs\Git layout.
    let local = dir.path().join("LocalAppData");
    let local_root = local.join("Programs").join("Git");
    write_pe(&local_root.join("bin").join("bash.exe"));
    write_pe(&local_root.join("usr").join("bin").join("bash.exe"));
    write_pe(&local_root.join("cmd").join("git.exe"));
    let env = vec![(
        OsString::from("LOCALAPPDATA"),
        local.as_os_str().to_os_string(),
    )];
    let resolved = resolve_windows_shell(ShellSelection::Auto, &env).unwrap();
    assert_eq!(resolved.executable, local_root.join("bin").join("bash.exe"));

    // PATH containing Git's cmd\git.exe derives and verifies the launcher.
    let env = path_env(&root.join("cmd").display().to_string());
    let resolved = resolve_windows_shell(ShellSelection::Auto, &env).unwrap();
    assert_eq!(resolved.executable, launcher);

    // Raw usr\bin\bash.exe is Git's shell path, not the selected launcher.
    let env = path_env(&root.join("usr").join("bin").display().to_string());
    assert!(resolve_windows_shell(ShellSelection::Auto, &env).is_err());
    let err = resolve_windows_shell(
        ShellSelection::Explicit(
            root.join("usr")
                .join("bin")
                .join("bash.exe")
                .to_str()
                .unwrap(),
        ),
        &env,
    )
    .unwrap_err();
    assert!(err.contains("verified native Git Bash"), "{err}");

    // Layout or executable verification failure rejects the candidate.
    let missing = dir.path().join("Missing");
    write_pe(&missing.join("bin").join("bash.exe"));
    write_pe(&missing.join("usr").join("bin").join("bash.exe"));
    write_pe(&missing.join("cmd").join("git.exe"));
    fs::remove_file(missing.join("cmd").join("git.exe")).unwrap();
    let env = path_env(&missing.join("bin").display().to_string());
    assert!(resolve_windows_shell(ShellSelection::Auto, &env).is_err());

    let text = dir.path().join("Text");
    fs::create_dir_all(text.join("bin")).unwrap();
    fs::create_dir_all(text.join("usr").join("bin")).unwrap();
    fs::create_dir_all(text.join("cmd")).unwrap();
    fs::write(text.join("bin").join("bash.exe"), b"not a PE").unwrap();
    fs::write(text.join("usr").join("bin").join("bash.exe"), b"MZx").unwrap();
    fs::write(text.join("cmd").join("git.exe"), b"MZx").unwrap();
    let env = path_env(&text.join("bin").display().to_string());
    assert!(resolve_windows_shell(ShellSelection::Auto, &env).is_err());

    let fake_pwsh = dir.path().join("fake-pwsh").join("pwsh.exe");
    fs::create_dir_all(fake_pwsh.parent().unwrap()).unwrap();
    fs::write(&fake_pwsh, b"not a PE").unwrap();
    let env = path_env(&dir.path().join("fake-pwsh").display().to_string());
    assert!(resolve_windows_shell(ShellSelection::Auto, &env).is_err());
    assert!(resolve_windows_shell(ShellSelection::Explicit("pwsh"), &env).is_err());
}

#[test]
fn prepare_shell_and_env_applies_windows_policy_and_resolves_prepared_path() {
    let dir = crate::temp::TestDir::new("se2b2-prepare-env");
    let root = fake_git_root(dir.path(), "Git");
    let bin = root.join("bin");
    let source = vec![
        (OsString::from("Path"), bin.as_os_str().to_os_string()),
        (OsString::from("KEEP_ME"), OsString::from("visible")),
        (OsString::from("PYTHONHOME"), OsString::from("pyhome")),
        (OsString::from("VIRTUAL_ENV"), OsString::from("venv")),
        (OsString::from("CONDA_PREFIX"), OsString::from("conda")),
        (OsString::from("TOOL_VAR"), OsString::from("tool")),
        (OsString::from("BASH_ENV"), OsString::from("evil.sh")),
        (OsString::from("ENV"), OsString::from("evil2.sh")),
        (OsString::from("SHELLOPTS"), OsString::from("xtrace")),
        (OsString::from("BASHOPTS"), OsString::from("x")),
        (OsString::from("CDPATH"), OsString::from("x")),
        (OsString::from("PROMPT_COMMAND"), OsString::from("x")),
        (OsString::from("PS4"), OsString::from("x")),
        (OsString::from("BASH_XTRACEFD"), OsString::from("2")),
        (OsString::from("GEV_TMP_DIR"), OsString::from("x")),
        (OsString::from("GEV_AI_LOG_DIR"), OsString::from("x")),
        (
            OsString::from("GEV_INTERNAL_SHELL_COMMAND"),
            OsString::from("echo hijack"),
        ),
        (
            OsString::from("BASH_FUNC_evil%%"),
            OsString::from("() { :; }"),
        ),
        (
            OsString::from("SYNTHETIC_API_KEY"),
            OsString::from("secret"),
        ),
    ];
    let additions = [
        ("GIT_PAGER", "cat"),
        ("BASH_ENV", "evil-addition.sh"),
        ("GEV_INTERNAL_SHELL_COMMAND", "echo addition-hijack"),
        ("SYNTHETIC_API_KEY", "restored"),
        ("ADDED_OK", "yes"),
    ];
    let prepared: PreparedShellEnv = prepare_shell_and_env(
        ShellSelection::Explicit("bash"),
        &source,
        &[OsString::from("SYNTHETIC_API_KEY")],
        &additions,
    )
    .unwrap();
    assert_eq!(prepared.shell.dialect, ExecDialect::Bash);
    assert_eq!(prepared.shell.executable, bin.join("bash.exe"));
    for (name, value) in [
        ("KEEP_ME", "visible"),
        ("PYTHONHOME", "pyhome"),
        ("VIRTUAL_ENV", "venv"),
        ("CONDA_PREFIX", "conda"),
        ("TOOL_VAR", "tool"),
    ] {
        assert_eq!(
            env_value(&prepared.env, name),
            Some(OsStr::new(value)),
            "{name}"
        );
    }
    assert_eq!(env_value(&prepared.env, "Path"), Some(bin.as_os_str()));
    assert_eq!(
        env_value(&prepared.env, "ADDED_OK"),
        Some(OsStr::new("yes"))
    );
    assert_eq!(
        env_value(&prepared.env, "GIT_PAGER"),
        Some(OsStr::new("cat"))
    );
    for excluded in [
        "BASH_ENV",
        "ENV",
        "SHELLOPTS",
        "BASHOPTS",
        "CDPATH",
        "PROMPT_COMMAND",
        "PS4",
        "BASH_XTRACEFD",
        "GEV_TMP_DIR",
        "GEV_AI_LOG_DIR",
        GIT_BASH_COMMAND_ENV,
        "BASH_FUNC_evil%%",
        "SYNTHETIC_API_KEY",
    ] {
        assert_eq!(
            env_value(&prepared.env, excluded),
            None,
            "{excluded} must be excluded from prepared env"
        );
    }

    // Mixed-case source/additions/credential comparison is
    // case-insensitive under Windows rules through the shared policy.
    let mixed = build_child_environment(
        &[
            (
                OsString::from("synthetic_api_key"),
                OsString::from("secret"),
            ),
            (OsString::from("KEEP"), OsString::from("1")),
        ],
        &[OsString::from("SYNTHETIC_API_KEY")],
        &[
            ("Synthetic_Api_Key", "restored"),
            ("gev_internal_shell_command", "restored-private"),
            ("KEEP_2", "2"),
        ],
    );
    assert_eq!(env_value(&mixed, "synthetic_api_key"), None);
    assert_eq!(env_value(&mixed, GIT_BASH_COMMAND_ENV), None);
    assert_eq!(env_value(&mixed, "KEEP_2"), Some(OsStr::new("2")));
}

#[test]
fn transport_spec_powershell_args_encoding_and_private_variable_isolation() {
    let dir = crate::temp::TestDir::new("se2b2-pwsh-spec");
    let (_, pwsh) = fake_pwsh_dir(dir.path(), "pwsh");
    let work = dir.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let command = "Write-Output 'ok'; exit 0";
    let env = vec![
        (
            OsString::from("Path"),
            OsString::from(r"C:\Windows\System32"),
        ),
        (
            OsString::from("gev_internal_shell_command"),
            OsString::from("echo HIJACK"),
        ),
    ];
    let req = PreparedExecRequest {
        execution_id: ExecutionId(9),
        dispatch_id: DispatchId::mint(),
        command: command.to_string(),
        shell: ResolvedShell {
            dialect: ExecDialect::PowerShell7,
            executable: pwsh,
        },
        cwd: work,
        env,
        timeout: Duration::from_secs(30),
        timeout_clamped: true,
        output_limits: Default::default(),
        redaction: Default::default(),
    };
    let spec = spec_from_prepared(&req).unwrap();
    assert_eq!(spec.execution_id, ExecutionId(9));
    assert!(spec.timeout_clamped);
    let line = decode_command_line(&spec.command_line);
    assert!(
        line.contains(" -NoLogo -NoProfile -NonInteractive -EncodedCommand "),
        "{line}"
    );
    assert!(!line.contains("-ExecutionPolicy"), "{line}");
    assert!(
        !line.contains(command),
        "source must be encoded, not raw: {line}"
    );
    // Base64 of UTF-16LE preamble + newline + "Write-Output 'ok'; exit 0".
    assert_eq!(
        line.rsplit(' ').next(),
        Some(
            "WwBDAG8AbgBzAG8AbABlAF0AOgA6AE8AdQB0AHAAdQB0AEUAbgBjAG8AZABpAG4AZwAgAD0AIABbAFMAeQBzAHQAZQBtAC4AVABlAHgAdAAuAFUAVABGADgARQBuAGMAbwBkAGkAbgBnAF0AOgA6AG4AZQB3ACgAJABmAGEAbABzAGUAKQAKAFcAcgBpAHQAZQAtAE8AdQB0AHAAdQB0ACAAJwBvAGsAJwA7ACAAZQB4AGkAdAAgADAA"
        ),
        "{line}"
    );
    let env_entries = decode_env_block(&spec.environment_block);
    assert!(!env_entries.iter().any(|e| e
        .to_ascii_uppercase()
        .starts_with("GEV_INTERNAL_SHELL_COMMAND=")));
    assert!(env_entries
        .iter()
        .any(|e| e.eq_ignore_ascii_case("Path=C:\\Windows\\System32")));

    // Reject PowerShell 5.1 and non-native pinned executable names.
    let old = PreparedExecRequest {
        shell: ResolvedShell {
            dialect: ExecDialect::PowerShell7,
            executable: dir.path().join("powershell.exe"),
        },
        ..req.clone()
    };
    write_pe(&old.shell.executable);
    assert!(spec_from_prepared(&old)
        .err()
        .unwrap()
        .contains("generation-only"));
    let text_exe = PreparedExecRequest {
        shell: ResolvedShell {
            dialect: ExecDialect::PowerShell7,
            executable: dir.path().join("pwsh.exe"),
        },
        ..req
    };
    fs::write(&text_exe.shell.executable, b"text").unwrap();
    assert!(spec_from_prepared(&text_exe).is_err());
}

#[test]
fn transport_spec_rejects_wsl_and_unverified_pinned_shells() {
    let dir = crate::temp::TestDir::new("se2b2-pinned");
    let work = dir.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let base_req = |executable: PathBuf| PreparedExecRequest {
        execution_id: ExecutionId(3),
        dispatch_id: DispatchId::mint(),
        command: "true".to_string(),
        shell: ResolvedShell {
            dialect: ExecDialect::Bash,
            executable,
        },
        cwd: work.clone(),
        env: vec![(
            OsString::from("PATH"),
            OsString::from(r"C:\Windows\System32"),
        )],
        timeout: Duration::from_secs(30),
        timeout_clamped: false,
        output_limits: Default::default(),
        redaction: Default::default(),
    };

    let wsl = dir.path().join("System32").join("bash.exe");
    write_pe(&wsl);
    let err = spec_from_prepared(&base_req(wsl)).err().unwrap();
    assert!(err.contains("WSL"), "{err}");
    let arbitrary = dir.path().join("bash.exe");
    write_pe(&arbitrary);
    let err = spec_from_prepared(&base_req(arbitrary)).err().unwrap();
    assert!(err.contains("verified native Git Bash"), "{err}");
    let sh_req = PreparedExecRequest {
        shell: ResolvedShell {
            dialect: ExecDialect::Sh,
            executable: dir.path().join("sh.exe"),
        },
        ..base_req(dir.path().join("bash.exe"))
    };
    assert!(spec_from_prepared(&sh_req).is_err());

    // Invalid/duplicate environment entries are dropped and preparation
    // continues with the remaining entries.
    let bad_env = vec![
        (OsString::from("Path"), OsString::from("one")),
        (OsString::from("PATH"), OsString::from("two")),
        (OsString::from(""), OsString::from("drop")),
    ];
    let block = build_windows_environment_block(&bad_env).unwrap();
    let env_entries = decode_env_block(&block);
    assert_eq!(env_entries, vec!["PATH=two".to_string()]);
    // Removing the pinned executable or cwd after resolution refuses
    // without re-resolving or substituting another shell.
    let root = fake_git_root(dir.path(), "RemovedGit");
    let resolved = resolve_windows_shell(
        ShellSelection::Auto,
        &path_env(&root.join("bin").display().to_string()),
    )
    .unwrap();
    let pinned = PreparedExecRequest {
        shell: resolved,
        ..base_req(root.join("bin").join("bash.exe"))
    };
    assert!(spec_from_prepared(&pinned).is_ok());
    fs::remove_file(root.join("bin").join("bash.exe")).unwrap();
    assert!(spec_from_prepared(&pinned).is_err());
    let other_root = fake_git_root(dir.path(), "CwdGit");
    let missing_work = dir.path().join("removed-work");
    fs::create_dir_all(&missing_work).unwrap();
    let pinned_cwd = PreparedExecRequest {
        cwd: missing_work.clone(),
        shell: ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: other_root.join("bin").join("bash.exe"),
        },
        ..base_req(other_root.join("bin").join("bash.exe"))
    };
    assert!(spec_from_prepared(&pinned_cwd).is_ok());
    fs::remove_dir(&missing_work).unwrap();
    assert!(spec_from_prepared(&pinned_cwd).is_ok());
    let env_secret = PreparedExecRequest {
        env: vec![(OsString::from("X"), OsString::from("secret\0value"))],
        ..base_req(dir.path().join("bash.exe"))
    };
    let err = spec_from_prepared(&env_secret).err().unwrap();
    assert!(!err.contains("secret"), "{err}");
}

// ---- Native transport tests ----

fn host_env() -> Vec<(OsString, OsString)> {
    std::env::vars_os().collect()
}

fn resolve_native(selection: ShellSelection<'_>) -> ResolvedShell {
    resolve_windows_shell(selection, &host_env())
        .unwrap_or_else(|reason| panic!("native shell resolution failed: {reason}"))
}

fn base_env(extras: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    let system_root =
        std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let mut env = vec![
        (OsString::from("SystemRoot"), system_root),
        (
            OsString::from("PATH"),
            OsString::from(r"C:\Windows\System32"),
        ),
    ];
    for (name, value) in extras {
        env.push((OsString::from(*name), OsString::from(*value)));
    }
    env
}

fn prepared_request(
    shell: ResolvedShell,
    command: &str,
    cwd: PathBuf,
    env: Vec<(OsString, OsString)>,
) -> PreparedExecRequest {
    let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    PreparedExecRequest {
        execution_id: ExecutionId(id),
        dispatch_id: DispatchId::mint(),
        command: command.to_string(),
        shell,
        cwd,
        env,
        timeout: Duration::from_secs(10),
        timeout_clamped: false,
        output_limits: Default::default(),
        redaction: Default::default(),
    }
}

fn execute(
    req: &PreparedExecRequest,
    dispatch: DispatchId,
    control: ExecControl,
) -> (WindowsOwnershipRegistry, ExecResult) {
    let registry = WindowsOwnershipRegistry::fixture();
    let result = execute_prepared(&registry, dispatch, req, control);
    (registry, result)
}

fn workspace(name: &str) -> PathBuf {
    let path = temp_dir("transport").join(name);
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn native_git_bash_command_fidelity_unicode_multiline_and_exit_codes() {
    let _fixture = fixture_guard();
    let shell = resolve_native(ShellSelection::Explicit("bash"));
    assert_eq!(shell.dialect, ExecDialect::Bash);
    let cwd = workspace("git bash space 世界");
    let command = r#"a='dq:"inner"'
b="sq:'inner'"
c='$UNSET_LITERAL'
d=`printf bt`
e=$((6*7))
printf '%s|' "$a" "$b" "$c" "$d" "$e"
printf '%s|' '世界 héllo' '  spaced  '
printf '%s' 'line1
line2'"#;
    let req = prepared_request(shell.clone(), command, cwd.clone(), base_env(&[]));
    let dispatch = req.dispatch_id;
    let (registry, result) = execute(&req, dispatch, ExecControl::new());
    assert_eq!(
        result.outcome,
        ExecOutcome::Exited(0),
        "{:?}",
        result.outcome
    );
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert_eq!(
        result.output.text,
        "dq:\"inner\"|sq:'inner'|$UNSET_LITERAL|bt|42|世界 héllo|  spaced  |line1\nline2"
    );
    assert!(result.stream.as_ref().is_some_and(|s| s.complete));
    assert_eq!(registry.status_for_dispatch(dispatch).unwrap().attempts, 1);

    // Leading '-'/'+' commands are user source, not invocation options:
    // eval tries them as command names (127), not bash options (0).
    for leading in ["-n", "+x"] {
        let req = prepared_request(shell.clone(), leading, cwd.clone(), base_env(&[]));
        let dispatch = req.dispatch_id;
        let (_, result) = execute(&req, dispatch, ExecControl::new());
        assert_eq!(result.outcome, ExecOutcome::Exited(127), "{leading}");
        assert_eq!(result.cleanup, CleanupStatus::Complete);
    }

    // Native exit codes (including 124/130) are Exited, never Unix signals.
    for code in [0, 7, 124, 130] {
        let req = prepared_request(
            shell.clone(),
            &format!("printf code; exit {code}"),
            cwd.clone(),
            base_env(&[]),
        );
        let dispatch = req.dispatch_id;
        let (_, result) = execute(&req, dispatch, ExecControl::new());
        assert_eq!(result.outcome, ExecOutcome::Exited(code), "{code}");
        assert_eq!(result.cleanup, CleanupStatus::Complete);
        assert_eq!(result.output.text, "code");
    }
}

#[test]
fn native_git_bash_runner_matches_direct_bash_semantics() {
    let _fixture = fixture_guard();
    let shell = resolve_native(ShellSelection::Explicit("bash"));
    assert_eq!(shell.dialect, ExecDialect::Bash);
    let cwd = workspace("git-bash-runner-equivalence");
    let cases: [(&str, i32, &str); 9] = [
        // A function named exit defined by user source must not shadow the
        // runner's status path when the evaluated command fails.
        ("exit() { echo shadowed; }; false", 1, ""),
        ("printf ok", 0, "ok"),
        ("printf before; false", 1, "before"),
        ("printf bye; exit 7", 7, "bye"),
        (r#"printf pre; exec "$BASH" -c 'exit 9'"#, 9, "pre"),
        ("trap 'echo trapped' EXIT; false", 1, "trapped\n"),
        ("trap 'echo trapped; exit 3' EXIT; false", 3, "trapped\n"),
        ("set -e; false; echo after", 1, ""),
        ("printf 'one\n'\nprintf 'two\n'\nfalse", 1, "one\ntwo\n"),
    ];
    for (command, expected_code, expected_text) in cases {
        let direct = std::process::Command::new(&shell.executable)
            .args(["--noprofile", "--norc", "-c", command])
            .current_dir(&cwd)
            .env_clear()
            .envs(base_env(&[]))
            .output()
            .expect("direct bash invocation");
        let direct_code = direct.status.code().expect("direct bash exit code");
        let direct_text = String::from_utf8(direct.stdout).expect("direct bash UTF-8");
        assert_eq!(direct_code, expected_code, "direct bash: {command}");
        assert_eq!(direct_text, expected_text, "direct bash: {command}");

        let req = prepared_request(shell.clone(), command, cwd.clone(), base_env(&[]));
        let dispatch = req.dispatch_id;
        let (_, result) = execute(&req, dispatch, ExecControl::new());
        assert_eq!(
            result.outcome,
            ExecOutcome::Exited(direct_code),
            "transport outcome differs from direct bash for: {command}; output: {:?}",
            result.output.text
        );
        assert_eq!(result.cleanup, CleanupStatus::Complete, "{command}");
        assert_eq!(
            result.output.text, direct_text,
            "transport output differs from direct bash for: {command}"
        );
    }
}

#[test]
fn native_git_bash_environment_isolation_credentials_and_private_variable() {
    let _fixture = fixture_guard();
    let shell = resolve_native(ShellSelection::Explicit("bash"));
    let cwd = workspace("git-bash-env");
    let marker = cwd.join("bash_env_marker");
    let script = cwd.join("evil.sh");
    fs::write(&script, format!("echo ran > '{}'\n", marker.display())).unwrap();

    // Build the prepared environment through the shared policy, then
    // deliberately try to smuggle a prepared private-variable value to
    // verify transport removal/injection precedence. Supply an explicit
    // Windows temp directory so Git for Windows' MSYS2 runtime does not
    // fall back to mounting SystemRoot over /tmp and remap System32.
    let temp = std::env::temp_dir();
    let temp = temp.to_str().unwrap();
    let mut prepared_env = build_child_environment(
        &base_env(&[
            ("TEMP", temp),
            ("TMP", temp),
            ("KEEP_ME", "visible"),
            ("HOME", "/prepared-home"),
            ("SYNTHETIC_API_KEY", "secret-value"),
            ("BASH_ENV", script.to_str().unwrap()),
            ("ENV", script.to_str().unwrap()),
            ("SHELLOPTS", "xtrace"),
            ("BASHOPTS", "x"),
            ("CDPATH", "x"),
            ("PROMPT_COMMAND", "true"),
            ("PS4", "+ "),
            ("BASH_XTRACEFD", "2"),
            ("GEV_TMP_DIR", "x"),
            ("GEV_AI_LOG_DIR", "x"),
            ("GEV_INTERNAL_SHELL_COMMAND", "printf HIJACKED"),
            ("BASH_FUNC_evil%%", "() { printf FUNC_HIJACK; }"),
        ]),
        &[OsString::from("SYNTHETIC_API_KEY")],
        &[
            ("GIT_PAGER", "cat"),
            ("BASH_ENV", script.to_str().unwrap()),
            ("GEV_INTERNAL_SHELL_COMMAND", "printf ADDITION_HIJACKED"),
            ("SYNTHETIC_API_KEY", "restored"),
            ("ADDED_OK", "yes"),
        ],
    );
    prepared_env.push((
        OsString::from("gev_internal_shell_command"),
        OsString::from("printf PREPARED_HIJACKED"),
    ));
    let command = r#"printf 'keep=%s\n' "${KEEP_ME-unset}"
printf 'added=%s\n' "${ADDED_OK-unset}"
printf 'pager=%s\n' "${GIT_PAGER-unset}"
printf 'private=%s\n' "${GEV_INTERNAL_SHELL_COMMAND-unset}"
printf 'secret=%s\n' "${SYNTHETIC_API_KEY-unset}"
printf 'bash_env=%s\n' "${BASH_ENV-unset}"
printf 'func=%s\n' "$(type -t evil 2>/dev/null || true)"
env | sort"#;
    let req = prepared_request(shell, command, cwd.clone(), prepared_env);
    let dispatch = req.dispatch_id;
    use crate::exec::{NullSink, ShellExecutor, WindowsShellExecutor};
    let executor = WindowsShellExecutor::new();
    let result = executor.execute(req, ExecControl::new(), Arc::new(NullSink));
    let report = executor.custody_status_for_dispatch(dispatch).unwrap();
    assert_eq!(report.phase, CustodyPhase::Reclaimed);
    executor.acknowledge_custody(report.custody_id);
    assert_eq!(
        result.outcome,
        ExecOutcome::Exited(0),
        "{:?}",
        result.outcome
    );
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    let text = &result.output.text;
    // Git for Windows derives these entries after CreateProcessW. It
    // preserves an explicit HOME and adds Git tools ahead of System32.
    let value = |name: &str| text.lines().find_map(|line| line.strip_prefix(name)).unwrap();
    assert_eq!(value("HOME="), "/prepared-home");
    assert!(!value("MSYSTEM=").is_empty());
    assert!(!value("EXEPATH=").is_empty());
    let path = value("PATH=").to_ascii_lowercase();
    assert!(path.find("/usr/bin").unwrap() < path.find("/windows/system32").unwrap());
    for expected in [
        "keep=visible",
        "added=yes",
        "pager=cat",
        "private=unset",
        "secret=unset",
        "bash_env=unset",
        "func=",
    ] {
        assert!(
            text.lines().any(|line| line == expected),
            "{expected} missing:\n{text}"
        );
    }
    assert!(!text.contains("HIJACK"), "private variable hijack:\n{text}");
    assert!(!text.contains("secret-value"), "{text}");
    assert!(!text.contains("SYNTHETIC_API_KEY="), "{text}");
    assert!(!text.contains("BASH_ENV="), "{text}");
    assert!(!text.contains("GEV_AI_LOG_DIR="), "{text}");
    assert!(!text.contains("GEV_INTERNAL_SHELL_COMMAND="), "{text}");
    assert!(!text.contains("BASH_FUNC_evil"), "{text}");
    assert!(!marker.exists(), "BASH_ENV startup script ran");
    // An unrelated ambient process variable was not implicitly inherited.
    if std::env::var_os("PROCESSOR_ARCHITECTURE").is_some() {
        assert!(!text.contains("PROCESSOR_ARCHITECTURE="), "{text}");
    }
}

#[test]
fn native_git_bash_long_command_beyond_argv_truncation() {
    let _fixture = fixture_guard();
    let shell = resolve_native(ShellSelection::Explicit("bash"));
    let cwd = workspace("git-bash-long");
    let payload = "x".repeat(16 * 1024);
    let command = format!("printf '%s' '{payload}'");
    assert!(command.len() > 8 * 1024);
    let req = prepared_request(shell, &command, cwd, base_env(&[]));
    let dispatch = req.dispatch_id;
    let (_, result) = execute(&req, dispatch, ExecControl::new());
    assert_eq!(
        result.outcome,
        ExecOutcome::Exited(0),
        "{:?}",
        result.outcome
    );
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert_eq!(result.output.raw_bytes_observed, payload.len());
    assert_eq!(result.output.text, payload);
}

#[test]
fn native_powershell7_fidelity_unicode_multiline_and_utf8_output() {
    let _fixture = fixture_guard();
    let shell = resolve_native(ShellSelection::Explicit("pwsh"));
    assert_eq!(shell.dialect, ExecDialect::PowerShell7);
    let cwd = workspace("pwsh space 世界");
    let command = r#"$a = 'double "quote"'
$b = "single 'quote'"
$c = '$dollar `backtick`'
$x = 6 * 7
$d = "line1`nline2"
[Console]::Out.Write($a + '|' + $b + '|' + $c + '|世界 héllo|' + $d + '|' + $x)"#;
    let req = prepared_request(shell.clone(), command, cwd.clone(), base_env(&[]));
    let dispatch = req.dispatch_id;
    let (_, result) = execute(&req, dispatch, ExecControl::new());
    assert_eq!(
        result.outcome,
        ExecOutcome::Exited(0),
        "{:?}",
        result.outcome
    );
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    let expected = "double \"quote\"|single 'quote'|$dollar `backtick`|世界 héllo|line1\nline2|42";
    assert_eq!(result.output.text, expected);
    assert_eq!(result.output.raw_bytes_observed, expected.as_bytes().len());
    assert!(result.stream.as_ref().is_some_and(|s| s.complete));

    // Near-exact command-line ceiling is accepted natively, while one
    // Base64 step beyond is refused before acquisition.
    let max_source = {
        let mut lo = 1usize;
        let mut hi = 20_000usize;
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            let candidate =
                prepared_request(shell.clone(), &"x".repeat(mid), cwd.clone(), base_env(&[]));
            if spec_from_prepared(&candidate).is_ok() {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        lo
    };
    let tail = "\n[Console]::Out.Write('near-limit-ok')";
    let padding = max_source - tail.len() - 1;
    let near = format!("#{}{}", "a".repeat(padding), tail);
    assert_eq!(near.len(), max_source);
    let near_req = prepared_request(shell.clone(), &near, cwd.clone(), base_env(&[]));
    let near_spec = spec_from_prepared(&near_req).unwrap();
    assert!(near_spec.command_line.len() <= WINDOWS_COMMAND_LINE_MAX_UTF16);
    assert!(near_spec.command_line.len() + 3 >= WINDOWS_COMMAND_LINE_MAX_UTF16);
    let dispatch = near_req.dispatch_id;
    let (_, near_result) = execute(&near_req, dispatch, ExecControl::new());
    assert_eq!(
        near_result.outcome,
        ExecOutcome::Exited(0),
        "{:?}",
        near_result.outcome
    );
    assert_eq!(near_result.output.text, "near-limit-ok");
    assert_eq!(near_result.cleanup, CleanupStatus::Complete);

    let over_req = prepared_request(shell, &"x".repeat(max_source + 100), cwd, base_env(&[]));
    let dispatch = over_req.dispatch_id;
    let registry = WindowsOwnershipRegistry::fixture();
    let over_result = execute_prepared(&registry, dispatch, &over_req, ExecControl::new());
    match over_result.outcome {
        ExecOutcome::SpawnFailed(ref reason) => {
            assert!(
                reason.contains("32767") && reason.contains("command line"),
                "{reason}"
            );
            assert!(!reason.contains("xxxx"), "{reason}");
        }
        other => panic!("expected pre-spawn command-line refusal, got {other:?}"),
    }
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.resources().is_empty());
}

#[test]
fn native_powershell7_transport_utf8_output_under_legacy_console_code_page() {
    let _fixture = fixture_guard();
    let shell = resolve_native(ShellSelection::Explicit("pwsh"));
    let root = crate::temp::TestDir::new("pwsh-legacy-console-cp");
    let cwd = root.path().join("work");
    fs::create_dir_all(&cwd).unwrap();
    let stdout_text = "世界 stdout é";
    let stderr_text = "世界 stderr é";
    let command =
        format!("[Console]::Out.Write('{stdout_text}')\n[Console]::Error.Write('{stderr_text}')");
    let req = prepared_request(shell, &command, cwd.clone(), base_env(&[]));
    let spec = spec_from_prepared(&req).unwrap();
    let command_line = decode_command_line(&spec.command_line);
    let env: Vec<(OsString, OsString)> = decode_env_block(&spec.environment_block)
        .into_iter()
        .map(|entry| {
            let (name, value) = entry.split_once('=').expect("KEY=VALUE environment entry");
            (OsString::from(name), OsString::from(value))
        })
        .collect();
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let shell_program = system_root.join("System32").join("cmd.exe");
    for code_page in [437u32, 1252u32] {
        let script = cwd.join(format!("run-{code_page}.cmd"));
        fs::write(
            &script,
            format!("@echo off\r\nchcp {code_page} >nul\r\n{command_line}\r\n"),
        )
        .unwrap();
        let raw = format!("/d /s /c \"\"{}\"\"", script.display());
        let output = std::process::Command::new(&shell_program)
            .raw_arg(&raw)
            .env_clear()
            .envs(env.iter().cloned())
            .creation_flags(0x0800_0000)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "code page {code_page}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            stdout_text,
            "stdout code page {code_page}"
        );
        assert_eq!(
            &output.stdout,
            stdout_text.as_bytes(),
            "stdout bytes code page {code_page}"
        );
        assert_eq!(
            &output.stderr,
            stderr_text.as_bytes(),
            "stderr bytes code page {code_page}"
        );
    }
}

#[test]
fn native_powershell7_exit_codes_and_high_bit_preservation() {
    let _fixture = fixture_guard();
    let shell = resolve_native(ShellSelection::Explicit("pwsh"));
    let cwd = workspace("pwsh-exit");
    for (command, expected) in [
        ("exit 0", ExecOutcome::Exited(0)),
        ("exit 7", ExecOutcome::Exited(7)),
        ("exit 124", ExecOutcome::Exited(124)),
        ("exit 130", ExecOutcome::Exited(130)),
        ("exit -1", ExecOutcome::Exited(-1)),
    ] {
        let req = prepared_request(shell.clone(), command, cwd.clone(), base_env(&[]));
        let dispatch = req.dispatch_id;
        let (_, result) = execute(&req, dispatch, ExecControl::new());
        assert_eq!(result.outcome, expected, "{command}");
        assert_eq!(result.cleanup, CleanupStatus::Complete, "{command}");
    }
}

#[test]
fn native_transport_supervisor_integration_pre_spawn_and_repeated_runs() {
    let _fixture = fixture_guard();
    let shell = resolve_native(ShellSelection::Explicit("bash"));
    let cwd = workspace("supervisor-integration");
    let marker = cwd.join("marker.txt");
    let req = prepared_request(
        shell.clone(),
        "printf x >> marker.txt; printf done",
        cwd.clone(),
        base_env(&[]),
    );

    // Same prepared request, two separate fresh-spec supervisor executions.
    for _ in 0..2 {
        let dispatch = DispatchId::mint();
        let registry = WindowsOwnershipRegistry::fixture();
        let result = execute_prepared(&registry, dispatch, &req, ExecControl::new());
        assert_eq!(
            result.outcome,
            ExecOutcome::Exited(0),
            "{:?}",
            result.outcome
        );
        assert_eq!(result.cleanup, CleanupStatus::Complete);
        assert_eq!(result.output.text, "done");
        assert!(result.stream.as_ref().is_some_and(|s| s.complete));
        assert!(result.custody_id.is_none());
        let report = registry.status_for_dispatch(dispatch).unwrap();
        assert_eq!(report.attempts, 1);
        let rows = registry.resources();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].charged == false && rows[0].owner == ResourceState::Disposed);
    }
    assert_eq!(fs::read_to_string(&marker).unwrap(), "xx");

    // Pre-spawn failures are SpawnFailed with no reservation, acquisition
    // or side effect; cancellation before preparation also reserves nothing.
    let marker_before = fs::read_to_string(&marker).unwrap();
    let missing_cwd = prepared_request(
        shell.clone(),
        "printf should_not_run >> marker.txt",
        cwd.join("absent"),
        base_env(&[]),
    );
    let missing_exe = PreparedExecRequest {
        shell: ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: cwd.join("absent-bash.exe"),
        },
        ..prepared_request(
            shell.clone(),
            "printf should_not_run >> marker.txt",
            cwd.clone(),
            base_env(&[]),
        )
    };
    let over_limit = prepared_request(
        shell.clone(),
        &"x".repeat(WINDOWS_ENV_BLOCK_MAX_UTF16),
        cwd.clone(),
        base_env(&[]),
    );
    for (case, req) in [
        ("missing cwd", missing_cwd),
        ("missing executable", missing_exe),
        ("over transport limit", over_limit),
    ] {
        let dispatch = DispatchId::mint();
        let registry = WindowsOwnershipRegistry::fixture();
        let result = execute_prepared(&registry, dispatch, &req, ExecControl::new());
        match result.outcome {
            ExecOutcome::SpawnFailed(ref reason) => {
                if case == "over transport limit" {
                    assert!(reason.contains("32767"), "{reason}");
                    assert!(reason.contains("limit"), "{reason}");
                    assert!(!reason.contains("xxxx"), "{reason}");
                }
            }
            other => panic!("{case}: expected SpawnFailed, got {other:?}"),
        }
        assert_eq!(result.cleanup, CleanupStatus::Complete, "{case}");
        assert!(result.custody_id.is_none(), "{case}");
        assert!(registry.status_for_dispatch(dispatch).is_none(), "{case}");
        assert!(registry.resources().is_empty(), "{case}");
    }
    let cancelled_control = ExecControl::new();
    cancelled_control.cancel();
    let dispatch = DispatchId::mint();
    let registry = WindowsOwnershipRegistry::fixture();
    let result = execute_prepared(&registry, dispatch, &req, cancelled_control);
    assert_eq!(result.outcome, ExecOutcome::Cancelled);
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.resources().is_empty());
    assert_eq!(fs::read_to_string(&marker).unwrap(), marker_before);
}

#[test]
fn native_transport_timeout_and_mixed_shells_cleanup() {
    let _fixture = fixture_guard();
    let git_bash = resolve_native(ShellSelection::Explicit("bash"));
    let pwsh = resolve_native(ShellSelection::Explicit("pwsh"));
    let cwd = workspace("mixed-timeout");

    let mut timeout_req = prepared_request(git_bash, "sleep 5", cwd.clone(), base_env(&[]));
    timeout_req.timeout = Duration::from_millis(250);
    let dispatch = timeout_req.dispatch_id;
    let registry = WindowsOwnershipRegistry::fixture();
    let result = execute_prepared(&registry, dispatch, &timeout_req, ExecControl::new());
    assert_eq!(
        result.outcome,
        ExecOutcome::TimedOut,
        "{:?}",
        result.outcome
    );
    assert_eq!(result.cleanup, CleanupStatus::Complete);
    assert!(result.duration < Duration::from_secs(4));
    assert!(result.custody_id.is_none());
    let row = &registry.resources()[0];
    assert!(!row.charged && row.owner == ResourceState::Disposed);

    // Mixed shells each run once in their own fresh registry entry with
    // clean disposal.
    for (req, expected) in [
        (
            prepared_request(
                resolve_native(ShellSelection::Explicit("bash")),
                "printf bash-ok",
                cwd.clone(),
                base_env(&[]),
            ),
            "bash-ok",
        ),
        (
            prepared_request(
                pwsh,
                "[Console]::Out.Write('pwsh-ok')",
                cwd.clone(),
                base_env(&[]),
            ),
            "pwsh-ok",
        ),
    ] {
        let dispatch = req.dispatch_id;
        let registry = WindowsOwnershipRegistry::fixture();
        let result = execute_prepared(&registry, dispatch, &req, ExecControl::new());
        assert_eq!(
            result.outcome,
            ExecOutcome::Exited(0),
            "{:?}",
            result.outcome
        );
        assert_eq!(result.output.text, expected);
        assert_eq!(result.cleanup, CleanupStatus::Complete);
        let row = &registry.resources()[0];
        assert!(!row.charged && row.owner == ResourceState::Disposed);
        assert_eq!(registry.status_for_dispatch(dispatch).unwrap().attempts, 1);
    }
    let _ = (
        WINDOWS_COMMAND_LINE_MAX_UTF16,
        WINDOWS_ENV_BLOCK_MAX_UTF16,
        build_windows_environment_block,
    );
}
