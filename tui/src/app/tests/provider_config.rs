use super::super::ai_panel::DropItem;
use super::*;
use crate::ai;
use crate::state::PersistedState;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[test]
fn editor_default_profile_advertises_shell() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Editor answer."])]);
    let (_home, mut m) = a6g_ops_home("editor-default-shell", &a8d_toml(&url));
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    assert_eq!(
        m.ai.session.config().map(|c| c.capabilities.shell),
        Some(true),
        "editor default profile starts with shell enabled"
    );
    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    let bodies = lock_unpoisoned(&bodies);
    assert_eq!(bodies.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(body["tools"][0]["function"]["name"], "shell");
}

#[test]
fn mid_session_provider_switch_attempts_new_provider_and_warns_once() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let err_body = r#"{"error":{"message":"boom"}}"#;
    let err = format!(
        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        err_body.len(),
        err_body
    );
    let (url, bodies) = ai_stub_recording(vec![
        ai_sse(&["Alpha answer."]),
        err,
        ai_sse(&["Beta answer."]),
    ]);
    let toml = format!(
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\nmodel = \"a/1\"\napi_key_env = \"\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"{url}\"\nmodel = \"b/1\"\napi_key_env = \"\"\n"
    );
    let (_home, mut m, _state_path) = a7f2_panel(
        "mid-session-provider-switch",
        &toml,
        "ai_provider = \"Alpha\"\n",
    );
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    m.ai
        .models_cache
        .push(("Alpha".to_string(), Ok(Vec::new())));
    m.ai
        .models_cache
        .push(("Beta".to_string(), Ok(Vec::new())));
    m.open_ai_panel();
    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["Alpha answer.".to_string()]);

    // Switch provider during the active session.
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Esc);
    assert_eq!(
        m.ai.session.config().map(|c| c.provider_name.as_str()),
        Some("Beta")
    );

    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    let seen = lock_unpoisoned(&bodies);
    assert_eq!(seen.len(), 2, "the next request was attempted against Beta");
    let body: serde_json::Value = serde_json::from_slice(&seen[1]).unwrap();
    assert_eq!(body["model"], "b/1");
    let notices = ai_notices(&m);
    assert_eq!(
        notices
            .iter()
            .filter(|n| n.contains("the session history was built under a different provider"))
            .count(),
        1,
        "the provider change warns once: {notices:?}"
    );
    assert!(
        notices.iter().any(|n| n.contains("HTTP 500: boom")),
        "the new provider's actual error is returned: {notices:?}"
    );
    assert!(
        !notices.iter().any(|n| n.contains("start a new conversation")),
        "no preemptive replay refusal: {notices:?}"
    );
    drop(seen);

    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    assert_eq!(lock_unpoisoned(&bodies).len(), 3);
    assert_eq!(
        ai_answers(&m),
        vec!["Alpha answer.".to_string(), "Beta answer.".to_string()]
    );
    assert_eq!(
        ai_notices(&m)
            .iter()
            .filter(|n| n.contains("the session history was built under a different provider"))
            .count(),
        1,
        "the warning is not repeated on later sends"
    );
}

#[test]
fn a6d_fix_rejected_config_selector_is_a_configuration_error() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unused"])]);
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let text = format!(
        "provider = \"Broken\"\n\
         [[providers]]\nname = \"Local\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"l/1\"\n\
         [[providers]]\nname = \"Broken\"\nbase_url = \"https://broken.example/v1\"\nauth = \"stored\"\nmodel = \"b/1\"\n"
    );
    let (_home, mut m) = a6a_open_panel(
        "fix-selector",
        Some(&text),
        &gev_ai::aistate::AiSlice::default(),
    );
    assert_eq!(m.ai.providers.len(), 1, "{:?}", m.ai.providers);
    assert!(m.ai.session.config().is_none(), "no config installed on resolution error");
    let error = m.ai.config_error.clone().expect("configuration error recorded");
    assert!(
        error.contains("Broken") && error.contains("requires a credential reference"),
        "{error}"
    );
    let notices = ai_notices(&m);
    assert_eq!(notices.len(), 2, "rejection + configuration error: {notices:?}");
    assert!(
        notices[0].contains("provider \"Broken\"")
            && notices[0].contains("requires a credential reference"),
        "the rejection is noticed with its reason: {}",
        notices[0]
    );
    assert!(
        notices[1].contains("AI configuration error") && notices[1].contains("Broken"),
        "the configuration error is noticed: {}",
        notices[1]
    );
    assert!(
        !notices.iter().any(|n| n.contains("is active instead")),
        "no substitution is presented as active: {notices:?}"
    );
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(lock_unpoisoned(&bodies).is_empty(), "no request left the machine");
    assert!(ai_answers(&m).is_empty(), "no answer arrived");
    assert!(m.ai.session.history_is_empty());
}

#[test]
fn a6d_fix_rejected_only_provider_is_a_configuration_error_instead_of_the_built_in_default() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let _key_env = EnvRestore::set(
        "OPENROUTER_API_KEY",
        std::ffi::OsStr::new("char-test-key"),
    );
    let text = "[[providers]]\nname = \"Broken\"\nbase_url = \"https://broken.example/v1\"\nauth = \"bogus\"\napi_key_env = \"GEV_CHAR_BROKEN_KEY\"\nmodel = \"b/1\"\n";
    let state = gev_ai::aistate::AiSlice {
        provider: Some("Broken".to_string()),
        ..gev_ai::aistate::AiSlice::default()
    };
    let (_home, mut m) = a6a_open_panel("fix-only", Some(text), &state);
    assert_eq!(m.ai.providers.len(), 1, "{:?}", m.ai.providers);
    assert_eq!(m.ai.providers[0].name, "OpenRouter");
    assert_eq!(m.ai.active_provider, 0);
    assert!(
        m.ai.session.config().is_none(),
        "no configuration and certainly not the built-in default"
    );
    let error = m.ai.config_error.clone().expect("configuration error recorded");
    assert!(error.contains("Broken") && error.contains("unrecognized auth value"), "{error}");
    let notices = ai_notices(&m);
    assert_eq!(notices.len(), 2, "rejection + configuration error: {notices:?}");
    assert!(notices[0].contains("provider \"Broken\""), "the rejection is noticed: {}", notices[0]);
    assert!(
        notices[1].contains("AI configuration error") && notices[1].contains("Broken"),
        "the configuration error is noticed: {}",
        notices[1]
    );
    assert!(!notices.iter().any(|n| n.contains("is active instead")));
    assert_eq!(m.state_ai.provider.as_deref(), Some("Broken"));
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(!m.ai.streaming(), "no request is in flight");
    assert!(m.ai.session.history_is_empty());
    assert!(ai_answers(&m).is_empty());
    let notices = ai_notices(&m);
    assert!(
        notices.iter().any(|n| n.contains("cannot send") && n.contains("Broken")),
        "the refusal is noticed too: {notices:?}"
    );
}

#[test]
fn a6d_fix_rejected_pick_persists_error_and_revives_when_the_definition_is_fixed() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let broken = "[[providers]]\nname = \"Local\"\nbase_url = \"http://localhost:11434/v1\"\napi_key_env = \"\"\nmodel = \"l/1\"\n\
        [[providers]]\nname = \"Broken\"\nbase_url = \"https://broken.example/v1\"\nauth = \"bogus\"\nmodel = \"b/1\"\n";
    let state = gev_ai::aistate::AiSlice {
        provider: Some("Broken".to_string()),
        ..gev_ai::aistate::AiSlice::default()
    };
    let (home, mut m) = a6a_open_panel("fix-revive", Some(broken), &state);
    assert!(m.ai.session.config().is_none(), "no config while the pick is rejected");
    assert!(
        m.ai.config_error.as_deref().is_some_and(|e| e.contains("Broken")),
        "the configuration error names the rejected provider"
    );
    assert_eq!(
        m.state_ai.provider.as_deref(),
        Some("Broken"),
        "the open left the stale pick in place"
    );
    let fixed = "[[providers]]\nname = \"Local\"\nbase_url = \"http://localhost:11434/v1\"\napi_key_env = \"\"\nmodel = \"l/1\"\n\
        [[providers]]\nname = \"Broken\"\nbase_url = \"https://broken.example/v1\"\napi_key_env = \"\"\nmodel = \"b/1\"\n";
    home.write_ai_toml(fixed);
    m.open_ai_panel();
    assert_eq!(m.ai.providers.len(), 2, "{:?}", m.ai.providers);
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Broken");
    assert_eq!(cfg.base_url, "https://broken.example/v1");
    assert!(m.ai.config_error.is_none(), "the repair cleared the configuration error");
    assert_eq!(
        ai_notices(&m)
            .iter()
            .filter(|n| n.contains("the entry was ignored"))
            .count(),
        1,
        "the reopen added no new rejection — the one notice is the first open's"
    );
}

#[test]
fn a6d_fix_repairing_the_definition_lifts_the_block_and_sends_to_the_repaired_provider() {
    // Lift path (a), end to end with transmission:
    // the selected provider is rejected while its
    // endpoint is the recording stub (so any leak
    // would be recorded); the user repairs the
    // definition; the next open resolves the
    // selection normally, and a send reaches the
    // repaired provider — and only it.
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Repaired answer."])]);
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let broken = format!(
        "[[providers]]\nname = \"Broken\"\nbase_url = \"{url}\"\nauth = \"bogus\"\napi_key_env = \"\"\nmodel = \"b/1\"\n\
         [[providers]]\nname = \"Local\"\nbase_url = \"http://localhost:11434/v1\"\napi_key_env = \"\"\nmodel = \"l/1\"\n"
    );
    let state = gev_ai::aistate::AiSlice {
        provider: Some("Broken".to_string()),
        ..gev_ai::aistate::AiSlice::default()
    };
    let (home, mut m) = a6a_open_panel("fix-repair", Some(&broken), &state);
    assert!(
        m.ai.session.config().is_none() && m.ai.config_error.is_some(),
        "no config while the definition is invalid"
    );
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    {
        let bodies = lock_unpoisoned(&bodies);
        assert_eq!(bodies.len(), 0, "nothing transmitted while blocked");
    }
    let fixed = format!(
        "[[providers]]\nname = \"Broken\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"b/1\"\n\
         [[providers]]\nname = \"Local\"\nbase_url = \"http://localhost:11434/v1\"\napi_key_env = \"\"\nmodel = \"l/1\"\n"
    );
    home.write_ai_toml(&fixed);
    m.open_ai_panel();
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Broken");
    assert_eq!(cfg.base_url, url);
    assert!(m.ai.config_error.is_none(), "the repair cleared the configuration error");
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    {
        let bodies = lock_unpoisoned(&bodies);
        assert_eq!(bodies.len(), 1, "exactly one request left the machine");
        let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
        assert_eq!(
            body["model"], "b/1",
            "the repaired provider's model was used"
        );
    }
    assert_eq!(ai_answers(&m), vec!["Repaired answer.".to_string()]);
}

#[test]
fn a6d_fix_deleted_pick_refuses_as_an_undefined_profile_provider() {
    // A legacy pick naming a provider that is not defined migrates to
    // the default profile; profile resolution then refuses explicitly
    // and transmits nothing instead of silently falling through.
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Fallback answer."])]);
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let text = format!(
        "[[providers]]\nname = \"Local\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"l/1\"\n"
    );
    let state = gev_ai::aistate::AiSlice {
        provider: Some("Gone".to_string()),
        ..gev_ai::aistate::AiSlice::default()
    };
    let (_home, mut m) = a6a_open_panel("fix-deleted", Some(&text), &state);
    assert!(m.ai.session.config().is_none(), "no config for an undefined provider");
    assert!(
        m.ai.config_error.as_deref().is_some_and(|e| e.contains("Gone")),
        "the error names the missing provider: {:?}",
        m.ai.config_error
    );
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(lock_unpoisoned(&bodies).is_empty(), "nothing was transmitted");
    assert!(ai_answers(&m).is_empty());
}

#[test]
fn dropdown_lists_providers_then_models_and_a_pick_persists_the_override() {
    // Follow-up 4 shape: Ctrl+P opens the PROVIDER
    // list (providers + add row — no models in
    // it); Tab moves the switcher to the MODEL
    // list for the active provider.
    let mut m = two_root_model();
    open_ai(&mut m, "http://127.0.0.1:9");
    m.ai.models_cache
        .push(("stub".to_string(), Ok(stub_models())));
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(m.ai.dropdown.is_some(), "Ctrl+P opens the switcher");
    assert_eq!(
        m.dropdown_items(),
        vec![DropItem::Provider(0), DropItem::AddProvider,]
    );
    press(&mut m, KeyCode::Tab);
    assert_eq!(
        m.dropdown_items(),
        vec![
            DropItem::Model(0),
            DropItem::Model(1),
            DropItem::Model(2),
        ]
    );
    // Typing filters the models and lands on the
    // first match.
    press(&mut m, KeyCode::Char('f'));
    press(&mut m, KeyCode::Char('r'));
    assert_eq!(m.dropdown_items(), vec![DropItem::Model(1),]);
    // Enter picks it: the override is remembered in
    // the state slice, the effective config follows,
    // and the dropdown closes.
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.dropdown.is_none());
    assert_eq!(
        m.state_ai.model_for("stub"),
        Some("vendor/free-one:free")
    );
    assert_eq!(
        m.ai.session.config().map(|c| c.model.as_str()),
        Some("vendor/free-one:free")
    );
    // Esc from a reopened dropdown just closes it.
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(m.ai.dropdown.is_some());
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.dropdown.is_none());
    assert!(m.ai.open, "the panel itself stayed open");
}

#[test]
fn dropdown_after_a_failed_fetch_shows_the_error_and_the_current_model() {
    let mut m = two_root_model();
    open_ai(&mut m, "http://127.0.0.1:9");
    m.ai.models_cache.push((
        "stub".to_string(),
        Err("HTTP 500: boom".to_string()),
    ));
    press_ctrl(&mut m, KeyCode::Char('p'));
    // Follow-up 4: the failed fetch's rows live in
    // the MODEL list — the current model, plus the
    // manual-entry row discovery's failure earns.
    press(&mut m, KeyCode::Tab);
    assert_eq!(
        m.dropdown_items(),
        vec![DropItem::CurrentModel, DropItem::ManualModel,]
    );
    m.ai.last_visible = 10; // as a draw would have set it
    let text: String = m
        .ai_dropdown_lines(m.theme.ui())
        .iter()
        .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("HTTP 500: boom"), "the error shows: {text}");
    assert!(
        text.contains("stub/model (current)"),
        "the current model shows: {text}"
    );
}

#[test]
fn dropdown_model_rows_show_reported_capabilities_and_bare_rows_unchanged() {
    // A8e follow-up 3: the editor renders the same
    // gev-ai capability annotation as the CLI
    // picker (`128k ctx · vision · tools`), built
    // from what the provider reported. A model with
    // nothing reported renders exactly as before —
    // no placeholder, no "unknown".
    let mut m = two_root_model();
    open_ai(&mut m, "http://127.0.0.1:9");
    m.ai.models_cache.push((
        "stub".to_string(),
        Ok(vec![
            ai::ModelInfo {
                id: "vendor/full".to_string(),
                context_length: Some(128_000),
                vision: Some(true),
                tools: Some(true),
                free: false,
            },
            ai::ModelInfo {
                id: "vendor/plain".to_string(),
                context_length: None,
                vision: None,
                tools: None,
                free: false,
            },
        ]),
    ));
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Tab);
    m.ai.last_visible = 10; // as a draw would have set it
    let lines: Vec<String> = m
        .ai_dropdown_lines(m.theme.ui())
        .iter()
        .map(|l| l.spans.iter().map(|s| s.content.to_string()).collect())
        .collect();
    assert!(
        lines
            .iter()
            .any(|l| l == " vendor/full · 128k ctx · vision · tools"),
        "the reported capabilities ride the row: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == " vendor/plain"),
        "a model with nothing reported renders exactly as before: {lines:?}"
    );
}

#[test]
fn provider_switch_persists_the_choice_and_loads_its_models() {
    let dir = gev_ai::temp::TestDir::new("gev-ai-switch");
    let path = dir.join("state.toml");
    let mut m = two_root_model();
    m.attach_state(
        Some(path.clone()),
        PersistedState::default(),
        false,
    );
    open_ai(&mut m, "http://127.0.0.1:9");
    m.ai.providers.push(ai::Provider {
        name: "second".to_string(),
        base_url: "http://127.0.0.1:9".to_string(),
        model: "second/model".to_string(),
        api_key_env: String::new(),
        auth: ai::AuthMethod::None,
        credential: String::new(),
    });
    m.ai.models_cache
        .push(("second".to_string(), Ok(stub_models())));
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.ai.active_provider, 1);
    assert_eq!(
        m.ai.session.config().map(|c| c.provider_name.as_str()),
        Some("second")
    );
    assert_eq!(
        m.ai.session.config().map(|c| c.model.as_str()),
        Some("second/model")
    );
    assert!(m.ai.dropdown.is_some(), "the dropdown stays open");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("ai_provider = \"second\""),
        "the choice persisted: {text}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn switching_is_disabled_while_a_request_streams() {
    let mut m = two_root_model();
    open_ai(&mut m, "http://127.0.0.1:9");
    let (tx, rx) = std::sync::mpsc::channel();
    m.ai.session
        .install_request(rx, Arc::new(AtomicBool::new(false)));
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(m.ai.dropdown.is_none(), "no dropdown mid-stream");
    let status = m.status.clone().unwrap_or_default();
    assert!(
        status.contains("disabled while a request is streaming"),
        "the status explains: {status}"
    );
    drop(tx);
    m.ai.session.cancel();
}

/// A disk-backed panel for the form tests (A6g):
/// a temp HOME whose ai.toml holds the "stub"
/// provider, with the state path attached — the
/// setup the form's management-layer confirm
/// runs against in production. (Before A6g these
/// tests opened the panel in memory only; the
/// confirm now validates and persists against
/// the two homes on disk, so the homes must
/// exist.) The caller holds HOME_LOCK.
fn form_test_panel(tag: &str) -> (ConfigHome, Model) {
    let home = ConfigHome::new(tag);
    home.write_ai_toml(
        "[[providers]]\nname = \"stub\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"stub/model\"\n",
    );
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(m.ai.open, "the panel opened");
    (home, m)
}

#[test]
fn form_add_provider_falls_back_to_state_when_ai_toml_cannot_be_appended() {
    // A temp HOME whose ai.toml ends in a foreign
    // table: appending a [[providers]] entry there
    // would land inside that table, so the provider
    // must be stored in state instead.
    let dir = gev_ai::temp::TestDir::new("gev-ai-form");
    let cfg_dir = dir.join(".config").join("gev");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(cfg_dir.join("ai.toml"), "[other]\nx = 1\n").unwrap();
    let state_path = cfg_dir.join("state.toml");
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let home_env = EnvRestore::set("HOME", dir.as_os_str());
    let mut m = two_root_model();
    m.attach_state(
        Some(state_path.clone()),
        PersistedState::default(),
        false,
    );
    open_ai(&mut m, "http://127.0.0.1:9");
    form_add_provider(&mut m, "Local", "http://localhost:11434/v1", "");
    drop(home_env);
    assert!(m.ai.form.is_none(), "the form closed on confirm");
    assert_eq!(m.state_ai.providers.len(), 1);
    assert_eq!(m.state_ai.providers[0].name, "Local");
    assert_eq!(
        m.ai.session.config().map(|c| c.provider_name.as_str()),
        Some("Local"),
        "the new provider is active"
    );
    let text = std::fs::read_to_string(&state_path).unwrap();
    assert!(
        text.contains("[[ai_providers]]") && text.contains("\"Local\""),
        "the provider persisted to state: {text}"
    );
    // ai.toml was NOT touched.
    assert_eq!(
        std::fs::read_to_string(cfg_dir.join("ai.toml")).unwrap(),
        "[other]\nx = 1\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn form_add_provider_appends_to_a_plain_ai_toml() {
    // A temp HOME whose ai.toml is the plain v1 flat
    // shape: the new provider is appended, existing
    // bytes untouched.
    let dir = gev_ai::temp::TestDir::new("gev-ai-form2");
    let cfg_dir = dir.join(".config").join("gev");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let original = "base_url = \"https://openrouter.ai/api/v1\"\nmodel = \"m/1\"\napi_key_env = \"K\"\n";
    std::fs::write(cfg_dir.join("ai.toml"), original).unwrap();
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let home_env = EnvRestore::set("HOME", dir.as_os_str());
    let mut m = two_root_model();
    // A6g: state is attached (as production always
    // attaches it) so the form's confirm can run
    // through the management layer.
    m.attach_state(
        Some(dir.join("state.toml")),
        PersistedState::default(),
        false,
    );
    open_ai(&mut m, "http://127.0.0.1:9");
    form_add_provider(&mut m, "Local", "http://localhost:11434/v1", "");
    drop(home_env);
    assert!(m.state_ai.providers.is_empty(), "nothing went to state");
    let after = std::fs::read_to_string(cfg_dir.join("ai.toml")).unwrap();
    assert!(after.starts_with(original), "existing bytes untouched");
    assert!(after.contains("[[providers]]"), "the entry was appended");
    assert!(after.contains("name = \"Local\""));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn form_add_provider_surfaces_an_append_failure_without_falling_back() {
    // A6c-3: a directory where ai.toml belongs.
    // The append cannot even re-read the file
    // inside the lock — a persistence failure
    // (ReadFailed), NOT the gate's ineligibility
    // verdict. The failure must surface as what
    // it is: the form reopens with the error, the
    // provider is added nowhere, and the state
    // fallback does NOT silently absorb it (the
    // state route is a separate strict operation,
    // reached only by the ineligibility verdict —
    // see the foreign-table test above).
    let dir = gev_ai::temp::TestDir::new("gev-ai-form3");
    let cfg_dir = dir.join(".config").join("gev");
    std::fs::create_dir_all(cfg_dir.join("ai.toml")).unwrap();
    let state_path = dir.join("state.toml");
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let home_env = EnvRestore::set("HOME", dir.as_os_str());
    let mut m = two_root_model();
    m.attach_state(Some(state_path.clone()), PersistedState::default(), false);
    open_ai(&mut m, "http://127.0.0.1:9");
    form_add_provider(&mut m, "Local", "http://localhost:11434/v1", "");
    drop(home_env);
    let form =
        m.ai.form
            .as_ref()
            .expect("the form reopened on the failure");

    assert!(
        form.error
            .as_deref()
            .is_some_and(|e| e.contains("could not be saved to ai.toml")),
        "the failure is surfaced as a failure: {:?}",
        form.error
    );
    assert_eq!(
        m.ai.providers.len(),
        1,
        "nothing was added to the working list"
    );
    assert!(
        m.state_ai.providers.is_empty(),
        "no silent state fallback for a persistence failure"
    );
    assert!(
        !state_path.exists(),
        "no state write happened for the failed add"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn form_rejects_a_duplicate_name_and_an_empty_endpoint() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = form_test_panel("form-dup");
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    // Follow-up 4: the add row opens the preset
    // menu; "Custom…" opens the form (on Name,
    // empty).
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some());
    // Name duplicates the existing "stub" provider.
    for c in "stub".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Tab);
    for c in "http://x/v1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    // Follow-up 5's order: step over the (empty)
    // API-key row to Auth, and confirm there.
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Enter);
    let form = m.ai.form.as_ref().expect("the form stayed open");
    assert!(
        form.error
            .as_deref()
            .is_some_and(|e| e.contains("already exists")),
        "the duplicate is refused: {:?}",
        form.error
    );
    // Esc cancels without adding anything.
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.form.is_none());
    assert_eq!(m.ai.providers.len(), 1);
}

/// A provider literal for merge expectations.
fn a6a_prov(name: &str, base_url: &str, model: &str, api_key_env: &str) -> ai::Provider {
    ai::Provider {
        name: name.to_string(),
        base_url: base_url.to_string(),
        model: model.to_string(),
        api_key_env: api_key_env.to_string(),
        auth: ai::AuthMethod::derive(api_key_env),
        credential: String::new(),
    }
}

/// A state-fallback provider literal.
fn a6a_added(name: &str, base_url: &str, model: &str, api_key_env: &str) -> gev_ai::aistate::AddedProvider {
    gev_ai::aistate::AddedProvider {
        name: name.to_string(),
        base_url: base_url.to_string(),
        model: model.to_string(),
        api_key_env: api_key_env.to_string(),
        auth: ai::AuthMethod::derive(api_key_env),
        credential: String::new(),
        unknown: Vec::new(),
    }
}

#[test]
fn a6a_merge_file_only_with_selector() {
    // Group 1: with no state at all, the merged list
    // is exactly the file's list, and the config's
    // `provider` selector picks the active entry.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let text = format!("system_prompt_extra = \"be terse\"\n{A6A_TWO_PROVIDERS}");
    let (_home, m) = a6a_open_panel("a6a-g1-file", Some(&text), &gev_ai::aistate::AiSlice::default());
    assert_eq!(
        m.ai.providers,
        vec![
            a6a_prov("Alpha", "https://alpha.example/v1", "alpha/m1", "GEV_A6A_ALPHA_KEY"),
            a6a_prov("Beta", "https://beta.example/v1", "beta/m2", ""),
        ]
    );
    assert_eq!(m.ai.active_provider, 1, "the selector names Beta");
    assert_eq!(
        m.ai.session.config().map(|c| c.system_prompt_extra.as_str()),
        Some("be terse"),
        "the shared layer rides along into the applied config"
    );
}

#[test]
fn a6a_merge_name_clash_file_wins() {
    // Group 1: a state fallback whose name clashes
    // with a file provider is dropped — the file's
    // entry (its URL, model, key env) is the merged
    // one, and a state pick of that name lands on
    // the file's entry.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let text = "[[providers]]\nname = \"Local\"\nbase_url = \"https://file.example/v1\"\napi_key_env = \"FILE_KEY\"\nmodel = \"file/m\"\n";
    let state = gev_ai::aistate::AiSlice {
        provider: Some("Local".to_string()),
        providers: vec![a6a_added("Local", "https://state.example/v1", "state/m", "STATE_KEY")],
        ..gev_ai::aistate::AiSlice::default()
    };
    let (_home, m) = a6a_open_panel("a6a-g1-clash", Some(text), &state);
    assert_eq!(
        m.ai.providers,
        vec![a6a_prov("Local", "https://file.example/v1", "file/m", "FILE_KEY")],
        "the state twin never joins the list"
    );
    assert_eq!(m.ai.active_provider, 0);
}

#[test]
fn a6a_merge_fallback_only_provider_appends_with_its_fields() {
    // Group 1: a state fallback with no file twin is
    // appended AFTER the file's list, its four
    // fields carried across verbatim.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let text = "[[providers]]\nname = \"File\"\nbase_url = \"https://file.example/v1\"\nmodel = \"file/m\"\n";
    let state = gev_ai::aistate::AiSlice {
        providers: vec![a6a_added("Solo", "http://solo.example/v1", "solo/m", "SOLO_KEY")],
        ..gev_ai::aistate::AiSlice::default()
    };
    let (_home, m) = a6a_open_panel("a6a-g1-fallback", Some(text), &state);
    assert_eq!(
        m.ai.providers,
        vec![
            a6a_prov("File", "https://file.example/v1", "file/m", ""),
            a6a_prov("Solo", "http://solo.example/v1", "solo/m", "SOLO_KEY"),
        ]
    );
    assert_eq!(m.ai.active_provider, 0, "no pick, no selector: the first entry");
}

#[test]
fn a6a_merge_empty_inputs_yield_the_built_in_default() {
    // Group 1: no ai.toml (the template is created
    // and loads as the defaults) and an empty state
    // slice merge to exactly the built-in default
    // provider, active.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, m) = a6a_open_panel("a6a-g1-empty", None, &gev_ai::aistate::AiSlice::default());
    assert_eq!(m.ai.providers, vec![ai::Provider::default_openrouter()]);
    assert_eq!(m.ai.active_provider, 0);
}

#[test]
fn a6a_merge_state_pick_selects_a_fallback_provider() {
    // Group 1: the remembered pick can name a
    // state-fallback provider; it resolves to that
    // provider's position in the merged list.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let text = "[[providers]]\nname = \"File\"\nbase_url = \"https://file.example/v1\"\nmodel = \"file/m\"\n";
    let state = gev_ai::aistate::AiSlice {
        provider: Some("Solo".to_string()),
        providers: vec![a6a_added("Solo", "http://solo.example/v1", "solo/m", "")],
        ..gev_ai::aistate::AiSlice::default()
    };
    let (_home, m) = a6a_open_panel("a6a-g1-pickfb", Some(text), &state);
    assert_eq!(m.ai.providers.len(), 2);
    assert_eq!(m.ai.active_provider, 1, "the pick lands on the fallback entry");
}

#[test]
fn a6a_merge_migrated_legacy_selector_selects_beta() {
    // A legacy ai.toml selector migrates into the default profile at
    // open; the panel binds its provider just as an ordinary profile.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let state = gev_ai::aistate::AiSlice::default();
    let (_home, m) = a6a_open_panel("a6a-g1-stale", Some(A6A_TWO_PROVIDERS), &state);
    assert_eq!(m.ai.providers.len(), 2);
    assert_eq!(m.ai.active_provider, 1, "the selector's Beta, not index 0");
}

#[test]
fn a6a_merge_clash_check_is_case_sensitive() {
    // Group 1: the merge's clash check is an exact
    // string comparison — a fallback differing only
    // by case is NOT a clash and joins the list.
    // (The add-provider FORM's duplicate check is
    // case-insensitive; the merge's is not. Both
    // facts are pinned, here and in group 5.)
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let text = "[[providers]]\nname = \"Mixed\"\nbase_url = \"https://file.example/v1\"\nmodel = \"file/m\"\n";
    let state = gev_ai::aistate::AiSlice {
        providers: vec![a6a_added("mixed", "http://state.example/v1", "state/m", "")],
        ..gev_ai::aistate::AiSlice::default()
    };
    let (_home, m) = a6a_open_panel("a6a-g1-case", Some(text), &state);
    assert_eq!(
        m.ai.providers,
        vec![
            a6a_prov("Mixed", "https://file.example/v1", "file/m", ""),
            a6a_prov("mixed", "http://state.example/v1", "state/m", ""),
        ]
    );
}

#[test]
fn a6a_merge_duplicate_state_fallbacks_keep_the_first() {
    // Group 1: two state fallbacks with the same
    // name — the merge's clash check runs against
    // the growing list, so only the first joins.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let text = "[[providers]]\nname = \"File\"\nbase_url = \"https://file.example/v1\"\nmodel = \"file/m\"\n";
    let state = gev_ai::aistate::AiSlice {
        providers: vec![
            a6a_added("Dup", "http://first.example/v1", "first/m", ""),
            a6a_added("Dup", "http://second.example/v1", "second/m", ""),
        ],
        ..gev_ai::aistate::AiSlice::default()
    };
    let (_home, m) = a6a_open_panel("a6a-g1-dupfb", Some(text), &state);
    assert_eq!(
        m.ai.providers,
        vec![
            a6a_prov("File", "https://file.example/v1", "file/m", ""),
            a6a_prov("Dup", "http://first.example/v1", "first/m", ""),
        ]
    );
}

/// A6a group 2: the engine-side counterpart. Build
/// the merged provider set from the parsed file
/// set and the state slice through the engine's
/// one assembly (A7e: `merged_with_state` — file
/// list + state fallbacks appended, file wins
/// clashes, the slice's removal blocks threaded;
/// before A7e this twin hand-wrote that assembly,
/// and its hand copy notably threaded NO blocks —
/// it cloned the parsed set's always-empty field).
/// Then resolve the engine's way: the pick first
/// (to learn which provider the override belongs
/// to), then with that provider's remembered
/// override applied. The twin's remaining
/// independence is exactly this two-phase override
/// application, which is the panel behaviour under
/// test; the assembly it shares with the panel is
/// the point of the consolidation, not a gap in
/// the equivalence.
fn a6a_engine_config(
    parsed: &ai::AiProviders,
    profile: &gev_ai::profile::Profile,
    state: &gev_ai::aistate::AiSlice,
) -> ai::AiConfig {
    gev_ai::profile::resolve_profile_config(parsed, state, profile)
        .expect("fixture resolves")
}

/// Group 2 driver: open the panel on a fixture and
/// assert the panel's effective config equals the
/// engine's resolution of the same inputs,
/// field-for-field. Returns both configs for any
/// cell-specific assertions.
fn a6a_assert_equivalent(
    tag: &str,
    ai_toml: Option<&str>,
    state: &gev_ai::aistate::AiSlice,
) -> (ai::AiConfig, ai::AiConfig) {
    let (home, m) = a6a_open_panel(tag, ai_toml, state);
    let parsed = ai::load_providers();
    let profile = gev_ai::profile::load_profile_effective(
        &home.config_dir().join("profiles"),
        "default",
    )
    .expect("the default profile loads");
    let engine = a6a_engine_config(&parsed, &profile, state);
    let panel = m
        .ai
        .session
        .config()
        .expect("the open applied a provider")
        .clone();
    assert_eq!(panel, engine, "panel and engine resolution agree");
    (panel, engine)
}

#[test]
fn c1_editor_named_profile_is_a_closed_regime() {
    // The editor's assignment names `research`; the
    // state pick names Beta and a state override
    // dresses Alpha — the panel must resolve from the
    // profile alone: Alpha with the PROFILE's model,
    // the profile's prompt layer and policy.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("c1-editor-profile");
    home.write_ai_toml(A6A_TWO_PROVIDERS);
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Alpha\"\nmodel = \"profile/alpha\"\nsystem_prompt_extra = \"profile prompt\"\ncontext_policy = \"full\"\n",
    )
    .unwrap();
    let mut state = gev_ai::aistate::AiSlice::default();
    state.provider = Some("Beta".to_string());
    state.set_model("Alpha", "legacy/override");
    state.profile_editor = Some("research".to_string());
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    let mut m = two_root_model();
    m.state_ai = state;
    m.open_ai_panel();
    assert!(m.ai.open, "the panel opened");
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(cfg.provider_name, "Alpha");
    assert_eq!(cfg.model, "profile/alpha", "the profile's model, not the state override");
    assert_eq!(cfg.system_prompt_extra, "profile prompt");
    assert_eq!(cfg.context_policy, ai::ContextPolicy::Full);
    assert_eq!(cfg.profile_name, "research");
    drop(m);
    drop(home);
}

#[test]
fn c1_editor_missing_assigned_profile_refuses() {
    // D4 in the editor: the assignment names a profile
    // with no file — the panel installs the blocked
    // stand-in naming the failure, never a legacy
    // fallback resolution.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("c1-editor-missing");
    home.write_ai_toml(A6A_TWO_PROVIDERS);
    let mut state = gev_ai::aistate::AiSlice::default();
    state.profile_editor = Some("ghost".to_string());
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    let mut m = two_root_model();
    m.state_ai = state;
    m.open_ai_panel();
    assert!(m.ai.session.config().is_none(), "no config installed for missing profile");
    assert!(m.ai.config_error.is_some(), "configuration error recorded");
    drop(m);
    drop(home);
}

#[test]
fn e1_b1_editor_missing_profile_with_state_pick_still_refuses() {
    // E1/B1 (Hana §11.2): the missing-profile case
    // WITH a legacy state pick standing — the pick
    // must not clear the block through the panel's
    // moved-on rule. The installed config is the
    // blocked stand-in, never a sendable legacy
    // resolution.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("e1-b1-editor-ghost-pick");
    home.write_ai_toml(A6A_TWO_PROVIDERS);
    let mut state = gev_ai::aistate::AiSlice::default();
    state.provider = Some("Alpha".to_string());
    state.set_model("Alpha", "legacy/override");
    state.profile_editor = Some("ghost".to_string());
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    let mut m = two_root_model();
    m.state_ai = state;
    m.open_ai_panel();
    assert!(m.ai.session.config().is_none(), "missing assigned profile installs no config");
    assert!(m.ai.config_error.is_some(), "configuration error recorded");
    drop(m);
    drop(home);
}

#[test]
fn e1_b2_editor_undefined_profile_provider_refuses() {
    // E1/B2: the profile names a provider that is
    // not defined. The CLI refuses; the editor must
    // install the blocked stand-in — never
    // providers[0] dressed in the profile's name with
    // legacy prompt/policy.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("e1-b2-editor-undefined");
    home.write_ai_toml(
        "system_prompt_extra = \"legacy prompt\"\ncontext_policy = \"full\"\n\n[[providers]]\nname = \"Alpha\"\nbase_url = \"https://alpha.example/v1\"\nmodel = \"alpha/m\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"https://beta.example/v1\"\nmodel = \"beta/m\"\n",
    );
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Ghost\"\nsystem_prompt_extra = \"profile prompt\"\n",
    )
    .unwrap();
    let mut state = gev_ai::aistate::AiSlice::default();
    state.provider = Some("Beta".to_string());
    state.profile_editor = Some("research".to_string());
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    let mut m = two_root_model();
    m.state_ai = state;
    m.open_ai_panel();
    assert!(m.ai.session.config().is_none(), "undefined profile provider installs no config");
    assert!(
        m.ai.config_error.as_deref().is_some_and(|e| e.contains("Ghost")),
        "the configuration error names the undefined provider"
    );
    drop(m);
    drop(home);
}

#[test]
fn e1_b3_editor_profile_edits_apply_at_the_next_turn() {
    // E1/B3: two real sends; the profile file is
    // edited between turns (prompt v1→v2, policy
    // view→full). The second wire body must carry
    // the NEW prompt and policy — contents re-resolve
    // at the turn boundary (D5).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["one"]), ai_sse(&["two"])]);
    let (home, mut m, _state_path) = a7f2_panel(
        "e1-b3-editor-edits",
        &a8d_toml(&url),
        "profile_editor = \"research\"\n",
    );
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Alpha\"\nsystem_prompt_extra = \"prompt v1\"\ncontext_policy = \"view\"\n",
    )
    .unwrap();
    m.open_ai_panel();
    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    {
        let seen = lock_unpoisoned(&bodies);
        assert_eq!(seen.len(), 1, "the first send dispatched");
        let body = String::from_utf8_lossy(&seen[0]).to_string();
        assert!(body.contains("prompt v1"), "first turn carries v1: {body}");
    }
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Alpha\"\nsystem_prompt_extra = \"prompt v2\"\ncontext_policy = \"full\"\n",
    )
    .unwrap();
    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    let seen = lock_unpoisoned(&bodies);
    assert_eq!(seen.len(), 2, "the second send dispatched");
    let body = String::from_utf8_lossy(&seen[1]).to_string();
    assert!(body.contains("prompt v2"), "second turn carries v2: {body}");
    assert!(!body.contains("prompt v1"), "no stale prompt: {body}");
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(cfg.context_policy, ai::ContextPolicy::Full);
    drop(m);
    drop(home);
}

#[test]
fn se1_f_editor_profile_capability_edit_applies_at_next_send() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["one"]), ai_sse(&["two"])]);
    let (home, mut m, _state_path) = a7f2_panel(
        "se1f-editor-shell",
        &a8d_toml(&url),
        "profile_editor = \"work\"\n",
    );
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    let profile_path = profiles.join("work.toml");
    std::fs::write(
        &profile_path,
        "provider = \"Alpha\"\n[capabilities]\nshell = false\n",
    )
    .unwrap();
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    m.open_ai_panel();
    assert_eq!(
        m.ai.session.config().map(|c| c.capabilities),
        Some(ai::Capabilities::default())
    );
    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    assert_eq!(lock_unpoisoned(&bodies).len(), 1, "first send dispatched");

    std::fs::write(&profile_path, "provider = \"Alpha\"\n[capabilities]\nshell = true\n").unwrap();
    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    assert_eq!(
        lock_unpoisoned(&bodies).len(),
        2,
        "the edited profile resolves and dispatches on the next send"
    );
    let body: serde_json::Value = serde_json::from_slice(&lock_unpoisoned(&bodies)[1]).unwrap();
    assert_eq!(body["tools"][0]["function"]["name"], "shell");
    let cfg = m.ai.session.config().expect("fresh config installed");
    assert!(cfg.capabilities.shell, "shell adopted");
    drop(m);
    drop(home);
}

#[test]
fn e1_editor_assignment_change_does_not_switch_the_session() {
    // E1/C1.5: the panel binds its profile at first
    // resolution; a later assignment change (written
    // to the state file by another process) and a
    // panel reopen must not switch the existing
    // session's profile.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("e1-editor-binding");
    home.write_ai_toml(A6A_TWO_PROVIDERS);
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Alpha\"\nsystem_prompt_extra = \"research prompt\"\n",
    )
    .unwrap();
    std::fs::write(
        profiles.join("other.toml"),
        "provider = \"Beta\"\nsystem_prompt_extra = \"other prompt\"\n",
    )
    .unwrap();
    let mut state = gev_ai::aistate::AiSlice::default();
    state.profile_editor = Some("research".to_string());
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    let mut m = two_root_model();
    m.state_ai = state;
    m.open_ai_panel();
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(cfg.profile_name, "research");
    // The assignment moves to `other` (as a CLI
    // `gev profile use other --for editor` from
    // another process would write it).
    m.state_ai.profile_editor = Some("other".to_string());
    m.open_ai_panel();
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(
        cfg.profile_name, "research",
        "the bound session keeps its profile: {cfg:?}"
    );
    assert_eq!(cfg.system_prompt_extra, "research prompt");
    drop(m);
    drop(home);
}

/// E2/N1 fixture: two profiles (research → Alpha,
/// other → Beta) over the a8d two-provider config,
/// the editor assigned `research`.
fn e2_n1_fixture(tag: &str, url: &str) -> (ConfigHome, Model, std::path::PathBuf) {
    let (home, m, state_path) = a7f2_panel(tag, &a8d_toml(url), "profile_editor = \"research\"\n");
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Alpha\"\nsystem_prompt_extra = \"research prompt\"\n",
    )
    .unwrap();
    std::fs::write(
        profiles.join("other.toml"),
        "provider = \"Beta\"\nsystem_prompt_extra = \"other prompt\"\n",
    )
    .unwrap();
    (home, m, state_path)
}

#[test]
fn e2_pending_pick_that_became_invalid_refuses_at_the_gate() {
    // E2 (§13.5): a session-only pick (pending
    // override) whose provider has since become
    // BLOCKED must not be silently consumed while
    // the turn sends under the profile's provider —
    // the gate refuses and names the dropped pick.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["one"]), ai_sse(&["two"])]);
    let (home, mut m, state_path) = a7f2_panel(
        "e2-pending-pick",
        &a8d_toml(&url),
        "profile_editor = \"research\"\n",
    );
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Alpha\"\nsystem_prompt_extra = \"research prompt\"\n",
    )
    .unwrap();
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    m.open_ai_panel();
    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    {
        let seen = lock_unpoisoned(&bodies);
        assert_eq!(seen.len(), 1, "the first send dispatched");
    }
    // A session-only pick of Beta stands for the
    // next turn — but Beta is then blocked by
    // another process (the block lands in the state
    // file the gate re-reads).
    m.ai.pending_override = Some(("Beta".to_string(), Some("b-1".to_string())));
    std::fs::write(
        &state_path,
        "profile_editor = \"research\"\n\n[[ai_blocked]]\nname = \"Beta\"\nreason = \"provider \\\"Beta\\\" was removed\"\n",
    )
    .unwrap();
    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    let seen = lock_unpoisoned(&bodies);
    assert_eq!(
        seen.len(),
        1,
        "nothing was dispatched under another provider: the invalid pick refuses the turn"
    );
    let notices = ai_notices(&m);
    assert!(
        notices.iter().any(|n| n.contains("Beta")),
        "the refusal names the dropped pick: {notices:?}"
    );
    drop(m);
    drop(home);
}

#[test]
fn e2_session_only_pick_keeps_shell_default_and_explicit_off() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    for (tag, before_open, after_open, expected_shell) in [
        (
            "e2-session-pick-shell-default",
            "provider = \"Alpha\"\n",
            "provider = \"Beta\"\n",
            true,
        ),
        (
            "e2-session-pick-shell-off",
            "provider = \"Alpha\"\n[capabilities]\nshell = false\n",
            "provider = \"Beta\"\n[capabilities]\nshell = false\n",
            false,
        ),
    ] {
        let (url, bodies) = ai_stub_recording(vec![ai_sse(&["one"])]);
        let (home, mut m, _state_path) =
            a7f2_panel(tag, &a8d_toml(&url), "profile_editor = \"research\"\n");
        let profiles = home.config_dir().join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        let profile_path = profiles.join("research.toml");
        std::fs::write(&profile_path, before_open).unwrap();
        m.open_ai_panel();
        // Another process moves the profile to Beta; the panel's active
        // provider is still Alpha, so a model pick for Alpha is session-only.
        std::fs::write(&profile_path, after_open).unwrap();
        m.ai
            .models_cache
            .push(("Alpha".to_string(), Ok(stub_models())));
        press_ctrl(&mut m, KeyCode::Char('p'));
        press(&mut m, KeyCode::Tab);
        press(&mut m, KeyCode::Char('f'));
        press(&mut m, KeyCode::Char('r'));
        press(&mut m, KeyCode::Enter);
        assert_eq!(
            m.ai.pending_override,
            Some((
                "Alpha".to_string(),
                Some("vendor/free-one:free".to_string())
            )),
            "{tag}: the pick is session-only and nothing was saved"
        );
        assert_eq!(
            m.ai.session.config().map(|c| c.capabilities.shell),
            Some(expected_shell),
            "{tag}: the session-only pick config keeps the resolved shell value"
        );
        assert_eq!(
            std::fs::read_to_string(&profile_path).unwrap(),
            after_open,
            "{tag}: the profile file was not rewritten by the session-only pick"
        );

        a8d_send(&mut m);
        ai_wait_idle(&mut m);
        let seen = lock_unpoisoned(&bodies);
        assert_eq!(seen.len(), 1, "{tag}: one request was sent");
        let body: serde_json::Value = serde_json::from_slice(&seen[0]).unwrap();
        let has_shell = body
            .get("tools")
            .and_then(|tools| tools.as_array())
            .is_some_and(|tools| {
                tools
                    .iter()
                    .any(|tool| tool["function"]["name"] == "shell")
            });
        assert_eq!(has_shell, expected_shell, "{tag}: wire tools match shell setting");
    }
}

#[test]
fn e3_n1_standin_recovers_by_still_open_send_after_reset() {
    // E3 residual 1 (§15.2): the panel opened while
    // the assigned profile was MISSING — the
    // profile-error stand-in stands installed (its
    // profile_name is `default`, as blocked_config
    // writes). The assignment is repaired to
    // `other`, the conversation reset, and a send
    // attempted in the STILL-OPEN panel: the fresh
    // binding must be taken before any check
    // against the discarded conversation's blocked
    // configuration, and the send must dispatch
    // under `other`.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["recovered"])]);
    let toml = format!(
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\nmodel = \"a/1\"\napi_key_env = \"\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"{url}\"\nmodel = \"b/1\"\napi_key_env = \"\"\n"
    );
    let (home, mut m, state_path) =
        a7f2_panel("e3-n1-standin", &toml, "profile_editor = \"ghost\"\n");
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("other.toml"),
        "provider = \"Beta\"\nsystem_prompt_extra = \"other prompt\"\n",
    )
    .unwrap();
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    m.open_ai_panel();
    assert!(m.ai.session.config().is_none(), "missing assigned profile installs no config");
    assert!(m.ai.config_error.is_some(), "configuration error recorded");
    // Repair the assignment, reset the conversation,
    // and send without reopening the panel.
    std::fs::write(&state_path, "profile_editor = \"other\"\n").unwrap();
    m.reset_ai_conversation();
    a8d_send(&mut m);
    ai_wait_idle(&mut m);
    let seen = lock_unpoisoned(&bodies);
    assert_eq!(seen.len(), 1, "the still-open send dispatched under the repaired assignment");
    let body = String::from_utf8_lossy(&seen[0]).to_string();
    assert!(body.contains("b/1"), "Beta's model on the wire: {body}");
    assert!(body.contains("other prompt"), "the new profile's prompt on the wire: {body}");
    assert_eq!(
        m.ai.bound_profile.as_deref(),
        Some("other"),
        "the fresh binding was taken"
    );
    drop(m);
    drop(home);
}

#[test]
fn e3_n1_selection_replacement_of_an_empty_conversation_rebinds() {
    // E3 residual 2 (§15.2): the panel opened under
    // `research` but no turn was ever sent (empty
    // conversation); the assignment moves to
    // `other`; a DIFFERENT selection reopens the
    // panel — a selection-triggered replacement is
    // a conversation boundary whether or not
    // history is non-empty, so the new conversation
    // resolves the current assignment. (A plain
    // reopen with no selection keeps the binding —
    // the E1 guarantee, covered elsewhere.)
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let (home, mut m, state_path) = e2_n1_fixture("e3-n1-empty-replacement", &url);
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    assert!(m.ai.session.history().is_empty(), "no turn was sent");
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(cfg.profile_name, "research");
    std::fs::write(&state_path, "profile_editor = \"other\"\n").unwrap();
    press(&mut m, KeyCode::Esc);
    drag_rows(&mut m, 5, 5);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(
        cfg.profile_name, "other",
        "the replacement of an empty conversation still rebinds: {cfg:?}"
    );
    assert_eq!(cfg.provider_name, "Beta");
    assert_eq!(cfg.system_prompt_extra, "other prompt");
    drop(m);
    drop(home);
}

#[test]
fn e2_n1_reset_releases_the_profile_binding() {
    // E2/N1: the binding is conversation-lifetime.
    // A plain reopen preserves it (the E1 guarantee);
    // a genuine conversation reset releases it, and
    // the next conversation resolves the CURRENT
    // assignment.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let (home, mut m, state_path) = e2_n1_fixture("e2-n1-reset", &url);
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    m.open_ai_panel();
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(cfg.profile_name, "research");
    // The assignment moves (another process rewrites
    // the state file); a plain reopen keeps the
    // existing conversation's binding.
    std::fs::write(&state_path, "profile_editor = \"other\"\n").unwrap();
    m.open_ai_panel();
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(cfg.profile_name, "research", "reopen preserves the binding");
    // A genuine reset ends the conversation: the
    // next one binds the current assignment.
    m.reset_ai_conversation();
    m.open_ai_panel();
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(
        cfg.profile_name, "other",
        "after a reset the new conversation resolves the current assignment: {cfg:?}"
    );
    assert_eq!(cfg.provider_name, "Beta");
    assert_eq!(cfg.system_prompt_extra, "other prompt");
    drop(m);
    drop(home);
}

#[test]
fn e2_n1_selection_triggered_replacement_rebinds() {
    // E2/N1: a selection-triggered conversation
    // replacement is a genuine new conversation —
    // it resolves the current assignment, not the
    // replaced conversation's binding. (The open
    // previously resolved BEFORE the clear, so the
    // fresh conversation inherited the old binding's
    // resolution.)
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let url = ai_stub(vec![ai_sse(&["First answer."])]);
    let (home, mut m, _state_path) = e2_n1_fixture("e2-n1-selection", &url);
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(m.ai.session.history().len(), 2, "a conversation stands");
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(cfg.profile_name, "research");
    // The assignment moves while the conversation
    // stands; then a different selection reopens the
    // panel, replacing the conversation.
    std::fs::write(&_state_path, "profile_editor = \"other\"\n").unwrap();
    press(&mut m, KeyCode::Esc);
    drag_rows(&mut m, 5, 5);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    assert!(
        m.ai.session.history().is_empty(),
        "the replacement conversation starts fresh"
    );
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(
        cfg.profile_name, "other",
        "the replacement conversation resolves the current assignment: {cfg:?}"
    );
    assert_eq!(cfg.provider_name, "Beta");
    drop(m);
    drop(home);
}

#[test]
fn e2_n1_deleted_bound_profile_recovers_after_reset() {
    // E2/N1: the bound profile is deleted. While the
    // assignment still names it, a new conversation
    // refuses (D4) — but after reassignment + reset
    // the editor recovers; under the process-lifetime
    // binding every later conversation refused
    // forever, whatever the assignment said.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let (home, mut m, _state_path) = e2_n1_fixture("e2-n1-deleted", &url);
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    m.open_ai_panel();
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(cfg.profile_name, "research");
    std::fs::remove_file(home.config_dir().join("profiles").join("research.toml")).unwrap();
    m.reset_ai_conversation();
    m.open_ai_panel();
    assert!(m.ai.session.config().is_none(), "deleted assigned profile installs no config");
    assert!(m.ai.config_error.is_some());
    // Reassign and reset: the new conversation
    // resolves the new assignment.
    std::fs::write(&_state_path, "profile_editor = \"other\"\n").unwrap();
    m.reset_ai_conversation();
    m.open_ai_panel();
    let cfg = m.ai.session.config().expect("a config is installed").clone();
    assert_eq!(cfg.profile_name, "other", "recovery after reassignment: {cfg:?}");
    assert!(m.ai.config_error.is_none());
    drop(m);
    drop(home);
}

#[test]
fn a6a_equiv_selector_active_with_a_model_override() {
    // Group 2: the config selector picks Beta; the
    // remembered override for Beta beats its file
    // model — identically on both paths.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let mut state = gev_ai::aistate::AiSlice::default();
    state.set_model("Beta", "picked/beta");
    let (panel, _engine) = a6a_assert_equivalent("a6a-g2-sel", Some(A6A_TWO_PROVIDERS), &state);
    assert_eq!(panel.provider_name, "Beta");
    assert_eq!(panel.model, "picked/beta");
    assert_eq!(panel.base_url, "https://beta.example/v1");
}

#[test]
fn a6a_equiv_state_pick_of_a_fallback_provider_with_override() {
    // Group 2: the active provider exists ONLY as a
    // state fallback; both paths resolve it with
    // its remembered override.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let text = "[[providers]]\nname = \"File\"\nbase_url = \"https://file.example/v1\"\nmodel = \"file/m\"\n";
    let mut state = gev_ai::aistate::AiSlice {
        provider: Some("Solo".to_string()),
        providers: vec![a6a_added("Solo", "http://solo.example/v1", "solo/m", "")],
        ..gev_ai::aistate::AiSlice::default()
    };
    state.set_model("Solo", "picked/solo");
    let (panel, _engine) = a6a_assert_equivalent("a6a-g2-fb", Some(text), &state);
    assert_eq!(panel.provider_name, "Solo");
    assert_eq!(panel.model, "picked/solo");
}

#[test]
fn a6a_equiv_stale_pick_and_blank_override_fall_back() {
    // Group 2: a stale pick falls back to the
    // selector on both paths, and a whitespace-only
    // override (an in-memory value the state-file
    // parser would have dropped, but the slice can
    // hold) is ignored by both — the provider's own
    // model stands.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let mut state = gev_ai::aistate::AiSlice::default();
    state.set_model("Beta", "   ");
    let (panel, _engine) = a6a_assert_equivalent("a6a-g2-blank", Some(A6A_TWO_PROVIDERS), &state);
    assert_eq!(panel.provider_name, "Beta");
    assert_eq!(panel.model, "beta/m2");
}

#[test]
fn a6a_equiv_override_for_another_provider_is_inert() {
    // Group 2: an override recorded for a provider
    // that is not the active one affects neither
    // path — overrides are per-provider by name.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let mut state = gev_ai::aistate::AiSlice::default();
    state.set_model("Beta", "picked/beta");
    let text = "provider = \"Alpha\"\n[[providers]]\nname = \"Alpha\"\nbase_url = \"https://alpha.example/v1\"\nmodel = \"alpha/m1\"\n[[providers]]\nname = \"Beta\"\nbase_url = \"https://beta.example/v1\"\nmodel = \"beta/m2\"\n";
    let (panel, _engine) = a6a_assert_equivalent("a6a-g2-inert", Some(text), &state);
    assert_eq!(panel.provider_name, "Alpha");
    assert_eq!(panel.model, "alpha/m1");
}

#[test]
fn a6a_equiv_padded_model_override_unified_trimmed() {
    // Group 2 — the former DIVERGENCE, corrected in
    // A6b. As characterized in A6a, a model override
    // carrying surrounding whitespace resolved
    // DIFFERENTLY on the two paths: the panel's
    // `ai_apply_provider` applied the remembered
    // override VERBATIM ("  picked/padded  " — it
    // only checked the trimmed value was non-empty),
    // while the engine's `resolve()` TRIMMED it
    // ("picked/padded"). Every other field agreed.
    // Jojo approved adopting the engine's trimmed
    // behavior as the unified one, and A6b's
    // consolidation (the panel resolving through
    // `config_for`, the assembly half of `resolve()`)
    // made it so. This test now pins the CORRECTED
    // behavior — both paths yield the trimmed model
    // and the configs agree in full — and serves as
    // its regression coverage; the A6a record above
    // is retained deliberately, not erased.
    //
    // The padded value is production-reachable: the
    // state-file parser keeps a quoted override's
    // padding (pinned first, below), so a
    // hand-edited state.toml is exactly the input
    // the correction governs.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    // Reachability: the padded override survives
    // the state file's own parser.
    let dir = gev_ai::temp::TestDir::new("gev-a6a-g2-pad");
    let state_path = dir.join("state.toml");
    std::fs::write(
        &state_path,
        "preset = \"Default\"\ncompact = false\ncomments = false\nai_provider = \"Pad\"\n\n[ai_models]\n\"Pad\" = \"  picked/padded  \"\n",
    )
    .unwrap();
    let stored = crate::state::load_from_path(&state_path);
    assert_eq!(
        stored.ai.model_for("Pad"),
        Some("  picked/padded  "),
        "the parser keeps the padding — the padded input is reachable"
    );
    let _ = std::fs::remove_dir_all(&dir);

    let text = "[[providers]]\nname = \"Pad\"\nbase_url = \"https://pad.example/v1\"\nmodel = \"pad/default\"\n";
    let mut state = gev_ai::aistate::AiSlice {
        provider: Some("Pad".to_string()),
        ..gev_ai::aistate::AiSlice::default()
    };
    state.set_model("Pad", "  picked/padded  ");
    let (home, m) = a6a_open_panel("a6a-g2-pad", Some(text), &state);
    let parsed = ai::load_providers();
    let profile = gev_ai::profile::load_profile_effective(
        &home.config_dir().join("profiles"),
        "default",
    )
    .expect("the default profile loads");
    let engine = a6a_engine_config(&parsed, &profile, &state);
    let panel = m.ai.session.config().expect("a config").clone();
    // Same provider, same everything — and, since
    // the A6b correction, the same model: both paths
    // trim the override, and the configs agree in
    // full. (In A6a the panel's model here was
    // "  picked/padded  " — verbatim — against the
    // engine's trimmed value.)
    assert_eq!(panel.provider_name, "Pad");
    assert_eq!(engine.provider_name, "Pad");
    assert_eq!(panel.base_url, engine.base_url);
    assert_eq!(panel.api_key_env, engine.api_key_env);
    assert_eq!(panel.system_prompt_extra, engine.system_prompt_extra);
    assert_eq!(panel.context_policy, engine.context_policy);
    assert_eq!(panel.model, "picked/padded", "the panel now trims the override too");
    assert_eq!(engine.model, "picked/padded", "resolve() trims the override");
    assert_eq!(panel, engine, "the unified behavior: the configs agree in full");
}

#[test]
fn a6a_panel_state_write_preserves_the_view_triple() {
    // Group 3 (panel level): a switcher write
    // through the panel's own persistence carries
    // the stored view triple through untouched and
    // lands the AI-slice change beside it. (The
    // writer/reader round-trip itself is pinned in
    // state.rs; this pins that the PANEL's writes
    // go through it with the model's effective
    // triple, not a reconstructed one.)
    //
    // A6c-2 setup note: the stored state is seeded
    // into the file before attaching. The old
    // wholesale writer serialized the model's
    // memory, so the original setup could hand
    // attach a state the file never held; the
    // transaction writer applies ops to the file's
    // fresh contents, so the premise production
    // always satisfies — attach's `stored` IS the
    // file's loaded state (main loads it from this
    // path) — is made true here explicitly. The
    // assertions below are the A6a ones, unchanged.
    let dir = gev_ai::temp::TestDir::new("gev-a6a-g3");
    let path = dir.join("state.toml");
    std::fs::write(
        &path,
        "preset = \"Matrix\"\ncompact = true\ncomments = false\nai_provider = \"stub\"\n",
    )
    .unwrap();
    let stored = PersistedState {
        preset: Some("Matrix".to_string()),
        compact: Some(true),
        comments: Some(false),
        repo_bar: None,
        chrome_bar: None,
        keybindings: None,
        ai: gev_ai::aistate::AiSlice {
            provider: Some("stub".to_string()),
            ..gev_ai::aistate::AiSlice::default()
        },
    };
    let mut m = two_root_model();
    m.attach_state(Some(path.clone()), stored, false);
    open_ai(&mut m, "http://127.0.0.1:9");
    m.ai.models_cache
        .push(("stub".to_string(), Ok(stub_models())));
    press_ctrl(&mut m, KeyCode::Char('p'));
    // Filter to the free model and pick it: an
    // AI-slice write through persist_state.
    press(&mut m, KeyCode::Char('f'));
    press(&mut m, KeyCode::Char('r'));
    press(&mut m, KeyCode::Enter);
    assert_eq!(
        m.state_ai.model_for("stub"),
        Some("vendor/free-one:free")
    );
    let back = crate::state::load_from_path(&path);
    assert_eq!(back.preset, Some("Matrix".to_string()), "the preset survived");
    assert_eq!(back.compact, Some(true), "compact survived");
    assert_eq!(back.comments, Some(false), "comments survived");
    assert_eq!(back.ai.provider.as_deref(), Some("stub"));
    assert_eq!(
        back.ai.model_for("stub"),
        Some("vendor/free-one:free"),
        "the pick landed beside the preserved triple"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn form_rejects_an_empty_name_and_typing_clears_the_error() {
    // Group 5: a name is required. The refusal is
    // the shared name/URL message, the form stays
    // open with nothing added, and the error clears
    // as soon as the user types again.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = form_test_panel("form-empty-name");
    form_add_provider(&mut m, "", "http://x.example/v1", "");
    let form = m.ai.form.as_ref().expect("the form stayed open");
    assert_eq!(
        form.error.as_deref(),
        Some("a provider needs a name and a base URL")
    );
    assert_eq!(m.ai.providers.len(), 1, "nothing was added");
    assert!(m.state_ai.providers.is_empty());
    // Typing into the field clears the error.
    press(&mut m, KeyCode::Char('L'));
    let form = m.ai.form.as_ref().expect("the form is still open");
    assert_eq!(form.error, None, "typing cleared the error");
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.form.is_none());
}

#[test]
fn form_rejects_an_empty_or_whitespace_only_base_url() {
    // Group 5: the base URL is required, and the
    // check runs on the TRIMMED value — a
    // whitespace-only URL is as empty as no URL.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = form_test_panel("form-empty-url");
    form_add_provider(&mut m, "Local", "", "");
    let form = m.ai.form.as_ref().expect("the form stayed open");
    assert_eq!(
        form.error.as_deref(),
        Some("a provider needs a name and a base URL")
    );
    assert_eq!(m.ai.providers.len(), 1);
    press(&mut m, KeyCode::Esc);
    form_add_provider(&mut m, "Local", "   ", "");
    let form = m.ai.form.as_ref().expect("the form stayed open again");
    assert_eq!(
        form.error.as_deref(),
        Some("a provider needs a name and a base URL"),
        "whitespace trims to empty"
    );
    assert_eq!(m.ai.providers.len(), 1, "still nothing added");
    press(&mut m, KeyCode::Esc);
}

#[test]
fn form_rejects_a_duplicate_name_case_insensitively() {
    // Group 5: the form's duplicate check ignores
    // case — "STUB" collides with the existing
    // "stub" even though the panel merge's clash
    // check (group 1) is case-sensitive. The error
    // names the name as typed (trimmed).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = form_test_panel("form-dup-case");
    form_add_provider(&mut m, "STUB", "http://x.example/v1", "");
    let form = m.ai.form.as_ref().expect("the form stayed open");
    assert_eq!(
        form.error.as_deref(),
        Some("a provider named STUB already exists")
    );
    assert_eq!(m.ai.providers.len(), 1, "nothing was added");
    assert!(m.state_ai.providers.is_empty());
    press(&mut m, KeyCode::Esc);
}

#[test]
fn form_trims_every_field_and_strips_trailing_url_slashes() {
    // Group 5: every field is trimmed on confirm,
    // and the base URL additionally loses ALL its
    // trailing slashes. Driven through the state
    // fallback (an unappendable ai.toml) so the
    // stored entry itself can be asserted.
    let dir = gev_ai::temp::TestDir::new("gev-a6a-g5");
    let cfg_dir = dir.join(".config").join("gev");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(cfg_dir.join("ai.toml"), "[other]\nx = 1\n").unwrap();
    let state_path = cfg_dir.join("state.toml");
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let home_env = EnvRestore::set("HOME", dir.as_os_str());
    let mut m = two_root_model();
    m.attach_state(
        Some(state_path.clone()),
        PersistedState::default(),
        false,
    );
    open_ai(&mut m, "http://127.0.0.1:9");
    form_add_provider(
        &mut m,
        "  Local  ",
        "http://localhost:11434/v1///",
        "  GEV_A6A_FORM_KEY  ",
    );
    drop(home_env);
    assert!(m.ai.form.is_none(), "the form closed on confirm");
    // Follow-up 4: the form has no Model field —
    // the stored entry's model is empty (the model
    // is chosen in the model dropdown); the fields
    // the form still owns are trimmed as before.
    assert_eq!(
        m.state_ai.providers,
        vec![a6a_added("Local", "http://localhost:11434/v1", "", "GEV_A6A_FORM_KEY")],
        "the stored entry carries the trimmed fields"
    );
    let active = &m.ai.providers[m.ai.active_provider];
    assert_eq!(active.name, "Local");
    assert_eq!(active.base_url, "http://localhost:11434/v1");
    assert_eq!(
        m.ai.session.config().map(|c| c.provider_name.as_str()),
        Some("Local"),
        "the trimmed provider is the active one"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------
// A6f-1 characterization: the provider-management
// rules at OPERATION level — the level the future
// management layer (A6f-2/3) will own. The A6a pins
// above characterize the form and the merge
// separately; these pins state the combined facts
// the management operations must absorb: validation
// runs against the EFFECTIVE (merged) list, it runs
// before the append/fallback home decision, and a
// fallback shadowed by a file provider stays alive
// in its own home. All pins are against unmodified
// behavior; the identity asymmetry they exercise
// (merge case-sensitive, validation
// case-insensitive) is OD-1 in the A6f-1 decision
// document — under I-3 both rules stand as pinned
// here.
// ------------------------------------------------

#[test]
fn a6f1_form_duplicate_check_covers_fallback_names_case_insensitively() {
    // Operation level: the form's duplicate check
    // runs against the merged effective list, which
    // includes state fallbacks — a name that exists
    // ONLY as a fallback still blocks an add, in
    // any case. (Group 5 pinned the check against a
    // session provider; this pins its reach across
    // the merge, which is the list a management
    // `add` will validate against.)
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let state = gev_ai::aistate::AiSlice {
        providers: vec![a6a_added("Solo", "http://solo.example/v1", "solo/m", "")],
        ..gev_ai::aistate::AiSlice::default()
    };
    let (home, mut m) = a6a_open_panel("a6f1-dupfb", None, &state);
    // A6g: the form's confirm runs through the
    // management layer, which validates against
    // the homes on disk — seed the state file the
    // a6a setup held in memory and attach it, as
    // production does.
    let a6g_state_path = home.config_dir().join("state.toml");
    std::fs::write(
        &a6g_state_path,
        "[[ai_providers]]\nname = \"Solo\"\nbase_url = \"http://solo.example/v1\"\napi_key_env = \"\"\nmodel = \"solo/m\"\n",
    )
    .unwrap();
    m.attach_state(
        Some(a6g_state_path.clone()),
        crate::state::load_from_path(&a6g_state_path),
        false,
    );
    assert_eq!(m.ai.providers.len(), 2, "template default + the fallback");
    // A6g completion follow-up 2: the built-in
    // default is a Stored provider now, so the
    // panel opened with its key prompt up (no key
    // has ever been stored on this home). Esc
    // cancels it — the provider stays configured
    // but unauthenticated — and the form flow
    // proceeds as before.
    if m.ai.credential_form.is_some() {
        press(&mut m, KeyCode::Esc);
    }
    form_add_provider(&mut m, "SOLO", "http://x.example/v1", "");
    let form = m.ai.form.as_ref().expect("the form stayed open");
    assert_eq!(
        form.error.as_deref(),
        Some("a provider named SOLO already exists"),
        "the fallback's name blocks the add, case-insensitively"
    );
    assert_eq!(m.ai.providers.len(), 2, "nothing was added");
    assert_eq!(m.state_ai.providers.len(), 1, "no second fallback copy");
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(
        !text.contains("SOLO"),
        "nothing was appended to ai.toml either: {text}"
    );
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.form.is_none());
}

#[test]
fn a6f1_form_validation_precedes_the_home_decision() {
    // Operation level: with a gate-ineligible
    // ai.toml (a foreign table — every add would
    // take the state-fallback home), a duplicate
    // name is still refused by validation BEFORE
    // any home is chosen: the fallback does not
    // gain a second copy of the name, and ai.toml
    // is untouched. Validation is not a property
    // of either home; it runs against the
    // effective list first.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let state = gev_ai::aistate::AiSlice {
        providers: vec![a6a_added("Local", "http://local.example/v1", "local/m", "")],
        ..gev_ai::aistate::AiSlice::default()
    };
    let (home, mut m) = a6a_open_panel("a6f1-valfirst", Some("[other]\nx = 1\n"), &state);
    // A6g: as in the pin above — the fallback the
    // a6a setup held in memory is seeded to disk
    // and attached, so the management-layer
    // confirm validates against it.
    let a6g_state_path = home.config_dir().join("state.toml");
    std::fs::write(
        &a6g_state_path,
        "[[ai_providers]]\nname = \"Local\"\nbase_url = \"http://local.example/v1\"\napi_key_env = \"\"\nmodel = \"local/m\"\n",
    )
    .unwrap();
    m.attach_state(
        Some(a6g_state_path.clone()),
        crate::state::load_from_path(&a6g_state_path),
        false,
    );
    assert_eq!(m.ai.providers.len(), 2, "built-in default + the fallback");
    // A6g completion follow-up 2: as in the pin
    // above — the Stored default's key prompt is
    // up; Esc cancels it before the form flow.
    if m.ai.credential_form.is_some() {
        press(&mut m, KeyCode::Esc);
    }
    form_add_provider(&mut m, "local", "http://x.example/v1", "");
    let form = m.ai.form.as_ref().expect("the form stayed open");
    assert_eq!(
        form.error.as_deref(),
        Some("a provider named local already exists")
    );
    assert_eq!(
        m.state_ai.providers.len(),
        1,
        "validation fired before the fallback push could duplicate the name"
    );
    assert_eq!(
        std::fs::read_to_string(home.ai_toml_path()).unwrap(),
        "[other]\nx = 1\n",
        "ai.toml untouched"
    );
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.form.is_none());
}

#[test]
fn a6f1_shadowed_fallback_survives_a_panel_state_write() {
    // Operation level: a state fallback whose name
    // exactly matches a file provider is shadowed
    // — it never joins the effective list (group 1)
    // — but it remains a live definition in its own
    // home: a panel-driven state write (here, a
    // model pick) leaves it in state.toml with its
    // own fields intact. The management layer will
    // edit/remove it in that home (§3 of the A6f
    // brief), so its survival through unrelated
    // writes is pinned now.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("a6f1-shadow");
    home.write_ai_toml(
        "[[providers]]\nname = \"Local\"\nbase_url = \"https://file.example/v1\"\napi_key_env = \"FILE_KEY\"\nmodel = \"file/m\"\n",
    );
    let state_path = home.dir.join("state.toml");
    std::fs::write(
        &state_path,
        "[[ai_providers]]\nname = \"Local\"\nbase_url = \"https://state.example/v1\"\napi_key_env = \"STATE_KEY\"\nmodel = \"state/m\"\n",
    )
    .unwrap();
    let stored = PersistedState {
        ai: gev_ai::aistate::AiSlice {
            providers: vec![a6a_added(
                "Local",
                "https://state.example/v1",
                "state/m",
                "STATE_KEY",
            )],
            ..gev_ai::aistate::AiSlice::default()
        },
        ..PersistedState::default()
    };
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    let mut m = two_root_model();
    m.attach_state(Some(state_path.clone()), stored, false);
    m.open_ai_panel();
    assert!(m.ai.open, "the panel opened");
    assert_eq!(
        m.ai.providers,
        vec![a6a_prov("Local", "https://file.example/v1", "file/m", "FILE_KEY")],
        "the shadowed fallback is not in the effective list"
    );
    // A panel state write that has nothing to do
    // with the fallback: pick a model for the
    // active (file) provider.
    m.ai.models_cache
        .push(("Local".to_string(), Ok(stub_models())));
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Char('f'));
    press(&mut m, KeyCode::Char('r'));
    press(&mut m, KeyCode::Enter);
    let profiles = home.config_dir().join("profiles");
    let default = gev_ai::profile::load_profile_effective(&profiles, "default").unwrap();
    assert_eq!(
        default.model.as_deref(),
        Some("vendor/free-one:free"),
        "the model pick landed in the default profile"
    );
    let back = crate::state::load_from_path(&state_path);
    assert_eq!(
        back.ai.providers,
        vec![a6a_added(
            "Local",
            "https://state.example/v1",
            "state/m",
            "STATE_KEY"
        )],
        "the shadowed fallback survived the write, fields intact"
    );
    assert!(
        back.ai.models.is_empty(),
        "the pick is recorded in the profile, not legacy state"
    );
}
