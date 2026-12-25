use super::*;
use crate::exec::sanitize_environment;
use crate::exec::ExecutionId;

fn block_entries(block: &[u16]) -> Vec<String> {
    assert!(block.len() >= 2);
    assert_eq!(&block[block.len() - 2..], &[0, 0]);
    if block.len() == 2 {
        return Vec::new();
    }
    block[..block.len() - 2]
        .split(|&unit| unit == 0)
        .map(|part| String::from_utf16(part).unwrap())
        .collect()
}

#[link(name = "shell32")]
extern "system" {
    fn CommandLineToArgvW(command_line: *const u16, argc: *mut i32) -> *mut *mut u16;
}
#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(memory: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
}

fn parse_command_line_to_argv(line: &[u16]) -> Vec<OsString> {
    use std::os::windows::ffi::OsStringExt;

    assert_eq!(line.last(), Some(&0));
    let mut argc = 0i32;
    // SAFETY: line is NUL-terminated and lives throughout the call; the
    // returned argv block is freed below.
    let argv = unsafe { CommandLineToArgvW(line.as_ptr(), &mut argc) };
    assert!(!argv.is_null(), "CommandLineToArgvW failed");
    let mut parsed = Vec::new();
    for index in 0..(argc as usize) {
        // SAFETY: argv has argc entries, each a NUL-terminated UTF-16 string.
        let ptr = unsafe { *argv.add(index) };
        let mut len = 0usize;
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        let units = unsafe { std::slice::from_raw_parts(ptr, len) };
        parsed.push(OsString::from_wide(units));
    }
    // SAFETY: argv is the block returned by CommandLineToArgvW.
    unsafe {
        LocalFree(argv.cast());
    }
    parsed
}

#[test]
fn mailbox_enforces_both_thresholds_and_removes_slots_on_unwind() {
    use crate::exec::OutputLimits;
    let executor = WindowsShellExecutor::new();
    let dispatch = DispatchId::mint();
    let mut mailbox = ProgressMailbox::open(&executor.mailboxes, dispatch).unwrap();
    assert!(ProgressMailbox::open(&executor.mailboxes, dispatch).is_err());
    let mut c = BoundedCollector::with_redaction(OutputLimits::default(), &["TOPSECRET".into()]);
    c.push(&[b'a'; 4093]);
    mailbox.publish(&c);
    assert!(executor.take_progress(dispatch).is_none());
    c.push(b"TOP");
    mailbox.publish(&c);
    c.push(b"SECRET");
    c.push(&[b'b'; 4096]);
    mailbox.publish(&c);
    let first = executor.take_progress(dispatch).unwrap();
    assert_eq!(first.observed_bytes, 4096);
    assert!(!first.text.contains("TOP"));
    assert!(executor.take_progress(dispatch).is_none());
    // Advance past the interval without sleeping. Leave the second
    // snapshot unread and verify that the third replaces it.
    for byte in [b'c', b'd'] {
        mailbox.last_at = Some(Instant::now() - SNAPSHOT_MIN_INTERVAL);
        c.push(&[byte; 4096]);
        mailbox.publish(&c);
    }
    let last = executor.take_progress(dispatch).unwrap();
    assert!(last.text.contains("[redacted]") && last.text.contains('d'));
    assert!(last.boundary_safe_redaction && !last.text.contains("TOPSECRET"));
    assert!(executor.take_progress(dispatch).is_none());
    drop(mailbox);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut slot = ProgressMailbox::open(&executor.mailboxes, dispatch).unwrap();
        slot.publish(&c);
        panic!("unwind after publication");
    }));
    assert!(executor.mailboxes.lock().unwrap().is_empty());
}

fn spec_err(req: &PreparedExecRequest) -> String {
    match spec_from_prepared(req) {
        Ok(_) => panic!("request unexpectedly produced a spec"),
        Err(reason) => reason,
    }
}

#[test]
fn base64_matches_padded_rfc4648_vectors() {
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(b"f"), "Zg==");
    assert_eq!(base64_encode(b"fo"), "Zm8=");
    assert_eq!(base64_encode(b"foo"), "Zm9v");
    assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
    assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
    assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
}

#[test]
fn powershell_encoded_command_is_utf16le_base64() {
    assert_eq!(
        powershell_encoded_command("echo hi"),
        "ZQBjAGgAbwAgAGgAaQA="
    );
    // Non-ASCII uses UTF-16LE surrogate/code-unit bytes, not UTF-8.
    assert_eq!(powershell_encoded_command("\u{4e16}"), "Fk4=");
}

#[test]
fn powershell_command_source_sets_only_utf8_console_output() {
    let command = "Write-Output '世界'";
    assert_eq!(
        powershell_command_source(command),
        format!("{POWERSHELL_UTF8_OUTPUT_PREAMBLE}\n{command}")
    );
    assert!(POWERSHELL_UTF8_OUTPUT_PREAMBLE.contains("[Console]::OutputEncoding"));
    assert!(POWERSHELL_UTF8_OUTPUT_PREAMBLE.contains("[System.Text.UTF8Encoding]::new($false)"));
    assert!(!POWERSHELL_UTF8_OUTPUT_PREAMBLE.contains("InputEncoding"));
    assert!(!POWERSHELL_UTF8_OUTPUT_PREAMBLE.contains("$OutputEncoding"));
}

#[test]
fn command_line_quoting_handles_spaces_quotes_and_trailing_backslashes() {
    let args = vec![
        OsString::from("plain"),
        OsString::from("a b"),
        OsString::from("quote\"inside"),
        OsString::from("trail\\"),
        OsString::from(""),
        OsString::from("trail space\\"),
        OsString::from("trail2 space\\\\"),
        OsString::from("a \"b\"\\"),
    ];
    let line = build_windows_command_line(Path::new(r"C:\Program Files\Git\bin\bash.exe"), &args);
    assert_eq!(line.last(), Some(&0));
    let text = String::from_utf16(&line[..line.len() - 1]).unwrap();
    assert_eq!(
        text,
        r#""C:\Program Files\Git\bin\bash.exe" plain "a b" "quote\"inside" trail\ "" "trail space\\" "trail2 space\\\\" "a \"b\"\\""#
    );
}

#[test]
fn command_line_quoting_handles_zero_one_and_multiple_backslashes_before_embedded_quotes() {
    let program = r"C:\Tool.exe";
    for (backslashes, arg) in [
        (0usize, r#"a"b"#),
        (1, r#"a\"b"#),
        (2, r#"a\\"b"#),
        (3, r#"a\\\"b"#),
    ] {
        let line = build_windows_command_line(Path::new(program), &[OsString::from(arg)]);
        let text = String::from_utf16(&line[..line.len() - 1]).unwrap();
        let expected_arg = format!("\"a{}\"b\"", "\\".repeat(backslashes * 2 + 1));
        assert_eq!(text, format!("{program} {expected_arg}"), "{backslashes}");
        assert_eq!(
            parse_command_line_to_argv(&line),
            vec![OsString::from(program), OsString::from(arg)],
            "{backslashes}"
        );
    }
}

#[test]
fn command_line_round_trips_against_native_parsing_reference() {
    let program = Path::new(r"C:\Program Files\Selected Tool\Tool.EXE");
    let args: Vec<OsString> = [
        r#"a"b"#,
        r#"a\"b"#,
        r#"a\\"b"#,
        r#"a\\\"b"#,
        r#"a\\\\"b"#,
        r#"""a\"b"""#,
        "trail space\\",
        "trail2 space\\\\",
        "",
        "plain",
        "世界 😀",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    let mut expected = vec![OsString::from(program.as_os_str())];
    expected.extend(args.iter().cloned());
    assert_eq!(
        parse_command_line_to_argv(&build_windows_command_line(program, &args)),
        expected
    );
    assert_eq!(
        parse_command_line_to_argv(
            &crate::launch::windows::encode_command_line(program, &args).unwrap()
        ),
        expected
    );
}

#[test]
fn production_git_bash_and_powershell_command_lines_keep_their_shapes() {
    let root = crate::temp::TestDir::new("se2h1c-transport-shapes");
    let root_path = root.path();
    let git_root = root_path.join("Git");
    for dir in ["bin", "usr/bin", "cmd"] {
        std::fs::create_dir_all(git_root.join(dir)).unwrap();
    }
    for file in ["bin/bash.exe", "usr/bin/bash.exe", "cmd/git.exe"] {
        std::fs::write(git_root.join(file), b"MZfixture").unwrap();
    }
    let work = root_path.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let env = vec![(
        OsString::from("PATH"),
        OsString::from(r"C:\Windows\System32"),
    )];
    let make = |dialect: ExecDialect, executable: PathBuf, command: &str| PreparedExecRequest {
        execution_id: ExecutionId(1),
        dispatch_id: DispatchId(1),
        command: command.to_string(),
        shell: ResolvedShell {
            dialect,
            executable,
        },
        cwd: work.clone(),
        env: env.clone(),
        timeout: std::time::Duration::from_secs(30),
        timeout_clamped: false,
        output_limits: Default::default(),
        redaction: Default::default(),
    };

    let bash = git_root.join("bin").join("bash.exe");
    let bash_spec =
        spec_from_prepared(&make(ExecDialect::Bash, bash.clone(), r#"printf 'a\\\"b'"#)).unwrap();
    let mut expected_bash = vec![OsString::from(bash.as_os_str())];
    expected_bash.extend(git_bash_invocation_args());
    assert_eq!(
        parse_command_line_to_argv(&bash_spec.command_line),
        expected_bash
    );

    let pwsh = find_pwsh(&std::env::vars_os().collect::<Vec<_>>()).expect("verified pwsh");
    let command = r#"echo "a\\\"b""#;
    let pwsh_spec =
        spec_from_prepared(&make(ExecDialect::PowerShell7, pwsh.clone(), command)).unwrap();
    assert_eq!(
        parse_command_line_to_argv(&pwsh_spec.command_line),
        vec![
            OsString::from(pwsh.as_os_str()),
            OsString::from("-NoLogo"),
            OsString::from("-NoProfile"),
            OsString::from("-NonInteractive"),
            OsString::from("-EncodedCommand"),
            OsString::from(powershell_encoded_command(&powershell_command_source(
                command
            ))),
        ]
    );
}

#[test]
fn launcher_command_line_encoding_matches_transport_for_shared_inputs() {
    use crate::launch::windows::encode_command_line;

    let cases = vec![
        (Path::new(r"C:\Selected\Tool.EXE"), Vec::new()),
        (
            Path::new(r"C:\Program Files\Git\bin\bash.exe"),
            vec![
                OsString::from(""),
                OsString::from("plain"),
                OsString::from("a b"),
                OsString::from("quote\"inside"),
                OsString::from(r#"a\"b"#),
                OsString::from(r#"a\\"b"#),
                OsString::from(r#"a\\\"b"#),
                OsString::from(r#"a\\\\"b"#),
                OsString::from("trail\\"),
                OsString::from("trail space\\"),
                OsString::from("trail2 space\\\\"),
                OsString::from("a \"b\"\\"),
                OsString::from("世界 héllo 😀"),
                OsString::from_wide(&[0x0041, 0xD800, 0x0042]),
            ],
        ),
    ];
    for (program, args) in cases {
        let transport = build_windows_command_line(program, &args);
        let launcher = encode_command_line(program, &args).unwrap();
        assert_eq!(launcher, transport);
        let mut expected = vec![OsString::from(program.as_os_str())];
        expected.extend(args.iter().cloned());
        assert_eq!(parse_command_line_to_argv(&transport), expected);
        assert_eq!(parse_command_line_to_argv(&launcher), expected);
    }
}

#[test]
fn git_bash_runner_removes_private_variable_and_ends_with_eval() {
    assert!(GIT_BASH_RUNNER.contains("GEV_INTERNAL_SHELL_COMMAND"));
    assert!(
        GIT_BASH_RUNNER
            .find("unset GEV_INTERNAL_SHELL_COMMAND")
            .unwrap()
            < GIT_BASH_RUNNER.find("eval ").unwrap()
    );
    assert!(GIT_BASH_RUNNER.ends_with("eval -- \"$__gev_internal_command\""));
    assert!(!GIT_BASH_RUNNER.contains("__gev_internal_status"));
    assert!(!GIT_BASH_RUNNER.contains("exit"));
    let args = git_bash_invocation_args();
    assert_eq!(args.len(), 4);
    assert!(args.iter().all(|arg| !arg.to_string_lossy().contains('\n')));
}

#[test]
fn prepared_env_sanitization_drops_malformed_and_duplicate_entries() {
    let cases: Vec<Vec<(OsString, OsString)>> = vec![
        vec![
            (OsString::from(""), OsString::from("x")),
            (OsString::from("KEEP"), OsString::from("yes")),
        ],
        vec![
            (OsString::from("A=B"), OsString::from("secret-value")),
            (OsString::from("KEEP"), OsString::from("yes")),
        ],
        vec![
            (OsString::from("A\0B"), OsString::from("secret-value")),
            (OsString::from("KEEP"), OsString::from("yes")),
        ],
        vec![
            (OsString::from("A"), OsString::from("secret\0value")),
            (OsString::from("KEEP"), OsString::from("yes")),
        ],
        vec![
            (OsString::from("Path"), OsString::from("one")),
            (OsString::from("PATH"), OsString::from("two")),
            (OsString::from("KEEP"), OsString::from("yes")),
        ],
        vec![
            (
                OsString::from_wide(&[0xD800]),
                OsString::from("secret-value"),
            ),
            (OsString::from("KEEP"), OsString::from("yes")),
        ],
        vec![
            (OsString::from("A"), OsString::from_wide(&[0xD800])),
            (OsString::from("KEEP"), OsString::from("yes")),
        ],
    ];
    for env in cases {
        let sanitized = sanitize_environment(&env);
        assert_eq!(
            env_value(&sanitized, "KEEP"),
            Some(OsStr::new("yes")),
            "valid entries survive"
        );
        let block = build_windows_environment_block(&env).unwrap();
        let entries = block_entries(&block);
        assert!(entries.iter().any(|entry| entry == "KEEP=yes"));
        assert!(entries
            .iter()
            .all(|entry| !entry.contains("secret-value") && !entry.contains("secret\0value")));
    }
    let dup = vec![
        (OsString::from("Path"), OsString::from("one")),
        (OsString::from("PATH"), OsString::from("two")),
    ];
    assert_eq!(
        env_value(&sanitize_environment(&dup), "PATH"),
        Some(OsStr::new("two"))
    );
}

#[test]
fn environment_block_is_case_insensitively_sorted_and_double_nul_terminated() {
    let env = vec![
        (OsString::from("zeta"), OsString::from("3")),
        (OsString::from("Alpha"), OsString::from("1")),
        (OsString::from("beta"), OsString::from("2")),
    ];
    let block = build_windows_environment_block(&env).unwrap();
    assert_eq!(block.last(), Some(&0));
    assert_eq!(block[block.len() - 2], 0);
    let text: Vec<String> = block[..block.len() - 2]
        .split(|&unit| unit == 0)
        .map(|part| String::from_utf16(part).unwrap())
        .collect();
    assert_eq!(text, vec!["Alpha=1", "beta=2", "zeta=3"]);
}

#[test]
fn environment_block_rejects_over_limit_without_leaking_content() {
    let secret = format!("SECRET_MARKER_{}", "x".repeat(40_000));
    let env = vec![(OsString::from("X"), OsString::from(secret))];
    let err = build_windows_environment_block(&env).expect_err("over env limit must refuse");
    assert!(err.contains("32767"), "{err}");
    assert!(err.contains("limit"), "{err}");
    assert!(!err.contains("SECRET_MARKER"), "{err}");
}

#[test]
fn sanitize_transport_env_removes_reserved_name_case_insensitively() {
    let env = vec![
        (OsString::from("Keep"), OsString::from("yes")),
        (
            OsString::from("gev_internal_shell_command"),
            OsString::from("echo HIJACK"),
        ),
    ];
    let sanitized = sanitize_transport_env(&env, Some("echo real")).unwrap();
    assert_eq!(
        env_value(&sanitized, GIT_BASH_COMMAND_ENV),
        Some(OsStr::new("echo real"))
    );
    assert_eq!(sanitized.len(), 2);
    let pwsh = sanitize_transport_env(&env, None).unwrap();
    assert_eq!(env_value(&pwsh, GIT_BASH_COMMAND_ENV), None);
    assert_eq!(env_value(&pwsh, "Keep"), Some(OsStr::new("yes")));
}

#[test]
fn prepared_request_validation_and_transport_shaping() {
    let root = crate::temp::TestDir::new("se2b2-unit-transport");
    let root_path = root.path();
    let git_root = root_path.join("Git");
    for dir in ["bin", "usr/bin", "cmd"] {
        std::fs::create_dir_all(git_root.join(dir)).unwrap();
    }
    for file in ["bin/bash.exe", "usr/bin/bash.exe", "cmd/git.exe"] {
        std::fs::write(git_root.join(file), b"MZfixture").unwrap();
    }
    let work = root_path.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let bash = git_root.join("bin").join("bash.exe");
    let make = |command: &str| PreparedExecRequest {
        execution_id: ExecutionId(7),
        dispatch_id: DispatchId(7),
        command: command.to_string(),
        shell: ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: bash.clone(),
        },
        cwd: work.clone(),
        env: vec![(
            OsString::from("PATH"),
            OsString::from(r"C:\Windows\System32"),
        )],
        timeout: std::time::Duration::from_secs(30),
        timeout_clamped: false,
        output_limits: Default::default(),
        redaction: Default::default(),
    };
    let req = make("printf ok");
    let spec = spec_from_prepared(&req).unwrap();
    assert_eq!(spec.execution_id, ExecutionId(7));
    assert_eq!(spec.application, bash);
    assert_eq!(spec.cwd, work);
    assert_eq!(spec.timeout, req.timeout);
    assert!(!spec.timeout_clamped);
    assert_eq!(spec.command_line.last(), Some(&0));
    let line = String::from_utf16(&spec.command_line[..spec.command_line.len() - 1]).unwrap();
    assert!(line.contains("--noprofile --norc -c"));
    assert!(line.contains("GEV_INTERNAL_SHELL_COMMAND"));
    assert_eq!(
        git_bash_invocation_args()[3],
        OsString::from(GIT_BASH_RUNNER)
    );
    assert!(!line.contains("printf ok"), "command text must not be argv");
    let env_block = spec.environment_block;
    let env_entries: Vec<String> = env_block[..env_block.len() - 2]
        .split(|&unit| unit == 0)
        .map(|part| String::from_utf16(part).unwrap())
        .collect();
    assert!(env_entries
        .iter()
        .any(|entry| entry == "GEV_INTERNAL_SHELL_COMMAND=printf ok"));
    assert!(!env_entries
        .iter()
        .any(|entry| entry.contains("PATH=") && !entry.starts_with("PATH=")));

    // Empty command and cwd values are passed through; missing cwd fails
    // at process creation rather than pre-judging it here.
    assert!(spec_from_prepared(&make("")).is_ok());
    let zero = PreparedExecRequest {
        timeout: std::time::Duration::ZERO,
        ..make("true")
    };
    assert!(spec_from_prepared(&zero).is_err());
    let over_timeout = PreparedExecRequest {
        timeout: std::time::Duration::from_secs(601),
        ..make("true")
    };
    let spec = spec_from_prepared(&over_timeout).unwrap();
    assert_eq!(spec.timeout, std::time::Duration::from_secs(601));
    assert!(!spec.timeout_clamped);
    let missing_cwd = PreparedExecRequest {
        cwd: root_path.join("absent"),
        ..make("true")
    };
    assert!(spec_from_prepared(&missing_cwd).is_ok());
    let relative_cwd = PreparedExecRequest {
        cwd: PathBuf::from("relative"),
        ..make("true")
    };
    assert!(spec_from_prepared(&relative_cwd).is_ok());
    // Git Bash transports the command through the environment block, so a
    // NUL cannot be represented and fails content-free before acquisition.
    let nul = make("printf secret\0value");
    let err = spec_err(&nul);
    assert!(err.contains("NUL") && !err.contains("secret"), "{err}");
}

#[test]
fn boundary_sizes_are_exact_and_names_the_limit() {
    let root = crate::temp::TestDir::new("se2b2-unit-boundary");
    let root_path = root.path();
    let git_root = root_path.join("Git");
    for dir in ["bin", "usr/bin", "cmd"] {
        std::fs::create_dir_all(git_root.join(dir)).unwrap();
    }
    for file in ["bin/bash.exe", "usr/bin/bash.exe", "cmd/git.exe"] {
        std::fs::write(git_root.join(file), b"MZfixture").unwrap();
    }
    let work = root_path.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let bash = git_root.join("bin").join("bash.exe");
    let env = vec![(
        OsString::from("PATH"),
        OsString::from(r"C:\Windows\System32"),
    )];

    let make = |command: String| PreparedExecRequest {
        execution_id: ExecutionId(1),
        dispatch_id: DispatchId(1),
        command,
        shell: ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: bash.clone(),
        },
        cwd: work.clone(),
        env: env.clone(),
        timeout: std::time::Duration::from_secs(30),
        timeout_clamped: false,
        output_limits: Default::default(),
        redaction: Default::default(),
    };
    // Binary search the exact Git Bash command-length boundary in UTF-16 units.
    let mut lo = 1usize;
    let mut hi = WINDOWS_ENV_BLOCK_MAX_UTF16;
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if spec_from_prepared(&make("x".repeat(mid))).is_ok() {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    assert!(spec_from_prepared(&make("x".repeat(lo))).is_ok());
    let err = spec_err(&make("x".repeat(lo + 1)));
    assert!(
        err.contains(&WINDOWS_ENV_BLOCK_MAX_UTF16.to_string()),
        "{err}"
    );
    assert!(err.contains("environment block"), "{err}");
    assert!(!err.contains("xxxxxxxx"), "{err}");

    // PowerShell 7 command-line boundary after Base64 expansion.
    let pwsh = find_pwsh(&std::env::vars_os().collect::<Vec<_>>()).unwrap();
    let make_pwsh = |command: String| PreparedExecRequest {
        shell: ResolvedShell {
            dialect: ExecDialect::PowerShell7,
            executable: pwsh.clone(),
        },
        ..make(command)
    };
    let mut lo = 1usize;
    let mut hi = WINDOWS_ENV_BLOCK_MAX_UTF16 * 2;
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if spec_from_prepared(&make_pwsh("x".repeat(mid))).is_ok() {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    assert!(lo > 10_000 && lo < 14_000, "unexpected pwsh capacity {lo}");
    let spec = spec_from_prepared(&make_pwsh("x".repeat(lo))).unwrap();
    assert!(spec.command_line.len() <= WINDOWS_COMMAND_LINE_MAX_UTF16);
    assert!(
        spec.command_line.len() + 3 >= WINDOWS_COMMAND_LINE_MAX_UTF16,
        "boundary should be within one Base64 step of the limit: {}",
        spec.command_line.len()
    );
    let err = spec_err(&make_pwsh("x".repeat(lo + 1)));
    assert!(
        err.contains(&WINDOWS_COMMAND_LINE_MAX_UTF16.to_string()),
        "{err}"
    );
    assert!(err.contains("command line"), "{err}");
    assert!(!err.contains("xxxxxxxx"), "{err}");
}
