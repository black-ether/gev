use super::*;

use crate::ask::*;
use crate::clipboard::*;
use crate::command::*;
use crate::document::*;
use crate::help::{self, Page};
use crate::model_cmd::*;
use crate::model_picker::*;
use crate::prepare::*;
use crate::prompt::*;
use crate::setup::*;
use crate::shell::*;

use std::path::{Path, PathBuf};
use std::time::Duration;

use gev_ai::client::{AiConfig, AiProviders, ModelInfo};
use gev_ai::session::Session;

use crate::session_driver::LogSetting;


fn tokens(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

/// The embedded async logger admits one writer per process; bin tests that
/// attach it in-process serialize here so parallel test threads do not make
/// each other's logger creation fail.
fn embedded_log_serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

/// A credential store that counts its reads and
/// hands out one fixed secret (E1 regression seam).
/// The counter is shared with the test through an
/// `Arc`, since the session holds the store behind
/// the trait object.
struct CountingStore {
    reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl CountingStore {
    fn counted(&self) {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl gev_ai::client::CredentialStore for CountingStore {
    fn resolve_credential(
        &self,
        _credential: &str,
    ) -> Result<String, gev_ai::client::StoreError> {
        self.counted();
        Ok("sk-cli-test-secret".to_string())
    }

    fn get_credential(
        &self,
        _credential: &str,
    ) -> Result<gev_ai::client::CredentialEnvelope, gev_ai::client::CredentialError> {
        self.counted();
        gev_ai::client::CredentialEnvelope::new(
            "https://example.test",
            "sk-cli-test-secret",
        )
    }
}

fn stored_session(store: Store) -> Session {
    let mut session = Session::new();
    let mut cfg = AiConfig {
        provider_name: "stored-prov".to_string(),
        base_url: "https://example.test/v1".to_string(),
        auth: gev_ai::client::AuthMethod::Stored,
        credential: "cred-1".to_string(),
        system_prompt_extra: "the key is sk-cli-test-secret".to_string(),
        ..Default::default()
    };
    cfg.model = "m1".to_string();
    session.set_config(cfg);
    session.attach_store(store);
    session
}

#[test]
fn logger_creation_failure_resolves_no_credentials() {
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let store: Store = std::sync::Arc::new(CountingStore {
        reads: reads.clone(),
    });
    let mut session = stored_session(store);
    // Uncreatable: a regular file as the log path's parent.
    let guard = gev_ai::temp::TestDir::new("gev-cli-log-blocker");
    let blocker = guard.join("blocker");
    std::fs::write(&blocker, b"not a directory").unwrap();
    let logging = LogSetting::Directory {
        path: blocker.join("logs"),
        label: "blocked".to_string(),
    };
    let note = attach_cli_logger(&mut session, &logging);
    assert!(
        note.as_deref().is_some_and(|n| n.contains("could not be created")),
        "{note:?}"
    );
    assert!(session.logger().is_none());
    assert_eq!(
        reads.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "creation failure must not resolve credentials (E1)"
    );
    let _ = std::fs::remove_file(&blocker);
}

#[test]
fn logger_creation_success_resolves_once_and_redacts() {
    let _serial = embedded_log_serial();
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let store: Store = std::sync::Arc::new(CountingStore {
        reads: reads.clone(),
    });
    let mut session = stored_session(store);
    let base = gev_ai::temp::TestDir::new("gev-cli-log-ok");
    let logging = LogSetting::Directory {
        path: base.path().to_path_buf(),
        label: base.display().to_string(),
    };
    let note = attach_cli_logger(&mut session, &logging);
    assert_eq!(note, None);
    assert_eq!(
        reads.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "exactly one resolution for the logger"
    );
    let logger = session.logger().expect("logger attached");
    let events = std::fs::read_to_string(logger.session_dir().join("events.jsonl"))
        .expect("events.jsonl written");
    assert!(events.contains("\"session_start\""), "got: {events}");
    assert!(!events.contains("sk-cli-test-secret"), "secret leaked: {events}");
    assert!(events.contains("[redacted]"), "redaction marked: {events}");

    let mut embedded = stored_session(std::sync::Arc::new(CountingStore { reads: reads.clone() }));
    let mut recording = crate::recording::Recording::new(crate::recording::Setting::Directory {
        path: base.path().to_path_buf(),
        explicit: true,
    });
    recording.attach(&mut embedded, None);
    recording.attach(&mut embedded, None);
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 2);
    let close = recording.take_close().expect("embedded receipt held by host");
    // Production close() caps its wait at 100 ms; observe the writer's
    // completion signal with a generous deadline, then collect the
    // already-completed receipt within the unchanged close cap.
    close.begin_close();
    assert!(
        close.wait_finished(std::time::Instant::now() + Duration::from_secs(20)),
        "recording writer did not signal completion"
    );
    assert_eq!(
        close.close(std::time::Instant::now() + Duration::from_millis(100)),
        gev_ai::ailog::RecordingStatus::Complete,
    );
    let events = std::fs::read_to_string(embedded.logger().unwrap().session_dir().join("events.jsonl")).unwrap();
    assert!(events.contains("\"session_start\"") && events.contains("\"session_end\""));
    assert!(events.contains("[redacted]"));
    assert!(!events.contains("sk-cli-test-secret"));

    let blocker = base.join("blocker");
    std::fs::write(&blocker, b"not a directory").unwrap();
    let mut refused = stored_session(std::sync::Arc::new(CountingStore { reads: reads.clone() }));
    let mut recording = crate::recording::Recording::new(crate::recording::Setting::Directory {
        path: blocker.join("logs"),
        explicit: true,
    });
    recording.attach(&mut refused, None);
    assert!(refused.logger().is_none());
    assert!(recording.take_close().is_none());
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 2);
}



#[test]
fn a_bare_word_is_a_question() {
    assert_eq!(path_like_input(&tokens(&["hello"])), None);
}

#[test]
fn a_single_token_with_a_separator_is_path_like() {
    assert_eq!(
        path_like_input(&tokens(&["src/main.rs"])),
        Some("src/main.rs".to_string())
    );
    assert_eq!(
        path_like_input(&tokens(&["src\\main.rs"])),
        Some("src\\main.rs".to_string())
    );
}

#[test]
fn a_single_token_with_a_known_extension_is_path_like() {
    assert_eq!(
        path_like_input(&tokens(&["notes.md"])),
        Some("notes.md".to_string())
    );
    assert_eq!(
        path_like_input(&tokens(&["main.rs"])),
        Some("main.rs".to_string())
    );
}

#[test]
fn a_single_token_naming_an_existing_file_is_path_like() {
    // Cargo.toml exists in the package root the
    // test runs beside; its extension is also
    // known, so use a directory instead: the
    // package's src dir exists and has no
    // extension.
    assert!(token_is_path_like("src"));
}

#[test]
fn a_quoted_question_containing_a_separator_is_not_path_like() {
    assert_eq!(
        path_like_input(&tokens(&["what does src/main.rs do"])),
        None
    );
    let windows_ask = r"write the finding to C:\Users\ncode\.gev\tmp\ci-run-finding.md";
    assert_eq!(path_like_input(&tokens(&[windows_ask])), None);
}

#[test]
fn a_spaced_existing_filename_is_still_path_like() {
    let dir = gev_ai::temp::TestDir::new("gev-path-like-spaced");
    let file = dir.path().join("my notes.md");
    std::fs::write(&file, b"notes").unwrap();
    let input = file.to_string_lossy().to_string();
    assert_eq!(path_like_input(&tokens(&[&input])), Some(input.clone()));
    let missing = dir.path().join("my missing notes.md").to_string_lossy().to_string();
    assert_eq!(path_like_input(&tokens(&[&missing])), None);
    assert_eq!(path_like_input(&tokens(&["my notes.md"])), None);
}

#[test]
fn two_path_tokens_are_path_like_but_a_sentence_is_not() {
    assert_eq!(
        path_like_input(&tokens(&["src/a.rs", "src/b.rs"])),
        Some("src/a.rs src/b.rs".to_string())
    );
    assert_eq!(path_like_input(&tokens(&["what", "is", "this"])), None);
    // First token path-like, second not: a
    // question that happens to start with a
    // filename.
    assert_eq!(path_like_input(&tokens(&["main.rs", "explained"])), None);
}

#[test]
fn the_delimiter_only_overrides_the_near_miss_guard() {
    // `--` is accepted solely as the near-miss guard's override; it does not
    // bypass the path-like guard or flag placement rules.
    assert_eq!(run(&tokens(&["--"])), 2);
    assert_eq!(run(&tokens(&["--", "main.rs"])), 2);
    let parsed = parse_ask_args(&tokens(&["--", "conifg"])).unwrap();
    assert!(parsed.near_miss_bypass);
    assert_eq!(
        parsed.question_tokens.as_deref(),
        Some(&["conifg".to_string()][..])
    );
    let parsed = parse_ask_args(&tokens(&["--", "what", "is", "this"])).unwrap();
    assert!(parsed.near_miss_bypass);
    assert_eq!(
        parsed.question_tokens.as_deref(),
        Some(&["what".to_string(), "is".to_string(), "this".to_string()][..])
    );
    assert!(matches!(
        parse_ask_args(&tokens(&["--", "--log"])),
        Err(AskParseError::FlagInQuestion(_))
    ));
}

#[test]
fn near_miss_subcommands_use_damerau_distance_one_and_skip_short_tokens() {
    for (arg, expected) in [
        ("conifg", Some("config")),
        ("sesion", Some("session")),
        ("modle", Some("model")),
        ("porfile", Some("profile")),
        ("confag", Some("config")),
        ("exts", Some("ext")),
        ("hey", None),
        ("opn", None),
        ("nwe", None),
        ("config", None),
        ("what", None),
    ] {
        assert_eq!(near_miss_subcommand(arg), expected, "{arg}");
    }
    // The guard fires before any config load or request.
    for arg in ["conifg", "sesion", "modle", "porfile"] {
        assert_eq!(run(&tokens(&[arg])), 2, "{arg}");
    }
}

#[test]
fn the_log_flag_needs_a_question_and_keeps_the_guard() {
    // --log alone is a usage error; --log in
    // front of a path-like token meets the same
    // guard as the plain ask (exit 2, before any
    // config load — these run in-process with no
    // home staged, so reaching the ask would
    // change the code); a second flag after
    // --log is a usage error too.
    assert_eq!(run(&tokens(&["--log"])), 2);
    assert_eq!(run(&tokens(&["--log", "main.rs"])), 2);
    assert_eq!(run(&tokens(&["--log", "--bogus", "hello"])), 2);
    // And --log is not recognised anywhere but
    // the lead.
    assert_eq!(run(&tokens(&["hello", "--log"])), 2);
}

// ---- A8f ask grammar -------------------------
//
// parse_ask_args is pure, so the flag grammar
// is pinned here without a process; the stdin
// roles and the document turns are pinned at
// binary level in tests/cli_pipes.rs.

#[test]
fn ask_flags_lead_and_the_question_follows() {
    let parsed = parse_ask_args(&tokens(&["--file", "src/main.rs", "what", "does", "it", "do"])).unwrap();
    assert_eq!(parsed.file.as_deref(), Some("src/main.rs"));
    assert_eq!(
        parsed.question_tokens.as_deref(),
        Some(&["what".to_string(), "does".to_string(), "it".to_string(), "do".to_string()][..])
    );
    assert!(!parsed.log && parsed.provider.is_none() && parsed.model.is_none());

    // Flags in any leading order, combined.
    let parsed = parse_ask_args(&tokens(&[
        "--provider", "Beta", "--log", "--model", "stub/beta-9", "hello",
    ]))
    .unwrap();
    assert!(parsed.log);
    assert_eq!(parsed.provider.as_deref(), Some("Beta"));
    assert_eq!(parsed.model.as_deref(), Some("stub/beta-9"));
    assert_eq!(
        parsed.question_tokens.as_deref(),
        Some(&["hello".to_string()][..])
    );

    // Flags alone: no question tokens — the
    // question is stdin's to supply (or a usage
    // error when the pipe has nothing).
    let parsed = parse_ask_args(&tokens(&["--provider", "Beta"])).unwrap();
    assert_eq!(parsed.question_tokens, None);
    let parsed = parse_ask_args(&tokens(&[])).unwrap();
    assert_eq!(parsed.question_tokens, None);
    assert!(!parsed.log && parsed.file.is_none());
    assert!(!parsed.raw);

    // --raw leads like --log and combines with it.
    let parsed = parse_ask_args(&tokens(&["--raw", "--log", "hello"])).unwrap();
    assert!(parsed.raw && parsed.log);

    // --quiet leads and combines with -a.
    let parsed = parse_ask_args(&tokens(&["--quiet", "-a", "hello"])).unwrap();
    assert!(parsed.quiet && parsed.shell == Some(true));

    // The profile-default overrides parse too.
    let parsed = parse_ask_args(&tokens(&["--markdown", "--no-quiet", "--no-log", "hello"])).unwrap();
    assert!(parsed.markdown && parsed.no_quiet && parsed.no_log);
    assert!(!parsed.raw && !parsed.quiet && !parsed.log);
}

#[test]
fn ask_flag_shapes_are_usage_errors() {
    // A value flag with nothing after it, or
    // another flag where its value belongs.
    assert!(matches!(
        parse_ask_args(&tokens(&["--file"])),
        Err(AskParseError::MissingValue("--file"))
    ));
    assert!(matches!(
        parse_ask_args(&tokens(&["--provider", "--log", "hello"])),
        Err(AskParseError::MissingValue("--provider"))
    ));
    // An unknown leading flag — including the
    // removed `--` delimiter, through the same
    // arm.
    assert!(matches!(
        parse_ask_args(&tokens(&["--bogus", "hello"])),
        Err(AskParseError::UnknownFlag(_))
    ));
    // A flag after the question started.
    assert!(matches!(
        parse_ask_args(&tokens(&["hello", "--file", "x.rs"])),
        Err(AskParseError::FlagInQuestion(_))
    ));
    // And through run(): decided at parse, before
    // stdin or any config load.
    assert_eq!(run(&tokens(&["--file"])), 2);
    assert_eq!(run(&tokens(&["--provider"])), 2);
    assert_eq!(run(&tokens(&["hello", "--model", "x"])), 2);
}

// ---- A8h command generation ------------------
//
// The `-c` grammar, the shell evidence table,
// the command prompt, and the output cleaning —
// all pure, all pinned here. The flow through
// prepare + the freshness gate + the stub is
// pinned with the flow tests below; the binary
// level is cli/tests/cli_command.rs.

#[test]
fn command_form_parses_in_its_flag_region() {
    // The plain form.
    let parsed = parse_command_args(&tokens(&["-c", "list files"]))
        .expect("the -c form is present")
        .expect("it parses");
    assert_eq!(parsed.instruction, "list files");
    assert_eq!(parsed.shell, None);
    assert!(!parsed.log);
    // --shell rides after the instruction (the
    // checklist's shape), and before -c alike.
    let parsed = parse_command_args(&tokens(&["-c", "list files", "--shell", "pwsh"]))
        .expect("present")
        .expect("parses");
    assert_eq!(parsed.shell, Some(ShellDialect::PowerShell7));
    let parsed = parse_command_args(&tokens(&["--shell", "bash", "-c", "list files"]))
        .expect("present")
        .expect("parses");
    assert_eq!(parsed.shell, Some(ShellDialect::Bash));
    // The ask flags compose: --log and the
    // invocation-local overrides, on both sides.
    let parsed = parse_command_args(&tokens(&[
        "--log",
        "--provider",
        "Beta",
        "-c",
        "list files",
        "--model",
        "m-1",
    ]))
    .expect("present")
    .expect("parses");
    assert!(parsed.log);
    assert_eq!(parsed.selection.provider.as_deref(), Some("Beta"));
    assert_eq!(parsed.selection.model.as_deref(), Some("m-1"));
    // No `-c` in the flag region — a question
    // that merely mentions it, and a plain ask —
    // are the ask route's, untouched.
    assert!(parse_command_args(&tokens(&["what", "does", "-c", "do"])).is_none());
    assert!(parse_command_args(&tokens(&["--log", "a question"])).is_none());
    assert!(parse_command_args(&tokens(&[])).is_none());
}

#[test]
fn command_form_shapes_are_usage_errors() {
    // No instruction after -c.
    assert!(matches!(
        parse_command_args(&tokens(&["-c"])),
        Some(Err(AskParseError::MissingValue("-c")))
    ));
    // An unknown shell name, decided in the
    // parse — the error lists the supported set.
    assert!(matches!(
        parse_command_args(&tokens(&["-c", "anything", "--shell", "tcsh"])),
        Some(Err(AskParseError::UnknownShell(_)))
    ));
    let rendered = match parse_command_args(&tokens(&["-c", "anything", "--shell", "tcsh"])) {
        Some(Err(err)) => err.render(),
        _ => panic!("the unknown shell is a usage error"),
    };
    assert!(rendered.contains("powershell, pwsh, cmd, bash, sh, zsh, fish"), "{rendered}");
    // A second bare token is not a second
    // instruction.
    assert!(matches!(
        parse_command_args(&tokens(&["-c", "one", "two"])),
        Some(Err(AskParseError::ExtraArgument(_)))
    ));
    // --file belongs to the ask form.
    assert!(matches!(
        parse_command_args(&tokens(&["-c", "one", "--file", "x.rs"])),
        Some(Err(AskParseError::NotWithCommand("--file")))
    ));
    // Through run(): all decided at parse, exit
    // 2, before any config load or request.
    assert_eq!(run(&tokens(&["-c"])), 2);
    assert_eq!(run(&tokens(&["-c", "anything", "--shell", "tcsh"])), 2);
    assert_eq!(run(&tokens(&["-c", "one", "two"])), 2);
}

#[test]
fn command_form_refuses_a_piped_document() {
    // v1 has no document context for -c: a
    // content-bearing pipe beside it is a usage
    // error, decided in the route before any
    // configuration is read. (The whitespace-only
    // pipe — no input at all, by the ask route's
    // rule — proceeds into the command path, so
    // it is pinned at binary level in
    // cli/tests/cli_command.rs, where the child
    // process owns a temp home.)
    assert_eq!(
        run_with_stdin(&tokens(&["-c", "summarize"]), Some("git log output")),
        2
    );
}

#[test]
fn shell_names_distinguish_the_powershell_dialects() {
    // Jojo's ruling: `powershell` is the 5.1
    // dialect, `pwsh` is the 7 dialect — in
    // explicit selection as in detection.
    assert_eq!(parse_shell_dialect("powershell"), Some(ShellDialect::PowerShell51));
    assert_eq!(parse_shell_dialect("pwsh"), Some(ShellDialect::PowerShell7));
    assert_eq!(parse_shell_dialect("cmd"), Some(ShellDialect::Cmd));
    assert_eq!(parse_shell_dialect("bash"), Some(ShellDialect::Bash));
    assert_eq!(parse_shell_dialect("sh"), Some(ShellDialect::Sh));
    assert_eq!(parse_shell_dialect("zsh"), Some(ShellDialect::Zsh));
    assert_eq!(parse_shell_dialect("fish"), Some(ShellDialect::Fish));
    assert_eq!(parse_shell_dialect("tcsh"), None);
    assert_eq!(ShellDialect::PowerShell51.prompt_name(), "Windows PowerShell 5.1");
    assert_eq!(ShellDialect::PowerShell7.prompt_name(), "PowerShell 7");
}

#[test]
fn shell_detection_reads_the_env_evidence() {
    use std::collections::HashMap;
    let detect = |pairs: &[(&str, &str)], windows: bool| {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        detect_shell(&|name| map.get(name).cloned(), windows)
    };
    // pwsh 7's footprint: the versioned module
    // path, and the per-user PowerShell\Modules
    // layout.
    assert_eq!(
        detect(
            &[("PSModulePath", "C:\\Program Files\\PowerShell\\7\\Modules")],
            true
        ),
        (ShellDialect::PowerShell7, ShellBasis::Detected)
    );
    assert_eq!(
        detect(
            &[("PSModulePath", "C:\\Users\\u\\Documents\\PowerShell\\Modules;C:\\Program Files\\PowerShell\\7\\Modules")],
            true
        ),
        (ShellDialect::PowerShell7, ShellBasis::Detected)
    );
    // 5.1's footprint: WindowsPowerShell paths —
    // including its per-user Modules path, whose
    // `powershell\modules` substring must NOT
    // trip the pwsh check (no leading separator
    // before `powershell` there).
    assert_eq!(
        detect(
            &[("PSModulePath", "C:\\Users\\u\\Documents\\WindowsPowerShell\\Modules;C:\\Program Files\\WindowsPowerShell\\Modules")],
            true
        ),
        (ShellDialect::PowerShell51, ShellBasis::Detected)
    );
    // No PowerShell footprint: COMSPEC names cmd.
    assert_eq!(
        detect(&[("COMSPEC", "C:\\Windows\\system32\\cmd.exe")], true),
        (ShellDialect::Cmd, ShellBasis::Detected)
    );
    // No evidence at all on Windows: the family
    // fallback, named as one.
    assert_eq!(detect(&[], true), (ShellDialect::PowerShell51, ShellBasis::Fallback));
    // Unix: the $SHELL basename for the named
    // shells; an unnamed shell or none at all
    // falls back to sh.
    assert_eq!(
        detect(&[("SHELL", "/bin/bash")], false),
        (ShellDialect::Bash, ShellBasis::Detected)
    );
    assert_eq!(
        detect(&[("SHELL", "/usr/local/bin/zsh")], false),
        (ShellDialect::Zsh, ShellBasis::Detected)
    );
    assert_eq!(
        detect(&[("SHELL", "/usr/bin/fish")], false),
        (ShellDialect::Fish, ShellBasis::Detected)
    );
    assert_eq!(
        detect(&[("SHELL", "/bin/tcsh")], false),
        (ShellDialect::Sh, ShellBasis::Fallback)
    );
    assert_eq!(detect(&[], false), (ShellDialect::Sh, ShellBasis::Fallback));
}

#[test]
fn parent_exe_names_map_to_dialects() {
    // The parent layer's recognition set, over
    // exe names as the platforms report them
    // (szExeFile on Windows; the /proc/<ppid>/exe
    // basename on Linux).
    assert_eq!(
        shell_dialect_for_parent_name("pwsh.exe"),
        Some(ShellDialect::PowerShell7)
    );
    assert_eq!(
        shell_dialect_for_parent_name("powershell.exe"),
        Some(ShellDialect::PowerShell51)
    );
    assert_eq!(
        shell_dialect_for_parent_name("bash.exe"),
        Some(ShellDialect::Bash)
    );
    assert_eq!(
        shell_dialect_for_parent_name("bash"),
        Some(ShellDialect::Bash)
    );
    assert_eq!(
        shell_dialect_for_parent_name("cmd.exe"),
        Some(ShellDialect::Cmd)
    );
    assert_eq!(
        shell_dialect_for_parent_name("zsh"),
        Some(ShellDialect::Zsh)
    );
    assert_eq!(
        shell_dialect_for_parent_name("fish"),
        Some(ShellDialect::Fish)
    );
    assert_eq!(
        shell_dialect_for_parent_name("sh"),
        Some(ShellDialect::Sh)
    );
    // Debian's /bin/sh IS dash: the exe name is
    // the binary's own, not the link's.
    assert_eq!(
        shell_dialect_for_parent_name("dash"),
        Some(ShellDialect::Sh)
    );
    // Case does not matter: the snapshot
    // reports the on-disk casing.
    assert_eq!(
        shell_dialect_for_parent_name("PWSH.EXE"),
        Some(ShellDialect::PowerShell7)
    );
    assert_eq!(
        shell_dialect_for_parent_name("PowerShell.exe"),
        Some(ShellDialect::PowerShell51)
    );
    // A path, if one ever arrives, reduces to
    // its file name.
    assert_eq!(
        shell_dialect_for_parent_name("C:\\Program Files\\PowerShell\\7\\pwsh.exe"),
        Some(ShellDialect::PowerShell7)
    );
    assert_eq!(
        shell_dialect_for_parent_name("/usr/bin/bash"),
        Some(ShellDialect::Bash)
    );
    // Unrecognised parents stay silent:
    // terminal hosts, IDEs, other tools, init.
    for name in [
        "WindowsTerminal.exe",
        "explorer.exe",
        "python3.12",
        "systemd",
        "tmux",
        "Code.exe",
        "",
    ] {
        assert_eq!(shell_dialect_for_parent_name(name), None, "{name}");
    }
}

#[test]
fn a_cmd_parent_steps_once_to_the_shell_that_launched_it() {
    let chain = |names: &[&str]| {
        let owned: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        shell_dialect_for_parent_chain(&owned)
    };
    // A recognised immediate parent decides,
    // chain or no chain.
    assert_eq!(chain(&["pwsh.exe"]), Some(ShellDialect::PowerShell7));
    assert_eq!(
        chain(&["pwsh.exe", "explorer.exe"]),
        Some(ShellDialect::PowerShell7)
    );
    assert_eq!(chain(&["bash", "systemd"]), Some(ShellDialect::Bash));
    // The launcher-shim case (A9.4 finding #1):
    // pwsh ran gev-dev.cmd, cmd.exe hosts it
    // and is gev's immediate parent — the step
    // up reaches the shell that actually
    // launched gev.
    assert_eq!(
        chain(&["cmd.exe", "pwsh.exe"]),
        Some(ShellDialect::PowerShell7)
    );
    assert_eq!(
        chain(&["cmd.exe", "powershell.exe"]),
        Some(ShellDialect::PowerShell51)
    );
    assert_eq!(chain(&["cmd.exe", "bash.exe"]), Some(ShellDialect::Bash));
    // An interactive cmd keeps cmd: its own
    // parent is the terminal or Explorer, not
    // a shell — and cmd under cmd stays cmd.
    assert_eq!(chain(&["cmd.exe", "explorer.exe"]), Some(ShellDialect::Cmd));
    assert_eq!(
        chain(&["cmd.exe", "WindowsTerminal.exe"]),
        Some(ShellDialect::Cmd)
    );
    assert_eq!(chain(&["cmd.exe", "cmd.exe"]), Some(ShellDialect::Cmd));
    assert_eq!(chain(&["cmd.exe"]), Some(ShellDialect::Cmd));
    // No parent, or an unrecognised one, stays
    // silent for the env layer to decide.
    assert_eq!(chain(&[]), None);
    assert_eq!(chain(&["WindowsTerminal.exe", "pwsh.exe"]), None);
}

#[test]
fn the_parent_shell_beats_contradictory_env_evidence() {
    use std::collections::HashMap;
    let resolve = |explicit: Option<ShellDialect>,
                   parent: Option<ShellDialect>,
                   pairs: &[(&str, &str)],
                   windows: bool| {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        resolve_command_shell(explicit, parent, &|name| map.get(name).cloned(), windows)
    };
    // pwsh→bash→gev: the environment still
    // carries the pwsh footprint (inherited
    // from the outer shell), the immediate
    // parent is bash — the parent wins.
    assert_eq!(
        resolve(
            None,
            Some(ShellDialect::Bash),
            &[("PSModulePath", "C:\\Program Files\\PowerShell\\7\\Modules")],
            true
        ),
        (ShellDialect::Bash, ShellBasis::Parent)
    );
    // bash→pwsh→gev: the environment says bash
    // ($SHELL, inherited), the immediate
    // parent is pwsh — the parent wins the
    // other way.
    assert_eq!(
        resolve(
            None,
            Some(ShellDialect::PowerShell7),
            &[("SHELL", "/bin/bash")],
            false
        ),
        (ShellDialect::PowerShell7, ShellBasis::Parent)
    );
    // An explicit --shell beats the parent too.
    assert_eq!(
        resolve(Some(ShellDialect::Cmd), Some(ShellDialect::Bash), &[], true),
        (ShellDialect::Cmd, ShellBasis::Explicit)
    );
    // No recognised parent: env detection
    // decides, exactly as before the layer
    // existed.
    assert_eq!(
        resolve(None, None, &[("SHELL", "/bin/zsh")], false),
        (ShellDialect::Zsh, ShellBasis::Detected)
    );
    assert_eq!(
        resolve(None, None, &[], true),
        (ShellDialect::PowerShell51, ShellBasis::Fallback)
    );
}

#[test]
fn the_command_prompt_names_the_dialect() {
    let prompt = command_system_prompt(ShellDialect::PowerShell7, ShellBasis::Explicit);
    assert!(prompt.contains("PowerShell 7"), "{prompt}");
    assert!(prompt.contains("exactly one command"), "{prompt}");
    assert!(prompt.contains("no Markdown code fences"), "{prompt}");
    // The prompt is the CLI's own — never the
    // editor's document-protocol text, and never
    // an invented minor version.
    assert!(!prompt.contains("code-outline viewer"), "{prompt}");
    let prompt51 = command_system_prompt(ShellDialect::PowerShell51, ShellBasis::Detected);
    assert!(prompt51.contains("Windows PowerShell 5.1"), "{prompt51}");
    // On the fallback basis the prompt asks for
    // the family's broadly-compatible syntax.
    let fallback = command_system_prompt(ShellDialect::Sh, ShellBasis::Fallback);
    assert!(fallback.contains("broadly compatible POSIX sh syntax"), "{fallback}");
    let fallback_ps = command_system_prompt(ShellDialect::PowerShell51, ShellBasis::Fallback);
    assert!(fallback_ps.contains("broadly compatible PowerShell syntax"), "{fallback_ps}");
}

#[test]
fn the_parent_basis_prompt_carries_no_fallback_hedge() {
    // A parent-named shell is established, not
    // guessed: the prompt names the dialect and
    // does NOT ask for broadly-compatible
    // syntax — that hedge belongs to the
    // fallback basis alone.
    let prompt = command_system_prompt(ShellDialect::Bash, ShellBasis::Parent);
    assert!(prompt.contains("The user's shell is bash."), "{prompt}");
    assert!(!prompt.contains("broadly compatible"), "{prompt}");
}

#[test]
fn command_output_cleaning_strips_one_fence() {
    // Unfenced: verbatim but for the trim.
    assert_eq!(clean_command_output("git status"), "git status");
    assert_eq!(clean_command_output("  git status \n"), "git status");
    // One surrounding fence goes, with or
    // without a language tag.
    assert_eq!(clean_command_output("```\ngit status\n```"), "git status");
    assert_eq!(
        clean_command_output("```powershell\nGet-ChildItem -Recurse\n```"),
        "Get-ChildItem -Recurse"
    );
    assert_eq!(clean_command_output("```git status```"), "git status");
    // A multi-line command survives whole.
    assert_eq!(
        clean_command_output("```bash\nls -la\nwc -l\n```"),
        "ls -la\nwc -l"
    );
    // Text that merely contains backticks is
    // not a fence and stays verbatim.
    assert_eq!(
        clean_command_output("echo `date`"),
        "echo `date`"
    );
}

#[test]
fn command_output_cleaning_strips_think_blocks() {
    // Follow-up 4 (aichat's cleaner, via Hana's
    // reference; Jojo's adoption): reasoning the
    // model leaked into the reply as a think
    // block is not part of the command. The
    // pinned order is think-strip → trim →
    // fence-strip → trim.
    // A paired block before the command goes
    // whole; the command survives.
    assert_eq!(
        clean_command_output("<think>The user wants recent commits.</think>\ngit status"),
        "git status"
    );
    // Multiline blocks, the `<thinking>`
    // spelling, and case-insensitivity.
    assert_eq!(
        clean_command_output("<thinking>\nfirst line\nsecond line\n</thinking>\nls -la"),
        "ls -la"
    );
    assert_eq!(
        clean_command_output("<THINK>loud reasoning</THINK>  git status"),
        "git status"
    );
    // A fence INSIDE the block goes with it —
    // it is never mistaken for the command's
    // own fence.
    assert_eq!(
        clean_command_output("<think>maybe:\n```\nfoo\n```\n</think>\ngit status"),
        "git status"
    );
    // The block goes first, so a fenced command
    // after it still loses its fence to the
    // fence step.
    assert_eq!(
        clean_command_output("<think>plan</think>\n```bash\ngit status\n```"),
        "git status"
    );
    // An unclosed tag takes the rest of the
    // reply: text before it survives, and a
    // reply that opens a block and never
    // leaves it cleans to nothing.
    assert_eq!(
        clean_command_output("git status\n<think>trailing reasoning"),
        "git status"
    );
    assert_eq!(clean_command_output("<think>reasoning that never ends"), "");
    // Replies with no command in them clean to
    // empty — the caller fails those as a
    // no-command generation (the seam pin
    // below), never prints or copies them.
    assert_eq!(clean_command_output("<think>only reasoning</think>"), "");
    assert_eq!(clean_command_output(""), "");
    assert_eq!(clean_command_output("  \n\t "), "");
    assert_eq!(clean_command_output("```\n```"), "");
    // A tag name that merely starts alike is
    // not a think tag, and a stray close tag
    // opens nothing.
    assert_eq!(
        clean_command_output("echo <thinkingfoo>"),
        "echo <thinkingfoo>"
    );
    assert_eq!(clean_command_output("echo </think>"), "echo </think>");
}

#[test]
fn command_with_no_command_fails_without_touching_the_clipboard() {
    // Follow-up 4's failure pin, over the
    // scripted seam on a terminal: a think-only
    // reply (and, the same shape, a
    // whitespace-only one) fails as a named
    // generation failure — exit 1, the
    // no-command note, and NO clipboard attempt
    // of either kind (no copy recorded, no copy
    // note). Stdout is empty by construction:
    // emit_command returns before the write.
    let mut prompt = ScriptedPrompt::new().with_terminal();
    let code = emit_command("<think>only reasoning, no command</think>", &mut prompt);
    assert_eq!(code, 1);
    assert!(
        prompt.copies.is_empty(),
        "no clipboard attempt for a failed generation: {:?}",
        prompt.copies
    );
    assert!(
        prompt.notes_text().contains("gev: the model returned no command"),
        "the failure is named: {}",
        prompt.notes_text()
    );
    assert!(
        !prompt.notes_text().contains("copied to clipboard")
            && !prompt.notes_text().contains("could not copy"),
        "no copy note of either kind: {}",
        prompt.notes_text()
    );
    let mut prompt = ScriptedPrompt::new().with_terminal();
    let code = emit_command("  \n ", &mut prompt);
    assert_eq!(code, 1);
    assert!(prompt.copies.is_empty());
    assert!(
        prompt.notes_text().contains("gev: the model returned no command"),
        "the failure is named: {}",
        prompt.notes_text()
    );
}

// Non-Windows only since follow-up 3: OSC 52
// is the clipboard mechanism there alone —
// Windows sets the clipboard through the API
// and compiles no sequence at all.
#[cfg(not(windows))]
#[test]
fn osc52_sequence_matches_the_editor_framing() {
    // The editor's own vectors (its clipboard
    // tests): the CLI's encoder must produce
    // the identical bytes — one framing across
    // the product.
    assert_eq!(osc52_sequence("fn"), "\x1b]52;c;Zm4=\x07");
    assert_eq!(osc52_sequence(""), "\x1b]52;c;\x07");
    // Base64 padding, exercised both ways: a
    // 20-byte command pads with one '=', a
    // 22-byte command with '=='.
    assert_eq!(
        osc52_sequence("git log --oneline -5"),
        "\x1b]52;c;Z2l0IGxvZyAtLW9uZWxpbmUgLTU=\x07"
    );
    assert_eq!(
        osc52_sequence("Get-ChildItem -Recurse"),
        "\x1b]52;c;R2V0LUNoaWxkSXRlbSAtUmVjdXJzZQ==\x07"
    );
    // Non-ASCII text rides as its UTF-8 bytes.
    assert_eq!(
        osc52_sequence("echo héllo"),
        "\x1b]52;c;ZWNobyBow6lsbG8=\x07"
    );
}

#[test]
fn command_clipboard_copy_is_attempted_iff_terminal() {
    // The seam pin for the -c clipboard copy,
    // adapted for follow-up 3 (the seam now
    // performs the copy and reports its
    // outcome, where follow-up 2 recorded the
    // emitted sequence): over a terminal seam
    // the copy is attempted with exactly the
    // text handed in — which the caller has
    // already cleaned — and the success note
    // accompanies a successful copy.
    let mut prompt = ScriptedPrompt::new().with_terminal();
    copy_command_to_clipboard(&mut prompt, "git log --oneline -5");
    assert_eq!(prompt.copies, vec!["git log --oneline -5".to_string()]);
    assert!(
        prompt.notes_text().contains("gev: copied to clipboard"),
        "the success note accompanies a successful copy: {}",
        prompt.notes_text()
    );
    // Off a terminal (a pipe, a redirect,
    // captured output): no attempt, no note —
    // the run is exactly today's.
    let mut prompt = ScriptedPrompt::new();
    copy_command_to_clipboard(&mut prompt, "git log --oneline -5");
    assert!(prompt.copies.is_empty(), "no copy attempt off a terminal");
    assert!(
        prompt.notes.is_empty(),
        "no clipboard note off a terminal: {}",
        prompt.notes_text()
    );
}

#[test]
fn command_clipboard_copy_never_claims_a_failed_copy() {
    // Follow-up 3's honesty pin (Jojo's ruling:
    // the note claims `copied` only when the
    // copy actually succeeded — the mintty run
    // claimed it over an unchanged clipboard):
    // the scripted seam reports the copy failed.
    // The attempt was still made, but the note
    // is the distinct failure wording and the
    // success claim never appears.
    let mut prompt = ScriptedPrompt::new().with_terminal().with_copy_failure();
    copy_command_to_clipboard(&mut prompt, "git log --oneline -5");
    assert_eq!(prompt.copies, vec!["git log --oneline -5".to_string()]);
    assert!(
        prompt.notes_text().contains("could not copy to clipboard"),
        "the failure is reported in plain words: {}",
        prompt.notes_text()
    );
    assert!(
        !prompt.notes_text().contains("gev: copied to clipboard"),
        "a failed copy is never claimed as copied: {}",
        prompt.notes_text()
    );
}

// ---- A8f snapshot identity -------------------

#[test]
fn normalize_lines_normalizes_text() {
    assert_eq!(normalize_lines(""), Vec::<String>::new());
    assert_eq!(normalize_lines("a\n"), vec!["a"]);
    assert_eq!(normalize_lines("a\n\n"), vec!["a", ""]);
    assert_eq!(normalize_lines("a\r\nb\rc"), vec!["a", "b", "c"]);
    assert_eq!(normalize_lines("\u{feff}fn main() {}"), vec!["fn main() {}"]);
}

#[test]
fn a_snapshot_doc_builds_context_from_its_lines() {
    let doc = SnapshotDoc {
        name: "sample.rs".to_string(),
        header: "sample.rs".to_string(),
        lang: "rust".to_string(),
        lines: normalize_lines(
            "fn alpha() {\n    needle(); needle();\n}\n\nfn beta() {\n    needle();\n}\n",
        ),
    };
    // Every policy uses the same whole-file plain-view framing.
    for policy in [
        gev_ai::client::ContextPolicy::View,
        gev_ai::client::ContextPolicy::Folded,
        gev_ai::client::ContextPolicy::Full,
    ] {
        let message = doc.context_message(policy, "what does beta do?");
        assert!(message.contains("File: sample.rs (rust)"));
        assert!(message.contains("View:\nsample.rs\n    1  fn alpha() {"));
        assert!(message.contains("    5  fn beta() {"));
        assert!(message.contains("fn beta() {"));
        assert!(message.ends_with("Question: what does beta do?"));
        assert!(!message.contains("Target:"));
        assert!(!message.contains("Outline:"));
    }
}

#[test]
fn a_plain_document_view_numbers_every_line() {
    let doc = SnapshotDoc {
        name: "nested.rs".to_string(),
        header: "nested.rs".to_string(),
        lang: "rust".to_string(),
        lines: normalize_lines(
            "struct App {\n    count: u32,\n}\n\nimpl App {\n    fn new() -> App {\n        App { count: 0 }\n    }\n\n    fn bump(&mut self) {\n        self.count += 1;\n    }\n}\n",
        ),
    };
    assert_eq!(
        doc.view_text(),
        "nested.rs\n    1  struct App {\n    2      count: u32,\n    3  }\n    4  \n    5  impl App {\n    6      fn new() -> App {\n    7          App { count: 0 }\n    8      }\n    9  \n    10      fn bump(&mut self) {\n    11          self.count += 1;\n    12      }\n    13  }\n"
    );
    // Every policy sends the same one-framing whole-file view; no
    // target/reference-only note and no extra source block.
    for policy in [
        gev_ai::client::ContextPolicy::View,
        gev_ai::client::ContextPolicy::Folded,
        gev_ai::client::ContextPolicy::Full,
    ] {
        let message = doc.context_message(policy, "how does bump work?");
        assert!(message.contains("View:\nnested.rs\n    1  struct App {"));
        assert!(message.contains("        self.count += 1;"));
        assert!(!message.contains("Target:"));
        assert!(!message.contains("reference only"));
        assert!(!message.contains("```"));
    }
}

// ---- A8f invocation-local selection ----------

const TWO_PROVIDERS: &str = "\
[[providers]]
name = \"Alpha\"
base_url = \"http://127.0.0.1:9101/v1\"
model = \"stub/alpha-1\"
auth = \"none\"

[[providers]]
name = \"Beta\"
base_url = \"http://127.0.0.1:9102/v1\"
model = \"stub/beta-1\"
auth = \"none\"
";

#[test]
fn resolve_selection_applies_overrides_for_one_invocation() {
    let providers = AiProviders::from_toml_str(TWO_PROVIDERS);
    let slice = gev_ai::aistate::AiSlice::default();
    // No override: the standing resolution.
    let cfg = resolve_selection(
        &providers,
        &slice,
        &Selection::NONE,
        std::path::Path::new("/nonexistent-profiles"),
    )
    .unwrap();
    assert_eq!(cfg.provider_name, "Alpha");
    assert_eq!(cfg.model, "stub/alpha-1");
    // --provider only: Beta under its own model.
    let sel = Selection {
        provider: Some("Beta".to_string()),
        model: None,
        profile: None,
        shell: None,
    };
    let cfg = resolve_selection(&providers, &slice, &sel, std::path::Path::new("/nonexistent-profiles")).unwrap();
    assert_eq!(cfg.provider_name, "Beta");
    assert_eq!(cfg.model, "stub/beta-1");
    // --provider + --model.
    let sel = Selection {
        provider: Some("Beta".to_string()),
        model: Some("stub/beta-9".to_string()),
        profile: None,
        shell: None,
    };
    let cfg = resolve_selection(&providers, &slice, &sel, std::path::Path::new("/nonexistent-profiles")).unwrap();
    assert_eq!(cfg.model, "stub/beta-9");
    // --model only: the standing provider, the
    // one-off model.
    let sel = Selection {
        provider: None,
        model: Some("stub/alpha-9".to_string()),
        profile: None,
        shell: None,
    };
    let cfg = resolve_selection(&providers, &slice, &sel, std::path::Path::new("/nonexistent-profiles")).unwrap();
    assert_eq!(cfg.provider_name, "Alpha");
    assert_eq!(cfg.model, "stub/alpha-9");
    // Legacy state model overrides are no longer read: --provider Beta
    // resolves Beta's own definition model when no --model is given.
    let slice = gev_ai::aistate::AiSlice {
        models: vec![("Beta".to_string(), "stub/beta-7".to_string())],
        ..Default::default()
    };
    let sel = Selection {
        provider: Some("Beta".to_string()),
        model: None,
        profile: None,
        shell: None,
    };
    let cfg = resolve_selection(&providers, &slice, &sel, std::path::Path::new("/nonexistent-profiles")).unwrap();
    assert_eq!(cfg.model, "stub/beta-1");
}

#[test]
fn c1_ask_args_carry_a_profile_name() {
    let parsed = parse_ask_args(&[
        "--profile".to_string(),
        "research".to_string(),
        "hello".to_string(),
    ])
    .unwrap();
    assert_eq!(parsed.profile.as_deref(), Some("research"));
    assert_eq!(
        parsed.question_tokens.as_deref(),
        Some(&["hello".to_string()][..])
    );
    // A profile flag inside the question is a usage
    // error, like every ask flag.
    assert!(parse_ask_args(&[
        "hello".to_string(),
        "--profile".to_string(),
        "research".to_string(),
    ])
    .is_err());
}

#[test]
fn c1_resolve_selection_named_profile_is_a_closed_regime() {
    // Two providers; the state pick names Beta and a
    // state override dresses Alpha — a named profile
    // naming Alpha must ignore both.
    let providers = AiProviders::from_toml_str(TWO_PROVIDERS);
    let mut slice = gev_ai::aistate::AiSlice::default();
    slice.provider = Some("Beta".to_string());
    slice.set_model("Alpha", "legacy-override");
    let dir = gev_ai::temp::TestDir::new("gev-c1-resolve");
    std::fs::write(
        dir.join("research.toml"),
        "provider = \"Alpha\"\n",
    )
    .unwrap();
    let sel = Selection {
        profile: Some("research".to_string()),
        ..Selection::NONE
    };
    let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
    assert_eq!(cfg.provider_name, "Alpha");
    assert_eq!(cfg.model, "stub/alpha-1", "the state override is not read under a named profile");
    assert_eq!(cfg.profile_name, "research");
    // A missing named profile refuses (D4).
    let sel = Selection {
        profile: Some("ghost".to_string()),
        ..Selection::NONE
    };
    assert!(resolve_selection(&providers, &slice, &sel, &dir).is_err());
    // The assignment path resolves the same way.
    slice.profile_cli = Some("research".to_string());
    let cfg = resolve_selection(&providers, &slice, &Selection::NONE, &dir).unwrap();
    assert_eq!(cfg.profile_name, "research");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn e2_n2_ensure_model_saves_an_omitted_provider_profile_pick() {
    // E2/N2 (Hana's PTY reproduction): a profile
    // that OMITS its provider resolves to the
    // first defined provider; a typed model pick
    // under it must SAVE — provider and model
    // together — not report "for this run only"
    // and loop against the freshness gate.
    let home = FlowHome::new("e2-n2");
    let profiles = home.root.join(".config").join("gev").join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("research.toml"),
        "system_prompt_extra = \"hi\"\n",
    )
    .unwrap();
    let provider = gev_ai::client::Provider {
        name: "Alpha".to_string(),
        // Port 9: discovery refuses instantly, so
        // the flow takes the typed-entry path.
        base_url: "http://127.0.0.1:9/v1".to_string(),
        model: String::new(),
        api_key_env: String::new(),
        auth: gev_ai::client::AuthMethod::None,
        credential: String::new(),
    };
    let mut cfg = gev_ai::client::config_for(
        &provider,
        None,
        "",
        gev_ai::client::ContextPolicy::default(),
    );
    cfg.profile_name = "research".to_string();
    let mut prompt = ScriptedPrompt::new().with_line("picked-model");
    let state = home.state();
    ensure_model(&mut prompt, Some(&state), &mut cfg, None)
        .expect("the pick flow completes");
    assert_eq!(cfg.model, "picked-model");
    let notes = prompt.notes_text();
    assert!(
        !notes.contains("for this run only"),
        "the pick was saved, not run-only: {notes}"
    );
    let loaded = gev_ai::profile::load_profile(&profiles, "research").unwrap();
    assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
    assert_eq!(loaded.model.as_deref(), Some("picked-model"));
}

#[test]
fn resolve_selection_refuses_unknown_and_blocked_names() {
    let providers = AiProviders::from_toml_str(TWO_PROVIDERS);
    let slice = gev_ai::aistate::AiSlice::default();
    let sel = Selection {
        provider: Some("NeverExisted".to_string()),
        model: None,
        profile: None,
        shell: None,
    };
    let err = resolve_selection(&providers, &slice, &sel, std::path::Path::new("/nonexistent-profiles"))
        .expect_err("an unknown provider is an error, not a fallthrough");
    assert!(err.contains("NeverExisted"), "the error names it: {err}");
    // A name under a removal block resolves to
    // the blocked stand-in — the override does
    // not lift the block and does not substitute
    // another provider.
    let slice = gev_ai::aistate::AiSlice {
        blocked: vec![gev_ai::aistate::BlockedSelection {
            name: "Beta".to_string(),
            reason: "removed".to_string(),
        }],
        ..Default::default()
    };
    let sel = Selection {
        provider: Some("Beta".to_string()),
        model: None,
        profile: None,
        shell: None,
    };
    let err = resolve_selection(&providers, &slice, &sel, std::path::Path::new("/nonexistent-profiles"))
        .expect_err("a blocked name is an ordinary configuration error");
    assert!(err.contains("Beta") && err.contains("removed"), "{err}");
}

#[test]
fn agent_flag_is_a_noop_alias_and_no_shell_opts_out() {
    let parsed = parse_ask_args(&tokens(&["-a", "task"])).unwrap();
    assert_eq!(parsed.shell, Some(true));
    assert_eq!(parsed.question_tokens.as_deref(), Some(&["task".to_string()][..]));

    let parsed = parse_ask_args(&tokens(&[
        "-a", "--provider", "DeepSeek", "--model", "r1", "task",
    ]))
    .unwrap();
    assert_eq!(parsed.shell, Some(true));
    assert_eq!(parsed.provider.as_deref(), Some("DeepSeek"));
    assert_eq!(parsed.model.as_deref(), Some("r1"));

    let parsed = parse_ask_args(&tokens(&["--agent", "task"])).unwrap();
    assert_eq!(parsed.shell, Some(true));
    let parsed = parse_ask_args(&tokens(&["--no-shell", "task"])).unwrap();
    assert_eq!(parsed.shell, Some(false));
    let parsed = parse_ask_args(&tokens(&["task"])).unwrap();
    assert_eq!(parsed.shell, None);
    assert!(parse_ask_args(&tokens(&["task", "-a"])).is_err());
    assert!(parse_ask_args(&tokens(&["task", "--agent"])).is_err());

    // -a composes with -c as a no-op; -c never executes.
    for args in [
        &["-a", "-c", "instruction"][..],
        &["--agent", "-c", "instruction"][..],
        &["-c", "instruction", "-a"][..],
        &["-c", "instruction", "--agent"][..],
        &["--no-shell", "-c", "instruction"][..],
    ] {
        let parsed = parse_command_args(&tokens(args))
            .expect("the -c form is recognised")
            .unwrap_or_else(|err| panic!("{args:?}: {}", err.render()));
        assert_eq!(parsed.selection.shell, Some(false));
    }

    // --no-shell cannot be honoured by the daemon route.
    assert_eq!(run(&tokens(&["--no-shell", "--backend", "daemon", "task"])), 2);
    assert_eq!(run(&tokens(&["--no-shell", "--session", "new", "task"])), 2);
    assert_eq!(run(&tokens(&["--no-shell", "--detach", "task"])), 2);
}

#[test]
fn shell_is_on_by_default_and_profile_opt_out_is_respected() {
    let providers = AiProviders::from_toml_str(TWO_PROVIDERS);
    let slice = gev_ai::aistate::AiSlice::default();
    let dir = gev_ai::temp::TestDir::new("gev-agent-resolve");
    std::fs::write(
        dir.join("quiet.toml"),
        "provider = \"Alpha\"\n[capabilities]\nshell = false\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("shell.toml"),
        "provider = \"Alpha\"\n[capabilities]\nshell = true\n",
    )
    .unwrap();
    std::fs::write(dir.join("plain.toml"), "provider = \"Alpha\"\n").unwrap();

    // Default profile: shell on with no flag at all.
    let cfg = resolve_selection(&providers, &slice, &Selection::NONE, &dir).unwrap();
    assert!(cfg.capabilities.shell);

    // --no-shell opts out for one ask.
    let sel = Selection {
        shell: Some(false),
        ..Selection::NONE
    };
    let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
    assert!(!cfg.capabilities.shell);

    // A profile that omits the setting takes the on default.
    let sel = Selection {
        profile: Some("plain".to_string()),
        ..Selection::NONE
    };
    let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
    assert!(cfg.capabilities.shell);

    // An explicit profile opt-out is a standing opt-out...
    let sel = Selection {
        provider: Some("Beta".to_string()),
        model: Some("override-model".to_string()),
        profile: Some("quiet".to_string()),
        shell: None,
    };
    let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
    assert_eq!(cfg.provider_name, "Beta");
    assert_eq!(cfg.model, "override-model");
    assert_eq!(cfg.profile_name, "quiet");
    assert!(!cfg.capabilities.shell);

    // ...which -a overrides for one ask.
    let sel = Selection {
        shell: Some(true),
        ..sel
    };
    let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
    assert!(cfg.capabilities.shell);

    // Explicit profile opt-in still works, and --no-shell beats it.
    let sel = Selection {
        profile: Some("shell".to_string()),
        ..Selection::NONE
    };
    let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
    assert!(cfg.capabilities.shell);
    let sel = Selection {
        shell: Some(false),
        ..sel
    };
    let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
    assert!(!cfg.capabilities.shell);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn there_is_no_ask_verb() {
    // `ask` as a first token is not a verb: it
    // is simply the first word of a question,
    // so it falls to the implicit route (here,
    // a two-token question whose first token is
    // not path-like is a question, not a route).
    assert_eq!(path_like_input(&tokens(&["ask", "me"])), None);
}

#[test]
fn config_and_model_shapes_route_as_usage_errors() {
    // `open`/`new` left this pin at A8c: they
    // delegate to a real companion process now,
    // so their routing is covered at binary
    // level (tests/cli_delegate.rs), not by an
    // in-process exit code.
    //
    // Bare `gev config` prints usage (Part 2 will
    // make it the interactive page); help is 0 and
    // unknown verbs are 2. The `model` shapes below
    // are decided before any path is consulted, so
    // they are safe to pin in-process with no home
    // staged.
    assert_eq!(run(&tokens(&["config"])), 2);
    assert_eq!(run(&tokens(&["config", "--help"])), 0);
    assert_eq!(run(&tokens(&["config", "bogus"])), 2);
    assert_eq!(run(&tokens(&["--bogus"])), 2);
    assert_eq!(run(&tokens(&[])), 2);
    assert_eq!(run(&tokens(&["model", "--help"])), 0);
    assert_eq!(run(&tokens(&["model", "bogus"])), 2);
    assert_eq!(run(&tokens(&["model", "edit", "X"])), 2);
    assert_eq!(run(&tokens(&["model", "test"])), 2);
    assert_eq!(run(&tokens(&["model", "use"])), 2);
    assert_eq!(run(&tokens(&["model", "rm"])), 2);
    assert_eq!(run(&tokens(&["model", "key"])), 2);
    assert_eq!(run(&tokens(&["model", "list", "extra"])), 2);
    assert_eq!(run(&tokens(&["model", "add", "extra"])), 2);
    assert_eq!(run(&tokens(&["model", "use", "--help"])), 2);
}

#[test]
fn help_and_version_are_zero() {
    assert_eq!(run(&tokens(&["--help"])), 0);
    assert_eq!(run(&tokens(&["-h"])), 0);
    assert_eq!(run(&tokens(&["--help-all"])), 0);
    assert_eq!(run(&tokens(&["--no-color", "--help"])), 0);
    assert_eq!(run(&tokens(&["--help-all", "--no-color"])), 0);
    assert_eq!(run(&tokens(&["--version"])), 0);
}

#[test]
fn help_routes_accept_no_color_forms_and_never_route_a_help_subcommand() {
    let os = |parts: &[&str]| {
        parts
            .iter()
            .map(|part| std::ffi::OsString::from(*part))
            .collect::<Vec<_>>()
    };
    assert_eq!(parse_help_invocation(&os(&["--help"])), Some((Page::Main, false)));
    assert_eq!(parse_help_invocation(&os(&["-h"])), Some((Page::Main, false)));
    assert_eq!(parse_help_invocation(&os(&["--help-all"])), Some((Page::All, false)));
    assert_eq!(
        parse_help_invocation(&os(&["--no-color", "--help"])),
        Some((Page::Main, true))
    );
    assert_eq!(
        parse_help_invocation(&os(&["--help-all", "--no-color"])),
        Some((Page::All, true))
    );
    assert_eq!(parse_help_invocation(&os(&["help"])), None);
    assert_eq!(parse_help_invocation(&os(&["--help", "extra"])), None);
    assert_eq!(parse_help_invocation(&os(&["--help", "--help-all"])), None);
}

#[test]
fn main_help_is_the_one_screen_layout() {
    let main = help::render(Page::Main, false);
    assert!(main.starts_with("gev — AI, right in your terminal\n"));
    for header in ["USAGE", "EDIT", "CONFIGURE", "OPTIONS"] {
        assert!(main.contains(&format!("\n{header}\n")), "missing {header}: {main}");
    }
    assert_eq!(
        main.lines().filter(|line| line.starts_with("    ")).count(),
        18,
        "the main page lists 18 items: {main}"
    );
    for item in [
        "gev \"question\"",
        "gev -a \"task\"",
        "gev -c \"instruction\"",
        "gev --file <path> \"…\"",
        "… | gev \"question\"",
        "gev pro",
        "gev pro \"task\"",
        "gev open <path>",
        "gev new <path>",
        "gev model",
        "gev profile",
        "gev config",
        "gev ext",
        "--provider <name>",
        "--model <id>",
        "--profile <name>",
        "--version",
        "--update",
        "Config:  ~/.config/gev/ai.toml",
        "More:    gev --help-all",
    ] {
        assert!(main.contains(item), "missing {item}: {main}");
    }
    for moved in [
        "--detach",
        "--attach",
        "--cancel-turn",
        "--serve-ai",
        "gev daemon",
        "gev --session",
        "--close-session",
        "--rollback",
        "--log",
        "--shell",
        "EXIT CODES",
        "RESEARCH LOGS",
        "gev -- ",
        "bypass",
        "NEED",
        "Empty GEV_AI_LOG_DIR",
    ] {
        assert!(!main.contains(moved), "{moved} belongs off the main page: {main}");
    }
    assert!(main.lines().count() <= 30, "main help fits one screen: {main}");
    assert!(
        main.lines().all(|line| line.chars().count() <= 80),
        "main help fits 80 columns: {main}"
    );
}

#[test]
fn advanced_help_groups_the_moved_machinery() {
    let all = help::render(Page::All, false);
    assert!(all.starts_with("gev — advanced\n"));
    for header in [
        "SESSIONS",
        "DAEMON",
        "SHELL EXECUTION",
        "LOGGING",
        "CONFIG",
        "MAINTENANCE",
        "EXIT CODES",
    ] {
        assert!(all.contains(&format!("\n{header}\n")), "missing {header}: {all}");
    }
    for item in [
        "gev pro",
        "gev pro \"task\"",
        "gev session list",
        "gev session resume <id>",
        "gev session delete <id>",
        "gev --session new \"…\"",
        "gev --session <id> \"…\"",
        "gev --close-session <id>",
        "gev daemon start|stop|restart|status|logs",
        "gev --serve-ai",
        "gev --detach \"…\"",
        "gev --attach <turn>",
        "gev --cancel-turn <turn>",
        "gev --no-shell \"question\"",
        "gev -c \"instruction\"",
        "gev -c --shell <name> \"…\"",
        "gev --log \"question\"",
        "gev --no-log \"question\"",
        "gev config list",
        "gev config set <key> <value>",
        "gev config unset <key>",
        "~/.config/gev/ai.toml",
        "~/.config/gev/profiles/",
        "GEV_CONFIG_DIR",
        "gev --update",
        "gev --rollback",
        "gev --version",
        "0 success · 1 failure · 2 usage error",
        "3 unconfirmed shell shutdown · 130 interrupted",
    ] {
        assert!(all.contains(item), "missing {item}: {all}");
    }
    assert!(all.contains("The daemon uses its own proxy environment and config."));
    assert!(all.contains("Restart it to pick up new settings."));
    assert!(all.contains("Shell execution is on by default;"));
    assert!(all.contains("-a/--agent is accepted and does nothing."));
    assert!(all.contains("force recording this ask"));
    assert!(all.contains("skip recording this ask"));
    assert!(all.contains("Asks record by default from the profile's recording setting;"));
    assert!(all.contains("--log and --no-log override for one ask."));
    assert!(all.contains("Recordings: ~/.gev/sessions (GEV_AI_LOG_DIR overrides)."));
    assert!(all.contains("gev --markdown \"…\""));
    assert!(all.contains("gev --no-quiet \"…\""));
    assert!(!all.contains("Empty GEV_AI_LOG_DIR"), "logging fine print lives in docs");
    assert!(!all.contains("leading --log"), "logging fine print lives in docs");
    assert!(all.contains("gev config list"), "config verbs are advertised");
    assert!(
        all.lines().all(|line| line.chars().count() <= 80),
        "advanced help fits 80 columns: {all}"
    );
}

// ---- A8b setup-flow tests ---------------------
//
// The flow driven end-to-end in-process: a
// scripted Prompt (the same seam the terminal
// implementation uses), a temp config home, and
// a local stub provider under the standing
// BLOCKING-socket discipline (blocking listener,
// blocking reads, dropped connections counted —
// docs/archive/checkpoints/A7B-WINDOWS-FAILURE-RECORD.md). No real TTY,
// no real network, no mocking framework.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const FLOW_SECRET: &str = "<redacted>";
const FLOW_REPLY: &str = "Alpha answers from the setup flow.";

#[derive(Default)]
struct ScriptedPrompt {
    interactive: bool,
    /// Models the real terminal for the seams
    /// that gate on it (the model picker, the
    /// `-c` clipboard copy): `is_terminal`
    /// reports this flag.
    terminal: bool,
    lines: VecDeque<Option<String>>,
    secrets: VecDeque<Option<String>>,
    confirms: VecDeque<bool>,
    file_store_on_key_entry: Option<PathBuf>,
    notes: Vec<String>,
    /// The texts the clipboard seam was asked
    /// to copy, verbatim — the clipboard pins
    /// read the attempts from this record.
    copies: Vec<String>,
    /// What the scripted clipboard copy
    /// reports: success, unless a test scripts
    /// the failure (`with_copy_failure`).
    copy_result: bool,
    /// Every prompt call, in order, as
    /// `line:<label>` / `secret:<label>` /
    /// `confirm:<label>` — the A8e follow-up's
    /// order pins read the flow's shape from
    /// this record (which question came first,
    /// and which questions were never asked).
    calls: Vec<String>,
}

impl ScriptedPrompt {
    fn new() -> ScriptedPrompt {
        ScriptedPrompt {
            interactive: true,
            copy_result: true,
            ..Default::default()
        }
    }
    fn with_line(mut self, line: &str) -> ScriptedPrompt {
        self.lines.push_back(Some(line.to_string()));
        self
    }
    fn with_secret(mut self, secret: &str) -> ScriptedPrompt {
        self.secrets.push_back(Some(secret.to_string()));
        self
    }
    fn with_confirm(mut self, yes: bool) -> ScriptedPrompt {
        self.confirms.push_back(yes);
        self
    }
    fn with_file_store_on_key_entry(mut self, ai_path: PathBuf) -> ScriptedPrompt {
        self.file_store_on_key_entry = Some(ai_path);
        self
    }
    fn with_terminal(mut self) -> ScriptedPrompt {
        self.terminal = true;
        self
    }
    fn with_copy_failure(mut self) -> ScriptedPrompt {
        self.copy_result = false;
        self
    }
    fn notes_text(&self) -> String {
        self.notes.join("\n")
    }
}

impl Prompt for ScriptedPrompt {
    fn interactive(&self) -> bool {
        self.interactive
    }
    fn is_terminal(&self) -> bool {
        self.terminal
    }
    fn note(&mut self, text: &str) {
        self.notes.push(text.to_string());
    }
    fn copy_to_clipboard(&mut self, text: &str) -> bool {
        self.copies.push(text.to_string());
        self.copy_result
    }
    fn line(&mut self, label: &str) -> Option<String> {
        self.calls.push(format!("line:{label}"));
        self.lines.pop_front().flatten()
    }
    fn secret(&mut self, label: &str) -> Option<String> {
        self.calls.push(format!("secret:{label}"));
        if let Some(path) = self.file_store_on_key_entry.take() {
            // First-run creates the config before it prompts for the key.
            // Use the fixture's own store to avoid the account-wide keyring.
            let text = std::fs::read_to_string(&path).unwrap();
            let auto = "\nstorage = \"auto\"\n";
            assert!(text.contains(auto), "first-run wrote the default storage policy");
            std::fs::write(path, text.replacen(auto, "\nstorage = \"file\"\n", 1)).unwrap();
        }
        self.secrets.pop_front().flatten()
    }
    fn confirm(&mut self, label: &str) -> bool {
        self.calls.push(format!("confirm:{label}"));
        self.confirms.pop_front().unwrap_or(false)
    }
}

struct FlowHome {
    root: gev_ai::temp::TestDir,
}

impl FlowHome {
    fn new(tag: &str) -> FlowHome {
        let root = gev_ai::temp::TestDir::new(&format!("gev-a8b-{tag}"));
        let cfg = root.join(".config").join("gev");
        std::fs::create_dir_all(&cfg).unwrap();
        gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(&cfg)
            .unwrap();
        FlowHome { root }
    }
    fn ai(&self) -> PathBuf {
        self.root.join(".config").join("gev").join("ai.toml")
    }
    fn state(&self) -> PathBuf {
        self.root.join(".config").join("gev").join("state.toml")
    }
    fn gevcard(&self) -> PathBuf {
        self.root.join(".config").join("gev").join("gevcard.toml")
    }
}

impl Drop for FlowHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct FlowStub {
    base_url: String,
    addr: std::net::SocketAddr,
    heads: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<String>>>,
    dropped: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn flow_find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn flow_serve(
    stream: &mut std::net::TcpStream,
    models_ok: bool,
    heads: &Mutex<Vec<String>>,
    bodies: &Mutex<Vec<String>>,
    replies: &mut impl Iterator<Item = FlowReply>,
) -> bool {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut body_at = None;
    while body_at.is_none() {
        match stream.read(&mut chunk) {
            Ok(0) => return false,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = flow_find(&buf, b"\r\n\r\n") {
                    body_at = Some(pos + 4);
                }
            }
            Err(_) => return false,
        }
    }
    let body_at = body_at.unwrap();
    let head = String::from_utf8_lossy(&buf[..body_at]).to_string();
    let len: usize = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse().ok())
        })
        .unwrap_or(0);
    while buf.len() < body_at + len {
        match stream.read(&mut chunk) {
            Ok(0) => return false,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return false,
        }
    }
    heads.lock().unwrap_or_else(|e| e.into_inner()).push(head.clone());
    bodies
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(String::from_utf8_lossy(&buf[body_at..body_at + len]).into_owned());
    let response = if head.contains(" /models") || head.contains("/models ") {
        if models_ok {
            let body = "{\"data\":[{\"id\":\"stub/alpha-1\"},{\"id\":\"stub/beta-2\"}]}";
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
        } else {
            let body = "{\"error\":\"no models here\"}";
            format!(
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
        }
    } else {
        let choice = match replies.next().unwrap_or(FlowReply::Text(FLOW_REPLY)) {
            FlowReply::Text(text) => serde_json::json!({"delta": {"content": text}, "finish_reason": "stop"}),
            FlowReply::Shell(command) => serde_json::json!({"delta": {"tool_calls": [{
                "index": 0, "id": "call_fixture", "type": "function",
                "function": {"name": "shell", "arguments": serde_json::json!({"command": command}).to_string()},
            }]}, "finish_reason": "tool_calls"}),
        };
        let event = serde_json::json!({"choices": [choice]});
        let body = format!("data: {event}\n\n")
            + "data: {\"choices\": [], \"usage\": {\"prompt_tokens\": 42, \"completion_tokens\": 6}}\n\ndata: [DONE]\n\n";
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
    };
    stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
}

fn start_flow_stub(models_ok: bool) -> FlowStub {
    start_flow_replies(models_ok, vec![])
}

enum FlowReply {
    Text(&'static str),
    Shell(&'static str),
}

fn start_flow_replies(models_ok: bool, script: Vec<FlowReply>) -> FlowStub {
    let mut replies = script.into_iter();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let dropped = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let (h, b, d, s) = (heads.clone(), bodies.clone(), dropped.clone(), stop.clone());
    let handle = std::thread::spawn(move || {
        while !s.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(_) => break,
            };
            if s.load(Ordering::SeqCst) {
                break;
            }
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            if !flow_serve(&mut stream, models_ok, &h, &b, &mut replies) {
                d.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    FlowStub {
        base_url: format!("http://{addr}/v1"),
        addr,
        heads,
        bodies,
        dropped,
        stop,
        handle: Some(handle),
    }
}

impl FlowStub {
    fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn chat_heads(&self) -> Vec<String> {
        self.heads()
            .into_iter()
            .filter(|h| h.contains("/chat/completions"))
            .collect()
    }
    fn chat_bodies(&self) -> Vec<String> {
        let heads = self.heads();
        let bodies = self.bodies();
        heads
            .into_iter()
            .zip(bodies)
            .filter(|(head, _)| head.contains("/chat/completions"))
            .map(|(_, body)| body)
            .collect()
    }
    /// The request bodies, verbatim, in
    /// arrival order (the A8h flow tests read
    /// the system message off the wire here).
    fn bodies(&self) -> Vec<String> {
        self.bodies.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

impl Drop for FlowStub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Drive prepare + the turn exactly as the ask
/// route does, returning the exit code and the
/// committed answer (stdout's content, captured
/// instead of printed).
fn flow_ask(
    prompt: &mut ScriptedPrompt,
    home: &FlowHome,
    question: &str,
) -> (i32, Option<String>) {
    match prepare(prompt, &home.ai(), Some(&home.state()), &Selection::NONE) {
        Ok((cfg, store, log_dir_cfg)) => match dispatch_plain_after_prepare(
            &Turn::bare(question),
            &cfg,
            store,
            log_dir_cfg.as_deref(),
            false,
            true,
            false,
            None,
        ) {
            Ok(answer) => (0, Some(answer)),
            Err(code) => (code, None),
        },
        Err(code) => (code, None),
    }
}

fn default_profile(home: &FlowHome) -> gev_ai::profile::Profile {
    let profiles = home
        .ai()
        .parent()
        .unwrap()
        .join("profiles");
    gev_ai::profile::load_profile_effective(&profiles, "default").unwrap()
}

fn resolve_default(home: &FlowHome) -> gev_ai::client::AiConfig {
    let slice = gev_ai::aistate::load_from_path(&home.state());
    let providers = AiProviders::load_from(&home.ai());
    let profile = default_profile(home);
    gev_ai::profile::resolve_profile_config(&providers, &slice, &profile).unwrap()
}

/// A home with one Stored provider at the stub,
/// staged through the management layer (the
/// editor's own operations), with the given
/// [gevcard] policy line and NO credential yet.
fn flow_provider_home(tag: &str, stub: &FlowStub, policy: &str) -> (FlowHome, String) {
    let home = FlowHome::new(tag);
    std::fs::write(home.ai(), format!("[gevcard]\nstorage = \"{policy}\"\n")).unwrap();
    let (ai, state) = (home.ai(), home.state());
    let id = gev_ai::manage::generate_credential_id(&ai, &state, "Flow Alpha");
    let provider = gev_ai::client::Provider {
        name: "Flow Alpha".to_string(),
        base_url: stub.base_url.clone(),
        model: "stub/alpha-1".to_string(),
        api_key_env: String::new(),
        auth: gev_ai::client::AuthMethod::Stored,
        credential: id.clone(),
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state, &provider);
    assert!(matches!(
        outcome.definition,
        gev_ai::manage::AddDefinition::Appended { .. }
            | gev_ai::manage::AddDefinition::StoredInState { .. }
    ));
    (home, id)
}

#[test]
fn a8b_first_run_custom_provider_completes_and_answers() {
    let stub = start_flow_stub(true);
    let home = FlowHome::new("firstrun-custom");
    // Choose Custom, enter the stub endpoint and key, approve fixture
    // file storage, then pick the discovered model.
    let mut prompt = ScriptedPrompt::new()
        .with_line("custom")
        .with_line("Stub Custom")
        .with_line(&stub.base_url)
        .with_file_store_on_key_entry(home.ai())
        .with_secret(FLOW_SECRET)
        .with_confirm(true)
        .with_line("2");
    let (code, answer) = flow_ask(&mut prompt, &home, "What does the stub do?");
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    // The provider landed in ai.toml, selected,
    // with a generated credential id…
    let providers = AiProviders::load_from(&home.ai());
    assert!(providers.list.iter().any(|p| p.name == "Stub Custom"));
    // …the model pick persisted into the default profile…
    let profile = default_profile(&home);
    assert_eq!(profile.provider.as_deref(), Some("Stub Custom"));
    assert_eq!(profile.model.as_deref(), Some("stub/beta-2"));
    // …discovery and the chat both carried the
    // stored key…
    let heads = stub.heads();
    assert!(heads.iter().any(|h| h.contains("/models")), "discovery ran: {heads:?}");
    let chat = stub.chat_heads();
    assert_eq!(chat.len(), 1);
    assert!(
        chat[0].to_ascii_lowercase().contains(&format!("bearer {FLOW_SECRET}")),
        "the chat carried the stored key"
    );
    assert_eq!(stub.dropped(), 0);
    // …and the key itself never appears in the
    // dialogue's notes.
    assert!(!prompt.notes_text().contains(FLOW_SECRET));
}

#[test]
fn a8b_first_run_ollama_provider_completes_and_answers_keylessly() {
    // The Ollama profile at first run (Jojo,
    // 2026-12-11): 'ollama' → the URL is the
    // only question (here the stub's endpoint
    // stands in for a typed one) → discovery
    // pick → the ask answers. No key is asked
    // at any point — none is queued in the
    // script, so a key question would cancel
    // the flow — and no Authorization header
    // reaches the server.
    let stub = start_flow_stub(true);
    let home = FlowHome::new("firstrun-ollama");
    let mut prompt = ScriptedPrompt::new()
        .with_line("ollama")
        .with_line(&stub.base_url)
        .with_line("2");
    let (code, answer) = flow_ask(&mut prompt, &home, "What does the stub do?");
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    // The provider landed in ai.toml, selected,
    // keyless by definition…
    let providers = AiProviders::load_from(&home.ai());
    let added = providers
        .list
        .iter()
        .find(|p| p.name == "Ollama")
        .expect("the Ollama provider was added");
    assert_eq!(added.base_url, stub.base_url);
    assert_eq!(added.auth, gev_ai::client::AuthMethod::None);
    assert!(added.credential.is_empty());
    assert!(added.api_key_env.is_empty());
    // …the discovery pick persisted into the default profile…
    let profile = default_profile(&home);
    assert_eq!(profile.provider.as_deref(), Some("Ollama"));
    assert_eq!(profile.model.as_deref(), Some("stub/beta-2"));
    // …and the chat went out with NO key.
    let chat = stub.chat_heads();
    assert_eq!(chat.len(), 1);
    assert!(
        !chat[0].to_ascii_lowercase().contains("authorization"),
        "a keyless provider sends no Authorization header: {}",
        chat[0]
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a8b_first_run_default_provider_prepares_without_network() {
    // The default path creates the template and
    // stores the key; prepare() must reach a
    // ready config whose credential resolves
    // through gev-ai's own surface (the editor's
    // resolution) — the send itself would go to
    // the real OpenRouter endpoint, so the test
    // stops at prepare, by design.
    let home = FlowHome::new("firstrun-default");
    let mut prompt = ScriptedPrompt::new()
        .with_line("")
        .with_secret(FLOW_SECRET)
        .with_confirm(true);
    let (cfg, store, _log_dir_cfg) = prepare(&mut prompt, &home.ai(), Some(&home.state()), &Selection::NONE)
        .expect("the default first run prepares");
    assert_eq!(cfg.provider_name, "OpenRouter");
    assert_eq!(cfg.credential, "openrouter-main");
    assert!(home.ai().exists(), "the template was created");
    let resolution =
        gev_ai::client::resolve_key_live(&cfg, store_ref(store.as_ref()));
    assert!(
        matches!(resolution, gev_ai::client::KeyResolution::Key(_)),
        "the stored key resolves through the engine surface: {resolution:?}"
    );
}

#[test]
fn a8b_consent_withheld_stores_nothing() {
    let stub = start_flow_stub(true);
    let (home, _id) = flow_provider_home("consent-no", &stub, "file");
    let mut prompt = ScriptedPrompt::new()
        .with_secret(FLOW_SECRET)
        .with_confirm(false);
    let (code, answer) = flow_ask(&mut prompt, &home, "hello?");
    assert_eq!(code, 1);
    assert_eq!(answer, None);
    assert!(
        prompt.notes_text().contains("consent declined"),
        "the refusal is the consent class: {}",
        prompt.notes_text()
    );
    assert!(!home.gevcard().exists(), "nothing was stored anywhere");
    assert!(stub.heads().is_empty(), "no request was made");
}

#[test]
fn a8b_consent_approved_stores_and_answers() {
    let stub = start_flow_stub(true);
    let (home, id) = flow_provider_home("consent-yes", &stub, "file");
    let mut prompt = ScriptedPrompt::new()
        .with_secret(FLOW_SECRET)
        .with_confirm(true);
    let (code, answer) = flow_ask(&mut prompt, &home, "hello?");
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    let stored = std::fs::read_to_string(home.gevcard()).unwrap();
    assert!(stored.contains(&id), "the credential landed under its id");
    let chat = stub.chat_heads();
    assert_eq!(chat.len(), 1);
    assert!(chat[0].to_ascii_lowercase().contains(&format!("bearer {FLOW_SECRET}")));
}

#[test]
fn a8b_discovery_failure_falls_back_to_manual_model_entry() {
    let stub = start_flow_stub(false);
    let home = FlowHome::new("manual-model");
    let mut prompt = ScriptedPrompt::new()
        .with_line("custom")
        .with_line("Stub Manual")
        .with_line(&stub.base_url)
        .with_file_store_on_key_entry(home.ai())
        .with_secret(FLOW_SECRET)
        .with_confirm(true)
        .with_line("stub/manual-1");
    let (code, answer) = flow_ask(&mut prompt, &home, "hello?");
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    assert!(
        prompt.notes_text().contains("model discovery failed"),
        "the failure was announced before the fallback: {}",
        prompt.notes_text()
    );
    let profile = default_profile(&home);
    assert_eq!(profile.provider.as_deref(), Some("Stub Manual"));
    assert_eq!(profile.model.as_deref(), Some("stub/manual-1"));
}

#[test]
fn a8b_missing_credential_prompts_on_a_later_run() {
    let stub = start_flow_stub(true);
    let (home, _id) = flow_provider_home("later-run", &stub, "auto");
    let mut prompt = ScriptedPrompt::new()
        .with_secret(FLOW_SECRET)
        .with_confirm(true);
    let (code, answer) = flow_ask(&mut prompt, &home, "hello again?");
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    assert!(
        prompt.notes_text().contains("needs an API key"),
        "the prompt was provider-driven: {}",
        prompt.notes_text()
    );
    // And a second run needs no prompt at all:
    // the credential now resolves on its own.
    let mut quiet = ScriptedPrompt::new();
    let (code, answer) = flow_ask(&mut quiet, &home, "and again?");
    assert_eq!(code, 0, "notes: {}", quiet.notes_text());
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
}

#[test]
fn a8b_non_interactive_setup_is_refused_without_requests() {
    // Clean home, no terminal: first-run cannot
    // run, nothing is created, nothing is sent.
    let home = FlowHome::new("nontty-clean");
    let mut prompt = ScriptedPrompt::default();
    prompt.interactive = false;
    let result = prepare(&mut prompt, &home.ai(), Some(&home.state()), &Selection::NONE);
    assert!(result.is_err(), "setup refuses without a terminal");
    assert!(!home.ai().exists(), "no template was created");

    // Configured provider, missing credential,
    // no terminal: the prompt cannot run either.
    let stub = start_flow_stub(true);
    let (home, _id) = flow_provider_home("nontty-absent", &stub, "auto");
    let mut prompt = ScriptedPrompt::default();
    prompt.interactive = false;
    let (code, answer) = flow_ask(&mut prompt, &home, "hello?");
    assert_eq!(code, 1);
    assert_eq!(answer, None);
    assert!(stub.heads().is_empty(), "zero requests without a terminal");
}

#[test]
fn a8b_cli_setup_is_usable_by_the_editor_surface() {
    // Interoperability, CLI → editor direction:
    // a provider + credential set up through the
    // CLI flow in a temp home is then resolved
    // and ANSWERED through the editor-side
    // surface (the A6h host shape: fresh checked
    // load → resolve_for_use → Session) with no
    // translation and no further setup.
    let stub = start_flow_stub(true);
    let home = FlowHome::new("interop-out");
    let mut prompt = ScriptedPrompt::new()
        .with_line("custom")
        .with_line("Stub Interop")
        .with_line(&stub.base_url)
        .with_file_store_on_key_entry(home.ai())
        .with_secret(FLOW_SECRET)
        .with_confirm(true)
        .with_line("1");
    let (code, _) = flow_ask(&mut prompt, &home, "first question");
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());

    let cfg = resolve_default(&home);
    assert_eq!(cfg.provider_name, "Stub Interop");
    let store = gev_ai::gevcard::installed_store(&home.ai())
        .unwrap()
        .expect("a store is installed for the CLI-stored credential");
    let (code, answer) = match run_turn(
        &Turn::bare("second question"),
        &cfg,
        Some(store),
        None,
        false,
        true,
        "Stub Interop | test",
        CLI_SYSTEM_PROMPT,
        gev_ai::context::HostPromptKind::Cli,
        true,
        false,
        None,
    ) {
        Ok(answer) => (0, Some(answer)),
        Err(code) => (code, None),
    };
    assert_eq!(code, 0);
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    assert_eq!(stub.chat_heads().len(), 2, "both hosts sent through the one store");
}

// ---- A8d (W2) pre-dispatch freshness --------
//
// The other-process shape, CLI form: `prepare`
// resolves the configuration, then the files
// change (process B), then the pre-dispatch
// check must refuse with ZERO requests reaching
// the stub. Each case names its expected class
// through the engine's own comparison over a
// fresh resolution, and asserts the gate's
// refusal separately.

const A8D_BETA: &str = "\n[[providers]]\nname = \"Flow Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"stub/beta-1\"\napi_key_env = \"\"\n";

fn a8d_alpha_entry(stub: &FlowStub, fields: &str) -> String {
    format!(
        "[[providers]]\nname = \"Flow Alpha\"\nbase_url = \"{}\"\nmodel = \"stub/alpha-1\"\napi_key_env = \"\"\n{fields}",
        stub.base_url
    )
}

/// A home defining Alpha at the stub (plus
/// `extra` ai.toml text), the state pick naming
/// Alpha. Alpha needs no key and has a model,
/// so `prepare` itself makes no requests.
fn a8d_home(tag: &str, stub: &FlowStub, extra: &str) -> FlowHome {
    let home = FlowHome::new(tag);
    std::fs::write(home.ai(), format!("{}{extra}", a8d_alpha_entry(stub, ""))).unwrap();
    std::fs::write(home.state(), "ai_provider = \"Flow Alpha\"\n").unwrap();
    home
}

#[test]
fn a8d_dispatch_proceeds_after_configuration_changed_since_prepare() {
    let stub = start_flow_stub(true);
    let home = a8d_home("w2-changed", &stub, "");
    let mut prompt = ScriptedPrompt::new();
    let (cfg, store, log_dir_cfg) =
        prepare(&mut prompt, &home.ai(), Some(&home.state()), &Selection::NONE).expect("prepare");
    assert_eq!(cfg.model, "stub/alpha-1");
    std::fs::write(
        home.ai(),
        format!(
            "[[providers]]\nname = \"Flow Alpha\"\nbase_url = \"{}\"\nmodel = \"stub/alpha-2\"\napi_key_env = \"\"\n",
            stub.base_url
        ),
    )
    .unwrap();
    let answer = dispatch_plain_after_prepare(
        &Turn::bare("hello?"),
        &cfg,
        store,
        log_dir_cfg.as_deref(),
        false,
        true,
        false,
        None,
    )
    .expect("the operation keeps the prepared configuration and dispatches");
    assert_eq!(answer, FLOW_REPLY);
    let heads = stub.chat_bodies();
    assert_eq!(heads.len(), 1, "one request reached the prepared endpoint");
    assert!(heads[0].contains("stub/alpha-1"), "prepared model used: {}", heads[0]);
    assert_eq!(stub.dropped(), 0);
}

/// SE1-F fixture: a named profile selected by the CLI assignment,
/// under the Flow Alpha stub provider. Returns the home and the
/// profile file path.
fn se1_f_profile_home(tag: &str, stub: &FlowStub, profile_text: &str) -> (FlowHome, PathBuf) {
    let home = a8d_home(tag, stub, "");
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    let profile_path = profiles.join("work.toml");
    std::fs::write(&profile_path, profile_text).unwrap();
    std::fs::write(home.state(), "profile_cli = \"work\"\n").unwrap();
    (home, profile_path)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn c1_scope(home: &FlowHome, prepared: &PreparedAsk) -> gev_ai::exec::ExecScope {
    match shell_scope::prepare(prepared, &home.ai(), Some(&home.state())).unwrap() {
        shell_scope::ShellPreparation::Enabled(Some(scope)) => scope,
        shell_scope::ShellPreparation::Disabled => panic!("fixture did not enable SHELL"),
        shell_scope::ShellPreparation::Enabled(None) => panic!("fixture could not pin a scope"),
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn secret_name_filter_applies_to_embedded_shell_prepare_with_user_allowlist() {
    use gev_ai::exec::env_names_equal;
    use std::ffi::{OsStr, OsString};

    let stub = start_flow_stub(true);
    let home = FlowHome::new("secret-env-filter");
    std::fs::write(
        home.ai(),
        format!(
            "[[providers]]\nname = \"Flow Alpha\"\nbase_url = {:?}\nmodel = \"stub/alpha-1\"\nauth = \"none\"\napi_key_env = \"GEV_TEST_PROVIDER_KEY\"\n",
            stub.base_url
        ),
    )
    .unwrap();
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("work.toml"),
        "provider = \"Flow Alpha\"\nshell_env_allow = [\"GEV_TEST_ALLOWED_TOKEN\", \"GEV_TEST_PROVIDER_KEY\"]\n[capabilities]\nshell = true\n",
    )
    .unwrap();
    std::fs::write(home.state(), "profile_cli = \"work\"\n").unwrap();
    let prepared = prepare_for_backend(
        &mut ScriptedPrompt::new(),
        &home.ai(),
        Some(&home.state()),
        &Selection::NONE,
    )
    .unwrap();
    assert_eq!(
        prepared.config.shell_env_allow,
        vec![
            "GEV_TEST_ALLOWED_TOKEN".to_string(),
            "GEV_TEST_PROVIDER_KEY".to_string(),
        ]
    );

    let mut source: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    for (name, value) in [
        ("GEV_TEST_API_KEY", "key"),
        ("GEV_TEST_LOWER_token", "token"),
        ("GEV_TEST_MIXED_SeCrEt", "secret"),
        ("gev_test_mixed_PASSWORD", "password"),
        ("GEV_TEST_ALLOWED_TOKEN", "allowed"),
        ("GEV_TEST_OTHER_TOKEN", "not-allowed"),
        ("GEV_TEST_PROVIDER_KEY", "provider"),
        ("GEV_TEST_ORDINARY", "keep"),
    ] {
        source.push((OsString::from(name), OsString::from(value)));
    }
    let original_path = source
        .iter()
        .find(|(key, _)| env_names_equal(key, OsStr::new("PATH")))
        .map(|(_, value)| value.clone())
        .expect("test process has PATH");
    let cwd = std::env::current_dir().unwrap();
    let scope = match shell_scope::prepare_from_source(
        &prepared,
        &home.ai(),
        Some(&home.state()),
        Some(cwd),
        source,
    )
    .unwrap()
    {
        shell_scope::ShellPreparation::Enabled(Some(scope)) => scope,
        shell_scope::ShellPreparation::Disabled => panic!("fixture did not enable SHELL"),
        shell_scope::ShellPreparation::Enabled(None) => panic!("fixture could not pin a scope"),
    };
    let child = scope.child_environment(Some(&prepared.config.api_key_env));
    let get = |name: &str| {
        child
            .iter()
            .find(|(key, _)| env_names_equal(key, OsStr::new(name)))
            .map(|(_, value)| value.clone())
    };
    assert_eq!(get("PATH"), Some(original_path));
    assert_eq!(get("GEV_TEST_ORDINARY"), Some(OsString::from("keep")));
    assert_eq!(
        get("GEV_TEST_ALLOWED_TOKEN"),
        Some(OsString::from("allowed"))
    );
    for name in [
        "GEV_TEST_API_KEY",
        "GEV_TEST_LOWER_token",
        "GEV_TEST_MIXED_SeCrEt",
        "gev_test_mixed_PASSWORD",
        "GEV_TEST_OTHER_TOKEN",
        "GEV_TEST_PROVIDER_KEY",
    ] {
        assert_eq!(get(name), None, "{name} survived shell preparation");
    }
}

#[cfg(windows)]
fn c1_windows_scope_child() -> bool {
    use gev_ai::launch::{launch, Console, Environment, LaunchSpec, Stdio};

    const FIXTURE: &str = "GEV_C1_SCOPE_FIXTURE";
    if std::env::var_os(FIXTURE).is_some() {
        assert!(std::env::vars_os().any(|(key, _)| key == "=C:"));
        return true;
    }
    let mut env: Vec<_> = std::env::vars_os()
        .filter(|(key, _)| !key.as_encoded_bytes().starts_with(b"="))
        .collect();
    env.push((FIXTURE.into(), "1".into()));
    env.push(("=C:".into(), "C:\\".into()));
    let thread = std::thread::current();
    let output = launch(LaunchSpec {
        program: std::env::current_exe().unwrap(),
        args: vec!["--exact".into(), thread.name().unwrap().into()],
        env: Environment::Replace(env),
        cwd: None,
        stdin: Stdio::Null,
        stdout: Stdio::Pipe,
        stderr: Stdio::Pipe,
        console: Console::Hidden,
    }).unwrap().wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    false
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn se3_c1_checked_exclusions_include_skipped_and_shadowed_definitions() {
    #[cfg(windows)]
    if !c1_windows_scope_child() {
        return;
    }
    let stub = start_flow_stub(true);
    let (home, _) = se1_f_profile_home(
        "c1-exclusions", &stub, "provider = \"Flow Alpha\"\n[capabilities]\nshell = true\n",
    );
    let providers = format!(
        "api_key_env = \"  FLAT_KEY  \"\n{}\n\
         [[providers]]\nname = \"Flow Alpha\"\nbase_url = \"https://other.test\"\napi_key_env = \"SHADOW_KEY\"\n\
         [[providers]]\nname = \"Skipped\"\napi_key_env = \"SKIPPED_KEY\"\n\
         [[providers]]\nname = \"Rejected\"\nbase_url = \"https://other.test\"\nauth = \"bad\"\napi_key_env = \"REJECTED_KEY\"\n",
        a8d_alpha_entry(&stub, "auth = \"none\"\n"),
    );
    std::fs::write(home.ai(), &providers).unwrap();
    let state = "profile_cli = \"work\"\n\
        [[ai_providers]]\nname = \"Flow Alpha\"\nbase_url = \"https://other.test\"\napi_key_env = \"STATE_KEY\"\n\
        [[ai_providers]]\nauth = \"bad\"\napi_key_env = \"STATE_SKIPPED_KEY\"\n\
        [[ai_providers]]\napi_key_env = \"shadow_key\"\n";
    std::fs::write(home.state(), state).unwrap();
    let selection = Selection {
        provider: Some("Flow Alpha".into()),
        model: Some("override".into()),
        profile: Some("work".into()),
        shell: None,
    };
    let prepared = prepare_for_backend(&mut ScriptedPrompt::new(), &home.ai(), Some(&home.state()), &selection).unwrap();
    assert_eq!(prepared.config.model, "override");
    let scope = c1_scope(&home, &prepared);
    assert_eq!(scope.base_cwd, std::env::current_dir().unwrap());
    for name in [
        "OPENROUTER_API_KEY", "FLAT_KEY", "SHADOW_KEY", "SKIPPED_KEY", "REJECTED_KEY",
        "STATE_KEY", "STATE_SKIPPED_KEY",
    ] {
        assert!(scope.credential_vars.contains(&OsString::from(name)), "{name}");
    }
    assert_eq!(scope.credential_vars.len(), if cfg!(windows) { 7 } else { 8 });
    std::fs::write(home.state(), state.replace("\"STATE_SKIPPED_KEY\"", "42")).unwrap();
    assert!(matches!(
        shell_scope::prepare(&prepared, &home.ai(), Some(&home.state())),
        Err(error) if error.contains("provider definitions could not be checked")
    ));
    let fallback_state = format!(
        "profile_cli = \"work\"\n{}",
        a8d_alpha_entry(&stub, "auth = \"none\"\n").replace("[[providers]]", "[[ai_providers]]"),
    );
    std::fs::write(home.state(), fallback_state).unwrap();
    std::fs::write(home.ai(), "api_key_env = [\"ambiguous\"]\n").unwrap();
    assert!(matches!(
        shell_scope::prepare(&prepared, &home.ai(), Some(&home.state())),
        Err(error) if error.contains("provider definitions could not be checked")
    ));
    assert!(stub.heads().is_empty());
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn se3_c1_committed_dispatch_uses_pinned_scope_after_profile_edit() {
    use crate::recording::Setting;
    use crate::session_driver::{Driver, Event, Output};
    use gev_ai::exec::{mock::MockExecutor, ExecOutcome};

    #[cfg(windows)]
    if !c1_windows_scope_child() {
        return;
    }
    let stub = start_flow_replies(true, vec![FlowReply::Shell("echo fixture"), FlowReply::Text(FLOW_REPLY)]);
    let (home, profile) = se1_f_profile_home(
        "c1-committed", &stub, "provider = \"Flow Alpha\"\n[capabilities]\nshell = true\n",
    );
    let prepared = prepare_for_backend(
        &mut ScriptedPrompt::new(), &home.ai(), Some(&home.state()), &Selection::NONE,
    ).unwrap();
    let scope = c1_scope(&home, &prepared);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut driver = Driver::new_embedded(
        prepared.config.clone(), prepared.store, "", gev_ai::context::HostPromptKind::Cli, Setting::Off,
    );
    driver.attach_shell_executor(mock.clone()).unwrap();
    driver.attach_exec_scope(scope.clone()).unwrap();
    let turn = Turn::bare("question");
    let mut output = Output::default();
    driver.drive_embedded(
        &turn.question, turn.question.clone(), &turn.target, None,
        || false,
        |event| {
            if matches!(event, Event::Dispatched) {
                std::fs::write(&profile, "provider = \"Flow Alpha\"\n[capabilities]\nshell = false\n").unwrap();
            }
            output.apply(event);
            true
        },
        |_| {},
        |_, _| {},
    );
    assert_eq!(output.finish().unwrap(), FLOW_REPLY);
    assert_eq!(stub.chat_heads().len(), 2);
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].shell, scope.shell);
    assert_eq!(requests[0].cwd, scope.base_cwd);
    assert!(requests[0].env == scope.child_environment(Some(&prepared.config.api_key_env)));
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn se3_c1_pins_invocation_directory_and_filters_discovery_environment() {
    use gev_ai::exec::env_names_equal;
    use std::ffi::OsStr;

    let dir = gev_ai::temp::TestDir::new("c1-invocation-cwd");
    let cwd = dir.path().to_path_buf();
    #[cfg(windows)]
    let (bin, executable) = {
        let root = cwd.join("Git");
        for name in ["bin/bash.exe", "usr/bin/bash.exe", "cmd/git.exe"] {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"MZ\x90\x00fixture").unwrap();
        }
        (root.join("bin"), root.join("bin/bash.exe"))
    };
    #[cfg(not(windows))]
    let (bin, executable) = {
        use std::os::unix::fs::PermissionsExt;
        let executable = cwd.join("bash");
        std::fs::write(&executable, "").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        (cwd.clone(), executable)
    };
    let mut source = vec![(OsString::from("PATH"), bin.into_os_string())];
    source.extend(
        ["VIRTUAL_ENV", "CONDA_PREFIX", "PYTHONHOME", "TOOL_VAR", "GIT_PAGER", "BASH_ENV", "C1_OTHER_KEY"]
            .map(|name| (OsString::from(name), OsString::from("host"))),
    );
    #[cfg(windows)]
    source.extend([
        (OsString::from("=C:"), OsString::from("C:\\before")),
        (OsString::from("=z:"), OsString::from("Z:\\before")),
        (OsString::from("=::"), OsString::from("::\\")),
        (OsString::from("=1:"), OsString::from("1:\\")),
        (OsString::from("=C:extra"), OsString::from("extra")),
        (OsString::from("c1_é_key"), OsString::from("host")),
    ]);
    let mut names = vec![OsString::from("GIT_PAGER"), OsString::from("C1_OTHER_KEY")];
    if cfg!(windows) {
        names.push(OsString::from("C1_É_KEY"));
    }
    let scope = shell_scope::pin(cwd.clone(), source.clone(), names.clone(), "GIT_PAGER").unwrap();
    assert_eq!(scope.base_cwd, cwd);
    assert_eq!(scope.shell.executable, executable);
    assert!(scope.env.iter().all(|(key, _)| !key.to_string_lossy().starts_with('=')));
    let child = scope.child_environment(Some("GIT_PAGER"));
    let get = |name| child.iter().find(|(k, _)| env_names_equal(k, OsStr::new(name))).map(|(_, v)| v);
    for name in ["VIRTUAL_ENV", "CONDA_PREFIX", "PYTHONHOME", "TOOL_VAR"] {
        assert_eq!(get(name), Some(&OsString::from("host")));
    }
    for name in ["GIT_PAGER", "BASH_ENV", "C1_OTHER_KEY", "c1_é_key"] {
        assert!(get(name).is_none(), "{name}");
    }
    names.push(OsString::from("PATH"));
    assert!(matches!(
        shell_scope::pin(cwd.clone(), source.clone(), names.clone(), "GIT_PAGER"),
        Err("no supported shell could be resolved")
    ));
    #[cfg(windows)]
    let without_path = {
        // The fixed Windows installation locations remain available independently of PATH.
        source.push((OsString::from("ProgramFiles"), cwd.clone().into_os_string()));
        shell_scope::pin(cwd, source.clone(), names, "GIT_PAGER").unwrap()
    };
    #[cfg(not(windows))]
    let without_path = {
        // Unix Auto searches only PATH. Check what Session would build from
        // the same source, even though this exclusion prevents discovery.
        let mut prepared = scope.clone();
        prepared.credential_vars = names;
        prepared
    };
    assert!(without_path.child_environment(None).iter().all(|(key, _)| {
        !env_names_equal(key, OsStr::new("PATH")) && !env_names_equal(key, OsStr::new("GIT_PAGER"))
    }));
    source.clear();
    assert_eq!(scope.child_environment(Some("GIT_PAGER")), child);
}

#[cfg(windows)]
#[test]
fn se3_c1_windows_drops_malformed_ordinary_environment_entries_and_continues() {
    use std::os::windows::ffi::OsStringExt;

    let dir = gev_ai::temp::TestDir::new("c1-drop-invalid-env");
    let cwd = dir.path().to_path_buf();
    let root = cwd.join("Git");
    for name in ["bin/bash.exe", "usr/bin/bash.exe", "cmd/git.exe"] {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"MZ\x90\x00fixture").unwrap();
    }
    let bin = root.join("bin");
    for extra in [
        vec![("bad=name".into(), "drop".into())],
        vec![("with_nul".into(), "bad\0value".into())],
        vec![("bad_utf16".into(), OsString::from_wide(&[0xd800]))],
        vec![("Case".into(), "one".into()), ("cASE".into(), "two".into())],
    ] {
        let mut source = vec![
            (OsString::from("PATH"), bin.clone().into_os_string()),
            (OsString::from("KEEP"), OsString::from("kept")),
        ];
        source.extend(extra);
        let scope = shell_scope::pin(cwd.clone(), source, Vec::new(), "").unwrap();
        let child = scope.child_environment(None);
        let get = |name: &str| {
            child
                .iter()
                .find(|(k, _)| gev_ai::exec::env_names_equal(k, std::ffi::OsStr::new(name)))
                .map(|(_, v)| v.to_string_lossy().into_owned())
        };
        assert_eq!(get("KEEP").as_deref(), Some("kept"));
        assert_eq!(get("PATH").as_deref(), Some(bin.to_string_lossy().as_ref()));
        assert!(child.iter().all(|(k, _)| !k.to_string_lossy().starts_with('=')
            && k != "bad=name"
            && k != "with_nul"
            && k != "bad_utf16"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn se3_c1_secret_service_does_not_gate_shell() {
    const FIXTURE: &str = "GEV_C1_SECRET_SERVICE_MARKER";
    if let Some(marker) = std::env::var_os(FIXTURE) {
        let stub = start_flow_stub(true);
        let (home, _) = se1_f_profile_home(
            "c1-secret-service", &stub, "provider = \"Flow Alpha\"\n[capabilities]\nshell = true\n",
        );
        let ai = std::fs::read_to_string(home.ai()).unwrap();
        std::fs::write(home.ai(), format!("[gevcard]\nbackend = \"keyring\"\n\n{ai}")).unwrap();
        let prepared = prepare_for_backend(
            &mut ScriptedPrompt::new(), &home.ai(), Some(&home.state()), &Selection::NONE,
        ).unwrap();
        assert_eq!(std::fs::read(marker).unwrap(), b"launched");
        assert!(prepared.store.is_some());
        assert!(matches!(
            shell_scope::prepare(&prepared, &home.ai(), Some(&home.state())),
            Ok(shell_scope::ShellPreparation::Enabled(Some(_)))
        ));
        let answer = dispatch_plain_after_prepare(
            &Turn::bare("question"), &prepared.config, prepared.store, Some(""), false, true, false, None,
        ).unwrap();
        assert_eq!(answer, FLOW_REPLY);
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let dir = gev_ai::temp::TestDir::new("c1-secret-service-helper");
    let program = dir.join("transport");
    let marker = dir.join("marker");
    std::fs::write(&program, "#!/bin/sh\nprintf launched > \"$GEV_C1_SECRET_SERVICE_MARKER\"\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let thread = std::thread::current();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", thread.name().unwrap()])
        .env(FIXTURE, marker)
        .env("DBUS_SESSION_BUS_ADDRESS", format!("unixexec:path={}", program.display()))
        .output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
#[ignore = "requires a native pseudo-terminal driver"]
fn se3_c1_terminal_restoration_fixture() {
    #[cfg(unix)]
    fn mode() -> impl PartialEq + std::fmt::Debug {
        let mut mode = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: mode is writable and is assumed initialized only on success.
        assert_eq!(unsafe { libc::tcgetattr(libc::STDIN_FILENO, mode.as_mut_ptr()) }, 0);
        let mode = unsafe { mode.assume_init() };
        (mode.c_iflag, mode.c_oflag, mode.c_cflag, mode.c_lflag, mode.c_cc)
    }
    #[cfg(windows)]
    fn mode() -> u32 {
        use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE};
        let mut mode = 0;
        // SAFETY: the console handle is borrowed and mode is writable.
        assert_ne!(unsafe { GetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), &mut mode) }, 0);
        mode
    }

    let before = mode();
    let mut prompt = TerminalPrompt::new();
    assert!(prompt.interactive());
    let secret = prompt.secret("c1 input: ");
    let expected = std::env::var_os("GEV_C1_TERMINAL_ACCEPT").map(|_| "fixture");
    assert!(secret.as_deref() == expected, "unexpected secret entry outcome");
    assert_eq!(mode(), before);
    assert_eq!(prompt.secret_setup(), SecretSetup::ReaderRetained);
}

#[test]
fn se1_f_predispatch_accepts_equivalent_default_capabilities() {
    let stub = start_flow_stub(true);
    let (home, profile_path) = se1_f_profile_home(
        "se1f-defaults",
        &stub,
        "provider = \"Flow Alpha\"\n",
    );
    let mut prompt = ScriptedPrompt::new();
    let (cfg, store, log_dir_cfg) =
        prepare(&mut prompt, &home.ai(), Some(&home.state()), &Selection::NONE)
            .expect("the staged profile prepares");
    assert!(cfg.capabilities.shell, "shell is on by default");
    // Rewrite omitted capabilities to an explicit opt-out; the
    // already-prepared config still dispatches as prepared.
    std::fs::write(
        &profile_path,
        "provider = \"Flow Alpha\"\n[capabilities]\nshell = false\n",
    )
    .unwrap();
    let answer = dispatch_plain_after_prepare(
        &Turn::bare("hello?"),
        &cfg,
        store,
        log_dir_cfg.as_deref(),
        false,
        true,
        false,
        None,
    )
    .expect("the prepared configuration still dispatches");
    assert_eq!(answer, FLOW_REPLY);
    assert_eq!(stub.chat_heads().len(), 1, "the turn dispatched normally");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a8d_predispatch_ignores_an_unrelated_providers_change() {
    let stub = start_flow_stub(true);
    let home = a8d_home("w2-unrelated", &stub, A8D_BETA);
    let mut prompt = ScriptedPrompt::new();
    let (cfg, store, log_dir_cfg) =
        prepare(&mut prompt, &home.ai(), Some(&home.state()), &Selection::NONE).expect("prepare");
    // Process B changes only Beta's model: the
    // comparison is field-scoped to the selected
    // provider's resolution, not a whole-file
    // hash — the turn proceeds and sends.
    std::fs::write(
        home.ai(),
        format!(
            "{}\n[[providers]]\nname = \"Flow Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"stub/beta-2\"\napi_key_env = \"\"\n",
            a8d_alpha_entry(&stub, "")
        ),
    )
    .unwrap();
    let answer = dispatch_plain_after_prepare(
        &Turn::bare("hello?"),
        &cfg,
        store,
        log_dir_cfg.as_deref(),
        false,
        true,
        false,
        None,
    )
    .expect("the turn dispatches under its prepared resolution");
    assert_eq!(answer, FLOW_REPLY);
    assert_eq!(stub.chat_heads().len(), 1, "the send went out normally");
    assert_eq!(stub.dropped(), 0);
}

/// A prompt that rewrites the provider's
/// endpoint WHILE the key entry is running —
/// another process acting during the lengthy
/// interactive setup, which is exactly the gap
/// the CLI's pre-dispatch check exists for.
struct SaboteurPrompt {
    inner: ScriptedPrompt,
    ai_path: PathBuf,
    from: String,
    to: String,
    fired: bool,
}

impl Prompt for SaboteurPrompt {
    fn interactive(&self) -> bool {
        true
    }
    fn is_terminal(&self) -> bool {
        self.inner.is_terminal()
    }
    fn note(&mut self, text: &str) {
        self.inner.note(text);
    }
    fn copy_to_clipboard(&mut self, text: &str) -> bool {
        self.inner.copy_to_clipboard(text)
    }
    fn line(&mut self, label: &str) -> Option<String> {
        self.inner.line(label)
    }
    fn secret(&mut self, label: &str) -> Option<String> {
        if !self.fired {
            self.fired = true;
            let text = std::fs::read_to_string(&self.ai_path).unwrap();
            assert!(text.contains(&self.from), "the staged endpoint is present");
            std::fs::write(&self.ai_path, text.replace(&self.from, &self.to)).unwrap();
        }
        self.inner.secret(label)
    }
    fn confirm(&mut self, label: &str) -> bool {
        self.inner.confirm(label)
    }
}

#[test]
fn a8d_predispatch_refuses_a_change_made_during_interactive_setup() {
    let stub = start_flow_stub(true);
    let (home, _id) = flow_provider_home("w2-setup-gap", &stub, "file");
    let moved = stub.base_url.trim_end_matches("/v1").to_string() + "/v2";
    let mut prompt = SaboteurPrompt {
        inner: ScriptedPrompt::new()
            .with_secret(FLOW_SECRET)
            .with_confirm(true),
        ai_path: home.ai(),
        from: stub.base_url.clone(),
        to: moved,
        fired: false,
    };
    // prepare resolves Alpha at /v1, then the
    // key entry runs — and during it, the
    // endpoint moves to /v2.
    let (cfg, store, log_dir_cfg) =
        prepare(&mut prompt, &home.ai(), Some(&home.state()), &Selection::NONE).expect("setup completes");
    assert!(prompt.fired, "the saboteur acted during setup");
    assert_eq!(cfg.base_url, stub.base_url, "the resolution predates the change");
    let result = dispatch_plain_after_prepare(
        &Turn::bare("hello?"),
        &cfg,
        store,
        log_dir_cfg.as_deref(),
        false,
        true,
        false,
        None,
    );
    assert_eq!(result.as_deref(), Ok(FLOW_REPLY), "the prepared configuration dispatches");
    assert_eq!(stub.chat_heads().len(), 1, "one request reached the prepared endpoint");
    assert_eq!(stub.dropped(), 0);
}

// ---- A8h command generation (flow) -----------
//
// The `-c` spine in-process: prepare + the
// command dispatch (freshness gate, then the
// turn under the command prompt), over the
// flow stub. The dialect is read off the wire
// from the recorded request bodies; stdout
// itself (cleaning, the trailing newline, the
// never-executes pin) is binary-level in
// cli/tests/cli_command.rs.

/// Drive prepare + the command dispatch
/// exactly as the `-c` route does, returning
/// the exit code and the raw committed answer.
fn flow_command(
    prompt: &mut ScriptedPrompt,
    home: &FlowHome,
    instruction: &str,
    sel: &Selection,
    dialect: ShellDialect,
    basis: ShellBasis,
) -> (i32, Option<String>) {
    match prepare(prompt, &home.ai(), Some(&home.state()), sel) {
        Ok((cfg, store, log_dir_cfg)) => match dispatch_command_after_prepare(
            &Turn::bare(instruction),
            &cfg,
            store,
            log_dir_cfg.as_deref(),
            false,
            true,
            dialect,
            basis,
        ) {
            Ok(answer) => (0, Some(answer)),
            Err(code) => (code, None),
        },
        Err(code) => (code, None),
    }
}

#[test]
fn a8h_command_flow_sends_the_dialect_prompt() {
    let stub = start_flow_stub(true);
    let home = a8d_home("cmd-dialects", &stub, "");
    let mut prompt = ScriptedPrompt::new();
    // Explicit pwsh: the system message names
    // PowerShell 7 — and not the 5.1 dialect.
    let (code, answer) = flow_command(
        &mut prompt,
        &home,
        "list files",
        &Selection::NONE,
        ShellDialect::PowerShell7,
        ShellBasis::Explicit,
    );
    assert_eq!(code, 0);
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    let bodies = stub.chat_bodies();
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].contains("The user's shell is PowerShell 7."),
        "the system message names the pwsh dialect: {}",
        bodies[0]
    );
    assert!(
        !bodies[0].contains("Windows PowerShell 5.1"),
        "the 5.1 dialect is not named: {}",
        bodies[0]
    );
    assert!(
        bodies[0].contains("list files"),
        "the instruction rides as the user message: {}",
        bodies[0]
    );
    // Explicit powershell: the 5.1 dialect, same
    // home, a second request.
    let (code, _) = flow_command(
        &mut prompt,
        &home,
        "list files",
        &Selection::NONE,
        ShellDialect::PowerShell51,
        ShellBasis::Explicit,
    );
    assert_eq!(code, 0);
    let bodies = stub.chat_bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[1].contains("The user's shell is Windows PowerShell 5.1."),
        "the system message names the 5.1 dialect: {}",
        bodies[1]
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a8h_command_dispatch_proceeds_after_configuration_change() {
    let stub = start_flow_stub(true);
    let home = a8d_home("cmd-fresh", &stub, "");
    let mut prompt = ScriptedPrompt::new();
    let (cfg, store, log_dir_cfg) =
        prepare(&mut prompt, &home.ai(), Some(&home.state()), &Selection::NONE)
            .expect("the staged home prepares");
    let moved = stub.base_url.trim_end_matches("/v1").to_string() + "/v2";
    std::fs::write(
        home.ai(),
        format!(
            "[[providers]]\nname = \"Flow Alpha\"\nbase_url = \"{moved}\"\nmodel = \"stub/alpha-1\"\napi_key_env = \"\"\n"
        ),
    )
    .unwrap();
    let result = dispatch_command_after_prepare(
        &Turn::bare("list files"),
        &cfg,
        store,
        log_dir_cfg.as_deref(),
        false,
        true,
        ShellDialect::Bash,
        ShellBasis::Explicit,
    );
    assert_eq!(result.as_deref(), Ok(FLOW_REPLY));
    assert_eq!(stub.chat_heads().len(), 1, "the prepared endpoint handled the request");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a8h_command_overrides_compose_and_write_no_state() {
    let stub = start_flow_stub(true);
    let home = FlowHome::new("cmd-override");
    // Two providers, both at the stub; Alpha is
    // the standing pick, Beta the override.
    std::fs::write(
        home.ai(),
        format!(
            "[[providers]]\nname = \"Flow Alpha\"\nbase_url = \"{}\"\nmodel = \"stub/alpha-1\"\napi_key_env = \"\"\n\n[[providers]]\nname = \"Flow Beta\"\nbase_url = \"{}\"\nmodel = \"stub/beta-2\"\napi_key_env = \"\"\n",
            stub.base_url, stub.base_url
        ),
    )
    .unwrap();
    std::fs::write(home.state(), "ai_provider = \"Flow Alpha\"\n").unwrap();
    let state_before = std::fs::read(home.state()).unwrap();
    let ai_before = std::fs::read(home.ai()).unwrap();
    let sel = Selection {
        provider: Some("Flow Beta".to_string()),
        model: Some("stub/beta-9".to_string()),
        profile: None,
        shell: None,
    };
    let mut prompt = ScriptedPrompt::new();
    let (code, answer) = flow_command(
        &mut prompt,
        &home,
        "list files",
        &sel,
        ShellDialect::Bash,
        ShellBasis::Explicit,
    );
    assert_eq!(code, 0, "the override command generation sends");
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    let bodies = stub.chat_bodies();
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].contains("stub/beta-9"),
        "the invocation-local model is on the wire: {}",
        bodies[0]
    );
    assert!(
        bodies[0].contains("The user's shell is bash."),
        "the dialect is on the wire: {}",
        bodies[0]
    );
    assert_eq!(
        std::fs::read(home.state()).unwrap(),
        state_before,
        "an override -c writes no state"
    );
    assert_eq!(
        std::fs::read(home.ai()).unwrap(),
        ai_before,
        "an override -c writes no configuration"
    );
    assert_eq!(stub.dropped(), 0);
}

// ---- A8e model verbs -------------------------
//
// The verbs driven in-process over staged
// homes, through the Prompt seam: add's full
// flow, key rotation, use (including the
// removal-block lift), rm's credential-fate
// report, and the read-only verbs' exit codes
// (their stdout content is pinned at binary
// level in tests/cli_model.rs — stdout is not
// captured in-process).

const ROTATED_SECRET: &str = "<redacted>";

/// Drive one `gev model` invocation in-process
/// over a staged home.
fn model_run(prompt: &mut ScriptedPrompt, home: &FlowHome, args: &[&str]) -> i32 {
    let tokens: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    model_command(&tokens, prompt, Some((&home.ai(), Some(&home.state()))))
}

/// A fresh home whose [gevcard] policy is the
/// file backend (so consent is scriptable and
/// no OS keyring is involved).
fn stage_home(tag: &str) -> FlowHome {
    let home = FlowHome::new(tag);
    std::fs::write(home.ai(), "[gevcard]\nstorage = \"file\"\n").unwrap();
    home
}

/// Stage one Stored provider through the
/// management layer (the editor's own
/// operations), optionally with a key already
/// stored under the given credential id.
fn stage_provider(
    home: &FlowHome,
    stub: &FlowStub,
    name: &str,
    credential: &str,
    key: Option<&str>,
) {
    let provider = gev_ai::client::Provider {
        name: name.to_string(),
        base_url: stub.base_url.clone(),
        model: "stub/alpha-1".to_string(),
        api_key_env: String::new(),
        auth: gev_ai::client::AuthMethod::Stored,
        credential: credential.to_string(),
    };
    let outcome = gev_ai::manage::add_provider(&home.ai(), &home.state(), &provider);
    assert!(
        matches!(
            outcome.definition,
            gev_ai::manage::AddDefinition::Appended { .. }
                | gev_ai::manage::AddDefinition::StoredInState { .. }
        ),
        "staging {name} landed: {:?}",
        outcome.definition
    );
    if let Some(key) = key {
        let origin = gev_ai::client::endpoint_origin(&stub.base_url)
            .unwrap()
            .canonical();
        let envelope =
            gev_ai::client::CredentialEnvelope::new(origin, key.to_string()).unwrap();
        let outcome = gev_ai::manage::setup_credential(
            &home.ai(),
            gev_ai::gevcard::PlaintextConsent::Approved,
            credential,
            &envelope,
        )
        .expect("the setup wrapper runs");
        assert!(matches!(
            outcome,
            gev_ai::gevcard::SetupOutcome::Complete { .. }
        ));
    }
}

/// The key a stored provider's config resolves
/// to, through the engine's own live resolution
/// over a freshly installed store.
fn resolved_key(home: &FlowHome, name: &str) -> Option<String> {
    let slice = gev_ai::aistate::load_from_path(&home.state());
    let providers = AiProviders::load_from(&home.ai());
    let merged = providers.merged_with_state(&slice);
    let provider = merged
        .list
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("{name} is staged"));
    let cfg = gev_ai::client::config_for(
        provider,
        None,
        "",
        gev_ai::client::ContextPolicy::default(),
    );
    let store = gev_ai::gevcard::installed_store(&home.ai())
        .unwrap()
        .expect("a store is installed");
    gev_ai::client::resolve_key_live(&cfg, Some(&*store)).into_key()
}

#[test]
fn a8e_model_add_stored_provider_completes_and_answers() {
    // The full add flow (name → endpoint →
    // masked key → consent → discovery pick;
    // Stored is the only auth the CLI add
    // creates — the A8e follow-up removed the
    // auth-type question), then the added
    // provider is usable by an ask and visible
    // to the editor-side resolution — the
    // minimal set's interoperability, CLI →
    // ask/editor direction.
    let stub = start_flow_stub(true);
    let home = FlowHome::new("model-add");
    let mut prompt = ScriptedPrompt::new()
        .with_line("Stub Added")
        .with_line(&stub.base_url)
        .with_secret(FLOW_SECRET)
        .with_confirm(true)
        .with_line("1");
    let code = model_run(&mut prompt, &home, &["add"]);
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    // The definition landed, selected, with a
    // generated credential id…
    let providers = AiProviders::load_from(&home.ai());
    let added = providers
        .list
        .iter()
        .find(|p| p.name == "Stub Added")
        .expect("the provider was added");
    assert_eq!(added.auth, gev_ai::client::AuthMethod::Stored);
    assert!(!added.credential.is_empty());
    // …the discovery pick persisted into the default profile…
    let profile = default_profile(&home);
    assert_eq!(profile.provider.as_deref(), Some("Stub Added"));
    assert_eq!(profile.model.as_deref(), Some("stub/alpha-1"));
    // …the key resolves through the engine's
    // own surface (the editor's resolution)…
    assert_eq!(
        resolved_key(&home, "Stub Added").as_deref(),
        Some(FLOW_SECRET)
    );
    // …and an ask over the same home answers,
    // carrying the stored key.
    let mut ask_prompt = ScriptedPrompt::new();
    let (code, answer) = flow_ask(&mut ask_prompt, &home, "What does the stub do?");
    assert_eq!(code, 0, "notes: {}", ask_prompt.notes_text());
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    let chat = stub.chat_heads();
    assert_eq!(chat.len(), 1);
    assert!(
        chat[0]
            .to_ascii_lowercase()
            .contains(&format!("bearer {FLOW_SECRET}")),
        "the ask carried the key stored by model add"
    );
    assert_eq!(stub.dropped(), 0);
    // The key never appears in the dialogue.
    assert!(!prompt.notes_text().contains(FLOW_SECRET));
}

#[test]
fn ollama_model_add_takes_the_default_url_and_never_asks_a_key() {
    // `gev model add` naming the profile (Jojo,
    // 2026-12-11): the name canonicalises, an
    // empty URL answer takes the local default,
    // and NO key is asked — none is queued in
    // the script, so a key question would
    // cancel the add. Discovery against the
    // (absent) local server fails, so the model
    // step lands on manual entry.
    let home = FlowHome::new("model-add-ollama");
    let mut prompt = ScriptedPrompt::new()
        .with_line("ollama")
        .with_line("")
        .with_line("llama3.2");
    let code = model_run(&mut prompt, &home, &["add"]);
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    let providers = AiProviders::load_from(&home.ai());
    let added = providers
        .list
        .iter()
        .find(|p| p.name == "Ollama")
        .expect("the provider was added under the canonical name");
    assert_eq!(added.base_url, gev_ai::client::OLLAMA_BASE_URL);
    assert_eq!(added.auth, gev_ai::client::AuthMethod::None);
    assert!(added.credential.is_empty());
    assert!(added.api_key_env.is_empty());
    let profile = default_profile(&home);
    assert_eq!(profile.provider.as_deref(), Some("Ollama"));
    assert_eq!(profile.model.as_deref(), Some("llama3.2"));
}

#[test]
fn a8e_model_add_refuses_without_a_terminal_and_creates_nothing() {
    let home = FlowHome::new("model-add-nontty");
    let mut prompt = ScriptedPrompt::new();
    prompt.interactive = false;
    let code = model_run(&mut prompt, &home, &["add"]);
    assert_eq!(code, 1);
    assert!(
        prompt.notes_text().contains("needs a terminal"),
        "the refusal names the terminal requirement: {}",
        prompt.notes_text()
    );
    assert!(
        !home.ai().exists(),
        "no configuration was created by a non-interactive add"
    );
}

#[test]
fn a8e_model_key_replaces_the_stored_key() {
    let stub = start_flow_stub(true);
    let home = stage_home("model-key");
    stage_provider(&home, &stub, "Flow Alpha", "flow-alpha-main", Some(FLOW_SECRET));
    assert_eq!(
        resolved_key(&home, "Flow Alpha").as_deref(),
        Some(FLOW_SECRET)
    );
    let mut prompt = ScriptedPrompt::new().with_secret(ROTATED_SECRET);
    let code = model_run(&mut prompt, &home, &["key", "Flow Alpha"]);
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    assert_eq!(
        resolved_key(&home, "Flow Alpha").as_deref(),
        Some(ROTATED_SECRET),
        "the stored key was replaced under the same credential"
    );
    // And the next ask carries the rotated key.
    let mut ask_prompt = ScriptedPrompt::new();
    let (code, answer) = flow_ask(&mut ask_prompt, &home, "What does alpha do?");
    assert_eq!(code, 0);
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    let chat = stub.chat_heads();
    assert_eq!(chat.len(), 1);
    assert!(
        chat[0]
            .to_ascii_lowercase()
            .contains(&format!("bearer {ROTATED_SECRET}")),
        "the ask carried the rotated key"
    );
    assert!(!prompt.notes_text().contains(ROTATED_SECRET));
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a8e_model_key_refuses_env_providers_and_non_terminals() {
    let stub = start_flow_stub(true);
    let home = stage_home("model-key-refusals");
    // An env provider: no stored key exists to
    // set, and gev never converts the auth
    // method on its own.
    let env_provider = gev_ai::client::Provider {
        name: "Env Alpha".to_string(),
        base_url: stub.base_url.clone(),
        model: "stub/alpha-1".to_string(),
        api_key_env: "FLOW_ENV_KEY".to_string(),
        auth: gev_ai::client::AuthMethod::Env,
        credential: String::new(),
    };
    let outcome = gev_ai::manage::add_provider(&home.ai(), &home.state(), &env_provider);
    assert!(matches!(
        outcome.definition,
        gev_ai::manage::AddDefinition::Appended { .. }
    ));
    let mut prompt = ScriptedPrompt::new().with_secret(ROTATED_SECRET);
    let code = model_run(&mut prompt, &home, &["key", "Env Alpha"]);
    assert_eq!(code, 1);
    assert!(
        prompt.notes_text().contains("FLOW_ENV_KEY"),
        "the refusal names the variable: {}",
        prompt.notes_text()
    );
    // A stored provider without a terminal: the
    // refusal lands before any prompt, and the
    // store is untouched.
    stage_provider(&home, &stub, "Flow Alpha", "flow-alpha-main", Some(FLOW_SECRET));
    let mut prompt = ScriptedPrompt::new();
    prompt.interactive = false;
    let code = model_run(&mut prompt, &home, &["key", "Flow Alpha"]);
    assert_eq!(code, 1);
    assert!(prompt.notes_text().contains("needs a terminal"));
    assert_eq!(
        resolved_key(&home, "Flow Alpha").as_deref(),
        Some(FLOW_SECRET),
        "the stored key is unchanged"
    );
    // An unknown provider is refused by name.
    let mut prompt = ScriptedPrompt::new().with_secret(ROTATED_SECRET);
    let code = model_run(&mut prompt, &home, &["key", "No Such"]);
    assert_eq!(code, 1);
    assert!(prompt.notes_text().contains("no provider named 'No Such'"));
}

#[test]
fn a8e_model_use_switches_provider_and_sets_model() {
    let stub = start_flow_stub(true);
    let home = stage_home("model-use");
    stage_provider(&home, &stub, "Flow Alpha", "flow-alpha-main", None);
    stage_provider(&home, &stub, "Flow Beta", "flow-beta-main", None);
    // The adds selected each in turn; the pick
    // stands at Beta. `use` moves it, and the
    // model form remembers the model in the
    // same invocation.
    let mut prompt = ScriptedPrompt::new();
    let code = model_run(&mut prompt, &home, &["use", "Flow Alpha"]);
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    let profile = default_profile(&home);
    assert_eq!(profile.provider.as_deref(), Some("Flow Alpha"));

    let mut prompt = ScriptedPrompt::new();
    let code = model_run(&mut prompt, &home, &["use", "Flow Beta", "stub/beta-2"]);
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    let profile = default_profile(&home);
    assert_eq!(profile.provider.as_deref(), Some("Flow Beta"));
    assert_eq!(profile.model.as_deref(), Some("stub/beta-2"));
    // Resolution sees the profile's model.
    let cfg = resolve_default(&home);
    assert_eq!(cfg.provider_name, "Flow Beta");
    assert_eq!(cfg.model, "stub/beta-2");

    // An unknown provider is refused by name
    // and the selection does not move.
    let mut prompt = ScriptedPrompt::new();
    let code = model_run(&mut prompt, &home, &["use", "No Such"]);
    assert_eq!(code, 1);
    assert!(prompt.notes_text().contains("no provider named 'No Such'"));
    let profile = default_profile(&home);
    assert_eq!(profile.provider.as_deref(), Some("Flow Beta"));
}

/// Stage the A6f-3 promotion scenario: a file
/// definition selected as current, shadowed by
/// a state fallback of the same name; removing
/// the file definition promotes the twin and
/// records the block. Returns the twin's
/// endpoint for the post-lift assertion.
fn stage_blocked_twin(home: &FlowHome, file_url: &str, twin_url: &str) {
    let file_provider = gev_ai::client::Provider {
        name: "Twin".to_string(),
        base_url: file_url.to_string(),
        model: "stub/alpha-1".to_string(),
        api_key_env: String::new(),
        auth: gev_ai::client::AuthMethod::Stored,
        credential: "twin-file-main".to_string(),
    };
    let outcome = gev_ai::manage::add_provider(&home.ai(), &home.state(), &file_provider);
    assert!(matches!(
        outcome.definition,
        gev_ai::manage::AddDefinition::Appended { .. }
    ));
    let twin = gev_ai::aistate::AddedProvider {
        name: "Twin".to_string(),
        base_url: twin_url.to_string(),
        model: "stub/alpha-1".to_string(),
        api_key_env: String::new(),
        auth: gev_ai::client::AuthMethod::Stored,
        credential: "twin-state-main".to_string(),
        unknown: Vec::new(),
    };
    let ops = [gev_ai::aistate::AiStateOp::SetAiProviders(vec![twin])];
    gev_ai::aistate::transact_state(
        &home.state(),
        &gev_ai::persist::TransactOpts::default(),
        &ops,
    )
    .expect("the fallback twin is staged");
    let outcome = gev_ai::manage::remove_provider(
        &home.ai(),
        &home.state(),
        "Twin",
        Some(gev_ai::manage::Home::AiToml),
    );
    assert!(
        matches!(
            outcome.definition,
            gev_ai::manage::RemoveDefinition::Removed { .. }
        ),
        "the file definition was removed: {:?}",
        outcome.definition
    );
    assert!(
        outcome.selection_blocked,
        "the promotion recorded the block (the scenario under test)"
    );
}

#[test]
fn a8e_model_use_lifts_a_removal_block() {
    let stub = start_flow_stub(true);
    let twin_stub = start_flow_stub(true);
    let home = stage_home("model-use-lift");
    stage_blocked_twin(&home, &stub.base_url, &twin_stub.base_url);
    // The block stands on the name: a
    // resolution FOR "Twin" is the blocked
    // stand-in — the promoted twin must not be
    // sent to under the old selection (the
    // A6f-3 shape; the removal cleared the
    // pick, so the fallthrough itself resolves
    // elsewhere and is not the assertion here).
    let slice = gev_ai::aistate::load_from_path(&home.state());
    assert!(
        slice.blocked.iter().any(|b| b.name == "Twin"),
        "the staged removal recorded the block"
    );
    let merged = AiProviders::load_from(&home.ai()).merged_with_state(&slice);
    let error = merged
        .resolve(Some("Twin"), None)
        .expect_err("a resolution for the blocked name is an ordinary error");
    assert!(error.contains("Twin"), "{error}");
    // The explicit selection lifts the block —
    // the A6 lift, through the CLI verb.
    let mut prompt = ScriptedPrompt::new();
    let code = model_run(&mut prompt, &home, &["use", "Twin"]);
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    assert!(
        prompt.notes_text().contains("block"),
        "the lift is announced: {}",
        prompt.notes_text()
    );
    let slice = gev_ai::aistate::load_from_path(&home.state());
    assert!(slice.blocked.is_empty(), "the block record is gone");
    let cfg = resolve_default(&home);
    assert_eq!(cfg.provider_name, "Twin");
    assert_eq!(
        cfg.base_url, twin_stub.base_url,
        "the lifted selection resolves to the promoted twin, knowingly"
    );
}

#[test]
fn a8e_model_rm_reports_an_orphaned_credential_without_deleting_it() {
    let stub = start_flow_stub(true);
    let home = stage_home("model-rm-orphan");
    stage_provider(&home, &stub, "Flow Alpha", "flow-alpha-main", Some(FLOW_SECRET));
    let mut prompt = ScriptedPrompt::new();
    let code = model_run(&mut prompt, &home, &["rm", "Flow Alpha"]);
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    let notes = prompt.notes_text();
    assert!(notes.contains("removed"), "the removal is reported: {notes}");
    assert!(
        notes.contains("flow-alpha-main")
            && notes.contains("no longer referenced")
            && notes.contains("remains stored"),
        "the fate report names the orphaned credential and its survival: {notes}"
    );
    // The definition is gone…
    let providers = AiProviders::load_from(&home.ai());
    assert!(!providers.list.iter().any(|p| p.name == "Flow Alpha"));
    // …and the credential is still in the store:
    // a removal never deletes one.
    let store = gev_ai::gevcard::installed_store(&home.ai())
        .unwrap()
        .expect("a store is installed");
    assert!(
        store.get_credential("flow-alpha-main").is_ok(),
        "the orphaned credential remains stored"
    );
}

#[test]
fn a8e_model_rm_reports_a_still_referenced_credential() {
    let stub = start_flow_stub(true);
    let home = stage_home("model-rm-shared");
    // Two providers sharing one credential id:
    // removing one must report the credential
    // still referenced by the other — and NOT
    // deleted.
    stage_provider(&home, &stub, "Flow Alpha", "shared-main", Some(FLOW_SECRET));
    stage_provider(&home, &stub, "Flow Beta", "shared-main", None);
    let mut prompt = ScriptedPrompt::new();
    let code = model_run(&mut prompt, &home, &["rm", "Flow Alpha"]);
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    let notes = prompt.notes_text();
    assert!(
        notes.contains("shared-main")
            && notes.contains("still referenced by Flow Beta")
            && notes.contains("NOT deleted"),
        "the fate report names the surviving reference: {notes}"
    );
    // Beta still resolves the shared key.
    assert_eq!(
        resolved_key(&home, "Flow Beta").as_deref(),
        Some(FLOW_SECRET)
    );
    // Removing an absent provider is a named
    // refusal, not a silent success.
    let mut prompt = ScriptedPrompt::new();
    let code = model_run(&mut prompt, &home, &["rm", "Flow Alpha"]);
    assert_eq!(code, 1);
    assert!(prompt.notes_text().contains("no provider named 'Flow Alpha'"));
}

#[test]
fn a8e_model_status_and_list_exit_codes() {
    // No configuration at all: both read-only
    // verbs refuse with the no-config note.
    let home = FlowHome::new("model-status-empty");
    let mut prompt = ScriptedPrompt::new();
    assert_eq!(model_run(&mut prompt, &home, &[]), 1);
    assert!(prompt.notes_text().contains("no provider is configured yet"));
    let mut prompt = ScriptedPrompt::new();
    assert_eq!(model_run(&mut prompt, &home, &["list"]), 1);
    // A staged home: both report successfully
    // (content is pinned at binary level).
    let stub = start_flow_stub(true);
    let home = stage_home("model-status-ok");
    stage_provider(&home, &stub, "Flow Alpha", "flow-alpha-main", Some(FLOW_SECRET));
    let mut prompt = ScriptedPrompt::new();
    assert_eq!(model_run(&mut prompt, &home, &[]), 0);
    let mut prompt = ScriptedPrompt::new();
    assert_eq!(model_run(&mut prompt, &home, &["list"]), 0);
}

#[test]
fn a8e_model_status_reports_a_blocked_selection() {
    // The A6g vacated-name shape: the ai.toml
    // selector selects "Gone"; removing it
    // vacates the name, clears the selector and
    // records the block — so the fallthrough
    // resolution status reads IS the blocked
    // stand-in, and status reports it (exit 1)
    // while list still reports (exit 0). An
    // explicit selection of the survivor then
    // resolves normally again.
    let home = FlowHome::new("model-status-blocked");
    std::fs::write(
        home.ai(),
        "provider = \"Gone\"\n\n[[providers]]\nname = \"Gone\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"GONE_KEY\"\nmodel = \"m1\"\n\n[[providers]]\nname = \"Stays\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"STAYS_KEY\"\nmodel = \"m2\"\n",
    )
    .unwrap();
    let outcome = gev_ai::manage::remove_provider(&home.ai(), &home.state(), "Gone", None);
    assert!(
        outcome.selection_blocked,
        "the staged removal recorded the block"
    );
    let mut prompt = ScriptedPrompt::new();
    assert_eq!(model_run(&mut prompt, &home, &[]), 1, "status reports the block");
    assert!(prompt.notes_text().contains("Gone"), "{}", prompt.notes_text());
    let mut prompt = ScriptedPrompt::new();
    assert_eq!(model_run(&mut prompt, &home, &["list"]), 1, "list reports the configuration error");
    assert!(prompt.notes_text().contains("Gone"), "{}", prompt.notes_text());
    let mut prompt = ScriptedPrompt::new();
    let code = model_run(&mut prompt, &home, &["use", "Stays"]);
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    let mut prompt = ScriptedPrompt::new();
    assert_eq!(
        model_run(&mut prompt, &home, &[]),
        0,
        "an explicit selection resolves past the fallthrough block"
    );
}

// ---- A8e follow-up: masked-entry component ---
//
// The entry state driven directly: typed and
// pasted input count visibly (the mask grows),
// the rendered form is glyphs only, and the
// assembled value is exactly what was fed.

#[test]
fn secret_entry_counts_typed_characters_and_backspace() {
    let mut entry = SecretEntry::new();
    for c in "sk-live".chars() {
        assert_eq!(entry.feed(SecretEvent::Char(c)), SecretStep::Pending);
    }
    assert_eq!(entry.mask(), "•".repeat(7));
    assert_eq!(entry.feed(SecretEvent::Backspace), SecretStep::Pending);
    assert_eq!(entry.mask(), "•".repeat(6));
    assert_eq!(entry.feed(SecretEvent::Enter), SecretStep::Done);
    assert_eq!(entry.take(), "sk-liv");
}

#[test]
fn secret_entry_counts_a_paste_as_one_event_and_drops_control_characters() {
    let mut entry = SecretEntry::new();
    // One paste event carrying the whole key —
    // the mask grows by the pasted length at
    // once (the feedback Jojo's report said
    // was missing entirely).
    assert_eq!(
        entry.feed(SecretEvent::Paste("sk-pasted-123".to_string())),
        SecretStep::Pending
    );
    assert_eq!(entry.mask(), "•".repeat(13));
    // A paste's line breaks and tabs are
    // control characters: they cannot enter a
    // credential and do not count.
    assert_eq!(
        entry.feed(SecretEvent::Paste("ab\ncd\t".to_string())),
        SecretStep::Pending
    );
    assert_eq!(entry.mask(), "•".repeat(17));
    assert_eq!(entry.feed(SecretEvent::Enter), SecretStep::Done);
    assert_eq!(entry.take(), "sk-pasted-123abcd");
}

#[test]
fn secret_entry_mask_is_glyphs_only_and_cancel_discards() {
    let mut entry = SecretEntry::new();
    entry.feed(SecretEvent::Paste(FLOW_SECRET.to_string()));
    let mask = entry.mask();
    assert_eq!(mask.chars().count(), FLOW_SECRET.chars().count());
    assert!(
        mask.chars().all(|c| c == '•'),
        "the rendered form is mask glyphs only: {mask}"
    );
    assert!(!mask.contains(FLOW_SECRET), "the value is never rendered");
    assert_eq!(entry.feed(SecretEvent::Cancel), SecretStep::Cancelled);
}

// ---- A8e follow-up: the picker state machine -
//
// Rows + keys in, effects out — no terminal,
// no PTY. The navigation rule is CLAMP at both
// ends (no wrap).

fn picker_row(name: &str, model: &str, current: bool) -> ProviderRow {
    ProviderRow {
        name: name.to_string(),
        model: model.to_string(),
        auth: gev_ai::client::AuthMethod::Stored,
        current,
    }
}

fn three_row_picker() -> ModelPicker {
    ModelPicker::new(vec![
        picker_row("Alpha", "alpha-1", true),
        picker_row("Beta", "beta-1", false),
        picker_row("Gamma", "gamma-1", false),
    ])
}

/// A discovered model whose provider reported
/// no capabilities — the bare OpenAI shape.
fn bare_model(id: &str) -> ModelInfo {
    ModelInfo {
        id: id.to_string(),
        context_length: None,
        vision: None,
        tools: None,
        free: false,
    }
}

#[test]
fn picker_navigation_clamps_at_both_ends_and_starts_on_the_current_provider() {
    let mut picker = three_row_picker();
    assert_eq!(picker.selected, 0, "Alpha is current and first");
    assert!(picker.on_key(PickerKey::Up).is_empty());
    assert_eq!(picker.selected, 0, "Up at the top clamps, never wraps");
    picker.on_key(PickerKey::Down);
    picker.on_key(PickerKey::Char('j'));
    assert_eq!(picker.selected, 2);
    picker.on_key(PickerKey::Down);
    assert_eq!(picker.selected, 2, "Down at the bottom clamps, never wraps");
    picker.on_key(PickerKey::Char('k'));
    assert_eq!(picker.selected, 1);
    assert_eq!(picker.highlighted().map(|r| r.name.as_str()), Some("Beta"));
}

#[test]
fn picker_filter_narrows_and_letters_type_instead_of_triggering_actions() {
    let mut picker = three_row_picker();
    assert!(picker.on_key(PickerKey::Char('/')).is_empty());
    assert_eq!(picker.mode, PickerMode::Filter);
    // 'd' would remove in Browse; in Filter it
    // is a letter of the filter.
    assert!(picker.on_key(PickerKey::Char('d')).is_empty());
    assert_eq!(picker.filter, "d");
    assert!(
        picker.visible_indices().is_empty(),
        "'d' the letter matches no row — and removed nothing"
    );
    picker.on_key(PickerKey::Backspace);
    assert_eq!(picker.filter, "");
    for c in "amm".chars() {
        picker.on_key(PickerKey::Char(c));
    }
    assert_eq!(picker.visible_indices().len(), 1, "only Gamma matches");
    assert_eq!(picker.highlighted().map(|r| r.name.as_str()), Some("Gamma"));
    // Enter leaves filter mode KEEPING the
    // filter; the narrowed list stays.
    assert!(picker.on_key(PickerKey::Enter).is_empty());
    assert_eq!(picker.mode, PickerMode::Browse);
    assert_eq!(picker.filter, "amm");
    assert_eq!(picker.visible_indices().len(), 1);
    // Esc in Browse (not filter) quits.
    assert_eq!(picker.on_key(PickerKey::Esc), vec![PickerEffect::Quit]);
}

#[test]
fn picker_provider_rows_do_not_show_the_endpoint() {
    // Amendment 2: name, model and auth state
    // are the row; the endpoint URL is gone.
    let picker = three_row_picker();
    let lines = picker.view_lines().join("\n");
    assert!(
        lines.contains("Alpha — model alpha-1 — auth stored"),
        "the row keeps name, model and auth: {lines}"
    );
    assert!(
        !lines.contains("http") && !lines.contains("example"),
        "no endpoint text anywhere on the provider page: {lines}"
    );
}

#[test]
fn picker_filter_matching_is_case_insensitive_over_name_and_model() {
    // Re-based under amendment 2 (was
    // `..._over_name_endpoint_and_model`): the
    // endpoint left the provider row, so it
    // left the filter too — nothing matches on
    // invisible text.
    let mut picker = three_row_picker();
    picker.on_key(PickerKey::Char('/'));
    for c in "BETA-1".chars() {
        picker.on_key(PickerKey::Char(c));
    }
    assert_eq!(
        picker.highlighted().map(|r| r.name.as_str()),
        Some("Beta"),
        "the model string matched, case-insensitively"
    );
    // Esc leaves filter mode keeping the
    // filter (it does NOT quit from here).
    assert!(picker.on_key(PickerKey::Esc).is_empty());
    assert_eq!(picker.mode, PickerMode::Browse);
    assert_eq!(picker.filter, "BETA-1");
    // Endpoint text matches NOTHING now: every
    // staged row's endpoint contained
    // "example" (http://<name>.example/v1), and
    // no name or model does.
    let mut picker = three_row_picker();
    picker.on_key(PickerKey::Char('/'));
    for c in "EXAMPLE".chars() {
        picker.on_key(PickerKey::Char(c));
    }
    assert_eq!(
        picker.visible_indices().len(),
        0,
        "endpoint text is not filter input"
    );
    assert!(picker.highlighted().is_none());
}

#[test]
fn picker_remove_asks_for_confirmation_before_any_removal_effect() {
    let mut picker = three_row_picker();
    picker.on_key(PickerKey::Down);
    let effects = picker.on_key(PickerKey::Char('d'));
    assert!(effects.is_empty(), "d alone removes nothing: {effects:?}");
    assert_eq!(
        picker.mode,
        PickerMode::ConfirmRemove("Beta".to_string())
    );
    // n backs out, still no effect.
    assert!(picker.on_key(PickerKey::Char('n')).is_empty());
    assert_eq!(picker.mode, PickerMode::Browse);
    // d then y is the only path to the effect.
    picker.on_key(PickerKey::Char('d'));
    assert_eq!(
        picker.on_key(PickerKey::Char('y')),
        vec![PickerEffect::RemoveProvider("Beta".to_string())]
    );
    assert_eq!(picker.mode, PickerMode::Browse);
}

#[test]
fn picker_enter_discovers_and_a_pick_selects_provider_and_model() {
    let mut picker = three_row_picker();
    assert_eq!(
        picker.on_key(PickerKey::Enter),
        vec![PickerEffect::Discover("Alpha".to_string())]
    );
    let effects = picker.on_models(
        "Alpha",
        Ok(vec![bare_model("alpha-1"), bare_model("alpha-2")]),
    );
    assert!(effects.is_empty());
    assert_eq!(
        picker.mode,
        PickerMode::PickModel {
            name: "Alpha".to_string(),
            models: vec![bare_model("alpha-1"), bare_model("alpha-2")],
            selected: 0,
            filter: String::new(),
        }
    );
    picker.on_key(PickerKey::Down);
    assert_eq!(
        picker.on_key(PickerKey::Enter),
        vec![PickerEffect::SelectProvider {
            name: "Alpha".to_string(),
            model: "alpha-2".to_string(),
        }]
    );
    assert_eq!(picker.mode, PickerMode::Browse);
}

#[test]
fn picker_model_list_has_no_manual_row_and_esc_backs_out() {
    let mut picker = three_row_picker();
    picker.on_key(PickerKey::Enter);
    picker.on_models(
        "Alpha",
        Ok(vec![bare_model("alpha-1"), bare_model("alpha-2")]),
    );
    // No manual-entry row exists on the page:
    // the rendered lines name no such option,
    // and Down clamps on the LAST MODEL — one
    // more Down goes nowhere, and Enter there
    // picks that model (before this change it
    // landed on the manual row instead).
    let lines = picker.view_lines().join("\n");
    assert!(
        !lines.contains("type a model name"),
        "the manual row is gone from the model page: {lines}"
    );
    picker.on_key(PickerKey::Down);
    picker.on_key(PickerKey::Down);
    picker.on_key(PickerKey::Down);
    assert_eq!(
        picker.on_key(PickerKey::Enter),
        vec![PickerEffect::SelectProvider {
            name: "Alpha".to_string(),
            model: "alpha-2".to_string(),
        }]
    );
    // Esc from a fresh model list (filter
    // empty) changes nothing and returns to
    // Browse.
    picker.on_key(PickerKey::Enter);
    picker.on_models("Alpha", Ok(vec![bare_model("alpha-1")]));
    assert!(picker.on_key(PickerKey::Esc).is_empty());
    assert_eq!(picker.mode, PickerMode::Browse);
}

// ---- A8e follow-up 2: the model page's
// type-to-filter ------------------------------
//
// Letters type directly on the model page
// (no `/` mode); the highlight is an index
// into the visible list and CLAMPS into its
// range when the filter narrows past it.

fn picker_on_alpha_models(models: Vec<&str>) -> ModelPicker {
    let mut picker = three_row_picker();
    picker.on_key(PickerKey::Enter);
    picker.on_models("Alpha", Ok(models.into_iter().map(bare_model).collect()));
    picker
}

fn picker_type(picker: &mut ModelPicker, text: &str) {
    for c in text.chars() {
        picker.on_key(PickerKey::Char(c));
    }
}

#[test]
fn picker_model_page_typing_narrows_and_backspace_widens() {
    let mut picker = picker_on_alpha_models(vec![
        "gpt-oss-20b",
        "gpt-oss-120b",
        "llama-3.3-70b",
        "mixtral-8x7b",
    ]);
    // Case-insensitive substring over the ids.
    picker_type(&mut picker, "GPT-OSS-1");
    match &picker.mode {
        PickerMode::PickModel {
            models,
            selected,
            filter,
            ..
        } => {
            assert_eq!(filter, "GPT-OSS-1");
            assert_eq!(
                visible_model_indices(models, filter),
                vec![1],
                "only gpt-oss-120b survives the filter"
            );
            assert_eq!(*selected, 0);
        }
        other => panic!("still on the model page: {other:?}"),
    }
    // The filter is rendered, with the count.
    let lines = picker.view_lines().join("\n");
    assert!(
        lines.contains("filter: GPT-OSS-1 (1 of 4)"),
        "the filter shows on the page: {lines}"
    );
    // Backspace widens the list again.
    picker.on_key(PickerKey::Backspace);
    picker.on_key(PickerKey::Backspace);
    match &picker.mode {
        PickerMode::PickModel {
            models, filter, ..
        } => {
            assert_eq!(filter, "GPT-OSS");
            assert_eq!(visible_model_indices(models, filter).len(), 2);
        }
        other => panic!("still on the model page: {other:?}"),
    }
}

#[test]
fn picker_model_page_highlight_clamps_when_the_filter_narrows_past_it() {
    let mut picker = picker_on_alpha_models(vec![
        "alpha-1", "alpha-2", "beta-1", "beta-2", "beta-3",
    ]);
    // Highlight the last of five…
    for _ in 0..4 {
        picker.on_key(PickerKey::Down);
    }
    // …then narrow to the two alpha models:
    // the highlight clamps to the last
    // VISIBLE row instead of pointing past
    // the narrowed list.
    picker_type(&mut picker, "alpha");
    match &picker.mode {
        PickerMode::PickModel { selected, .. } => {
            assert_eq!(*selected, 1, "clamped into the narrowed range");
        }
        other => panic!("still on the model page: {other:?}"),
    }
    // Enter picks the narrowed highlight.
    assert_eq!(
        picker.on_key(PickerKey::Enter),
        vec![PickerEffect::SelectProvider {
            name: "Alpha".to_string(),
            model: "alpha-2".to_string(),
        }]
    );
}

#[test]
fn picker_model_page_esc_clears_the_filter_before_backing_out() {
    let mut picker =
        picker_on_alpha_models(vec!["alpha-1", "alpha-2", "beta-1"]);
    picker_type(&mut picker, "beta");
    // First Esc: the filter clears, the page
    // stays open on the full list.
    assert!(picker.on_key(PickerKey::Esc).is_empty());
    match &picker.mode {
        PickerMode::PickModel {
            models,
            selected,
            filter,
            ..
        } => {
            assert_eq!(filter, "");
            assert_eq!(visible_model_indices(models, filter).len(), 3);
            assert_eq!(*selected, 0);
        }
        other => panic!("the first Esc stays on the model page: {other:?}"),
    }
    // Second Esc (filter now empty) backs
    // out to the provider list.
    assert!(picker.on_key(PickerKey::Esc).is_empty());
    assert_eq!(picker.mode, PickerMode::Browse);
}

#[test]
fn picker_model_page_enter_on_an_empty_filter_match_picks_nothing() {
    let mut picker = picker_on_alpha_models(vec!["alpha-1", "alpha-2"]);
    picker_type(&mut picker, "zzz");
    assert!(
        picker.on_key(PickerKey::Enter).is_empty(),
        "no visible row, no pick"
    );
    match &picker.mode {
        PickerMode::PickModel { .. } => {}
        other => panic!("still on the model page: {other:?}"),
    }
    let lines = picker.view_lines().join("\n");
    assert!(
        lines.contains("no models match the filter"),
        "the empty match is rendered: {lines}"
    );
}

// ---- A8e follow-up 3: reported capabilities
// on the model page ---------------------------
//
// The annotation is gev-ai's shared format —
// the same string the editor's dropdown
// renders. Display only: the filter keeps
// matching ids, never annotation text.

#[test]
fn picker_model_page_renders_reported_capabilities_and_bare_rows_unchanged() {
    let mut picker = three_row_picker();
    picker.on_key(PickerKey::Enter);
    let mut full = bare_model("alpha-vision");
    full.context_length = Some(128_000);
    full.vision = Some(true);
    full.tools = Some(true);
    picker.on_models("Alpha", Ok(vec![full, bare_model("alpha-plain")]));
    let lines = picker.view_lines();
    assert!(
        lines
            .iter()
            .any(|l| l == "> alpha-vision · 128k ctx · vision · tools"),
        "the reported capabilities ride the row: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == "  alpha-plain"),
        "a model with nothing reported renders exactly as before: {lines:?}"
    );
}

#[test]
fn picker_model_filter_matches_ids_not_capability_text() {
    let mut picker = three_row_picker();
    picker.on_key(PickerKey::Enter);
    let mut capable = bare_model("alpha-1");
    capable.vision = Some(true);
    capable.tools = Some(true);
    picker.on_models("Alpha", Ok(vec![capable]));
    // "vision" is in the row's annotation but
    // not in its id: the filter must NOT match.
    picker_type(&mut picker, "vision");
    let lines = picker.view_lines().join("\n");
    assert!(
        lines.contains("no models match the filter"),
        "annotation text is not filter input: {lines}"
    );
}

#[test]
fn picker_discovery_failure_reports_and_changes_nothing() {
    let mut picker = three_row_picker();
    picker.on_key(PickerKey::Enter);
    let effects = picker.on_models("Alpha", Err("connection refused".to_string()));
    assert!(effects.is_empty(), "a failure produces no effect: {effects:?}");
    assert_eq!(picker.mode, PickerMode::Browse);
    let message = picker.message.clone().unwrap_or_default();
    assert!(
        message.contains("discovery for Alpha failed") && message.contains("nothing was changed"),
        "the failure is reported distinctly: {message}"
    );
    // An empty discovery now reports exactly
    // like a failure (A8e follow-up 2): the
    // picker has no manual-entry fallback, so
    // nothing is effected and nothing changes.
    picker.on_key(PickerKey::Enter);
    assert!(picker.on_models("Alpha", Ok(Vec::new())).is_empty());
    assert_eq!(picker.mode, PickerMode::Browse);
    let message = picker.message.clone().unwrap_or_default();
    assert!(
        message.contains("discovery returned no models for Alpha")
            && message.contains("nothing was changed"),
        "the empty result is reported like the failure: {message}"
    );
}

#[test]
fn picker_action_keys_emit_their_effects_and_quit_keys_quit() {
    let mut picker = three_row_picker();
    assert_eq!(
        picker.on_key(PickerKey::Char('r')),
        vec![PickerEffect::ReplaceKey("Alpha".to_string())]
    );
    assert_eq!(
        picker.on_key(PickerKey::Char('a')),
        vec![PickerEffect::AddProvider]
    );
    assert_eq!(picker.on_key(PickerKey::Char('q')), vec![PickerEffect::Quit]);
    assert_eq!(picker.on_key(PickerKey::CtrlC), vec![PickerEffect::Quit]);
}

// ---- A8e follow-up: the add flow's shape -----
//
// The recorded prompt sequence is the pin: a
// key prompt is present, NO auth-type question
// exists anywhere in it (Jojo's amendment —
// the CLI never asks auth type), and the key
// precedes the model pick.

#[test]
fn a8e_followup_add_asks_for_a_key_and_never_for_an_auth_type() {
    let stub = start_flow_stub(true);
    let home = FlowHome::new("model-add-order");
    let mut prompt = ScriptedPrompt::new()
        .with_line("Stub Added")
        .with_line(&stub.base_url)
        .with_secret(FLOW_SECRET)
        .with_confirm(true)
        .with_line("1");
    let code = model_run(&mut prompt, &home, &["add"]);
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    let calls = &prompt.calls;
    let secret_at = calls
        .iter()
        .position(|c| c.starts_with("secret"))
        .expect("the key was prompted");
    assert!(
        calls.iter().all(|c| !c.contains("Auth —")),
        "no auth-type question is asked anywhere in the flow: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .all(|c| !c.contains("Environment variable name")),
        "no env question either — Stored is the only CLI add: {calls:?}"
    );
    let pick_at = calls
        .iter()
        .position(|c| c.starts_with("line:pick a model"))
        .expect("the discovery pick ran");
    assert!(secret_at < pick_at, "the key precedes the model pick: {calls:?}");
    // And the provider the flow created is
    // Stored, with a generated credential id.
    let providers = AiProviders::load_from(&home.ai());
    let added = providers
        .list
        .iter()
        .find(|p| p.name == "Stub Added")
        .expect("the provider was added");
    assert_eq!(added.auth, gev_ai::client::AuthMethod::Stored);
    assert!(!added.credential.is_empty());
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a8e_followup_first_run_never_asks_an_auth_type_either() {
    // The A8b first-run custom flow shares the
    // CLI's rule (it never had an auth-type
    // question — the custom provider was
    // always Stored): the recorded sequence
    // pins that the amendment's removal leaves
    // first-run aligned, Stored-only.
    let stub = start_flow_stub(true);
    let home = FlowHome::new("firstrun-noauth");
    let mut prompt = ScriptedPrompt::new()
        .with_line("custom")
        .with_line("Stub Custom")
        .with_line(&stub.base_url)
        .with_file_store_on_key_entry(home.ai())
        .with_secret(FLOW_SECRET)
        .with_confirm(true)
        .with_line("2");
    let (code, answer) = flow_ask(&mut prompt, &home, "What does the stub do?");
    assert_eq!(code, 0, "notes: {}", prompt.notes_text());
    assert_eq!(answer.as_deref(), Some(FLOW_REPLY));
    assert!(
        prompt.calls.iter().any(|c| c.starts_with("secret")),
        "the key was prompted: {:?}",
        prompt.calls
    );
    assert!(
        prompt.calls.iter().all(|c| !c.contains("Auth —")),
        "no auth-type question in first-run either: {:?}",
        prompt.calls
    );
    let providers = AiProviders::load_from(&home.ai());
    let added = providers
        .list
        .iter()
        .find(|p| p.name == "Stub Custom")
        .expect("the provider was added");
    assert_eq!(added.auth, gev_ai::client::AuthMethod::Stored);
    assert_eq!(stub.dropped(), 0);
}

// ---- SE3-A private embedded owner structural pin ----

fn collect_rust_sources(
    dir: &Path,
    out: &mut Vec<(PathBuf, String)>,
) {
    for entry in std::fs::read_dir(dir).expect("cli src directory") {
        let entry = entry.expect("cli src entry");
        let path = entry.path();
        if path.is_dir() {
            collect_rust_sources(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let text = std::fs::read_to_string(&path).expect("read cli source");
            out.push((path, text));
        }
    }
}

#[test]
fn se3_a_embedded_owner_is_the_only_platform_executor_construction_site() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    collect_rust_sources(&src, &mut sources);
    let embedded = include_str!("embedded.rs");
    assert_eq!(
        embedded.matches("for_embedded_host").count(),
        1,
        "embedded owner has one construction site"
    );
    for forbidden in [
        "impl Clone",
        "derive(Clone",
        "impl Deref",
        "into_session",
        "pub(crate) fn driver",
        "pub(crate) fn session",
        "pub(crate) fn executor",
    ] {
        assert!(
            !embedded.contains(forbidden),
            "private embedded owner must not expose escape hatch: {forbidden}"
        );
    }
    for (path, text) in &sources {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "embedded.rs" || name == "tests.rs" {
            continue;
        }
        for forbidden in [
            "UnixShellExecutor",
            "WindowsShellExecutor",
            "execute_process",
            "CustodyRegistry",
            "for_embedded_host",
        ] {
            assert!(
                !text.contains(forbidden),
                "{} must not construct/name `{forbidden}` outside the private embedded owner",
                path.display()
            );
        }
        if name != "session_driver.rs" {
            assert!(
                !text.contains("ShellExecutor"),
                "{} must not name `ShellExecutor` outside the private owner/Driver forwarding",
                path.display()
            );
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn isolated_owner_test() -> bool {
    let current = std::thread::current();
    let name = current.name().unwrap();
    if std::env::var("GEV_OWNER_TEST").as_deref() == Ok(name) { return true; }
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name]).env("GEV_OWNER_TEST", name).spawn().unwrap();
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            return false;
        }
        if start.elapsed() > std::time::Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("owner watchdog expired");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn embedded_owner_binds_views_are_clean_on_idle_driver() {
    if isolated_owner_test() { crate::embedded::tests::idle(); }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn replacement_waits_for_worker_before_reserve_and_reuses_only_same_executor() {
    if !isolated_owner_test() { return; }
    let stub = start_flow_replies(true, vec![FlowReply::Shell("echo fixture"), FlowReply::Shell("echo fixture")]);
    let (home, _) = se1_f_profile_home("embedded-retirement", &stub, "provider = \"Flow Alpha\"\n[capabilities]\nshell = true\n");
    let (cfg, store, _) = prepare(&mut ScriptedPrompt::new(), &home.ai(), Some(&home.state()), &Selection::NONE).unwrap();
    crate::embedded::tests::replacement(cfg, store, &Turn::bare("question").target);
    assert_eq!(stub.dropped.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn driver_observes_shell_and_redispatch_before_forwarding_the_batch() {
    use crate::session_driver::{Driver, Event, LogSetting, Output};
    use gev_ai::exec::{mock::MockExecutor, ExecDialect, ExecOutcome, ExecScope, ResolvedShell};
    use gev_ai::session::{AnswerDisposition, Outcome};
    use std::cell::Cell;
    let stub = start_flow_replies(
        true,
        vec![
            FlowReply::Shell("cargo test --lib"),
            FlowReply::Text(FLOW_REPLY),
        ],
    );
    let (home, _) = se1_f_profile_home(
        "driver-boundaries",
        &stub,
        "provider = \"Flow Alpha\"\n[capabilities]\nshell = true\n",
    );
    let (cfg, store, _) = prepare(
        &mut ScriptedPrompt::new(),
        &home.ai(),
        Some(&home.state()),
        &Selection::NONE,
    )
    .unwrap();
    let turn = Turn::bare("question");
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(9));
    let mut driver = Driver::new(cfg, store, "", gev_ai::context::HostPromptKind::Cli);
    driver.attach_shell_executor(mock.clone()).unwrap();
    driver
        .attach_exec_scope(ExecScope::new(
            std::env::current_dir().unwrap(),
            ResolvedShell {
                dialect: ExecDialect::Bash,
                executable: std::env::current_exe().unwrap(),
            },
            vec![],
        ))
        .unwrap();
    let phase = Cell::new(0);
    let mut output = Output::default();
    let mut starts = vec![];
    let mut ends = vec![];
    driver.drive_observed(
        "question",
        "question".into(),
        &turn.target,
        &LogSetting::Off,
        || false,
        |event| {
            match &event {
                Event::Dispatched => assert_eq!(phase.get(), 1),
                Event::Engine(Outcome::AnswerCompleted {
                    disposition: AnswerDisposition::ToolBatch,
                    ..
                }) => assert_eq!(phase.get(), 2),
                Event::Engine(Outcome::ExecutionCompleted { result, .. }) => {
                    assert_eq!(phase.get(), 3);
                    assert_eq!(result.exit_code, Some(9));
                }
                Event::Engine(Outcome::TurnEnded) => assert_eq!(phase.get(), 4),
                _ => {}
            }
            output.apply(event);
            true
        },
        |boundary| {
            phase.set(phase.get() + 1);
            if let Some(end) = boundary.ended {
                assert!(end.provider_duration_ms.is_some());
                assert_eq!(end.usage.as_ref().unwrap().prompt_tokens, Some(42));
                ends.push(end.origin.request);
            }
            if let Some(start) = boundary.started {
                starts.push(start.origin.request);
            }
            if let Some(view) = boundary.dispatch {
                assert_eq!(phase.get(), 2);
                assert_eq!(view.command.text, "cargo test --lib");
                assert_eq!(view.origin.request, 1);
            }
        },
    );
    assert_eq!(starts, [1, 2]);
    assert_eq!(ends, starts);
    assert_eq!(mock.calls(), 1);
    assert_eq!(output.finish().unwrap(), FLOW_REPLY);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn shell_driver_captures_and_retires_a_redispatch_when_time_or_interrupt_wins() {
    use crate::session_driver::{Driver, Event, TURN_TIMEOUT};
    use gev_ai::exec::{mock::MockExecutor, ExecDialect, ExecOutcome, ExecScope, ResolvedShell};
    use gev_ai::session::{Outcome, RequestEndKind};
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    for interrupted in [false, true] {
        let stub = start_flow_replies(
            true,
            vec![
                FlowReply::Shell("exit 9"),
                FlowReply::Text(FLOW_REPLY),
            ],
        );
        let (home, _) = se1_f_profile_home(
            "driver-redispatch-stop",
            &stub,
            "provider = \"Flow Alpha\"\nturn_timeout_s = 300\n[capabilities]\nshell = true\n",
        );
        let (cfg, store, _) = prepare(
            &mut ScriptedPrompt::new(), &home.ai(), Some(&home.state()), &Selection::NONE,
        ).unwrap();
        let mut driver = Driver::new(cfg, store, "", gev_ai::context::HostPromptKind::Cli);
        let mock = Arc::new(MockExecutor::new());
        mock.script_outcome(ExecOutcome::Exited(9));
        driver.attach_shell_executor(mock.clone()).unwrap();
        driver.attach_exec_scope(ExecScope::new(
            std::env::current_dir().unwrap(),
            ResolvedShell { dialect: ExecDialect::Bash, executable: std::env::current_exe().unwrap() },
            vec![],
        )).unwrap();
        let expired = Arc::new(AtomicBool::new(false));
        let advance = expired.clone();
        driver.clock = Some(Box::new(move || {
            Instant::now() + if expired.load(Ordering::SeqCst) { TURN_TIMEOUT } else { Duration::ZERO }
        }));
        let latched = Cell::new(false);
        let observed_stop = Cell::new(false);
        let captured = Cell::new(false);
        let mut started = Vec::new();
        let mut ended = Vec::new();
        driver.drive_shell(
            "question", "question".into(), &Turn::bare("question").target,
            None, || latched.get(),
            |event| {
                match event {
                    Event::TimedOut => { assert!(!interrupted); observed_stop.set(true); }
                    Event::Cancelled => { assert!(interrupted); observed_stop.set(true); }
                    Event::Engine(Outcome::ExecutionCompleted { .. }) => panic!("stopped batch reached emission"),
                    _ => {}
                }
                true
            },
            |boundary| {
                if let Some(end) = boundary.ended {
                    ended.push((end.origin.request, end.end.unwrap()));
                }
                if let Some(start) = boundary.started {
                    started.push(start.origin.request);
                    if start.origin.request == 2 {
                        assert!(captured.get());
                        latched.set(interrupted);
                    }
                }
            },
            |batch, session| {
                if let Some(Outcome::ExecutionCompleted { result, .. }) = batch.first() {
                    assert_eq!(result.exit_code, Some(9));
                    assert!(matches!(session.execution_transition(), Some(gev_ai::session::ExecutionTransition::Consumed(_))));
                    captured.set(true);
                    advance.store(true, Ordering::SeqCst);
                }
            },
        );
        assert!(observed_stop.get());
        assert!(!driver.active_turn());
        assert_eq!(started, [1, 2]);
        assert_eq!(ended, [(1, RequestEndKind::Done), (2, RequestEndKind::Cancelled)]);
        assert_eq!(mock.calls(), 1);
        assert_eq!(stub.dropped(), 0);
    }
}

#[test]
fn default_turn_timeout_is_uncapped() {
    use crate::session_driver::{Driver, Event};
    use gev_ai::exec::{mock::MockExecutor, ExecDialect, ExecOutcome, ExecScope, ResolvedShell};
    use gev_ai::session::Outcome;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    let stub = start_flow_replies(
        true,
        vec![
            FlowReply::Shell("exit 9"),
            FlowReply::Text(FLOW_REPLY),
        ],
    );
    let (home, _) = se1_f_profile_home(
        "driver-default-uncapped",
        &stub,
        "provider = \"Flow Alpha\"\n[capabilities]\nshell = true\n",
    );
    let (cfg, store, _) = prepare(
        &mut ScriptedPrompt::new(),
        &home.ai(),
        Some(&home.state()),
        &Selection::NONE,
    )
    .unwrap();
    assert_eq!(cfg.turn_timeout_s, 0);
    let mut driver = Driver::new(cfg, store, "", gev_ai::context::HostPromptKind::Cli);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(9));
    driver.attach_shell_executor(mock.clone()).unwrap();
    driver
        .attach_exec_scope(ExecScope::new(
            std::env::current_dir().unwrap(),
            ResolvedShell {
                dialect: ExecDialect::Bash,
                executable: std::env::current_exe().unwrap(),
            },
            vec![],
        ))
        .unwrap();
    let base = Instant::now();
    let tick = Arc::new(AtomicU64::new(0));
    let clock_tick = tick.clone();
    driver.clock = Some(Box::new(move || {
        let step = clock_tick.fetch_add(1, Ordering::SeqCst);
        base + Duration::from_secs(step.saturating_mul(200))
    }));
    let timed_out = Cell::new(false);
    let ended = Cell::new(false);
    driver.drive_shell(
        "question",
        "question".into(),
        &Turn::bare("question").target,
        None,
        || false,
        |event| {
            match event {
                Event::TimedOut => timed_out.set(true),
                Event::Engine(Outcome::TurnEnded) => ended.set(true),
                _ => {}
            }
            true
        },
        |_| {},
        |_, _| {},
    );
    assert!(!timed_out.get());
    assert!(ended.get());
    assert_eq!(mock.calls(), 1);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn nt1_step4_cli_profile_resolves_inline_output_limits() {
    let providers = AiProviders::from_toml_str(TWO_PROVIDERS);
    let slice = gev_ai::aistate::AiSlice::default();
    let dir = gev_ai::temp::TestDir::new("gev-step4-profile-limits");
    std::fs::write(
        dir.join("research.toml"),
        "provider = \"Alpha\"\nmax_inline_output_bytes = 2048\nmax_inline_output_lines = 17\n",
    )
    .unwrap();
    let sel = Selection {
        profile: Some("research".to_string()),
        ..Selection::NONE
    };
    let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
    assert_eq!(cfg.max_inline_output_bytes, 2048);
    assert_eq!(cfg.max_inline_output_lines, 17);

    std::fs::write(dir.join("research.toml"), "provider = \"Alpha\"\n").unwrap();
    let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
    assert_eq!(
        cfg.max_inline_output_bytes,
        gev_ai::client::DEFAULT_MAX_INLINE_OUTPUT_BYTES
    );
    assert_eq!(
        cfg.max_inline_output_lines,
        gev_ai::client::DEFAULT_MAX_INLINE_OUTPUT_LINES
    );

    for invalid in [
        "provider = \"Alpha\"\nmax_inline_output_bytes = 0\n",
        "provider = \"Alpha\"\nmax_inline_output_lines = -3\n",
        "provider = \"Alpha\"\nmax_inline_output_bytes = \"51200\"\n",
        "provider = \"Alpha\"\nmax_inline_output_lines = 100001\n",
    ] {
        std::fs::write(dir.join("research.toml"), invalid).unwrap();
        let err = resolve_selection(&providers, &slice, &sel, &dir).unwrap_err();
        assert!(
            err.contains("max_inline_output_"),
            "invalid profile value is rejected explicitly: {err}"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn nt6_cli_profile_parallel_shell_limit_defaults_and_rejects_invalid_values() {
    let providers = AiProviders::from_toml_str(TWO_PROVIDERS);
    let slice = gev_ai::aistate::AiSlice::default();
    let dir = gev_ai::temp::TestDir::new("gev-nt6-profile-parallel");
    let sel = Selection {
        profile: Some("research".to_string()),
        ..Selection::NONE
    };
    std::fs::write(dir.join("research.toml"), "provider = \"Alpha\"\n").unwrap();
    let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
    assert_eq!(cfg.max_parallel_shell_calls, 10);
    let builtin = resolve_selection(
        &providers,
        &slice,
        &Selection::NONE,
        &dir,
    )
    .unwrap();
    assert_eq!(builtin.max_parallel_shell_calls, 10);
    for value in [1usize, 10, 32] {
        std::fs::write(
            dir.join("research.toml"),
            format!("provider = \"Alpha\"\nmax_parallel_shell_calls = {value}\n"),
        )
        .unwrap();
        let cfg = resolve_selection(&providers, &slice, &sel, &dir).unwrap();
        assert_eq!(cfg.max_parallel_shell_calls, value);
    }
    for invalid in [
        "provider = \"Alpha\"\nmax_parallel_shell_calls = 0\n",
        "provider = \"Alpha\"\nmax_parallel_shell_calls = -1\n",
        "provider = \"Alpha\"\nmax_parallel_shell_calls = \"10\"\n",
        "provider = \"Alpha\"\nmax_parallel_shell_calls = true\n",
        "provider = \"Alpha\"\nmax_parallel_shell_calls = 10.5\n",
        "provider = \"Alpha\"\nmax_parallel_shell_calls = 33\n",
    ] {
        std::fs::write(dir.join("research.toml"), invalid).unwrap();
        let err = resolve_selection(&providers, &slice, &sel, &dir).unwrap_err();
        assert!(
            err.contains("max_parallel_shell_calls"),
            "embedded profile load rejects explicitly: {err}"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn context_window_resolves_on_embedded_ask_path() {
    let home = FlowHome::new("ctx-window-embedded");
    let provider = "\
[[providers]]
name = \"Fixture\"
base_url = \"http://127.0.0.1:1/v1\"
model = \"model-a\"
auth = \"none\"
";
    // Matching declared entry reaches the prepared embedded config.
    std::fs::write(
        home.ai(),
        format!(
            "{provider}\n[[models]]\nprovider = \"Fixture\"\nmodel = \"model-a\"\ncontext_window = 64000\n"
        ),
    )
    .unwrap();
    let prepared = prepare_for_backend(
        &mut ScriptedPrompt::new(),
        &home.ai(),
        Some(&home.state()),
        &Selection::NONE,
    )
    .unwrap();
    assert_eq!(prepared.config.provider_name, "Fixture");
    assert_eq!(prepared.config.model, "model-a");
    assert_eq!(prepared.config.context_window, Some(64000));

    // A named profile model override changes which entry matches.
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(profiles.join("work.toml"), "provider = \"Fixture\"\nmodel = \"model-b\"\n")
        .unwrap();
    std::fs::write(
        home.ai(),
        format!(
            "{provider}\n[[models]]\nprovider = \"Fixture\"\nmodel = \"model-a\"\ncontext_window = 64000\n\n\
             [[models]]\nprovider = \"Fixture\"\nmodel = \"model-b\"\ncontext_window = 32000\n"
        ),
    )
    .unwrap();
    let sel = Selection {
        profile: Some("work".to_string()),
        ..Selection::NONE
    };
    let prepared = prepare_for_backend(
        &mut ScriptedPrompt::new(),
        &home.ai(),
        Some(&home.state()),
        &sel,
    )
    .unwrap();
    assert_eq!(prepared.config.model, "model-b");
    assert_eq!(prepared.config.context_window, Some(32000));

    // No matching entry (and no entry at all) leaves the window unknown.
    std::fs::write(home.ai(), provider).unwrap();
    let prepared = prepare_for_backend(
        &mut ScriptedPrompt::new(),
        &home.ai(),
        Some(&home.state()),
        &Selection::NONE,
    )
    .unwrap();
    assert_eq!(prepared.config.context_window, None);

    // Strict validation at config load rejects an invalid entry.
    std::fs::write(
        home.ai(),
        format!(
            "{provider}\n[[models]]\nprovider = \"Fixture\"\nmodel = \"model-a\"\ncontext_window = 0\n"
        ),
    )
    .unwrap();
    let mut prompt = ScriptedPrompt::new();
    assert_eq!(
        prepare_for_backend(
            &mut prompt,
            &home.ai(),
            Some(&home.state()),
            &Selection::NONE,
        )
        .err(),
        Some(1)
    );
}

// ---- Session list/resume/delete + gev pro --------------------------------

#[test]
fn pro_parses_prompt_selection_and_rejects_unknown_flags() {
    // `gev pro` alone has no initial turn.
    let parsed = parse_pro_args(&tokens(&[])).unwrap();
    assert!(parsed.question.is_none());
    assert!(parsed.selection.provider.is_none());
    assert!(parsed.selection.model.is_none());
    assert!(parsed.selection.profile.is_none());

    // `gev pro "task"` starts turn 1 with that prompt.
    let parsed = parse_pro_args(&tokens(&["task"])).unwrap();
    assert_eq!(parsed.question.as_deref(), Some("task"));
    // Bare multi-token pro args join into one prompt, like an ask question.
    let parsed = parse_pro_args(&tokens(&["fix", "the", "tests"])).unwrap();
    assert_eq!(parsed.question.as_deref(), Some("fix the tests"));

    // Selection flags work as they do for asks.
    let parsed = parse_pro_args(&tokens(&["--profile", "x"])).unwrap();
    assert_eq!(parsed.selection.profile.as_deref(), Some("x"));
    assert!(parsed.question.is_none());
    let parsed = parse_pro_args(&tokens(&[
        "--provider", "Beta", "--model", "stub/beta-9", "task",
    ]))
    .unwrap();
    assert_eq!(parsed.selection.provider.as_deref(), Some("Beta"));
    assert_eq!(parsed.selection.model.as_deref(), Some("stub/beta-9"));
    assert_eq!(parsed.question.as_deref(), Some("task"));

    // Unknown flags after pro are usage errors, never prompt text.
    assert!(matches!(
        parse_pro_args(&tokens(&["--bogus", "task"])),
        Err(AskParseError::UnknownFlag(_))
    ));
    assert!(matches!(
        parse_pro_args(&tokens(&["-task"])),
        Err(AskParseError::UnknownFlag(_))
    ));
    assert!(matches!(
        parse_pro_args(&tokens(&["--session", "new", "task"])),
        Err(AskParseError::NotWithPro("--session"))
    ));
    // Existing `--` convention permits a single-dash prompt after it.
    let parsed = parse_pro_args(&tokens(&["--", "-task"])).unwrap();
    assert_eq!(parsed.question.as_deref(), Some("-task"));
}

#[test]
fn longer_is_removed_and_points_at_pro() {
    for args in [
        &["--longer", "hello"][..],
        &["hello", "--longer"][..],
        &["--longer"][..],
    ] {
        let err = parse_ask_args(&tokens(args)).err().unwrap();
        let text = err.render();
        assert!(
            text.contains("--longer") && text.contains("gev pro"),
            "{args:?}: {text}"
        );
    }
    let err = parse_pro_args(&tokens(&["--longer"])).err().unwrap();
    assert!(err.render().contains("gev pro"), "{}", err.render());
    assert_eq!(run(&tokens(&["-c", "instruction", "--longer"])), 2);
    assert_eq!(run(&tokens(&["--longer", "-c", "instruction"])), 2);
    assert_eq!(run(&tokens(&["--longer", "hello"])), 2);
    assert_eq!(run(&tokens(&["hello", "--longer"])), 2);

    assert_eq!(run(&tokens(&["session"])), 2);
    assert_eq!(run(&tokens(&["session", "bogus"])), 2);
    assert_eq!(run(&tokens(&["session", "resume"])), 2);
    assert_eq!(run(&tokens(&["session", "resume", "1", "follow-up"])), 2);
    assert_eq!(run(&tokens(&["session", "delete"])), 2);
}

#[test]
fn help_advertises_sessions_and_pro() {
    let main = help::render(Page::Main, false);
    let all = help::render(Page::All, false);
    assert!(main.contains("gev pro"), "{main}");
    assert!(main.contains("gev pro \"task\""), "{main}");
    assert!(all.contains("gev pro"), "{all}");
    assert!(all.contains("gev pro \"task\""), "{all}");
    assert!(!main.contains("--longer"), "{main}");
    assert!(!all.contains("--longer"), "{all}");
    assert!(all.contains("gev session list"), "{all}");
    assert!(all.contains("gev session resume <id>"), "{all}");
    assert!(all.contains("gev session delete <id>"), "{all}");
}

#[test]
fn pro_without_prompt_records_no_turn_before_first_input() {
    let _serial = embedded_log_serial();
    let stub = start_flow_replies(false, vec![FlowReply::Text("first answer")]);
    let home = FlowHome::new("pro-no-initial");
    let logs = home.root.join("logs");
    std::fs::write(
        home.ai(),
        format!(
            "log_dir = {:?}\n[[providers]]\nname = \"Flow Alpha\"\nbase_url = {:?}\nmodel = \"stub/alpha-1\"\nauth = \"none\"\n",
            logs.to_string_lossy(),
            stub.base_url
        ),
    )
    .unwrap();
    std::fs::write(home.state(), "ai_provider = \"Flow Alpha\"\n").unwrap();
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("plain.toml"),
        "provider = \"Flow Alpha\"\n[capabilities]\nshell = false\n",
    )
    .unwrap();
    let selection = Selection {
        profile: Some("plain".to_string()),
        ..Selection::NONE
    };
    let prepared = prepare_for_backend(
        &mut ScriptedPrompt::new(),
        &home.ai(),
        Some(&home.state()),
        &selection,
    )
    .unwrap();
    let heads = stub.heads.clone();
    let mut lines = VecDeque::from(vec!["first question".to_string()]);
    let latch = AtomicBool::new(false);
    let mut first_read = true;
    let read = move || {
        if first_read {
            first_read = false;
            assert!(
                heads
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .all(|head| !head.contains("/chat/completions")),
                "pro must not create a turn before the first input"
            );
        }
        lines
            .pop_front()
            .map(crate::chat::LineRead::Line)
            .unwrap_or(crate::chat::LineRead::Eof)
    };
    let code = crate::chat::run_pro_with_reader(
        None,
        prepared,
        &home.ai(),
        Some(&home.state()),
        true,
        false,
        false,
        false,
        true,
        &latch,
        read,
    );
    assert_eq!(code, 0);

    let bodies = stub.chat_bodies();
    assert_eq!(bodies.len(), 1, "only the first submitted line made a turn");
    let request: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert!(bodies[0].contains("first question"));
    assert!(
        request["tools"].as_array().is_some_and(|tools| {
            tools.iter().all(|tool| tool["function"]["name"] != "shell")
        }),
        "standing shell opt-out leaves no shell tool advertised: {}",
        bodies[0]
    );
    let dirs: Vec<PathBuf> = std::fs::read_dir(&logs)
        .unwrap()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .collect();
    assert_eq!(dirs.len(), 1, "one recorded session for the first turn");
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs[0].join("state.json")).unwrap()).unwrap();
    assert_eq!(state["turns"], 1);
    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs[0].join("meta.json")).unwrap()).unwrap();
    assert_eq!(meta["turns"], 1);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn pro_loop_runs_two_turns_in_one_recorded_session_and_ignores_empty_lines() {
    let _serial = embedded_log_serial();
    let stub = start_flow_replies(
        false,
        vec![FlowReply::Text("first answer"), FlowReply::Text("second answer")],
    );
    let home = FlowHome::new("longer-loop");
    let logs = home.root.join("logs");
    std::fs::write(
        home.ai(),
        format!(
            "log_dir = {:?}\n[[providers]]\nname = \"Flow Alpha\"\nbase_url = {:?}\nmodel = \"stub/alpha-1\"\nauth = \"none\"\n",
            logs.to_string_lossy(),
            stub.base_url
        ),
    )
    .unwrap();
    std::fs::write(home.state(), "ai_provider = \"Flow Alpha\"\n").unwrap();
    let mut prompt = ScriptedPrompt::new();
    // Shell is disabled for this fixture: the single shell loop still runs,
    // without an attached executor, so the turn advertises no shell tool.
    let selection = Selection {
        shell: Some(false),
        ..Selection::NONE
    };
    let prepared = prepare_for_backend(
        &mut prompt,
        &home.ai(),
        Some(&home.state()),
        &selection,
    )
    .unwrap();
    let mut lines = VecDeque::from(vec![String::new(), "second question".to_string()]);
    let latch = AtomicBool::new(false);
    let read = move || {
        lines
            .pop_front()
            .map(crate::chat::LineRead::Line)
            .unwrap_or(crate::chat::LineRead::Eof)
    };
    let code = crate::chat::run_pro_with_reader(
        Some(&Turn::bare("first question")),
        prepared,
        &home.ai(),
        Some(&home.state()),
        true,
        false,
        false,
        false,
        false,
        &latch,
        read,
    );
    assert_eq!(code, 0);

    let dirs: Vec<PathBuf> = std::fs::read_dir(&logs)
        .unwrap()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .collect();
    assert_eq!(dirs.len(), 1, "two turns occupy one session directory");
    let dir = &dirs[0];
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["turns"], 2);
    assert_eq!(
        state["history"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "user")
            .count(),
        2,
        "empty line made no turn"
    );
    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
    assert_eq!(meta["turns"], 2);
    let bodies = stub.chat_bodies();
    assert_eq!(bodies.len(), 2);
    let first_request: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert!(first_request["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().all(|tool| tool["function"]["name"] != "schedule")));
    assert!(bodies[0].contains("first question"));
    assert!(bodies[1].contains("first question"));
    assert!(bodies[1].contains("first answer"));
    assert!(bodies[1].contains("second question"));
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn pro_loop_works_with_agent_shell_enabled() {
    let _serial = embedded_log_serial();
    let stub = start_flow_replies(
        false,
        vec![FlowReply::Text("first answer"), FlowReply::Text("second answer")],
    );
    let home = FlowHome::new("longer-shell-loop");
    let logs = home.root.join("logs");
    std::fs::write(
        home.ai(),
        format!(
            "log_dir = {:?}\n[[providers]]\nname = \"Flow Alpha\"\nbase_url = {:?}\nmodel = \"stub/alpha-1\"\nauth = \"none\"\n",
            logs.to_string_lossy(),
            stub.base_url
        ),
    )
    .unwrap();
    std::fs::write(home.state(), "ai_provider = \"Flow Alpha\"\n").unwrap();
    let mut prompt = ScriptedPrompt::new();
    let selection = Selection {
        shell: Some(true),
        ..Selection::NONE
    };
    let prepared = prepare_for_backend(
        &mut prompt,
        &home.ai(),
        Some(&home.state()),
        &selection,
    )
    .unwrap();
    let mut lines = VecDeque::from(vec![String::new(), "second question".to_string()]);
    let latch = AtomicBool::new(false);
    let read = move || {
        lines
            .pop_front()
            .map(crate::chat::LineRead::Line)
            .unwrap_or(crate::chat::LineRead::Eof)
    };
    let code = crate::chat::run_pro_with_reader(
        Some(&Turn::bare("first question")),
        prepared,
        &home.ai(),
        Some(&home.state()),
        true,
        false,
        false,
        false,
        true,
        &latch,
        read,
    );
    assert_eq!(code, 0);
    let bodies = stub.chat_bodies();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[0].contains("\"tools\""), "shell advertised: {}", bodies[0]);
    let first_request: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert!(first_request["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(|tool| tool["function"]["name"] == "schedule")));
    assert!(bodies[1].contains("first question"));
    assert!(bodies[1].contains("first answer"));
    assert!(bodies[1].contains("second question"));
    let dirs: Vec<PathBuf> = std::fs::read_dir(&logs)
        .unwrap()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .collect();
    assert_eq!(dirs.len(), 1);
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs[0].join("state.json")).unwrap()).unwrap();
    assert_eq!(state["turns"], 2);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn pro_loop_schedule_advertisement_respects_profile_and_shell_gates() {
    let _serial = embedded_log_serial();
    for (tag, profile_text, allow_schedule, expected) in [
        (
            "longer-schedule-on",
            "provider = \"Flow Alpha\"\n[capabilities]\nshell = false\n",
            true,
            true,
        ),
        (
            "longer-schedule-off",
            "provider = \"Flow Alpha\"\nschedule_tool = false\n[capabilities]\nshell = false\n",
            true,
            false,
        ),
        (
            "longer-no-shell",
            "provider = \"Flow Alpha\"\n[capabilities]\nshell = false\n",
            false,
            false,
        ),
    ] {
        let stub = start_flow_replies(false, vec![FlowReply::Text("answer")]);
        let home = FlowHome::new(tag);
        let logs = home.root.join("logs");
        std::fs::write(
            home.ai(),
            format!(
                "log_dir = {:?}\n[[providers]]\nname = \"Flow Alpha\"\nbase_url = {:?}\nmodel = \"stub/alpha-1\"\nauth = \"none\"\n",
                logs.to_string_lossy(),
                stub.base_url
            ),
        )
        .unwrap();
        std::fs::write(home.state(), "ai_provider = \"Flow Alpha\"\n").unwrap();
        let profiles = home.ai().parent().unwrap().join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        std::fs::write(profiles.join("plain.toml"), profile_text).unwrap();
        let selection = Selection {
            profile: Some("plain".to_string()),
            ..Selection::NONE
        };
        let prepared = prepare_for_backend(
            &mut ScriptedPrompt::new(),
            &home.ai(),
            Some(&home.state()),
            &selection,
        )
        .unwrap();
        let latch = AtomicBool::new(false);
        let code = crate::chat::run_pro_with_reader(
            Some(&Turn::bare("question")),
            prepared,
            &home.ai(),
            Some(&home.state()),
            true,
            false,
            false,
            false,
            allow_schedule,
            &latch,
            || crate::chat::LineRead::Eof,
        );
        assert_eq!(code, 0, "{tag}");
        let bodies = stub.chat_bodies();
        assert_eq!(bodies.len(), 1, "{tag}");
        let request: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        let has_schedule = request["tools"].as_array().is_some_and(|tools| {
            tools.iter().any(|tool| tool["function"]["name"] == "schedule")
        });
        assert_eq!(has_schedule, expected, "{tag}: {}", bodies[0]);
        let has_shell = request["tools"].as_array().is_some_and(|tools| {
            tools.iter().any(|tool| tool["function"]["name"] == "shell")
        });
        assert!(!has_shell, "{tag}: profile shell opt-out respected: {}", bodies[0]);
        assert_eq!(stub.dropped(), 0, "{tag}");
    }
}

#[test]
fn markdown_and_quiet_profile_defaults_and_flag_overrides() {
    use crate::ask::{effective_markdown, effective_quiet};
    // markdown: profile default applies unless --raw/--markdown override.
    assert!(effective_markdown(false, false, true));
    assert!(!effective_markdown(false, false, false));
    assert!(!effective_markdown(false, true, true));
    assert!(effective_markdown(true, false, false));
    // quiet: profile default applies unless --quiet/--no-quiet override.
    assert!(!effective_quiet(false, false, false));
    assert!(effective_quiet(false, false, true));
    assert!(effective_quiet(true, false, false));
    assert!(!effective_quiet(false, true, true));
}
