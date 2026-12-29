//! A8e — binary-level tests for the lightweight
//! `gev` executable's `gev model` surface: the
//! read-only verbs' stdout content over an
//! editor-staged home (status and list describe
//! what the management layer wrote, with no
//! translation), the non-interactive behaviour of
//! every verb (the interactive ones refuse by
//! name and write nothing; use/rm work fine
//! without a terminal), and the routing pins —
//! bare `gev config` prints usage while its
//! list/set/unset verbs work over the shared
//! settings core, and the deliberately dropped
//! `edit`/`test` verbs do not exist.
//!
//! The interactive dialogues themselves (add's
//! flow, key's masked prompt) are covered
//! in-process through the Prompt seam (see the
//! `a8e_*` unit tests in `src/main.rs`): a pipe
//! cannot answer a masked prompt, by design.
//!
//! No stub is needed here — none of these verbs
//! sends a request; the staged endpoints point
//! at a dead loopback port so an accidental send
//! would fail loudly instead of answering.

use gev_ai::client::{AuthMethod, CredentialEnvelope, Provider};
use gev_ai::gevcard::{PlaintextConsent, SetupOutcome};
use gev_ai::manage::AddDefinition;
use std::path::PathBuf;
use std::process::{Command, Output};

struct TempHome {
    root: gev_ai::temp::TestDir,
    home: PathBuf,
}

impl TempHome {
    fn new(tag: &str) -> TempHome {
        let root = gev_ai::temp::TestDir::new(&format!("gev-a8e-{tag}"));
        let home = root.join("home");
        let cfg = home.join(".config").join("gev");
        std::fs::create_dir_all(&cfg).unwrap();
        gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(&cfg)
            .unwrap();
        TempHome { root, home }
    }

    fn ai(&self) -> PathBuf {
        self.home.join(".config").join("gev").join("ai.toml")
    }

    fn state(&self) -> PathBuf {
        self.home.join(".config").join("gev").join("state.toml")
    }

    fn gevcard(&self) -> PathBuf {
        self.home.join(".config").join("gev").join("gevcard.toml")
    }

    /// Run the real binary. `Command::output`
    /// gives the child a non-TTY stdin — the
    /// non-interactive shape under test.
    fn run(&self, args: &[&str]) -> Output {
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gev"));
        cmd.args(args)
            .current_dir(&workdir)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home);
        for var in [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ] {
            cmd.env_remove(var);
        }
        cmd.output().expect("the gev binary runs")
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const SECRET: &str = "<redacted>";
const DEAD_URL: &str = "http://127.0.0.1:9/v1";

/// Stage a two-provider home through gev-ai's
/// management layer (the operations the editor
/// drives): "Cli Alpha", stored, key in the file
/// store, selected; "Cli Beta", env auth.
fn stage_two_providers(home: &TempHome) {
    std::fs::write(home.ai(), "[gevcard]\nstorage = \"file\"\n").unwrap();
    let (ai, state) = (home.ai(), home.state());
    let alpha = Provider {
        name: "Cli Alpha".to_string(),
        base_url: DEAD_URL.to_string(),
        model: "stub/alpha-1".to_string(),
        api_key_env: String::new(),
        auth: AuthMethod::Stored,
        credential: "cli-alpha-main".to_string(),
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state, &alpha);
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
    ));
    let envelope = CredentialEnvelope::new(DEAD_URL, SECRET).unwrap();
    let outcome = gev_ai::manage::setup_credential(
        &ai,
        PlaintextConsent::Approved,
        "cli-alpha-main",
        &envelope,
    )
    .expect("the setup wrapper runs");
    assert!(matches!(outcome, SetupOutcome::Complete { .. }));
    let beta = Provider {
        name: "Cli Beta".to_string(),
        base_url: "http://127.0.0.1:8/v1".to_string(),
        model: "stub/beta-1".to_string(),
        api_key_env: "CLI_BETA_KEY".to_string(),
        auth: AuthMethod::Env,
        credential: String::new(),
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state, &beta);
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
    ));
    // The adds selected each in turn; put the pick
    // back on Alpha for the status/list baseline.
    let outcome = gev_ai::manage::select_provider(&ai, &state, "Cli Alpha");
    assert!(matches!(outcome, gev_ai::manage::SelectOutcome::Landed { .. }));
}

#[test]
fn model_status_and_list_describe_an_editor_staged_home() {
    let home = TempHome::new("status-list");
    stage_two_providers(&home);

    let output = home.run(&["model"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("provider: Cli Alpha"), "status names the current provider: {out}");
    assert!(
        !out.contains(DEAD_URL),
        "status no longer prints the endpoint (amendment 2): {out}"
    );
    assert!(out.contains("model:    stub/alpha-1"), "status names the model: {out}");
    assert!(
        out.contains("stored (credential cli-alpha-main)"),
        "status names the auth method and the credential reference: {out}"
    );
    assert!(
        out.contains("a key resolved"),
        "status reports the key's resolution class: {out}"
    );
    assert!(
        !out.contains(SECRET) && !stderr(&output).contains(SECRET),
        "no secret value is ever printed"
    );

    let output = home.run(&["model", "list"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(
        out.contains("* Cli Alpha"),
        "the current provider is marked: {out}"
    );
    assert!(
        out.contains("  Cli Beta"),
        "the other provider is listed unmarked: {out}"
    );
    assert!(out.contains("auth stored"), "alpha's auth is listed: {out}");
    assert!(out.contains("auth env"), "beta's auth is listed: {out}");
    assert!(
        !out.contains(DEAD_URL) && !out.contains("127.0.0.1:8"),
        "list rows no longer print endpoints (amendment 2): {out}"
    );
    assert!(!out.contains(SECRET), "list never prints a secret");
}

#[test]
fn model_use_and_rm_work_without_a_terminal() {
    let home = TempHome::new("use-rm");
    stage_two_providers(&home);

    // A state-fallback provider too (the
    // editor-shaped half of the set): the CLI
    // verbs must see and preserve it.
    let fallback = gev_ai::aistate::AddedProvider {
        name: "Cli Fallback".to_string(),
        base_url: "http://127.0.0.1:7/v1".to_string(),
        model: "stub/fallback-1".to_string(),
        api_key_env: String::new(),
        auth: AuthMethod::None,
        credential: String::new(),
        unknown: Vec::new(),
    };
    let ops = [gev_ai::aistate::AiStateOp::SetAiProviders(vec![fallback])];
    gev_ai::aistate::transact_state(
        &home.state(),
        &gev_ai::persist::TransactOpts::default(),
        &ops,
    )
    .expect("the fallback is staged");

    let output = home.run(&["model", "list"]);
    assert!(
        stdout(&output).contains("Cli Fallback"),
        "list sees the state-fallback provider: {}",
        stdout(&output)
    );

    let output = home.run(&["model", "use", "Cli Beta"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let output = home.run(&["model"]);
    assert!(
        stdout(&output).contains("provider: Cli Beta"),
        "status follows the switch: {}",
        stdout(&output)
    );

    // Beta is the SELECTED provider when it is
    // removed, and nothing stands under its name:
    // the A6g vacated-name rule records a block,
    // so the name stays un-sendable (and nothing
    // is silently substituted) until an explicit
    // selection. The removal's stderr report and
    // the list's `!` line both disclose it.
    let output = home.run(&["model", "rm", "Cli Beta"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("removed"),
        "the removal is reported: {}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("block was recorded"),
        "the removal discloses the block: {}",
        stderr(&output)
    );
    let output = home.run(&["model", "list"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "list reports the ordinary configuration error"
    );
    let err = stderr(&output);
    assert!(
        err.contains("Cli Beta") && err.contains("blocked"),
        "the configuration error names the removed selection: {err}"
    );
    let out = stdout(&output);
    assert!(
        !out.contains("Cli Beta —"),
        "beta's definition is gone from the list: {out}"
    );
    let output = home.run(&["model"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "status reports the blocked selection"
    );
    // The explicit selection is the recovery: it
    // resolves normally again (the block on the
    // absent name no longer governs the walk).
    let output = home.run(&["model", "use", "Cli Alpha"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let output = home.run(&["model"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(
        stdout(&output).contains("provider: Cli Alpha"),
        "status is healthy again after the explicit selection: {}",
        stdout(&output)
    );

    // Removing what is not there is a named
    // refusal, not a silent success.
    let output = home.run(&["model", "rm", "Cli Beta"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("no provider named 'Cli Beta'"),
        "the refusal names the absent provider: {}",
        stderr(&output)
    );
}

#[test]
fn model_add_and_key_refuse_without_a_terminal() {
    // Clean home: add refuses and creates
    // nothing — not even the template.
    let home = TempHome::new("nontty-add");
    let output = home.run(&["model", "add"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("needs a terminal"),
        "the refusal names the terminal requirement: {}",
        stderr(&output)
    );
    assert!(
        !home.ai().exists(),
        "no configuration was created by a non-interactive add"
    );

    // Staged home: key refuses and the store is
    // untouched (no gevcard.toml appears, the
    // staged credential state is unchanged).
    let home = TempHome::new("nontty-key");
    std::fs::write(home.ai(), "[gevcard]\nstorage = \"file\"\n").unwrap();
    let (ai, state) = (home.ai(), home.state());
    let alpha = Provider {
        name: "Cli Alpha".to_string(),
        base_url: DEAD_URL.to_string(),
        model: "stub/alpha-1".to_string(),
        api_key_env: String::new(),
        auth: AuthMethod::Stored,
        credential: "cli-alpha-main".to_string(),
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state, &alpha);
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
    ));
    let output = home.run(&["model", "key", "Cli Alpha"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("needs a terminal"),
        "the refusal names the terminal requirement: {}",
        stderr(&output)
    );
    assert!(
        !home.gevcard().exists(),
        "no credential was written by a non-interactive key"
    );
}

#[test]
fn config_list_set_unset_named_and_json_shape() {
    let home = TempHome::new("config-verbs");
    let cfg = home.ai().parent().unwrap().to_path_buf();
    std::fs::create_dir_all(cfg.join("profiles")).unwrap();
    std::fs::write(
        home.ai(),
        "# keep comment\nprovider = \"Alpha\"\n\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n",
    )
    .unwrap();
    std::fs::write(
        cfg.join("profiles").join("work.toml"),
        "provider = \"Alpha\"\nmax_parallel_shell_calls = 4\n",
    )
    .unwrap();
    std::fs::write(home.state(), "profile_cli = \"work\"\n").unwrap();

    let output = home.run(&["config", "set", "work", "reasoning_lines", "3"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(
        stdout(&output).trim(),
        "reasoning_lines = 3 (profile work)"
    );

    let output = home.run(&["config", "list", "work", "--json"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let row = |key: &str| {
        rows.iter()
            .find(|row| row.get("key").and_then(|v| v.as_str()) == Some(key))
            .unwrap_or_else(|| panic!("missing key {key}: {rows:?}"))
    };
    let provider = row("provider");
    assert_eq!(provider["label"], "Provider");
    assert_eq!(provider["group"], "Model");
    assert_eq!(provider["value"], "Alpha");
    assert_eq!(provider["source"], "profile");
    assert_eq!(provider["status"], "active");
    assert_eq!(row("reasoning_lines")["value"], "3");
    assert_eq!(row("reasoning_lines")["source"], "profile");
    let checkpoint = row("checkpoint_activation_percent");
    assert_eq!(checkpoint["status"], "inactive");
    assert!(checkpoint["reason"]
        .as_str()
        .unwrap()
        .contains("context_window"));

    // Bare list follows the CLI assignment.
    let output = home.run(&["config", "list"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("Parallel shell calls: 4 (profile)"));

    let output = home.run(&["config", "set", "work", "sfx", "on"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "sfx = on (global)");
    let ai_text = std::fs::read_to_string(home.ai()).unwrap();
    assert!(ai_text.contains("# keep comment"), "{ai_text}");
    assert!(ai_text.contains("sfx = \"on\""), "{ai_text}");

    let output = home.run(&["config", "unset", "work", "reasoning_lines"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(
        stdout(&output).trim(),
        "reasoning_lines = 0 (default)"
    );

    let before = std::fs::read_to_string(cfg.join("profiles").join("work.toml")).unwrap();
    let output = home.run(&["config", "set", "work", "max_parallel_shell_calls", "99"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("max_parallel_shell_calls"));
    assert_eq!(
        std::fs::read_to_string(cfg.join("profiles").join("work.toml")).unwrap(),
        before
    );
}

#[test]
fn config_bare_is_usage_and_the_dropped_verbs_do_not_exist() {
    let home = TempHome::new("routing");
    // Bare `gev config` prints usage for now; Part 2
    // makes it the interactive page. Malformed shapes
    // remain usage errors.
    for args in [&["config"][..], &["config", "bogus"][..]] {
        let output = home.run(args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "args {args:?}, stderr: {}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains("gev config list")
                && stderr(&output).contains("gev config set")
                && stderr(&output).contains("gev config unset"),
            "usage lists the verbs: {}",
            stderr(&output)
        );
        assert_eq!(stdout(&output), "", "nothing reaches stdout");
        assert!(
            !stdout(&output).contains('\x1b') && !stderr(&output).contains('\x1b'),
            "non-TTY bare config prints usage, never terminal escapes"
        );
    }
    let output = home.run(&["config", "--help"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("gev config list"));
    assert!(stdout(&output).contains("gev config set"));
    assert!(stdout(&output).contains("gev config unset"));
    // The deliberately dropped verbs (edit/test)
    // and unknown verbs are usage errors showing
    // the model help.
    for args in [
        &["model", "edit", "Cli Alpha"][..],
        &["model", "test"][..],
        &["model", "bogus"][..],
        &["model", "use"][..],
    ] {
        let output = home.run(args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "args {args:?}, stderr: {}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains("gev model"),
            "usage points at `gev model`: {}",
            stderr(&output)
        );
    }
}

#[test]
fn config_context_window_sources_inactive_note_and_default_prompt_warning() {
    let home = TempHome::new("config-followup");
    let cfg = home.ai().parent().unwrap().to_path_buf();
    std::fs::create_dir_all(cfg.join("profiles")).unwrap();
    std::fs::write(
        home.ai(),
        "# keep comment\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n",
    )
    .unwrap();
    std::fs::write(
        cfg.join("profiles").join("work.toml"),
        "provider = \"Alpha\"\nmodel = \"a-1\"\n",
    )
    .unwrap();

    // Inactive note once at group level; Context rows stay clean.
    let output = home.run(&["config", "list", "work"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert_eq!(
        out.matches("[inactive: no declared context_window").count(),
        1,
        "context status is printed once at group level:\n{out}"
    );
    assert!(out.contains("Context window: (not declared)"), "{out}");
    assert!(out.contains("[inactive: no declared context_window"), "{out}");
    assert!(!out.lines().any(|line| {
        line.contains("Context management:")
            && line.contains("[inactive")
    }), "Context rows stay clean:\n{out}");

    // Context window set writes/updates [[models]] and shows declared;
    // unset removes it and returns to not declared.
    let output = home.run(&["config", "set", "work", "context_window", "128000"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "context_window = 128000 (profile work)");
    let ai_text = std::fs::read_to_string(home.ai()).unwrap();
    assert!(ai_text.contains("# keep comment"), "{ai_text}");
    assert!(ai_text.contains("[[models]]"), "{ai_text}");
    assert!(ai_text.contains("context_window = 128000"), "{ai_text}");
    let output = home.run(&["config", "list", "work", "--json"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let row = |key: &str| {
        rows.iter()
            .find(|row| row.get("key").and_then(|v| v.as_str()) == Some(key))
            .unwrap_or_else(|| panic!("missing key {key}: {rows:?}"))
    };
    assert_eq!(row("context_window")["value"], "128000");
    assert_eq!(row("context_window")["source"], "declared");
    assert_eq!(row("checkpoint_activation_percent")["status"], "active");
    let output = home.run(&["config", "unset", "work", "context_window"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let ai_text = std::fs::read_to_string(home.ai()).unwrap();
    assert!(!ai_text.contains("[[models]]"), "{ai_text}");
    assert!(ai_text.contains("# keep comment"), "{ai_text}");

    // A cached detected entry lists as detected.
    let cached = format!(
        "{ai_text}\n[[models]]\nprovider = \"Alpha\"\nmodel = \"a-1\"\ncontext_window = 64000 # detected 2026-12-28\n"
    );
    std::fs::write(home.ai(), cached).unwrap();
    let output = home.run(&["config", "list", "work", "--json"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let context = rows
        .iter()
        .find(|row| row.get("key").and_then(|v| v.as_str()) == Some("context_window"))
        .unwrap();
    assert_eq!(context["value"], "64000");
    assert_eq!(context["source"], "detected");

    // Four legacy fields under default route to ai.toml root and never
    // create or edit profiles/default.toml; an old file is left alone.
    let default_file = cfg.join("profiles").join("default.toml");
    let old_default = "# materialised\nprovider = \"Alpha\"\nmodel = \"a-1\"\ncontext_policy = \"folded\"\nsystem_prompt_extra = \"hello\"\n";
    std::fs::write(&default_file, old_default).unwrap();
    let output = home.run(&["config", "list", "default"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(
        !stderr(&output).contains("only takes effect in a named profile"),
        "no no-effect warning under default: {}",
        stderr(&output)
    );
    assert!(
        !stdout(&output).contains("hello"),
        "legacy default.toml values are ignored for the routed keys: {}",
        stdout(&output)
    );
    for (key, value, expected) in [
        ("provider", "Beta", "provider = \"Beta\""),
        ("model", "b-1", "model = \"b-1\""),
        ("context_policy", "folded", "context_policy = \"folded\""),
        ("system_prompt_extra", "bye", "system_prompt_extra = \"bye\""),
    ] {
        let output = home.run(&["config", "set", "default", key, value]);
        assert_eq!(output.status.code(), Some(0), "{key}: {}", stderr(&output));
        assert!(
            !stderr(&output).contains("only takes effect in a named profile"),
            "set does not warn for {key} under default: {}",
            stderr(&output)
        );
        let ai_text = std::fs::read_to_string(home.ai()).unwrap();
        let table: toml::Value = toml::from_str(&ai_text).unwrap();
        assert_eq!(
            table.as_table().and_then(|table| table.get(key)).and_then(|value| value.as_str()),
            Some(value),
            "{key} lands in ai.toml root: {ai_text}"
        );
        assert!(ai_text.contains(expected), "{key}: {ai_text}");
        assert_eq!(
            std::fs::read_to_string(&default_file).unwrap(),
            old_default,
            "{key} leaves old default.toml untouched"
        );
    }
    let output = home.run(&["config", "list", "default", "--json"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    for key in ["provider", "model", "context_policy", "system_prompt_extra"] {
        let row = rows
            .iter()
            .find(|row| row.get("key").and_then(|v| v.as_str()) == Some(key))
            .unwrap();
        assert_eq!(row["source"], "global", "{key}: {row}");
    }
    // Unset removes the root key and leaves the old default.toml alone.
    for key in ["provider", "model", "context_policy", "system_prompt_extra"] {
        let output = home.run(&["config", "unset", "default", key]);
        assert_eq!(output.status.code(), Some(0), "{key}: {}", stderr(&output));
    }
    let ai_text = std::fs::read_to_string(home.ai()).unwrap();
    let table: toml::Value = toml::from_str(&ai_text).unwrap();
    let table = table.as_table().unwrap();
    for key in ["provider", "model", "context_policy", "system_prompt_extra"] {
        assert!(!table.contains_key(key), "{key} removed from root: {ai_text}");
    }
    assert_eq!(
        std::fs::read_to_string(&default_file).unwrap(),
        old_default,
        "unset leaves old default.toml untouched"
    );
    // A fresh default profile setting never creates profiles/default.toml.
    std::fs::remove_file(&default_file).unwrap();
    let output = home.run(&["config", "set", "default", "system_prompt_extra", "fresh"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(std::fs::read_to_string(home.ai()).unwrap().contains("system_prompt_extra = \"fresh\""));
    assert!(!default_file.exists(), "default routing never creates default.toml");
}
