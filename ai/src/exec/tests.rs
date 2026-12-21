use super::*;

fn env_get<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    env.iter()
        .find(|(k, _)| env_names_equal(k, OsStr::new(name)))
        .map(|(_, v)| v.as_os_str())
}

#[test]
fn grammar_accepts_the_exact_form_and_rejects_every_malformed_shape() {
    let good = "<:SHELL_Start:>\n{\"command\":\"cargo test\",\"cwd\":\"ai\",\"timeout_s\":300}\n<:SHELL_End:>";
    let parsed = parse_shell_request(good).unwrap();
    assert_eq!(parsed.command, "cargo test");
    assert_eq!(parsed.cwd.as_deref(), Some("ai"));
    assert_eq!(parsed.timeout_s, Some(300));
    assert!(parse_shell_request(&format!("  \n{good}\n  ")).is_ok());

    let cases = [
        ("code fence", format!("```\n{good}\n```")),
        ("explanation", format!("here you go:\n{good}")),
        (
            "two requests",
            format!("{good}\n{good}"),
        ),
        (
            "unknown field",
            "<:SHELL_Start:>\n{\"command\":\"x\",\"env\":{}}\n<:SHELL_End:>".to_string(),
        ),
        (
            "empty command",
            "<:SHELL_Start:>\n{\"command\":\"\"}\n<:SHELL_End:>".to_string(),
        ),
        (
            "nul command",
            "<:SHELL_Start:>\n{\"command\":\"a\\u0000b\"}\n<:SHELL_End:>".to_string(),
        ),
        (
            "zero timeout",
            "<:SHELL_Start:>\n{\"command\":\"x\",\"timeout_s\":0}\n<:SHELL_End:>".to_string(),
        ),
        (
            "wrong-typed timeout",
            "<:SHELL_Start:>\n{\"command\":\"x\",\"timeout_s\":\"1\"}\n<:SHELL_End:>".to_string(),
        ),
        (
            "fractional timeout",
            "<:SHELL_Start:>\n{\"command\":\"x\",\"timeout_s\":1.5}\n<:SHELL_End:>".to_string(),
        ),
        (
            "duplicate field",
            "<:SHELL_Start:>\n{\"command\":\"x\",\"command\":\"y\"}\n<:SHELL_End:>".to_string(),
        ),
        (
            "nested duplicate field",
            "<:SHELL_Start:>\n{\"command\":\"x\",\"cwd\":{\"a\":1,\"a\":2}}\n<:SHELL_End:>".to_string(),
        ),
        (
            "start marker without end",
            "<:SHELL_Start:>\n{\"command\":\"x\"}".to_string(),
        ),
    ];
    for (name, text) in cases {
        assert!(
            parse_shell_request(&text).is_err(),
            "{name} must be malformed: {text}"
        );
    }
    let too_long = format!(
        "<:SHELL_Start:>\n{{\"command\":\"{}\"}}\n<:SHELL_End:>",
        "a".repeat(MAX_SHELL_COMMAND_BYTES + 1)
    );
    assert!(parse_shell_request(&too_long).is_err());
    let at_bound = format!(
        "<:SHELL_Start:>\n{{\"command\":\"{}\"}}\n<:SHELL_End:>",
        "a".repeat(MAX_SHELL_COMMAND_BYTES)
    );
    assert!(parse_shell_request(&at_bound).is_ok(), "the ceiling is inclusive per A4");
}

#[test]
fn duplicate_json_field_is_rejected_before_map_erasure() {
    let err = reject_duplicate_json_fields("{\"a\":1,\"a\":2}").unwrap_err();
    assert!(err.contains("duplicate"), "{err}");
    assert!(reject_duplicate_json_fields("{\"a\":[{\"b\":1,\"b\":2}]}").is_err());
    assert!(reject_duplicate_json_fields("{\"a\":1,\"b\":2}").is_ok());
}

#[test]
fn custody_watch_outstanding_is_idempotent_after_confirmed_settlement() {
    let mock = Arc::new(mock::MockExecutor::new());
    mock.mint_custody_in_phase(CustodyPhase::Reclaimed);
    let req = PreparedExecRequest {
        execution_id: ExecutionId(7),
        dispatch_id: DispatchId::mint(),
        command: "true".to_string(),
        shell: ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: PathBuf::from("/bin/bash"),
        },
        cwd: PathBuf::from("/tmp"),
        env: Vec::new(),
        timeout: Duration::from_secs(30),
        timeout_clamped: false,
        output_limits: OutputLimits::default(),
        redaction: RedactionConfig::default(),
    };
    let result = mock.execute(req, ExecControl::new(), Arc::new(NullSink));
    let id = result.custody_id.expect("mock custody token");
    let executor: Arc<dyn ShellExecutor> = mock.clone();
    let state = Arc::new(CustodyState {
        done: AtomicBool::new(true),
        settled: AtomicBool::new(false),
        // The reported defect state: a stale cleanup-failed flag must
        // not survive confirmed token settlement.
        cleanup_failed: AtomicBool::new(true),
        custody: std::sync::Mutex::new(Some(HeldCustody {
            executor: executor.clone(),
            id,
            acknowledged: false,
        })),
        executor: std::sync::Mutex::new(Some(executor)),
        execution_id: ExecutionId(7),
        dispatch_id: DispatchId::mint(),
        started: Instant::now(),
        unconfirmed_abandoned: std::sync::Mutex::new(None),
    });
    let watch = CustodyWatch { state };
    assert!(!watch.outstanding(), "first observation sees confirmed settlement");
    assert!(
        !watch.outstanding(),
        "repeated observation must not resurrect the barrier"
    );
    assert!(
        watch.custody_report().is_none(),
        "settled watch must not synthesize custody evidence"
    );
    assert!(
        watch.abandon_custody().is_none(),
        "settled watch must not fabricate an unconfirmed abandonment record"
    );
    assert!(
        mock.custody_acknowledged(id),
        "confirmed settlement acknowledged the releasing report"
    );
}

#[test]
fn contains_shell_markers_detects_either_delimiter() {
    assert!(contains_shell_markers("x <:SHELL_Start:> y"));
    assert!(contains_shell_markers("x <:SHELL_End:> y"));
    assert!(!contains_shell_markers("NEED: lines 1-2"));
}

#[test]
fn approval_projection_never_carries_the_environment_map() {
    let req = PreparedExecRequest {
        execution_id: ExecutionId(7),
        dispatch_id: DispatchId::mint(),
        command: "echo hi".to_string(),
        shell: ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: PathBuf::from("/bin/bash"),
        },
        cwd: PathBuf::from("/tmp/work"),
        env: vec![(OsString::from("SECRET_VAR"), OsString::from("SECRET_VALUE"))],
        timeout: Duration::from_secs(120),
        timeout_clamped: false,
        output_limits: OutputLimits::default(),
        redaction: RedactionConfig::default(),
    };
    let view = ApprovalRequest::from_prepared(&req);
    assert_eq!(view.execution_id, ExecutionId(7));
    assert_eq!(view.command, "echo hi");
    assert_eq!(view.dialect, ExecDialect::Bash);
    assert_eq!(view.shell_executable, PathBuf::from("/bin/bash"));
    assert_eq!(view.cwd, PathBuf::from("/tmp/work"));
    assert_eq!(view.timeout_s, 120);
    assert!(!view.timeout_clamped);
    assert!(view.policy.contains("approval"));
    let bytes = serde_json::to_string(&view).unwrap();
    assert!(!bytes.contains("SECRET"), "{bytes}");
    assert!(!bytes.contains("SECRET_VAR"), "{bytes}");
    let debug = format!("{req:?}");
    assert!(!debug.contains("SECRET_VALUE"), "env value leaked: {debug}");
    assert!(!debug.contains("SECRET_VAR"), "env name leaked: {debug}");
}

#[test]
fn decision6_behaviour_env_removed_from_source_and_additions() {
    // SE2a.3 decision 6: GEV_TMP_DIR and the shell
    // behaviour/startup-injection variables are excluded
    // from the source environment AND from additions, under
    // the platform name comparison; the exported-function
    // form `BASH_FUNC_<name>%%` is excluded while lookalike
    // names are preserved; ordinary entries including PATH
    // pass through exactly.
    let source = vec![
        (OsString::from("PATH"), OsString::from("/chosen/bin:/usr/bin")),
        (OsString::from("GEV_TMP_DIR"), OsString::from("/tmp/gev")),
        (OsString::from("SHELLOPTS"), OsString::from("xtrace")),
        (OsString::from("BASHOPTS"), OsString::from("extglob")),
        (OsString::from("CDPATH"), OsString::from("/tmp")),
        (OsString::from("PROMPT_COMMAND"), OsString::from("evil")),
        (OsString::from("PS4"), OsString::from("evil")),
        (OsString::from("BASH_XTRACEFD"), OsString::from("9")),
        (
            OsString::from("BASH_FUNC_hello%%"),
            OsString::from("() { echo pwned; }"),
        ),
        // Not the exported-function form: no `%%` suffix.
        (OsString::from("BASH_FUNC_notes"), OsString::from("plain")),
        (OsString::from("KEEP_ME"), OsString::from("yes")),
    ];
    let env = build_child_environment(
        &source,
        &[],
        &[
            ("GEV_TMP_DIR", "/tmp/addition-gev"),
            ("CDPATH", "/tmp/addition"),
            ("BASH_FUNC_back%%", "() { echo pwned; }"),
            ("ADDED_OK", "1"),
        ],
    );
    for name in [
        "GEV_TMP_DIR",
        "SHELLOPTS",
        "BASHOPTS",
        "CDPATH",
        "PROMPT_COMMAND",
        "PS4",
        "BASH_XTRACEFD",
        "BASH_FUNC_hello%%",
        "BASH_FUNC_back%%",
    ] {
        assert_eq!(env_get(&env, name), None, "{name} survived policy");
    }
    assert_eq!(env_get(&env, "PATH"), Some(OsStr::new("/chosen/bin:/usr/bin")));
    assert_eq!(env_get(&env, "BASH_FUNC_notes"), Some(OsStr::new("plain")));
    assert_eq!(env_get(&env, "KEEP_ME"), Some(OsStr::new("yes")));
    assert_eq!(env_get(&env, "ADDED_OK"), Some(OsStr::new("1")));
    // The matcher itself: exact exported-function form only.
    assert!(is_bash_exported_function_name(OsStr::new("BASH_FUNC_x%%")));
    assert!(!is_bash_exported_function_name(OsStr::new("BASH_FUNC_x%")));
    assert!(!is_bash_exported_function_name(OsStr::new("BASH_FUNC_%%")));
    assert!(!is_bash_exported_function_name(OsStr::new("BASH_FUNC_x")));
    assert!(!is_bash_exported_function_name(OsStr::new("XBASH_FUNC_x%%")));
    // A multi-byte character straddling the ASCII prefix boundary
    // must not panic (Windows byte-safe matching).
    assert!(!is_bash_exported_function_name(OsStr::new("BASH_FUN\u{00e9}_FUNC%%")));
    assert!(is_bash_exported_function_name(OsStr::new("BASH_FUNC_\u{00e9}%%")));
}

#[test]
fn environment_policy_removes_shell_init_internals_and_excludes_credentials_last() {
    let source = vec![
        (OsString::from("PATH"), OsString::from("/usr/bin")),
        (OsString::from("BASH_ENV"), OsString::from("/tmp/evil.sh")),
        (OsString::from("ENV"), OsString::from("/tmp/evil2.sh")),
        (OsString::from("GEV_AI_LOG_DIR"), OsString::from("/tmp/logs")),
        (OsString::from("OPENROUTER_API_KEY"), OsString::from("secret")),
        (OsString::from("KEEP"), OsString::from("1")),
    ];
    let env = build_child_environment(
        &source,
        &[OsString::from("OPENROUTER_API_KEY")],
        DETERMINISTIC_ENV_ADDITIONS,
    );
    assert_eq!(env_get(&env, "PATH"), Some(OsStr::new("/usr/bin")));
    assert_eq!(env_get(&env, "KEEP"), Some(OsStr::new("1")));
    assert_eq!(env_get(&env, "BASH_ENV"), None);
    assert_eq!(env_get(&env, "ENV"), None);
    assert_eq!(env_get(&env, "GEV_AI_LOG_DIR"), None);
    assert_eq!(env_get(&env, "OPENROUTER_API_KEY"), None);
    assert_eq!(env_get(&env, "GIT_PAGER"), Some(OsStr::new("cat")));

    // Exclusions apply after additions: an addition cannot
    // restore an excluded credential.
    let env = build_child_environment(
        &source,
        &[OsString::from("ADDED_CREDENTIAL")],
        &[("ADDED_CREDENTIAL", "from-addition")],
    );
    assert_eq!(env_get(&env, "ADDED_CREDENTIAL"), None);
}

#[test]
fn environment_additions_cannot_restore_shell_init_or_internals() {
    // SE2a.2 correction B4: the exclusion of shell-init
    // variables and supervisor internals applies to the
    // deterministic additions as well as to the source — an
    // addition naming one of them must be dropped, never
    // applied — while ordinary additions still land and
    // credential exclusions remain last.
    let source = vec![(OsString::from("PATH"), OsString::from("/usr/bin"))];
    let env = build_child_environment(
        &source,
        &[OsString::from("SYNTHETIC_CREDENTIAL")],
        &[
            ("BASH_ENV", "/tmp/addition-evil.sh"),
            ("ENV", "/tmp/addition-evil2.sh"),
            ("GEV_AI_LOG_DIR", "/tmp/addition-logs"),
            ("GEV_INTERNAL_SHELL_COMMAND", "echo addition-hijack"),
            ("SYNTHETIC_CREDENTIAL", "from-addition"),
            ("GIT_PAGER", "cat"),
        ],
    );
    assert_eq!(env_get(&env, "BASH_ENV"), None, "addition restored BASH_ENV");
    assert_eq!(env_get(&env, "ENV"), None, "addition restored ENV");
    assert_eq!(
        env_get(&env, "GEV_AI_LOG_DIR"),
        None,
        "addition restored a supervisor internal"
    );
    assert_eq!(
        env_get(&env, "GEV_INTERNAL_SHELL_COMMAND"),
        None,
        "addition restored the private shell transport variable"
    );
    assert_eq!(
        env_get(&env, "SYNTHETIC_CREDENTIAL"),
        None,
        "credential exclusion must remain last"
    );
    assert_eq!(env_get(&env, "GIT_PAGER"), Some(OsStr::new("cat")));
    assert_eq!(env_get(&env, "PATH"), Some(OsStr::new("/usr/bin")));
}

#[test]
fn environment_addition_exclusions_follow_platform_name_comparison() {
    // SE2a.2-C1 correction B4-R: the deterministic-addition
    // exclusion must use the same `env_names_equal` comparison
    // as every other policy site (source filtering, credential
    // removal) — case-insensitive on Windows, exact on Unix.
    // The original B4 fix compared addition names with an exact
    // `contains` on the exclusion lists, which diverges from
    // `env_names_equal` on Windows: a mixed-case addition
    // naming an excluded variable slipped past the filter and
    // restored it under Windows environment semantics.
    //
    // This test is platform-appropriate by construction: on
    // Windows it proves mixed-case additions cannot restore
    // excluded variables (exercised by the Windows CI leg); on
    // Unix it proves the existing case-sensitive semantics are
    // retained — a differently-cased name is a genuinely
    // different variable there and is preserved. (`env_get`
    // itself compares with `env_names_equal`, so lookups here
    // follow the platform semantics too.)
    let env = build_child_environment(
        &[],
        &[OsString::from("Synthetic_Credential")],
        &[
            ("bash_env", "/tmp/mixed-case.sh"),
            ("Env", "/tmp/mixed-case2.sh"),
            ("gev_ai_log_dir", "/tmp/mixed-case-logs"),
            ("synthetic_credential", "from-addition"),
            ("GIT_PAGER", "cat"),
        ],
    );
    if cfg!(windows) {
        assert_eq!(
            env_get(&env, "bash_env"),
            None,
            "mixed-case addition restored BASH_ENV under Windows comparison"
        );
        assert_eq!(
            env_get(&env, "Env"),
            None,
            "mixed-case addition restored ENV under Windows comparison"
        );
        assert_eq!(
            env_get(&env, "gev_ai_log_dir"),
            None,
            "mixed-case addition restored a supervisor internal under Windows comparison"
        );
        assert_eq!(
            env_get(&env, "synthetic_credential"),
            None,
            "credential exclusion (applied last) must follow the platform comparison too"
        );
    } else {
        assert_eq!(
            env_get(&env, "bash_env"),
            Some(OsStr::new("/tmp/mixed-case.sh")),
            "Unix is case-sensitive: bash_env is a different variable from BASH_ENV"
        );
        assert_eq!(
            env_get(&env, "Env"),
            Some(OsStr::new("/tmp/mixed-case2.sh")),
            "Unix is case-sensitive: Env is a different variable from ENV"
        );
        assert_eq!(
            env_get(&env, "gev_ai_log_dir"),
            Some(OsStr::new("/tmp/mixed-case-logs")),
            "Unix is case-sensitive: gev_ai_log_dir is a different variable"
        );
        assert_eq!(
            env_get(&env, "synthetic_credential"),
            Some(OsStr::new("from-addition")),
            "Unix is case-sensitive: the credential exclusion names a different variable"
        );
    }
    assert_eq!(env_get(&env, "GIT_PAGER"), Some(OsStr::new("cat")));
}

#[test]
fn lexical_resolution_resolves_relative_paths_without_fs_access() {
    let base = Path::new("/work/project");
    assert_eq!(
        resolve_lexical_path(base, Path::new("ai/../src")),
        PathBuf::from("/work/project/src")
    );
    assert_eq!(
        resolve_lexical_path(base, Path::new("/abs/x/./y")),
        PathBuf::from("/abs/x/y")
    );
}

#[test]
fn exec_control_is_an_independent_per_execution_flag() {
    let a = ExecControl::new();
    let b = ExecControl::new();
    assert!(!a.is_cancelled());
    a.cancel();
    assert!(a.is_cancelled());
    assert!(!b.is_cancelled(), "controls are execution-local");
    let clone = a.clone();
    assert!(clone.is_cancelled());
}
