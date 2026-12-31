use super::super::ai_panel::{AiEntry, DropItem, FormField};
use super::*;
use crate::ai;
use crate::state::PersistedState;

/// The A6g step-2 fixture: a temp HOME whose
/// state file holds a fallback provider "Twin"
/// (at `twin_url`), the pick naming it, and a
/// removal block recorded against it (the
/// NameVacated-with-fallback shape: the file
/// definition was removed while selected; the
/// state definition stands). The panel opens
/// blocked. Returns the home, the model (state
/// attached at the home's state path, so the
/// management paths are live), and the state
/// path.
fn a6g_blocked_panel(
    tag: &str,
    twin_url: &str,
) -> (ConfigHome, Model, std::path::PathBuf) {
    let home = ConfigHome::new(tag);
    home.write_ai_toml(
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n",
    );
    let state_path = home.config_dir().join("state.toml");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    std::fs::write(
        &state_path,
        format!(
            "ai_provider = \"Twin\"\n\n[[ai_providers]]\nname = \"Twin\"\nbase_url = \"{twin_url}\"\napi_key_env = \"\"\nmodel = \"twin/m\"\n\n[[ai_blocked]]\nname = \"Twin\"\nreason = \"provider \\\"Twin\\\" was removed and nothing stands under its name; sends stay blocked until a provider is explicitly selected\"\n"
        ),
    )
    .unwrap();
    let mut m = two_root_model();
    m.attach_state(
        Some(state_path.clone()),
        crate::state::load_from_path(&state_path),
        false,
    );
    m.open_ai_panel();
    assert!(m.ai.open, "the panel opened");
    (home, m, state_path)
}

#[test]
fn a6g_switch_to_a_blocked_provider_lifts_its_block_and_a_send_resolves() {
    // A6g carried requirement 1, panel half: the
    // panel opens on the blocked stand-in for the
    // removed-but-selected "Twin" (its state
    // definition stands in the list). Explicitly
    // selecting Twin in the switcher routes
    // through the management layer, which lifts
    // the block on disk; the session then
    // resolves Twin and a send reaches its
    // endpoint (the recording stub).
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Lifted answer."])]);
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m, state_path) = a6g_blocked_panel("a6g-lift", &url);
    assert!(m.ai.session.config().is_none(), "the panel opens with no config on the removed selection");
    assert!(m.ai.config_error.is_some(), "the removed selection is a configuration error");
    // Pre-seed the model caches so opening the
    // switcher fires no /models fetch.
    m.ai.models_cache
        .push(("Twin".to_string(), Ok(Vec::new())));
    m.ai.models_cache
        .push(("Alpha".to_string(), Ok(Vec::new())));
    // The dropdown opens with the selection on
    // the active row — Twin's. Enter selects it:
    // under the follow-up-3 Enter rule a blocked
    // provider's row still SELECTS (the lift),
    // rather than opening its edit form.
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(m.ai.dropdown.is_some());
    press(&mut m, KeyCode::Enter);
    // The lift landed on disk, through manage.
    let state = crate::state::load_from_path(&state_path);
    assert!(
        state.ai.blocked.is_empty(),
        "the explicit selection lifted the block on disk"
    );
    assert_eq!(state.ai.provider.as_deref(), Some("Twin"));
    let notices = ai_notices(&m);
    assert!(
        notices.iter().any(|n| n.contains("removal block is lifted")),
        "the lift is announced: {notices:?}"
    );
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Twin");
    assert_eq!(cfg.base_url, url);
    assert!(m.ai.config_error.is_none(), "the session resolves Twin now");
    press(&mut m, KeyCode::Esc);
    // And a send goes out — to Twin, the provider
    // the user just explicitly selected.
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    {
        let bodies = lock_unpoisoned(&bodies);
        assert_eq!(bodies.len(), 1, "exactly one request left the machine");
        let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
        assert_eq!(body["model"], "twin/m");
    }
    assert_eq!(ai_answers(&m), vec!["Lifted answer.".to_string()]);
}

#[test]
fn a6g_model_pick_on_a_blocked_provider_lifts_nothing() {
    // A6g carried requirement 1, the negative
    // half: picking a MODEL for the blocked
    // provider is not a provider selection — the
    // block record stays on disk, the session
    // stays blocked, and a send still refuses.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m, state_path) =
        a6g_blocked_panel("a6g-model-nolift", "http://127.0.0.1:9/v1");
    assert!(m.ai.session.config().is_none() && m.ai.config_error.is_some(), "the panel opens with a configuration error");
    m.ai.models_cache.push((
        "Twin".to_string(),
        Ok(vec![ai::ModelInfo {
            id: "twin/other".to_string(),
            context_length: None,
            vision: None,
            tools: None,
            free: false,
        }]),
    ));
    m.ai.models_cache
        .push(("Alpha".to_string(), Ok(Vec::new())));
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(m.ai.dropdown.is_some());
    // Follow-up 4: models live in their own list.
    // Tab moves the switcher to Twin's models; the
    // first row is the cached model. (Entering the
    // model list is not a provider selection
    // either — the block assertions below cover
    // the pick; the mode switch changes nothing.)
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Enter);
    // The model override was recorded in the default profile...
    let default = gev_ai::profile::load_profile_effective(
        &_home.config_dir().join("profiles"),
        "default",
    )
    .unwrap();
    assert_eq!(default.model.as_deref(), Some("twin/other"));
    // ...and nothing else moved: the block stands
    // on disk and in the session.
    let state = crate::state::load_from_path(&state_path);
    assert_eq!(state.ai.blocked.len(), 1, "the block was not lifted");
    assert_eq!(state.ai.blocked[0].name, "Twin");
    assert!(
        m.ai.session.config().is_none() && m.ai.config_error.is_some(),
        "a model pick leaves the configuration error standing"
    );
    // A send still refuses, with the block's
    // refusal notice.
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(ai_answers(&m).is_empty(), "no answer arrived");
    assert!(
        m.ai.session.history_is_empty(),
        "a refused send records no turn"
    );
}

/// The A6g step-3 fixture: a temp HOME whose
/// ai.toml pins the gevcard file backend and
/// holds the given stored providers; state is
/// attached at the home's state path so the
/// management paths are live. The config dir is
/// put under the controlled fixture descriptor
/// on every platform, through the E4
/// test-support mechanism (0755 on Unix; the
/// controlled ACL on Windows, where a directory
/// created under %TEMP% inherits ACEs the file
/// store's posture rule rightly refuses — the
/// E1 finding). Production enforcement is
/// untouched: the fixture earns approval on the
/// descriptor's merits.
///
/// ORDER MATTERS (A6g follow-up, Jojo's Windows
/// verification): the descriptor is applied to
/// the EMPTY directory, before ai.toml is
/// written — the construction sequence the
/// management-level fixtures use. The intended
/// descriptor's ACEs carry no inheritance
/// flags, and replacing a directory's DACL with
/// a protected one recomputes the inherited
/// ACEs of files already inside it: a
/// pre-existing ai.toml, whose DACL was purely
/// inherited, is left with an empty DACL and
/// every later read fails PermissionDenied
/// (observed on Windows as
/// Refused(Policy(Unreadable(PermissionDenied)))).
/// A file created AFTER the descriptor instead
/// receives the creator token's default DACL
/// and stays readable and writable, and files
/// created later still (state.toml, the
/// management lock) are in that same class.
fn a6g_credential_home(tag: &str, providers_toml: &str) -> (ConfigHome, Model) {
    let home = ConfigHome::new(tag);
    std::fs::create_dir_all(home.config_dir()).unwrap();
    gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(
        &home.config_dir(),
    )
    .unwrap();
    home.write_ai_toml(&format!(
        "{providers_toml}\n[gevcard]\nstorage = \"file\"\n"
    ));
    let state_path = home.config_dir().join("state.toml");
    let mut m = two_root_model();
    m.attach_state(
        Some(state_path),
        crate::state::PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(m.ai.open, "the panel opened");
    (home, m)
}

#[test]
fn a6g_credential_form_consent_flow_stores_the_key_masked() {
    // A6g step 3, panel half, as reshaped by the
    // A6g completion: the panel opens ON a stored
    // provider whose credential is absent, so the
    // masked credential form is ALREADY open (the
    // provider-driven prompt — no Ctrl+K anywhere
    // in this flow). Saving runs WITHOUT consent
    // first, the flow's plaintext refusal arms the
    // form's explicit consent prompt, a stray key
    // stands it down (nothing stored), and only
    // the prompt's own 'y' stores the key — into
    // the file backend, bound to the provider's
    // origin.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_credential_home(
        "a6g-cred-consent",
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n",
    );
    assert!(m.ai.dropdown.is_none(), "no dropdown — the prompt replaced it");
    let form = m.ai.credential_form.as_ref().expect("the credential form opened");
    assert_eq!(form.credential, "vault-main");
    for c in "sk-secret-1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter);
    let form = m.ai.credential_form.as_ref().expect("the form stays open for consent");
    assert!(form.consent_prompt, "the plaintext refusal armed the consent prompt");
    // A stray key stands the prompt down; the key
    // is NOT stored.
    press(&mut m, KeyCode::Char('x'));
    let form = m.ai.credential_form.as_ref().expect("the form is still open");
    assert!(!form.consent_prompt);
    assert!(
        form.error.as_deref().is_some_and(|e| e.contains("not approved")),
        "the stand-down is stated: {:?}",
        form.error
    );
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .expect("the file policy installs a store");
    assert!(
        matches!(
            store.get_credential("vault-main"),
            Err(ai::CredentialError::Absent)
        ),
        "nothing was stored without consent"
    );
    // Save again and approve at the prompt.
    press(&mut m, KeyCode::Enter);
    let form = m.ai.credential_form.as_ref().expect("the form stays open for consent");
    assert!(form.consent_prompt);
    press(&mut m, KeyCode::Char('y'));
    assert!(m.ai.credential_form.is_none(), "the form closed on the store");
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("credential vault-main for Vault stored")),
        "the store is announced: {notices:?}"
    );
    let envelope = store.get_credential("vault-main").expect("the key resolves");
    assert_eq!(envelope.origin(), "http://127.0.0.1:9");
    assert_eq!(envelope.secret().as_str(), "sk-secret-1");
}

#[test]
fn a6g_credential_form_delete_reports_the_store_outcome() {
    // Ctrl+D in the credential form deletes
    // through the management wrapper: the
    // deletion is announced, and the store no
    // longer holds the credential.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_credential_home(
        "a6g-cred-delete",
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n",
    );
    let envelope =
        ai::CredentialEnvelope::new("http://127.0.0.1:9", "sk-to-delete").unwrap();
    let setup = gev_ai::manage::setup_credential(
        &home.ai_toml_path(),
        gev_ai::gevcard::PlaintextConsent::Approved,
        "vault-main",
        &envelope,
    )
    .unwrap();
    assert!(
        matches!(
            setup,
            gev_ai::gevcard::SetupOutcome::Complete { .. }
        ),
        "the fixture setup completes, not merely returns: {setup:?}"
    );
    // No key shortcut exists any more: the
    // credential form is the one the provider-driven
    // prompt opened automatically at panel open
    // (the credential was absent then; the fixture
    // has since stored it directly).
    assert!(m.ai.credential_form.is_some());
    press_ctrl(&mut m, KeyCode::Char('d'));
    assert!(m.ai.credential_form.is_none(), "the form closed on the deletion");
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("the stored credential vault-main was deleted")),
        "the deletion is announced: {notices:?}"
    );
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    assert!(matches!(
        store.get_credential("vault-main"),
        Err(ai::CredentialError::Absent)
    ));
}

#[test]
fn a6g_credential_form_delete_refuses_while_another_provider_references_it() {
    // The still-referenced protection at the
    // panel: two providers share one credential;
    // deleting it from the first provider's form
    // is refused, naming the second, and the
    // credential survives.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_credential_home(
        "a6g-cred-shared",
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"shared\"\nmodel = \"v/1\"\n\n[[providers]]\nname = \"VaultTwo\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"shared\"\nmodel = \"v/2\"\n",
    );
    let envelope =
        ai::CredentialEnvelope::new("http://127.0.0.1:9", "sk-shared").unwrap();
    let setup = gev_ai::manage::setup_credential(
        &home.ai_toml_path(),
        gev_ai::gevcard::PlaintextConsent::Approved,
        "shared",
        &envelope,
    )
    .unwrap();
    assert!(
        matches!(
            setup,
            gev_ai::gevcard::SetupOutcome::Complete { .. }
        ),
        "the fixture setup completes, not merely returns: {setup:?}"
    );
    // As above: the credential form is the
    // automatically opened provider-driven prompt.
    assert!(m.ai.credential_form.is_some());
    press_ctrl(&mut m, KeyCode::Char('d'));
    let form = m.ai.credential_form.as_ref().expect("the form stays open on the refusal");
    assert!(
        form.error
            .as_deref()
            .is_some_and(|e| e.contains("still referenced by VaultTwo")),
        "the refusal names the other provider: {:?}",
        form.error
    );
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    assert!(
        store.get_credential("shared").is_ok(),
        "the credential survives the refused deletion"
    );
}

#[test]
fn a6g_model_change_lives_in_the_model_dropdown_not_the_edit_form() {
    // Follow-up 4 replaced the A6g step-4 pin
    // "edit form changes a model through the
    // management layer": the edit form has NO
    // Model row any more — the model is chosen in
    // the model dropdown, where a pick persists
    // as the per-provider state override and the
    // definition in ai.toml is untouched. This
    // pin states both halves.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_ops_home(
        "a6g-edit",
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the edit form opened");
    set_viewport(&mut m, 80, 24, 0);
    let _ = draw_text(&mut m, 80, 24);
    let fields: Vec<FormField> = m.ai.form_hits.iter().map(|(_, f)| *f).collect();
    assert_eq!(
        fields,
        vec![FormField::Name, FormField::BaseUrl, FormField::Auth],
        "the custom edit form is Name + Base URL + Auth — no Model row"
    );
    press(&mut m, KeyCode::Esc);
    // The model change itself: seed discovery's
    // answer, open the model list, pick a/2.
    m.ai.models_cache.push((
        "Alpha".to_string(),
        Ok(vec![
            ai::ModelInfo {
                id: "a/1".to_string(),
                context_length: None,
                vision: None,
                tools: None,
                free: false,
            },
            ai::ModelInfo {
                id: "a/2".to_string(),
                context_length: None,
                vision: None,
                tools: None,
                free: false,
            },
        ]),
    ));
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    let default = gev_ai::profile::load_profile_effective(
        &home.config_dir().join("profiles"),
        "default",
    )
    .unwrap();
    assert_eq!(
        default.model.as_deref(),
        Some("a/2"),
        "the pick persisted into the default profile"
    );
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(
        text.contains("model = \"a/1\""),
        "the definition's model is untouched by a pick: {text}"
    );
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("model switched to a/2 (Alpha)")),
        "the pick is announced: {notices:?}"
    );
}

#[test]
fn a6g_edit_form_rename_migrates_the_pick() {
    // A rename through the form rides manage's
    // edit: the ai.toml selector-less pick in
    // state follows the new name, and the session
    // resolves the renamed provider.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_ops_home(
        "a6g-rename",
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n",
    );
    // Make Alpha the profile's selection and the remembered state pick
    // first. (Enter on the active row opens its edit form now — it no
    // longer re-selects — so the selections are staged directly; the
    // rename migration under test is what moves them.)
    let profiles_dir = home.config_dir().join("profiles");
    gev_ai::profile::record_selection(&profiles_dir, "default", "Alpha", None).unwrap();
    m.state_ai.provider = Some("Alpha".to_string());
    m.persist_state();
    let default =
        gev_ai::profile::load_profile_effective(&profiles_dir, "default").unwrap();
    assert_eq!(default.provider.as_deref(), Some("Alpha"));
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some());
    for _ in 0..5 {
        press(&mut m, KeyCode::Backspace);
    }
    for c in "Beta".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    // Follow-up 4 form shape: Name → Base URL →
    // Auth, and Enter on Auth (the last row)
    // confirms.
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_none(), "the form closed on the rename");
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(text.contains("name = \"Beta\""), "the rename landed: {text}");
    assert!(!text.contains("\"Alpha\""), "the old name is gone: {text}");
    let state = crate::state::load_from_path(&home.config_dir().join("state.toml"));
    assert_eq!(
        state.ai.provider.as_deref(),
        Some("Beta"),
        "the pick migrated with the rename"
    );
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Beta");
}

#[test]
fn a6g_remove_arms_then_removes_through_the_management_layer() {
    // A6g step 4: Delete on a provider row arms
    // (nothing is removed, and the arm says so);
    // a second Delete runs manage's removal.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_ops_home(
        "a6g-remove",
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"b/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down); // Beta's row
    press(&mut m, KeyCode::Delete);
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(text.contains("\"Beta\""), "the first Delete only arms: {text}");
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("press Delete again to remove Beta")),
        "the arm is announced: {notices:?}"
    );
    // C3.1 E4: the confirming Delete needs a
    // PRESENTED disclosure — a real draw at a real
    // size renders the dropdown's arm line (the
    // unknown-size bypass that used to let this
    // test confirm with no draw is removed).
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("cannot be undone"),
        "the removal disclosure is presented:\n{}",
        drawn.join("\n")
    );
    press(&mut m, KeyCode::Delete);
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(!text.contains("\"Beta\""), "the removal landed: {text}");
    assert!(text.contains("\"Alpha\""), "the other provider stands: {text}");
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("provider Beta removed (from ai.toml)")),
        "the removal is announced: {notices:?}"
    );
    assert_eq!(m.ai.providers.len(), 1);
    assert_eq!(m.ai.providers[0].name, "Alpha");
}

#[test]
fn a6g_remove_of_the_selected_provider_blocks_the_session() {
    // Removing the provider the pick names:
    // manage sets the removal block (its
    // aftermath here is NameVacated), and the
    // panel's session lands on the blocked
    // stand-in with the block announced — the
    // remaining provider is NOT silently
    // substituted.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_ops_home(
        "a6g-remove-selected",
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"b/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    // Record the pick of Alpha the way the Enter
    // rule now allows: switch away to Beta and
    // back (Enter on the active row opens its
    // edit form instead of re-selecting it).
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter); // switch to Beta
    press(&mut m, KeyCode::Up);
    press(&mut m, KeyCode::Enter); // switch back to Alpha — the pick
    press(&mut m, KeyCode::Esc);
    let default = gev_ai::profile::load_profile_effective(
        &home.config_dir().join("profiles"),
        "default",
    )
    .unwrap();
    assert_eq!(default.provider.as_deref(), Some("Alpha"));
    press_ctrl(&mut m, KeyCode::Char('p'));
    // The dropdown reopens on the active row (Alpha).
    press(&mut m, KeyCode::Delete);
    // C3.1 E4: present the removal disclosure with
    // a real draw before confirming (no bypass).
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("cannot be undone"),
        "the removal disclosure is presented:\n{}",
        drawn.join("\n")
    );
    press(&mut m, KeyCode::Delete);
    let state = crate::state::load_from_path(&home.config_dir().join("state.toml"));
    assert_eq!(state.ai.blocked.len(), 1, "the removal set the block");
    assert_eq!(state.ai.blocked[0].name, "Alpha");
    assert!(
        m.ai.session.config().is_none() && m.ai.config_error.is_some(),
        "the session has no config and reports a configuration error, not a substitute"
    );
    let notices = ai_notices(&m);
    assert!(
        notices.iter().any(|n| n.contains("AI configuration error")),
        "the configuration error is announced: {notices:?}"
    );
}

#[test]
fn a6g_connection_test_discloses_then_reports_both_steps() {
    // A6g step 4: the first Ctrl+T discloses the
    // possibly-billable chat step and runs
    // nothing; the second runs the test, and the
    // poll path reports the two steps separately
    // (here both fail — deterministically, against
    // a local stub that answers both requests
    // with HTTP 500; the A6g follow-up replaced a
    // dead-loopback-port version whose
    // connection-refused timing assumption did
    // not hold on Windows).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let failure_body = "{\"error\":{\"message\":\"stub failure\"}}";
    let failure = format!(
        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        failure_body.len(),
        failure_body
    );
    let url = ai_stub(vec![failure.clone(), failure]);
    let (_home, mut m) = a6g_ops_home(
        "a6g-test-conn",
        &format!(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"a/1\"\n"
        ),
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press_ctrl(&mut m, KeyCode::Char('t'));
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("can incur a provider charge")),
        "the billing disclosure precedes any request: {notices:?}"
    );
    // C3.1 E4: present the charge disclosure with
    // a real draw before confirming (no bypass).
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "the charge disclosure is presented:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    // The test runs on a thread; poll until its
    // two step reports land (bounded).
    for _ in 0..200 {
        m.poll_ai_events();
        if ai_notices(&m)
            .iter()
            .any(|n| n.contains("chat request failed"))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("model discovery failed")),
        "the models step is reported: {notices:?}"
    );
    assert!(
        notices
            .iter()
            .any(|n| n.contains("chat request failed")),
        "the chat step is reported: {notices:?}"
    );
}

// ------------------------------------------------
// A6g completion: the provider-driven setup flow
// (presets + auth selector in the form, internal
// credential ids, the automatic key prompt on
// selection, discovery after storage, and the
// edit form's key rows). No test in this section
// uses a key shortcut for credentials — there is
// none; the conversion test takes the edit-form
// route the Env notice describes.
// ------------------------------------------------

#[test]
fn a6gc_add_form_stored_default_stores_the_key_typed_on_the_same_page() {
    // The ordinary setup (follow-up 5): add a
    // provider accepting the form's defaults
    // (Auth = Stored) and type the key INTO the
    // form's own masked API-key row. ONE confirm
    // creates the provider (internally generated
    // credential id) and stores the key — the
    // separate credential form never opens. The
    // plaintext consent prompt arms inside this
    // same form (this fixture's policy is the
    // file backend).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_credential_home(
        "a6gc-add-stored",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    assert!(m.ai.credential_form.is_none(), "the keyless provider prompts for nothing");
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    // Follow-up 4: the add row opens the preset
    // menu; "Custom…" opens the reduced form.
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the add form opened");
    // Follow-up 5's field order, exactly:
    // Name → Base URL → API key → Auth.
    set_viewport(&mut m, 80, 24, 0);
    let _ = draw_text(&mut m, 80, 24);
    let fields: Vec<FormField> = m.ai.form_hits.iter().map(|(_, f)| *f).collect();
    assert_eq!(
        fields,
        vec![
            FormField::Name,
            FormField::BaseUrl,
            FormField::ApiKey,
            FormField::Auth
        ],
        "the custom add form's rows, in order"
    );
    for c in "Vault".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Tab);
    for c in "http://127.0.0.1:9/v1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Tab);
    // The API-key row: type the key. It renders
    // masked — the raw key never reaches the
    // screen buffer.
    for c in "sk-same-page-1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    let lines = draw_text(&mut m, 80, 24);
    assert!(
        !lines.iter().any(|l| l.contains("sk-same-page-1")),
        "the raw key is never rendered: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("••••")),
        "the key row shows bullets: {lines:?}"
    );
    // Auth row: leave the Stored default — Enter
    // on it (the last row) is the ONE confirm.
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Enter);
    assert!(
        m.ai.credential_form.is_none(),
        "the separate credential form never opened"
    );
    // The provider was created, and the store is
    // waiting on plaintext consent — armed inside
    // the provider form itself.
    let form = m
        .ai
        .form
        .as_ref()
        .expect("the provider form stays open for its in-form consent prompt");
    assert!(form.consent_prompt, "the consent prompt armed in the same page");
    let added = m
        .ai
        .providers
        .iter()
        .find(|p| p.name == "Vault")
        .expect("the new provider is in the working list");
    assert_eq!(added.auth, ai::AuthMethod::Stored, "the form's Stored default");
    assert_eq!(added.credential, "vault-main", "the generated internal id");
    let state_text =
        std::fs::read_to_string(home.config_dir().join("state.toml")).unwrap();
    assert!(
        state_text.contains("vault-main"),
        "the generated id persisted as a reference, never a key: {state_text}"
    );
    assert!(
        !state_text.contains("sk-same-page-1"),
        "the key itself is never written to a config file"
    );
    // Approve: the key stores, the form closes,
    // and the flow lands in the model dropdown.
    press(&mut m, KeyCode::Char('y'));
    assert!(m.ai.form.is_none(), "the form closed on the store");
    assert!(m.ai.credential_form.is_none());
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    let envelope = store.get_credential("vault-main").expect("the key resolves");
    assert_eq!(envelope.secret().as_str(), "sk-same-page-1");
    assert_eq!(envelope.origin(), "http://127.0.0.1:9");
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("credential vault-main for Vault stored")),
        "the store is announced: {notices:?}"
    );
    assert_eq!(
        m.ai.dropdown.as_ref().map(|d| d.mode),
        Some(crate::app::ai_panel::DropMode::Models),
        "setup lands in the model dropdown after the store"
    );
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_add_form_generated_id_steps_past_an_existing_reference() {
    // The collision rule at the panel: another
    // provider already references `vault-main`, so
    // the new Vault's generated id is `vault-main-2`.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_credential_home(
        "a6gc-add-collision",
        "[[providers]]\nname = \"Other\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"o/1\"\n",
    );
    // The panel opened on Other (stored, absent):
    // its prompt is open; cancel it first.
    assert!(m.ai.credential_form.is_some());
    press(&mut m, KeyCode::Esc);
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    for c in "Vault".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Tab);
    for c in "http://127.0.0.1:9/v1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    // Follow-up 5's order: step over the (empty)
    // API-key row to Auth, and confirm there. An
    // empty key row creates the provider
    // unauthenticated — no credential form, no
    // error; the id is what this pin is about.
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_none(), "the add confirmed");
    assert!(
        m.ai.credential_form.is_none(),
        "no separate key entry opens in a setup flow (follow-up 5)"
    );
    let added = m
        .ai
        .providers
        .iter()
        .find(|p| p.name == "Vault")
        .expect("the new provider is in the working list");
    assert_eq!(added.credential, "vault-main-2");
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_selecting_a_stored_provider_with_an_absent_credential_prompts_and_reprompts() {
    // Selection is the trigger: switching to a
    // stored provider with no credential opens the
    // key entry; cancelling leaves it selected but
    // unauthenticated; selecting it again reopens
    // the prompt.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_credential_home(
        "a6gc-select-prompt",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n\n[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n",
    );
    assert!(m.ai.credential_form.is_none(), "First is keyless: no prompt at open");
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    let form = m
        .ai
        .credential_form
        .as_ref()
        .expect("selecting Vault opened its key entry");
    assert_eq!(form.credential, "vault-main");
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.credential_form.is_none());
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("stays configured but unauthenticated")),
        "the cancel left it unauthenticated, stated"
    );
    // Away and back: the prompt reopens. (The
    // prompt closed the switcher; reopen it. A
    // switch keeps it open, so the trip back is
    // just Down + Enter.)
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Up);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.credential_form.is_none(), "First never prompts");
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert!(
        m.ai.credential_form.is_some(),
        "selecting Vault again reopened the prompt"
    );
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_storing_the_key_discovers_models_without_any_chat_request() {
    // After the key stores, discovery runs on its
    // own (the /models fetch — here answered by a
    // local stub) and the switcher reopens on the
    // discovered models. No chat request is made:
    // the session history stays empty and every
    // transcript entry is a notice.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let body = "{\"data\":[{\"id\":\"disc/1\"},{\"id\":\"disc/2\"}]}";
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let url = ai_stub(vec![response]);
    let (_home, mut m) = a6g_credential_home(
        "a6gc-discovery",
        &format!(
            "[[providers]]\nname = \"Vault\"\nbase_url = \"{url}\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"\"\n"
        ),
    );
    let form = m
        .ai
        .credential_form
        .as_ref()
        .expect("the panel opened on Vault, so its key entry is open");
    assert!(form.setup_flow, "the provider-driven open is a setup-flow open");
    for c in "sk-disc-0001".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter);
    assert!(
        m.ai.credential_form
            .as_ref()
            .is_some_and(|f| f.consent_prompt),
        "the plaintext consent prompt armed"
    );
    press(&mut m, KeyCode::Char('y'));
    assert!(m.ai.credential_form.is_none(), "the key stored and the form closed");
    assert!(m.ai.dropdown.is_some(), "the switcher reopened for model selection");
    for _ in 0..200 {
        m.poll_ai_events();
        if m.ai.models_cache.iter().any(|(n, r)| n == "Vault" && r.is_ok()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (_, result) = m
        .ai
        .models_cache
        .iter()
        .find(|(n, _)| n == "Vault")
        .expect("discovery ran for Vault");
    let models = result.as_ref().expect("discovery succeeded against the stub");
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "disc/1");
    assert!(m.ai.session.history_is_empty(), "no chat request was sent");
    assert!(
        m.ai.entries
            .iter()
            .all(|e| matches!(e, AiEntry::Notice(_))),
        "the transcript holds notices only — no question, no answer"
    );
}

#[test]
fn a6gc_store_unavailable_reports_the_store_and_never_prompts() {
    // A bogus [gevcard] policy: no store can be
    // installed. Selecting the stored provider
    // reports the STORE problem — the key entry
    // does not open (a key typed now could go
    // nowhere the resolver would read).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("a6gc-store-down");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    home.write_ai_toml(
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n\n[gevcard]\nstorage = \"bogus\"\n",
    );
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(m.ai.open);
    assert!(
        m.ai.credential_form.is_none(),
        "no key prompt when the store is unavailable"
    );
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("the credential store isn't available")),
        "the store problem is reported as itself: {notices:?}"
    );
}

#[test]
fn a6gc_origin_mismatch_reports_the_binding_and_never_prompts() {
    // The credential EXISTS, bound to another
    // endpoint's origin: resolution withholds it.
    // That is not absence — no key prompt opens,
    // and the notice names the binding refusal.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("a6gc-origin");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(
        &home.config_dir(),
    )
    .unwrap();
    home.write_ai_toml(
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n\n[gevcard]\nstorage = \"file\"\n",
    );
    let envelope =
        ai::CredentialEnvelope::new("http://127.0.0.1:9999", "sk-bound-elsewhere").unwrap();
    let setup = gev_ai::manage::setup_credential(
        &home.ai_toml_path(),
        gev_ai::gevcard::PlaintextConsent::Approved,
        "vault-main",
        &envelope,
    )
    .unwrap();
    assert!(matches!(
        setup,
        gev_ai::gevcard::SetupOutcome::Complete { .. }
    ));
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(
        m.ai.credential_form.is_none(),
        "an origin mismatch is not an absent credential: no prompt"
    );
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("bound to a different endpoint")),
        "the binding refusal is reported as itself: {notices:?}"
    );
}

#[test]
fn a6gc_env_provider_with_a_missing_variable_is_offered_conversion_not_a_prompt() {
    // Env keeps its behaviour; a missing variable
    // draws an OFFER to convert (explicit choice),
    // never a key prompt and never a silent
    // migration. Taking the offer (the edit form,
    // per the notice's wording) and cycling Auth to
    // Stored lands the conversion through manage
    // and chains to the key entry.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    std::env::remove_var("A6GC_UNSET_VAR_9F3");
    let (home, mut m) = a6g_credential_home(
        "a6gc-env-offer",
        "[[providers]]\nname = \"Envoy\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"A6GC_UNSET_VAR_9F3\"\nmodel = \"e/1\"\n",
    );
    assert!(m.ai.credential_form.is_none(), "an Env provider never gets a key prompt");
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("A6GC_UNSET_VAR_9F3 is not set") && n.contains("switch this provider to a stored key") && n.contains("open it with Enter") && n.contains("cycle Auth to stored")),
        "the conversion offer is made, pointing at the edit form: {notices:?}"
    );
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(
        !text.contains("auth = \"stored\""),
        "nothing migrated silently: {text}"
    );
    // Take the offer, exactly as the notice
    // describes: ^P to the switcher, Enter to
    // open the (active) provider, cycle Auth to
    // stored, save.
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the edit form opened for the conversion");
    // Focus starts on Name: Tab past Base URL to
    // the Auth row, cycle Env → Stored (Left);
    // Enter on Auth (now the last row) confirms.
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Left);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_none(), "the conversion edit landed");
    let form = m
        .ai
        .credential_form
        .as_ref()
        .expect("the converted provider's key entry opened");
    assert_eq!(form.credential, "envoy-main");
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(text.contains("auth = \"stored\""), "the conversion persisted: {text}");
    assert!(text.contains("credential = \"envoy-main\""), "{text}");
    // Store the key; it resolves for Envoy.
    for c in "sk-envoy-0001".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('y'));
    assert!(m.ai.credential_form.is_none());
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    let envelope = store.get_credential("envoy-main").expect("the key resolves");
    assert_eq!(envelope.origin(), "http://127.0.0.1:9");
    assert_eq!(envelope.secret().as_str(), "sk-envoy-0001");
}

#[test]
fn a6gc_none_provider_never_prompts_and_is_never_offered_a_key() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_credential_home(
        "a6gc-none",
        "[[providers]]\nname = \"Local\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"l/1\"\n",
    );
    assert!(m.ai.credential_form.is_none());
    assert!(
        ai_notices(&m).iter().all(|n| !n.contains("stored key")),
        "no key offer is made to a keyless provider"
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter);
    assert!(
        m.ai.credential_form.is_none(),
        "selecting a None provider prompts for nothing"
    );
}

#[test]
fn a6gc_edit_form_replaces_and_deletes_the_stored_key() {
    // Key management inside the edit interface:
    // the Replace-key row opens the masked entry
    // (the stored value changes); the Delete-key
    // row arms, then deletes through the shared
    // management helper. No Ctrl+K anywhere.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("a6gc-edit-keys");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(
        &home.config_dir(),
    )
    .unwrap();
    home.write_ai_toml(
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n\n[gevcard]\nstorage = \"file\"\n",
    );
    let envelope = ai::CredentialEnvelope::new("http://127.0.0.1:9", "sk-original-1").unwrap();
    let setup = gev_ai::manage::setup_credential(
        &home.ai_toml_path(),
        gev_ai::gevcard::PlaintextConsent::Approved,
        "vault-main",
        &envelope,
    )
    .unwrap();
    assert!(matches!(
        setup,
        gev_ai::gevcard::SetupOutcome::Complete { .. }
    ));
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(
        m.ai.credential_form.is_none(),
        "the key is present: no prompt at open"
    );
    // Replace: Enter on the active row, Tab from
    // Name past Base URL and Auth to the
    // Replace-key row (follow-up 4: no Model row).
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the edit form opened");
    for _ in 0..3 {
        press(&mut m, KeyCode::Tab);
    }
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_none(), "the edit form closed into the key entry");
    assert!(m.ai.credential_form.is_some(), "the masked key entry opened");
    for c in "sk-replacement-2".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('y'));
    assert!(m.ai.credential_form.is_none());
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    assert_eq!(
        store.get_credential("vault-main").unwrap().secret().as_str(),
        "sk-replacement-2",
        "the key was replaced through the edit form"
    );
    // Delete: reopen the edit form, Tab to the
    // Delete-key row (one past Replace), arm, fire.
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some());
    for _ in 0..4 {
        press(&mut m, KeyCode::Tab);
    }
    press(&mut m, KeyCode::Enter);
    let form = m.ai.form.as_ref().expect("the delete arm keeps the form open");
    assert!(
        form.error
            .as_deref()
            .is_some_and(|e| e.contains("press Enter again to delete")),
        "the arm is stated in the form: {:?}",
        form.error
    );
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_none(), "the deletion closed the form");
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("the stored credential vault-main was deleted")),
        "the deletion is announced"
    );
    assert!(matches!(
        store.get_credential("vault-main"),
        Err(ai::CredentialError::Absent)
    ));
}

// ------------------------------------------------
// A6g completion follow-up 3: mouse + arrow keys
// in the AI panel (Jojo's manual feedback — the
// panel was keyboard-only, and the provider form
// had no Up/Down focus movement).
// ------------------------------------------------

/// A plain click (press + release, no drag) at a
/// panel position.
fn panel_click(m: &mut Model, column: u16, row: u16) {
    mouse_down(m, column, row);
    mouse_up(m, column, row);
}

/// The terminal row a dropdown item rendered at
/// (the hits the last draw recorded).
fn dropdown_row_of(m: &Model, item: DropItem) -> u16 {
    m.ai.dropdown_hits
        .iter()
        .find(|(_, i)| *i == item)
        .map(|(row, _)| *row)
        .expect("the dropdown item was drawn")
}

/// The terminal row a provider-form field rendered
/// at (the hits the last draw recorded).
fn form_row_of(m: &Model, field: FormField) -> u16 {
    m.ai.form_hits
        .iter()
        .find(|(_, f)| *f == field)
        .map(|(row, _)| *row)
        .expect("the form field was drawn")
}

#[test]
fn a6gc_form_up_down_arrows_step_focus_like_tab() {
    // Up/Down in the provider form move the focus
    // exactly as Tab/BackTab do — the same wrapping
    // step over the visible rows, landing the cursor
    // at the row text's end.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_credential_home(
        "a6gc-form-arrows",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    // Follow-up 4 drive: the add row opens the
    // preset menu; "Custom…" opens the reduced
    // add form (Name + Base URL + Auth).
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert_eq!(
        m.ai.dropdown.as_ref().map(|d| d.mode),
        Some(crate::app::ai_panel::DropMode::Presets),
        "the add row opened the preset menu"
    );
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    let focus = |m: &Model| {
        m.ai.form
            .as_ref()
            .expect("the form is open")
            .current_field()
    };
    assert_eq!(focus(&m), FormField::Name, "the add form opens on Name");
    press(&mut m, KeyCode::Down);
    assert_eq!(focus(&m), FormField::BaseUrl, "Down steps forward");
    press(&mut m, KeyCode::Down);
    // Follow-up 5's order: the API-key row sits
    // between Base URL and Auth.
    assert_eq!(focus(&m), FormField::ApiKey);
    press(&mut m, KeyCode::Down);
    assert_eq!(focus(&m), FormField::Auth);
    press(&mut m, KeyCode::Up);
    assert_eq!(focus(&m), FormField::ApiKey, "Up steps back");
    // Parity with Tab/BackTab from the same row.
    press(&mut m, KeyCode::Tab);
    assert_eq!(focus(&m), FormField::Auth, "Tab == Down");
    press(&mut m, KeyCode::BackTab);
    assert_eq!(focus(&m), FormField::ApiKey, "BackTab == Up");
    // The wrap is Tab's too: Down from the last
    // visible row (Auth, under Stored) lands back
    // on Name, and Up from Name wraps to Auth.
    press(&mut m, KeyCode::Down);
    assert_eq!(focus(&m), FormField::Auth);
    press(&mut m, KeyCode::Down);
    assert_eq!(focus(&m), FormField::Name, "Down wraps over the bottom");
    press(&mut m, KeyCode::Up);
    assert_eq!(focus(&m), FormField::Auth, "Up wraps over the top");
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_dropdown_click_switches_provider_and_prompts_for_its_key() {
    // A plain click on a provider row is Enter on
    // that row: the switch runs the provider-driven
    // credential check, so the stored provider's
    // masked key entry opens automatically.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_credential_home(
        "a6gc-click-switch",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n\n[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n",
    );
    assert!(m.ai.credential_form.is_none(), "First is keyless: no prompt");
    set_viewport(&mut m, 80, 24, 0);
    press_ctrl(&mut m, KeyCode::Char('p'));
    let _ = draw_text(&mut m, 80, 24);
    let row = dropdown_row_of(&m, DropItem::Provider(1));
    let col = m.ai.rect.expect("the panel was drawn").x + 2;
    panel_click(&mut m, col, row);
    assert_eq!(
        m.ai.providers[m.ai.active_provider].name, "Vault",
        "the click switched the active provider"
    );
    let form = m
        .ai
        .credential_form
        .as_ref()
        .expect("selecting Vault by click opened its key entry");
    assert_eq!(form.credential, "vault-main");
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_dropdown_click_picks_a_model_and_the_add_row_opens_the_form() {
    // A click on a model row picks it (the choice
    // persists as the per-provider override, as an
    // Enter pick does); a click on "+ add provider…"
    // opens the preset menu (follow-up 4), and a
    // click on its "Custom…" row opens the add form.
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    open_ai(&mut m, "http://127.0.0.1:9");
    m.ai.models_cache
        .push(("stub".to_string(), Ok(stub_models())));
    press_ctrl(&mut m, KeyCode::Char('p'));
    // Follow-up 4: models live in their own list —
    // Tab moves the switcher to it.
    press(&mut m, KeyCode::Tab);
    let _ = draw_text(&mut m, 80, 24);
    let row = dropdown_row_of(&m, DropItem::Model(1));
    let col = m.ai.rect.expect("the panel was drawn").x + 2;
    panel_click(&mut m, col, row);
    assert!(m.ai.dropdown.is_none(), "the pick closed the switcher");
    assert_eq!(
        m.state_ai.model_for("stub"),
        Some("vendor/free-one:free"),
        "the clicked model was picked"
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    let _ = draw_text(&mut m, 80, 24);
    let row = dropdown_row_of(&m, DropItem::AddProvider);
    panel_click(&mut m, col, row);
    assert_eq!(
        m.ai.dropdown.as_ref().map(|d| d.mode),
        Some(crate::app::ai_panel::DropMode::Presets),
        "the add row opened the preset menu"
    );
    let _ = draw_text(&mut m, 80, 24);
    let row = dropdown_row_of(&m, DropItem::CustomAdd);
    panel_click(&mut m, col, row);
    assert!(m.ai.dropdown.is_none());
    assert!(m.ai.form.is_some(), "the add form opened from the click");
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_form_click_focuses_fields_cycles_choices_and_places_the_cursor() {
    // Clicking a form row focuses it: a text row
    // takes its text cursor from the click column,
    // the Auth row cycles the method. (Follow-up
    // 4: the form is the reduced add-Custom form —
    // there is no Preset row to cycle any more;
    // the preset lives in the preset menu.)
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_credential_home(
        "a6gc-form-click",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    set_viewport(&mut m, 80, 24, 0);
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the add form opened");
    // Give the Name row a value to click into.
    for c in "Custom".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    let _ = draw_text(&mut m, 80, 24);
    let inner_x = m.ai.rect.expect("the panel was drawn").x;
    // Name row, clicked two columns into the value
    // (the value starts 15 columns into the row):
    // focus lands there and so does the text cursor.
    let row = form_row_of(&m, FormField::Name);
    panel_click(&mut m, inner_x + 15 + 2, row);
    let form = m.ai.form.as_ref().expect("the form is open");
    assert_eq!(form.current_field(), FormField::Name, "the click focused Name");
    assert_eq!(form.cursor, 2, "the cursor followed the click column");
    // Auth row: a click cycles Stored → Env.
    let row = form_row_of(&m, FormField::Auth);
    panel_click(&mut m, inner_x + 2, row);
    let form = m.ai.form.as_ref().expect("the form is open");
    assert_eq!(form.current_field(), FormField::Auth);
    assert_eq!(form.auth, ai::AuthMethod::Env, "the click cycled Auth");
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_edit_form_click_replace_and_delete_key_rows() {
    // The edit form's key rows are clickable: the
    // Replace row opens the masked entry; the
    // Delete row arms on a first click and deletes
    // on a second — the same actions Enter drives.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("a6gc-edit-click");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(
        &home.config_dir(),
    )
    .unwrap();
    home.write_ai_toml(
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n\n[gevcard]\nstorage = \"file\"\n",
    );
    let envelope =
        ai::CredentialEnvelope::new("http://127.0.0.1:9", "sk-click-fixture-1").unwrap();
    let setup = gev_ai::manage::setup_credential(
        &home.ai_toml_path(),
        gev_ai::gevcard::PlaintextConsent::Approved,
        "vault-main",
        &envelope,
    )
    .unwrap();
    assert!(matches!(
        setup,
        gev_ai::gevcard::SetupOutcome::Complete { .. }
    ));
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(m.ai.credential_form.is_none(), "the key is present: no prompt");
    set_viewport(&mut m, 80, 24, 0);
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the edit form opened");
    let _ = draw_text(&mut m, 80, 24);
    let inner_x = m.ai.rect.expect("the panel was drawn").x;
    let row = form_row_of(&m, FormField::ReplaceKey);
    panel_click(&mut m, inner_x + 2, row);
    assert!(m.ai.form.is_none(), "the edit form closed into the key entry");
    assert!(
        m.ai.credential_form.is_some(),
        "clicking Replace key opened the masked entry"
    );
    press(&mut m, KeyCode::Esc);
    // Delete: reopen the edit form, click the row
    // twice (arm, then confirm).
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some());
    let _ = draw_text(&mut m, 80, 24);
    let row = form_row_of(&m, FormField::DeleteKey);
    panel_click(&mut m, inner_x + 2, row);
    let form = m.ai.form.as_ref().expect("the arm keeps the form open");
    assert!(
        form.error
            .as_deref()
            .is_some_and(|e| e.contains("press Enter again to delete")),
        "the first click armed the deletion: {:?}",
        form.error
    );
    panel_click(&mut m, inner_x + 2, row);
    assert!(m.ai.form.is_none(), "the second click deleted and closed");
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    assert!(matches!(
        store.get_credential("vault-main"),
        Err(ai::CredentialError::Absent)
    ));
}

#[test]
fn a6gc_panel_drag_over_dropdown_rows_selects_text_and_switches_nothing() {
    // A drag is a text selection, never a click:
    // dragging across a provider row leaves the
    // selection in place and the active provider —
    // and its credential prompt — untouched.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_credential_home(
        "a6gc-click-drag",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n\n[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n",
    );
    set_viewport(&mut m, 80, 24, 0);
    press_ctrl(&mut m, KeyCode::Char('p'));
    let _ = draw_text(&mut m, 80, 24);
    let row = dropdown_row_of(&m, DropItem::Provider(1));
    let col = m.ai.rect.expect("the panel was drawn").x;
    mouse_down(&mut m, col + 1, row);
    mouse_drag(&mut m, col + 14, row);
    mouse_up(&mut m, col + 14, row);
    let sel = m.selection.expect("the drag left a text selection");
    assert_eq!(sel.region, crate::textsel::SelRegion::Panel);
    assert_eq!(
        m.ai.providers[m.ai.active_provider].name, "First",
        "the drag did not switch providers"
    );
    assert!(m.ai.credential_form.is_none(), "and no key prompt opened");
    assert!(m.ai.dropdown.is_some(), "the switcher stayed open");
}

#[test]
fn a6gc_enter_switches_an_inactive_provider_and_opens_the_active_one_for_edit() {
    // Follow-up 3, manual feedback: edit belongs
    // on Enter, not Ctrl+E. Enter on an INACTIVE
    // provider row switches to it (no form); Enter
    // on the now-ACTIVE row opens its edit form —
    // Enter, Enter. Ctrl+E does nothing at all.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_ops_home(
        "a6gc-enter-open",
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"b/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press_ctrl(&mut m, KeyCode::Char('e'));
    assert!(m.ai.form.is_none(), "Ctrl+E no longer opens anything");
    assert!(m.ai.dropdown.is_some(), "and the switcher stayed open");
    press(&mut m, KeyCode::Down); // Beta's row
    press(&mut m, KeyCode::Enter);
    assert_eq!(
        m.ai.providers[m.ai.active_provider].name, "Beta",
        "Enter on the inactive row switched to it"
    );
    assert!(m.ai.form.is_none(), "a switch opens no form");
    assert!(m.ai.dropdown.is_some(), "the switcher stayed open");
    press(&mut m, KeyCode::Enter); // Beta again — now the active row
    assert!(m.ai.form.is_some(), "Enter on the active row opened its edit form");
    assert!(m.ai.dropdown.is_none());
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.form.is_none());
}

#[test]
fn a6gc_dropdown_click_on_the_active_provider_opens_its_edit_form() {
    // Mouse parity for the Enter rule: clicking
    // the ACTIVE provider's row opens its edit
    // form (the click dispatch shares
    // ai_dropdown_enter).
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    open_ai(&mut m, "http://127.0.0.1:9");
    press_ctrl(&mut m, KeyCode::Char('p'));
    let _ = draw_text(&mut m, 80, 24);
    let row = dropdown_row_of(&m, DropItem::Provider(0));
    let col = m.ai.rect.expect("the panel was drawn").x + 2;
    panel_click(&mut m, col, row);
    assert!(m.ai.form.is_some(), "the click opened the active provider's edit form");
    assert!(m.ai.dropdown.is_none());
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_enter_on_the_active_stored_provider_with_no_key_reprompts_instead_of_editing() {
    // The provider-driven rule beats the edit
    // rule: Enter on the ACTIVE Stored provider
    // whose credential is absent reopens the
    // automatic key entry (the manual §3 flow —
    // delete the key, re-select, get prompted),
    // not the edit form.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_credential_home(
        "a6gc-enter-reprompt",
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n",
    );
    assert!(m.ai.credential_form.is_some(), "the open prompted automatically");
    press(&mut m, KeyCode::Esc); // cancel: configured, unauthenticated
    assert!(m.ai.credential_form.is_none());
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter); // Vault's row — the active provider
    assert!(
        m.ai.credential_form.is_some(),
        "Enter re-opened the key entry, not the edit form"
    );
    assert!(m.ai.form.is_none(), "the edit form did not open");
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_dropdown_replace_key_row_is_stored_only_and_the_new_key_resolves() {
    // Follow-up 3 (Jojo: "there should be a
    // replace key option"): the switcher carries
    // a replace-key row for a Stored ACTIVE
    // provider. Enter on it — and a click on it —
    // opens the masked entry for that provider,
    // and after storing, the NEW key is the one
    // in the store.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("a6gc-replace-row");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(
        &home.config_dir(),
    )
    .unwrap();
    home.write_ai_toml(
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n\n[gevcard]\nstorage = \"file\"\n",
    );
    let envelope =
        ai::CredentialEnvelope::new("http://127.0.0.1:9", "sk-before-replace-1").unwrap();
    let setup = gev_ai::manage::setup_credential(
        &home.ai_toml_path(),
        gev_ai::gevcard::PlaintextConsent::Approved,
        "vault-main",
        &envelope,
    )
    .unwrap();
    assert!(matches!(
        setup,
        gev_ai::gevcard::SetupOutcome::Complete { .. }
    ));
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(m.ai.credential_form.is_none(), "the key is present: no prompt");
    set_viewport(&mut m, 80, 24, 0);
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(
        m.dropdown_items().contains(&DropItem::ReplaceKey),
        "the Stored active provider offers the row: {:?}",
        m.dropdown_items()
    );
    // Enter on the row (Provider, Add, Replace).
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.dropdown.is_none());
    let form = m
        .ai
        .credential_form
        .as_ref()
        .expect("Enter on the row opened the masked entry");
    assert_eq!(form.credential, "vault-main", "for the active provider");
    for c in "sk-after-replace-2".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('y')); // plaintext consent prompt
    assert!(m.ai.credential_form.is_none(), "the replace stored and closed");
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    assert_eq!(
        store.get_credential("vault-main").unwrap().secret().as_str(),
        "sk-after-replace-2",
        "the new key is the one that resolves"
    );
    // Clicking the row does the same.
    press_ctrl(&mut m, KeyCode::Char('p'));
    let _ = draw_text(&mut m, 80, 24);
    let row = dropdown_row_of(&m, DropItem::ReplaceKey);
    let col = m.ai.rect.expect("the panel was drawn").x + 2;
    panel_click(&mut m, col, row);
    assert!(
        m.ai.credential_form.is_some(),
        "clicking the row opened the masked entry"
    );
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_dropdown_has_no_replace_key_row_for_a_keyless_active_provider() {
    // The row is Stored-only: a None-auth active
    // provider (and by the same check an Env one)
    // offers nothing to replace.
    let mut m = two_root_model();
    open_ai(&mut m, "http://127.0.0.1:9");
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(
        !m.dropdown_items().contains(&DropItem::ReplaceKey),
        "no replace row for a keyless provider: {:?}",
        m.dropdown_items()
    );
}

#[test]
fn a6gc_delete_arm_shows_in_the_dropdown_and_navigation_keeps_it() {
    // Follow-up 3 (Jojo: "the Del key does
    // nothing"): the arm used to live only in a
    // transcript notice behind the dropdown, and
    // any arrow key disarmed it. Now the dropdown
    // itself shows the armed line, and navigating
    // does not disarm — Del, wander, Del removes.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_ops_home(
        "a6gc-del-arm",
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"b/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down); // Beta's row
    press(&mut m, KeyCode::Delete);
    m.ai.last_visible = 10; // as a draw would have set it
    let text: String = m
        .ai_dropdown_lines(m.theme.ui())
        .iter()
        .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("press Del again to remove Beta — this cannot be undone"),
        "the dropdown itself shows the arm: {text}"
    );
    // Wander and come back: the arm survives.
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Up);
    let text: String = m
        .ai_dropdown_lines(m.theme.ui())
        .iter()
        .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("press Del again to remove Beta"),
        "navigation did not disarm: {text}"
    );
    // C3.1 E4: present the removal disclosure with
    // a real draw before the confirming Delete
    // (the unknown-size bypass is removed; the arm
    // and its target survived the wander, and the
    // draw now renders the arm line for real).
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("press Del again to remove Beta"),
        "the removal disclosure is presented:\n{}",
        drawn.join("\n")
    );
    press(&mut m, KeyCode::Delete);
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(!text.contains("\"Beta\""), "the second Del removed Beta: {text}");
    assert!(text.contains("\"Alpha\""), "the other provider stands: {text}");
}

#[test]
fn a6gc_delete_on_the_add_row_notices_and_removes_nothing() {
    // Del with no provider under the selected row
    // answers instead of silently doing nothing.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_ops_home(
        "a6gc-del-add-row",
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down); // the "+ add provider…" row
    press(&mut m, KeyCode::Delete);
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("select a provider row to remove it")),
        "the no-target Del is answered: {notices:?}"
    );
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(text.contains("\"Alpha\""), "nothing was removed: {text}");
    assert_eq!(m.ai.providers.len(), 1);
    assert!(m.ai.dropdown.is_some(), "the switcher stayed open");
}

#[test]
fn a6gc_ctrl_t_without_the_dropdown_tests_the_active_provider() {
    // Follow-up 3, manual feedback ("the Ctrl+T
    // test does nothing now"): with the panel open
    // but the switcher closed, Ctrl+T used to be
    // ignored entirely. It now arms on the ACTIVE
    // provider with the same charge disclosure, and
    // a second press runs the same test (here
    // against the local 500 stub — no real network).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let failure_body = "{\"error\":{\"message\":\"stub failure\"}}";
    let failure = format!(
        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        failure_body.len(),
        failure_body
    );
    let url = ai_stub(vec![failure.clone(), failure]);
    let (_home, mut m) = a6g_ops_home(
        "a6gc-ctrl-t-panel",
        &format!(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"a/1\"\n"
        ),
    );
    assert!(m.ai.dropdown.is_none(), "no switcher is open");
    press_ctrl(&mut m, KeyCode::Char('t'));
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("testing Alpha sends one minimal chat request")),
        "the first press arms with the disclosure: {notices:?}"
    );
    assert!(
        !notices.iter().any(|n| n.contains("testing Alpha's connection")),
        "and runs nothing yet: {notices:?}"
    );
    // C3.1 E4: present the charge disclosure with
    // a real draw before confirming (no bypass).
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "the charge disclosure is presented:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("testing Alpha's connection")),
        "the second press runs the test"
    );
    for _ in 0..200 {
        m.poll_ai_events();
        if ai_notices(&m)
            .iter()
            .any(|n| n.contains("chat request failed"))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let notices = ai_notices(&m);
    assert!(
        notices.iter().any(|n| n.contains("model discovery failed")),
        "the models step is reported: {notices:?}"
    );
    assert!(
        notices.iter().any(|n| n.contains("chat request failed")),
        "the chat step is reported: {notices:?}"
    );
}

#[test]
fn a6gc_dropdown_ctrl_t_on_the_add_row_notices_and_sends_nothing() {
    // The other silent path: Ctrl+T in the switcher
    // while the "+ add provider…" row is selected
    // has no provider to test. It now says so
    // instead of doing nothing, and no test starts.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_ops_home(
        "a6gc-ctrl-t-add-row",
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down); // the "+ add provider…" row
    press_ctrl(&mut m, KeyCode::Char('t'));
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("select a provider row to test its connection")),
        "the no-target press is answered: {notices:?}"
    );
    assert!(
        !notices
            .iter()
            .any(|n| n.contains("testing Alpha") || n.contains("can incur a provider charge")),
        "nothing was armed or run: {notices:?}"
    );
    assert!(m.ai.dropdown.is_some(), "the switcher stayed open");
}

#[test]
fn a6gc_clean_config_default_is_stored_and_prompts_automatically() {
    // A6g completion follow-up 2, pin (a): the
    // first-run experience Jojo reported broken.
    // A clean configuration — no ai.toml at all —
    // creates the shipped template, whose default
    // OpenRouter is a STORED provider. The panel
    // opens on it with its credential absent, and
    // absence here wears the not-yet-set-up shape
    // (the template's [gevcard] is `auto` with no
    // backend chosen yet): the masked key entry
    // opens BY ITSELF, and no notice lectures
    // about setting a variable in the shell first.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("a6gc-clean-config");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(
        &home.config_dir(),
    )
    .unwrap();
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(m.ai.open, "the panel opened");
    assert!(
        home.ai_toml_path().exists(),
        "the shipped template was created"
    );
    let template_text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(
        template_text.contains("auth = \"stored\""),
        "the created template's default entry is stored: {template_text}"
    );
    assert_eq!(m.ai.providers.len(), 1);
    let provider = &m.ai.providers[m.ai.active_provider];
    assert_eq!(provider.name, "OpenRouter");
    assert_eq!(
        provider.auth,
        ai::AuthMethod::Stored,
        "the shipped default is a stored provider, not the legacy env one"
    );
    assert_eq!(provider.credential, ai::DEFAULT_CREDENTIAL);
    assert_eq!(provider.credential, "openrouter-main");
    let form = m
        .ai
        .credential_form
        .as_ref()
        .expect("the masked key entry opened automatically on the clean config");
    assert_eq!(form.credential, "openrouter-main");
    assert!(form.setup_flow, "the provider-driven open is a setup-flow open");
    let notices = ai_notices(&m);
    assert!(
        notices.iter().all(|n| !n.contains("in your shell")),
        "no shell instruction precedes the prompt: {notices:?}"
    );
    assert!(
        notices.iter().all(|n| !n.contains("AI isn't set up")),
        "no setup lecture precedes the prompt: {notices:?}"
    );
    // Cancel: the provider stays configured but
    // unauthenticated, and the prompt's own notice
    // says exactly that.
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.credential_form.is_none());
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("no key stored — it stays configured but unauthenticated")),
        "the cancel is stated truthfully: {:?}",
        ai_notices(&m)
    );
}

#[test]
fn a6gc_env_missing_key_notice_offers_both_options() {
    // A6g completion follow-up 2, pin (b): the
    // missing-key guidance an Env provider
    // produces (the setup notice at open, built
    // from key_setup_hint) names BOTH fixes in the
    // one notice — set the variable in the shell,
    // or switch the provider to a stored key
    // through its edit form. The provider is NOT
    // migrated and no key prompt opens.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    std::env::remove_var("A6GC_UNSET_VAR_9F3");
    let (_home, m) = a6g_credential_home(
        "a6gc-env-hint",
        "[[providers]]\nname = \"Envoy\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"A6GC_UNSET_VAR_9F3\"\nmodel = \"e/1\"\n",
    );
    assert!(m.ai.credential_form.is_none(), "an Env provider never gets a key prompt");
    let notices = ai_notices(&m);
    assert!(
        notices.iter().any(|n| n.contains(
            "set A6GC_UNSET_VAR_9F3 in your shell, or switch this provider to a stored key (open it with Enter, cycle Auth to stored, save; the masked key prompt follows)"
        )),
        "the one notice offers both options, conversion first-class: {notices:?}"
    );
}

#[test]
fn a6gc_first_store_under_auto_chooses_a_backend_and_discovers_in_session() {
    // A6g completion follow-up 2: the clean-config
    // flow end to end, against a stub endpoint.
    // The config has NO [gevcard] table — `auto`
    // with no backend chosen yet. Adding a Stored
    // provider prompts (absence, not
    // store-unavailable); the first store chooses
    // the backend and persists the pointer; and
    // discovery then resolves in the SAME session
    // (the panel installs the just-chosen store —
    // it does not wait for a reopen).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let body = "{\"data\":[{\"id\":\"disc/1\"},{\"id\":\"disc/2\"}]}";
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let url = ai_stub(vec![response]);
    let home = ConfigHome::new("a6gc-auto-first-store");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(
        &home.config_dir(),
    )
    .unwrap();
    home.write_ai_toml(
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(m.ai.credential_form.is_none(), "the keyless provider prompts for nothing");
    assert!(
        m.ai.session.credential_store().is_none(),
        "no backend chosen yet: no store is installed"
    );
    // Add Vault (the preset menu's Custom…, the
    // stub endpoint, Auth left at the Stored
    // default).
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the add form opened");
    for c in "Vault".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Tab);
    for c in url.chars() {
        press(&mut m, KeyCode::Char(c));
    }
    // Follow-up 5: the key is typed into the
    // form's own API-key row (the row after Base
    // URL), and ONE confirm on Auth creates the
    // provider and stores it — absence, not
    // store-unavailable, is what a clean config
    // under `auto` resolves.
    press(&mut m, KeyCode::Tab);
    for c in "sk-auto-0001".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Enter);
    assert!(
        m.ai.credential_form.is_none(),
        "the separate credential form never opens in a setup flow"
    );
    // Under `auto` the first store chooses the
    // backend: the keyring needs no consent; the
    // plaintext file fallback arms the consent
    // prompt first (inside the provider form).
    // Either way the store lands.
    if m.ai.form.as_ref().is_some_and(|f| f.consent_prompt) {
        press(&mut m, KeyCode::Char('y'));
    }
    assert!(m.ai.form.is_none(), "the key stored and the form closed");
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(
        text.contains("backend = "),
        "the chosen backend was persisted as the pointer: {text}"
    );
    assert!(
        m.ai.session.credential_store().is_some(),
        "the just-chosen store is installed in this session"
    );
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .expect("a store is now installed");
    assert_eq!(
        store.get_credential("vault-main").unwrap().secret().as_str(),
        "sk-auto-0001"
    );
    // Discovery ran in-session against the stub.
    for _ in 0..200 {
        m.poll_ai_events();
        if m.ai.models_cache.iter().any(|(n, r)| n == "Vault" && r.is_ok()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (_, result) = m
        .ai
        .models_cache
        .iter()
        .find(|(n, _)| n == "Vault")
        .expect("discovery ran for Vault in the same session");
    let models = result.as_ref().expect("discovery succeeded against the stub");
    assert_eq!(models.len(), 2);
    assert!(m.ai.session.history_is_empty(), "no chat request was sent");
}

// ------------------------------------------------
// A6g completion follow-up 4: the simplified
// setup — split provider/model dropdowns, the
// preset menu (set-up presets hidden), preset
// pick = key only, the minimal preset edit view,
// and the manual model-entry row.
// ------------------------------------------------

#[test]
fn a6gc_preset_menu_hides_a_setup_preset_by_name_and_by_url() {
    // The menu's core rule: a preset that is
    // already set up — by name OR by endpoint,
    // whatever the existing provider is called —
    // never appears; "Custom…" always does.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    // By name: a provider named OpenRouter exists.
    let (_home, mut m) = a6g_credential_home(
        "a6gc-menu-by-name",
        "[[providers]]\nname = \"OpenRouter\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert_eq!(
        m.dropdown_items(),
        vec![DropItem::Preset(1), DropItem::CustomAdd],
        "the set-up preset is hidden; the un-setup Ollama preset and Custom… remain"
    );
    press(&mut m, KeyCode::Esc);
    press(&mut m, KeyCode::Esc);
    // By URL: a differently-named provider already
    // points at the preset's endpoint.
    let (_home, mut m) = a6g_credential_home(
        "a6gc-menu-by-url",
        "[[providers]]\nname = \"MyRouter\"\nbase_url = \"https://openrouter.ai/api/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert_eq!(
        m.dropdown_items(),
        vec![DropItem::Preset(1), DropItem::CustomAdd],
        "the endpoint match hides the preset too"
    );
    press(&mut m, KeyCode::Esc);
    press(&mut m, KeyCode::Esc);
    // Absent: the preset is offered.
    let (_home, mut m) = a6g_credential_home(
        "a6gc-menu-absent",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert_eq!(
        m.dropdown_items(),
        vec![DropItem::Preset(0), DropItem::Preset(1), DropItem::CustomAdd],
        "un-setup presets are offered in table order, Custom… after them"
    );
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_preset_pick_opens_a_setup_page_and_creates_nothing_before_confirm() {
    // Follow-up 5 reshapes follow-up 4's preset
    // pick: the pick opens a minimal SETUP PAGE
    // (preset name as title; rows exactly
    // [API key, Auth]) and creates NOTHING until
    // the page confirms. Esc leaves no provider
    // behind. The confirm creates the provider
    // through manage (preset name + endpoint,
    // Stored, generated id) and stores the key
    // typed on the page — the separate credential
    // form never opens.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_credential_home(
        "a6gc-preset-pick",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Enter); // the OpenRouter preset row
    assert!(m.ai.form.is_some(), "the preset setup page opened");
    assert!(
        !m.ai.providers.iter().any(|p| p.name == "OpenRouter"),
        "nothing is created before the page confirms"
    );
    set_viewport(&mut m, 80, 24, 0);
    let _ = draw_text(&mut m, 80, 24);
    let fields: Vec<FormField> = m.ai.form_hits.iter().map(|(_, f)| *f).collect();
    assert_eq!(
        fields,
        vec![FormField::ApiKey, FormField::Auth],
        "the setup page is the key row and Auth only"
    );
    // Esc cancels the whole setup: no provider.
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.form.is_none());
    assert!(
        !m.ai.providers.iter().any(|p| p.name == "OpenRouter"),
        "Esc left no provider behind"
    );
    // Pick it again and complete the page this
    // time: type the key (the key row is focused
    // first), step to Auth, confirm.
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the setup page reopened");
    for c in "sk-preset-page-1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter); // key row → Auth
    press(&mut m, KeyCode::Enter); // Auth confirms
    assert!(
        m.ai.credential_form.is_none(),
        "the separate credential form never opened"
    );
    // The file-backend policy arms the consent
    // prompt inside the setup page; the provider
    // is already created at that point (the
    // create-then-store order).
    let form = m
        .ai
        .form
        .as_ref()
        .expect("the setup page stays open for its consent prompt");
    assert!(form.consent_prompt, "consent armed in the setup page");
    let added = m
        .ai
        .providers
        .iter()
        .find(|p| p.name == "OpenRouter")
        .expect("the preset provider was created at confirm");
    assert_eq!(added.base_url, "https://openrouter.ai/api/v1");
    assert_eq!(added.auth, ai::AuthMethod::Stored);
    assert_eq!(added.credential, "openrouter-main", "the generated internal id");
    let notices = ai_notices(&m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("provider OpenRouter added")),
        "the add is announced: {notices:?}"
    );
    let state_text =
        std::fs::read_to_string(home.config_dir().join("state.toml")).unwrap();
    assert!(
        state_text.contains("credential = \"openrouter-main\""),
        "the definition persisted through manage: {state_text}"
    );
    press(&mut m, KeyCode::Char('y'));
    assert!(m.ai.form.is_none(), "the page closed on the store");
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    let envelope = store
        .get_credential("openrouter-main")
        .expect("the key stored from the setup page resolves");
    assert_eq!(envelope.secret().as_str(), "sk-preset-page-1");
    assert_eq!(envelope.origin(), "https://openrouter.ai:443");
}

#[test]
fn ollama_preset_setup_page_is_url_first_and_keyless() {
    // The Ollama profile (Jojo, 2026-12-11): its
    // setup page leads with the Base URL row —
    // prefilled with the local default — and
    // carries NO key row: Ollama has no key, its
    // auth starts at None, and the confirm creates
    // the provider keyless (no credential id, no
    // consent prompt, no credential form).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_credential_home(
        "ollama-preset-setup",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter); // the preset menu
    press(&mut m, KeyCode::Down); // the Ollama row
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the Ollama setup page opened");
    assert!(
        !m.ai.providers.iter().any(|p| p.name == "Ollama"),
        "nothing is created before the page confirms"
    );
    set_viewport(&mut m, 80, 24, 0);
    let _ = draw_text(&mut m, 80, 24);
    let fields: Vec<FormField> = m.ai.form_hits.iter().map(|(_, f)| *f).collect();
    assert_eq!(
        fields,
        vec![FormField::BaseUrl, FormField::Auth],
        "the page is the URL row and Auth — no key row"
    );
    let form = m.ai.form.as_ref().unwrap();
    assert_eq!(form.auth, ai::AuthMethod::None, "the profile starts keyless");
    // Replace the prefilled default with a typed
    // endpoint: End, clear, retype.
    press(&mut m, KeyCode::End);
    for _ in 0.."http://localhost:11434/v1".len() {
        press(&mut m, KeyCode::Backspace);
    }
    for c in "http://127.0.0.1:11434/v1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter); // URL row → Auth
    press(&mut m, KeyCode::Enter); // Auth confirms
    assert!(
        m.ai.form.is_none(),
        "the page closed on confirm — no consent prompt, no key store"
    );
    assert!(
        m.ai.credential_form.is_none(),
        "no credential form for a keyless profile"
    );
    let added = m
        .ai
        .providers
        .iter()
        .find(|p| p.name == "Ollama")
        .expect("the Ollama provider was created at confirm");
    assert_eq!(
        added.base_url, "http://127.0.0.1:11434/v1",
        "the typed URL won over the preset default"
    );
    assert_eq!(added.auth, ai::AuthMethod::None);
    assert!(added.credential.is_empty(), "no credential id for a keyless provider");
    assert!(added.api_key_env.is_empty());
}

#[test]
fn ollama_provider_edit_shows_base_url_and_writes_a_changed_url() {
    // A provider matching the Ollama preset gets
    // the preset edit PLUS its Base URL row: the
    // endpoint is the user's own, so it stays
    // fixable after setup, and the confirm writes
    // a changed URL through the edit (a fixed
    // preset's confirm never touches its endpoint).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("ollama-preset-edit");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    home.write_ai_toml(
        "[[providers]]\nname = \"Ollama\"\nbase_url = \"http://localhost:11434/v1\"\nauth = \"none\"\nmodel = \"llama3.2\"\n",
    );
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    set_viewport(&mut m, 80, 24, 0);
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the edit view opened");
    let _ = draw_text(&mut m, 80, 24);
    let fields: Vec<FormField> = m.ai.form_hits.iter().map(|(_, f)| *f).collect();
    assert_eq!(
        fields,
        vec![FormField::BaseUrl, FormField::Auth],
        "the Ollama edit is the URL row and Auth"
    );
    press(&mut m, KeyCode::End);
    for _ in 0.."http://localhost:11434/v1".len() {
        press(&mut m, KeyCode::Backspace);
    }
    for c in "http://192.168.1.20:11434/v1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter); // URL row → Auth
    press(&mut m, KeyCode::Enter); // Auth confirms
    assert!(m.ai.form.is_none(), "the edit closed on confirm");
    let edited = m
        .ai
        .providers
        .iter()
        .find(|p| p.name == "Ollama")
        .expect("the provider is still there");
    assert_eq!(edited.base_url, "http://192.168.1.20:11434/v1");
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(
        text.contains("http://192.168.1.20:11434/v1"),
        "the new endpoint persisted: {text}"
    );
}

#[test]
fn a6gc_setup_page_consent_declined_stores_no_key_and_keeps_the_provider() {
    // The create-then-store order's consent
    // consequence, pinned (follow-up 5): the
    // provider IS created at confirm; a non-'y'
    // answer at the in-page consent prompt
    // stores NO key and does not roll the
    // provider back — it stays configured but
    // unauthenticated, stated in the form.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_credential_home(
        "a6gc-setup-consent-no",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Enter); // the OpenRouter preset row
    for c in "sk-declined-1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Enter);
    let form = m.ai.form.as_ref().expect("the setup page is open");
    assert!(form.consent_prompt, "consent armed");
    press(&mut m, KeyCode::Char('x'));
    let form = m
        .ai
        .form
        .as_ref()
        .expect("the page stays open after the stand-down");
    assert!(!form.consent_prompt);
    assert!(
        form.error
            .as_deref()
            .is_some_and(|e| e.contains("not approved — the key was not stored")),
        "the stand-down is stated: {:?}",
        form.error
    );
    assert!(
        m.ai.providers.iter().any(|p| p.name == "OpenRouter"),
        "the provider was created and is NOT rolled back"
    );
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            store.get_credential("openrouter-main"),
            Err(ai::CredentialError::Absent)
        ),
        "no key was stored without consent"
    );
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_empty_key_confirm_creates_an_unauthenticated_provider_in_both_setup_flows() {
    // An empty key row is not an error in either
    // setup flow (follow-up 5): the provider is
    // created unauthenticated, no credential form
    // opens, and the store stays empty — the
    // provider-driven re-prompt on selection is
    // the fallback that remains.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    // Preset setup page, key left empty.
    let (home, mut m) = a6g_credential_home(
        "a6gc-empty-key-preset",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Enter); // key row → Auth
    press(&mut m, KeyCode::Enter); // confirm with an empty key
    assert!(m.ai.form.is_none(), "the preset setup confirmed");
    assert!(m.ai.credential_form.is_none(), "no key entry opened");
    assert!(
        m.ai.providers.iter().any(|p| p.name == "OpenRouter"),
        "the preset provider was created unauthenticated"
    );
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    assert!(matches!(
        store.get_credential("openrouter-main"),
        Err(ai::CredentialError::Absent)
    ));
    press(&mut m, KeyCode::Esc);
    // Custom form, key left empty.
    let (home, mut m) = a6g_credential_home(
        "a6gc-empty-key-custom",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    for c in "Vault".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Tab);
    for c in "http://127.0.0.1:9/v1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_none(), "the custom add confirmed");
    assert!(m.ai.credential_form.is_none(), "no key entry opened");
    assert!(
        m.ai.providers.iter().any(|p| p.name == "Vault"),
        "the custom provider was created unauthenticated"
    );
    let store = gev_ai::gevcard::installed_store(&home.ai_toml_path())
        .unwrap()
        .unwrap();
    assert!(matches!(
        store.get_credential("vault-main"),
        Err(ai::CredentialError::Absent)
    ));
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_add_form_env_order_places_the_env_row_after_auth() {
    // Follow-up 5's field order under Env: the
    // key row is gone, and the env-name row —
    // Auth's dependent field — sits AFTER Auth:
    // exactly [Name, BaseUrl, Auth, Env].
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m) = a6g_credential_home(
        "a6gc-add-env-order",
        "[[providers]]\nname = \"First\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"f/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the add form opened");
    // Walk to Auth (Name → Base URL → API key →
    // Auth) and cycle Stored → Env.
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Tab);
    press(&mut m, KeyCode::Right);
    set_viewport(&mut m, 80, 24, 0);
    let _ = draw_text(&mut m, 80, 24);
    let fields: Vec<FormField> = m.ai.form_hits.iter().map(|(_, f)| *f).collect();
    assert_eq!(
        fields,
        vec![
            FormField::Name,
            FormField::BaseUrl,
            FormField::Auth,
            FormField::Env
        ],
        "under Env the rows are Name, Base URL, Auth, then the env row"
    );
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_preset_provider_edit_shows_only_key_rows_and_auth() {
    // The minimal edit view (Jojo's sketch): a
    // provider matching a preset — here by name,
    // with a non-preset endpoint — shows ONLY the
    // key rows and Auth. No Name, no Base URL, no
    // Model. And its confirm never rewrites the
    // name/endpoint: cycling Auth away and back
    // and confirming leaves ai.toml's entry
    // carrying the original endpoint.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("a6gc-preset-edit");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(
        &home.config_dir(),
    )
    .unwrap();
    home.write_ai_toml(
        "[[providers]]\nname = \"OpenRouter\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"openrouter-main\"\nmodel = \"f/1\"\n\n[gevcard]\nstorage = \"file\"\n",
    );
    let envelope =
        ai::CredentialEnvelope::new("http://127.0.0.1:9", "sk-preset-0001").unwrap();
    let setup = gev_ai::manage::setup_credential(
        &home.ai_toml_path(),
        gev_ai::gevcard::PlaintextConsent::Approved,
        "openrouter-main",
        &envelope,
    )
    .unwrap();
    assert!(matches!(
        setup,
        gev_ai::gevcard::SetupOutcome::Complete { .. }
    ));
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(m.ai.credential_form.is_none(), "the key is present: no prompt");
    set_viewport(&mut m, 80, 24, 0);
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the edit view opened");
    let _ = draw_text(&mut m, 80, 24);
    let fields: Vec<FormField> = m.ai.form_hits.iter().map(|(_, f)| *f).collect();
    assert_eq!(
        fields,
        vec![FormField::ReplaceKey, FormField::DeleteKey, FormField::Auth],
        "the preset edit is key rows + Auth only"
    );
    let lines = draw_text(&mut m, 80, 24);
    assert!(
        lines.iter().any(|l| l.contains("API KEY:")),
        "the key rows sit under their header: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("Base URL")),
        "no endpoint row is shown: {lines:?}"
    );
    press(&mut m, KeyCode::Esc);
}

#[test]
fn a6gc_no_provider_chip_shows_dash_and_model_dropdown_refuses() {
    // No provider set up: the chip's model
    // segment is "-/-", and the model dropdown
    // does not open — it says a provider comes
    // first. (The fixture empties the provider
    // list directly: a real load always yields
    // at least the default, so this state is the
    // panel's own "nothing detected" case.)
    let mut m = two_root_model();
    open_ai(&mut m, "http://127.0.0.1:9");
    m.ai.providers.clear();
    set_viewport(&mut m, 80, 24, 0);
    let lines = draw_text(&mut m, 80, 24);
    assert!(
        lines.iter().any(|l| l.contains("-/-")),
        "the chip shows -/- for the model segment: {lines:?}"
    );
    m.ai_toggle_model_dropdown();
    assert!(m.ai.dropdown.is_none(), "no model dropdown without a provider");
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("no provider is set up yet")),
        "the refusal is stated: {:?}",
        ai_notices(&m)
    );
}

#[test]
fn a6gc_manual_model_entry_saves_a_typed_model_when_discovery_failed() {
    // Discovery failed (the cache holds the
    // error): the model list offers the current
    // model and "type a model name…"; the typed
    // name saves through the per-provider
    // persistence, exactly as a pick does.
    let mut m = two_root_model();
    open_ai(&mut m, "http://127.0.0.1:9");
    m.ai.models_cache.push((
        "stub".to_string(),
        Err("HTTP 500: boom".to_string()),
    ));
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Tab);
    assert_eq!(
        m.dropdown_items(),
        vec![DropItem::CurrentModel, DropItem::ManualModel]
    );
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.model_entry.is_some(), "the manual entry opened");
    // Replace the prefilled current model.
    press(&mut m, KeyCode::End);
    for _ in 0..20 {
        press(&mut m, KeyCode::Backspace);
    }
    for c in "typed/model-1".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.model_entry.is_none(), "the entry closed on confirm");
    assert_eq!(
        m.state_ai.model_for("stub"),
        Some("typed/model-1"),
        "the typed model persisted per provider"
    );
    assert_eq!(
        m.ai.session.config().map(|c| c.model.as_str()),
        Some("typed/model-1"),
        "the effective config follows"
    );
}

#[test]
fn a6gc_setup_flow_opens_the_model_dropdown_after_the_key_stores() {
    // The setup flow's landing (follow-up 4):
    // after a successful store in setup flow, the
    // MODEL dropdown — not the provider list — is
    // what reopens, its models discovered from
    // the stub.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_credential_home(
        "a6gc-setup-lands-models",
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://127.0.0.1:9/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n",
    );
    let _ = home;
    // Panel opened on Vault (stored, absent): the
    // prompt is up. Store a key.
    assert!(m.ai.credential_form.is_some(), "the setup prompt opened at select");
    for c in "sk-landing-0001".chars() {
        press(&mut m, KeyCode::Char(c));
    }
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('y')); // plaintext consent
    assert!(m.ai.credential_form.is_none(), "the key stored");
    let dropdown = m.ai.dropdown.as_ref().expect("a dropdown reopened");
    assert_eq!(
        dropdown.mode,
        crate::app::ai_panel::DropMode::Models,
        "setup lands in the model dropdown"
    );
    press(&mut m, KeyCode::Esc);
}
