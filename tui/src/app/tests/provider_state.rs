use super::super::ai_panel::AiEntry;
use super::*;
use std::sync::Arc;

#[test]
fn ai_open_without_a_key_opens_with_the_setup_notice() {
    // A temp HOME whose ai.toml names an env var
    // that is not set: `a` opens the panel anyway —
    // the provider switcher must stay reachable —
    // with the setup notice inside it, and sending
    // is what refuses.
    let dir = std::env::temp_dir().join(format!("gev-ai-nokey-{}", std::process::id()));
    let cfg_dir = dir.join(".config").join("gev");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(
        cfg_dir.join("ai.toml"),
        "api_key_env = \"GEV_TEST_KEY_NEVER_SET\"\n",
    )
    .unwrap();
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let home_env = EnvRestore::set("HOME", dir.as_os_str());
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    assert!(m.ai.open, "the panel opens");
    let notices: Vec<&str> = m
        .ai
        .entries
        .iter()
        .filter_map(|e| match e {
            AiEntry::Notice(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    // A6g completion: the setup notice is joined
    // by the conversion offer (an Env provider
    // whose variable is missing is offered Stored
    // — an explicit choice, never a prompt).
    assert_eq!(notices.len(), 2, "setup notice + conversion offer: {notices:?}");
    assert!(
        notices[1].contains("switch this provider to a stored key"),
        "the second notice is the conversion offer: {}",
        notices[1]
    );
    assert!(
        notices[0].contains("GEV_TEST_KEY_NEVER_SET"),
        "the notice names the env var: {}",
        notices[0]
    );
    assert!(
        notices[0].contains("ai.toml"),
        "the notice names the config file: {}",
        notices[0]
    );
    // Enter (a send attempt) refuses: nothing
    // streams, no history is recorded, and the
    // refusal lands as another notice.
    press(&mut m, KeyCode::Enter);
    assert!(!m.ai.streaming(), "nothing was sent");
    assert!(m.ai.session.history().is_empty(), "no question recorded");
    assert_eq!(
        m.ai
            .entries
            .iter()
            .filter(|e| matches!(e, AiEntry::Notice(_)))
            .count(),
        3,
        "the send refusal follows the setup notice and the conversion offer"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a6d_stored_provider_opens_with_the_store_notice_and_send_refuses() {
    // A6d: a `stored` provider's key comes from the
    // gevcard credential store. The panel opens (the
    // switcher stays reachable), the setup notice
    // names the credential and the store — never an
    // env var — and sending refuses as
    // store-unavailable: the question never goes
    // out keyless.
    //
    // Fixture note (A6g completion follow-up 2):
    // the store here is GENUINELY unavailable —
    // the [gevcard] policy names a bogus storage
    // value, a policy error. The original fixture
    // had no [gevcard] table at all; that state is
    // `auto` with no backend chosen yet, which the
    // completion flow treats as not-yet-set-up
    // (nothing has ever been stored) and answers
    // with the automatic key prompt, so it no
    // longer characterizes an unavailable store.
    let dir = std::env::temp_dir().join(format!("gev-ai-stored-{}", std::process::id()));
    let cfg_dir = dir.join(".config").join("gev");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(
        cfg_dir.join("ai.toml"),
        "[[providers]]\nname = \"Vault\"\nbase_url = \"https://vault.example/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"v/1\"\n\n[gevcard]\nstorage = \"bogus\"\n",
    )
    .unwrap();
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let home_env = EnvRestore::set("HOME", dir.as_os_str());
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    assert!(m.ai.open, "the panel opens");
    let notices: Vec<String> =
        m.ai.entries
            .iter()
            .filter_map(|e| match e {
                AiEntry::Notice(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
    // A6g completion: the setup notice is joined
    // by the provider-driven check's own report —
    // the store class named as itself, and (the
    // point of the class split) NO key prompt
    // opened for it. The bogus policy is surfaced
    // first, at store installation.
    assert_eq!(
        notices.len(),
        3,
        "policy error + setup notice + store-class report: {notices:?}"
    );
    assert!(
        notices[0].contains("ai.toml"),
        "the policy error is surfaced at open: {}",
        notices[0]
    );
    assert!(
        notices[2].contains("the credential store isn't available"),
        "the store class is reported distinctly: {}",
        notices[2]
    );
    assert!(
        notices[1].contains("vault-main"),
        "the notice names the credential reference: {}",
        notices[1]
    );
    assert!(
        notices[1].contains("gevcard credential store"),
        "the notice names the store: {}",
        notices[1]
    );
    assert!(
        !notices[1].contains("in your shell"),
        "a stored provider is never told to set an env var: {}",
        notices[1]
    );
    assert!(
        m.ai.credential_form.is_none(),
        "a genuinely unavailable store never prompts for a key"
    );
    // Enter refuses with the store wording: nothing
    // streams, no history is recorded.
    press(&mut m, KeyCode::Enter);
    assert!(!m.ai.streaming(), "nothing was sent");
    assert!(m.ai.session.history().is_empty(), "no question recorded");
    let notices: Vec<String> =
        m.ai.entries
            .iter()
            .filter_map(|e| match e {
                AiEntry::Notice(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
    assert_eq!(
        notices.len(),
        4,
        "the refusal follows the three open notices: {notices:?}"
    );
    assert!(
        notices[3].contains("stored credential (vault-main)"),
        "the refusal names the stored credential: {}",
        notices[3]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a6d_rejected_provider_is_surfaced_at_open() {
    // A6d: an entry with an explicitly invalid auth
    // value is rejected by the loader and the
    // rejection is a notice in the panel — the
    // provider never just silently vanishes from
    // the switcher, and no method is derived for it.
    let dir = std::env::temp_dir().join(format!("gev-ai-badauth-{}", std::process::id()));
    let cfg_dir = dir.join(".config").join("gev");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(
        cfg_dir.join("ai.toml"),
        "[[providers]]\nname = \"Broken\"\nbase_url = \"https://broken.example/v1\"\nauth = \"bogus\"\nmodel = \"b/1\"\n[[providers]]\nname = \"Local\"\nbase_url = \"http://localhost:11434/v1\"\napi_key_env = \"\"\nmodel = \"l/1\"\n",
    )
    .unwrap();
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let home_env = EnvRestore::set("HOME", dir.as_os_str());
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    assert!(m.ai.open, "the panel opens");
    assert_eq!(
        m.ai.providers.len(),
        1,
        "only the valid provider loads: {:?}",
        m.ai.providers
    );
    assert_eq!(m.ai.providers[0].name, "Local");
    let notices: Vec<String> =
        m.ai.entries
            .iter()
            .filter_map(|e| match e {
                AiEntry::Notice(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
    assert_eq!(notices.len(), 1, "one rejection notice: {notices:?}");
    assert!(
        notices[0].contains("provider \"Broken\""),
        "the notice names the rejected provider: {}",
        notices[0]
    );
    assert!(
        notices[0].contains("unrecognized auth value \"bogus\""),
        "the notice names the bad value: {}",
        notices[0]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------
// The rejected-selected-provider line: first the
// pre-A6e characterization (4906606, Jojo's
// verification requirement), then the A6d
// follow-up correction (Jojo's order).
//
// As characterized against the unmodified
// implementation: when the EXPLICITLY SELECTED
// provider was the one the loader rejected for an
// invalid authentication definition, resolution
// fell through (state pick → config selector →
// first entry → built-in default) and the panel
// applied the substitute — in scenario A a send
// actually transmitted to the substitute's
// endpoint; in scenario C the substitute was the
// built-in OpenRouter default, an endpoint in no
// user configuration. Only the rejection was
// noticed; the substitution never was.
//
// The correction (engine-level, in
// `AiProviders::resolve` + `Session::send`): a
// rejected explicit selection BLOCKS — no
// fall-through, no transmission to any endpoint —
// until the definition is repaired or the user
// explicitly selects another provider. A selection
// absent for any other reason (deleted, renamed)
// keeps the fallthrough and gains a substitution
// notice. The tests below pin the corrected
// behavior; each records the original observation
// it replaces.
// ------------------------------------------------

#[test]
fn a6d_fix_rejected_state_pick_blocks_the_send_and_a_switch_lifts_it() {
    // Scenario A, flipped. The state pick names
    // "Broken"; Broken's entry carries an
    // unrecognized `auth` value and is rejected at
    // load. As characterized, "Local" became active
    // and a send transmitted to Local's endpoint
    // (the recording stub received it, carrying
    // Local's model). Now the session's config is
    // the blocked stand-in — it names Broken and
    // targets nothing — the send refuses in the
    // engine, and the stub receives NOTHING. The
    // block lifts when the user explicitly switches
    // to Local in the dropdown; only then does a
    // send go out, to the provider just chosen.
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Chosen answer."])]);
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let text = format!(
        "[[providers]]\nname = \"Broken\"\nbase_url = \"https://broken.example/v1\"\nauth = \"bogus\"\nmodel = \"b/1\"\n\
         [[providers]]\nname = \"Local\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"l/1\"\n"
    );
    let state = gev_ai::aistate::AiSlice {
        provider: Some("Broken".to_string()),
        ..gev_ai::aistate::AiSlice::default()
    };
    let (_home, mut m) = a6a_open_panel("fix-pick", Some(&text), &state);
    // The rejected entry never loads; Local is the
    // whole working list (a display matter — the
    // transmission invariant is the config's).
    assert_eq!(m.ai.providers.len(), 1, "{:?}", m.ai.providers);
    assert_eq!(m.ai.providers[0].name, "Local");
    assert_eq!(m.ai.active_provider, 0);
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Broken");
    assert_eq!(cfg.base_url, "", "the blocked config targets nothing");
    let block = cfg
        .selection_block
        .as_ref()
        .expect("the resolution carries the block");
    assert_eq!(block.provider_name, "Broken");
    assert!(
        block.reason.contains("unrecognized auth value \"bogus\""),
        "the block names the cause: {}",
        block.reason
    );
    // Two notices: the rejection itself, then the
    // block. Nothing names a substitute as active.
    let notices = ai_notices(&m);
    assert_eq!(notices.len(), 2, "rejection + block: {notices:?}");
    assert!(
        notices[0].contains("provider \"Broken\"") && notices[0].contains("the entry was ignored"),
        "the rejection is noticed: {}",
        notices[0]
    );
    assert!(
        notices[1].contains("sending is blocked") && notices[1].contains("\"Broken\""),
        "the block is noticed: {}",
        notices[1]
    );
    assert!(
        !notices.iter().any(|n| n.contains("is active instead")),
        "no substitution is presented as active: {notices:?}"
    );
    // The stale pick is untouched by the open.
    assert_eq!(m.state_ai.provider.as_deref(), Some("Broken"));
    // A send refuses — and nothing reaches the stub
    // at the substitute's endpoint.
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    {
        let bodies = lock_unpoisoned(&bodies);
        assert_eq!(bodies.len(), 0, "no request left the machine");
    }
    assert!(ai_answers(&m).is_empty(), "no answer arrived");
    assert!(
        m.ai.session.history_is_empty(),
        "a refused send records no turn"
    );
    let notices = ai_notices(&m);
    assert_eq!(notices.len(), 3, "the refusal is noticed too: {notices:?}");
    assert!(
        notices[2].contains("sending is blocked") && notices[2].contains("\"Broken\""),
        "the refusal names the cause: {}",
        notices[2]
    );
    // Lift (b): the user explicitly switches to
    // Local in the dropdown. (The model cache is
    // pre-seeded so opening the switcher does not
    // fire a /models fetch at the stub.)
    m.ai.models_cache
        .push(("Local".to_string(), Ok(Vec::new())));
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(m.ai.dropdown.is_some(), "the switcher opens while blocked");
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.state_ai.provider.as_deref(), Some("Local"));
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Local");
    assert_eq!(cfg.base_url, url);
    assert!(cfg.selection_block.is_none(), "the switch lifted the block");
    // The switcher stays open on the provider's row
    // after a switch; close it before asking.
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.dropdown.is_none());
    // Now the send goes out — to Local, the provider
    // the user just explicitly selected.
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    {
        let bodies = lock_unpoisoned(&bodies);
        assert_eq!(bodies.len(), 1, "exactly one request left the machine");
        let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
        assert_eq!(body["model"], "l/1", "the chosen provider's model was used");
    }
    assert_eq!(ai_answers(&m), vec!["Chosen answer.".to_string()]);
}

const A7F2_ALPHA_TOML: &str = "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n";

const A7F2_TWIN_STATE_ENTRY: &str = "\n[[ai_providers]]\nname = \"Twin\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"twin/m\"\n";

const A7F2_TWIN_BLOCK: &str = "\n[[ai_blocked]]\nname = \"Twin\"\nreason = \"provider \\\"Twin\\\" was removed\"\n";

/// A7f.2, W1 shape (a): the selected provider was
/// STATE-defined; process B removes it (definition
/// deleted, block recorded) after this process
/// attached. At re-open the reconcile adopts B's
/// state: Twin is not resurrected in the provider
/// list, resolution returns the blocked stand-in,
/// and a later flush writes none of it back.
#[test]
fn a7f2_reopen_adopts_a_state_defined_providers_removal_and_block() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m, state_path) = a7f2_panel(
        "a7f2-w1-state",
        A7F2_ALPHA_TOML,
        &format!("ai_provider = \"Twin\"\n{A7F2_TWIN_STATE_ENTRY}"),
    );
    assert_eq!(m.state_ai.providers.len(), 1, "attach-time slice holds Twin");
    // Process B removes Twin: definition deleted,
    // block recorded; the pick still names it.
    std::fs::write(
        &state_path,
        format!("ai_provider = \"Twin\"\n{A7F2_TWIN_BLOCK}"),
    )
    .unwrap();
    m.open_ai_panel();
    assert!(m.ai.open, "the panel opened");
    assert!(
        !m.ai.providers.iter().any(|p| p.name == "Twin"),
        "the removed provider is not resurrected in the list: {:?}",
        m.ai.providers.iter().map(|p| &p.name).collect::<Vec<_>>()
    );
    assert!(
        m.state_ai.providers.is_empty(),
        "the working slice adopted the removal"
    );
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Twin");
    assert!(
        cfg.selection_block.is_some(),
        "resolution is the blocked stand-in, not the removed provider"
    );
    assert!(cfg.base_url.is_empty(), "the stand-in has no endpoint");
    // Nothing is written back: the exit flush
    // derives no providers op from the adopted
    // slice, so B's file stands byte-for-byte in
    // the respects that matter.
    m.flush_state_on_exit();
    let text = std::fs::read_to_string(&state_path).unwrap();
    assert!(
        !text.contains("[[ai_providers]]"),
        "the removal was not written back:\n{text}"
    );
    assert!(text.contains("[[ai_blocked]]"), "the block stands:\n{text}");
}

/// A7f.2, W1 shape (b): the selected provider was
/// FILE-defined with a state twin; process B
/// removes the file definition and records the
/// block (the state definition stands — the
/// NameVacated shape). This process's stale slice
/// holds the twin with NO block, so without the
/// reconcile the twin would resolve unblocked —
/// the promoted-twin scenario. At re-open the
/// adopted block makes resolution the stand-in.
#[test]
fn a7f2_reopen_adopts_the_block_on_a_promoted_twin() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let twin_toml = format!(
        "{A7F2_ALPHA_TOML}\n[[providers]]\nname = \"Twin\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"twin/m\"\n"
    );
    let (home, mut m, state_path) = a7f2_panel(
        "a7f2-w1-twin",
        &twin_toml,
        &format!("ai_provider = \"Twin\"\n{A7F2_TWIN_STATE_ENTRY}"),
    );
    assert!(
        m.state_ai.blocked.is_empty(),
        "the attach-time slice has no block — that is the window"
    );
    // Process B removes Twin's file definition and
    // records the block in state; the state twin
    // definition stands.
    home.write_ai_toml(A7F2_ALPHA_TOML);
    std::fs::write(
        &state_path,
        format!("ai_provider = \"Twin\"\n{A7F2_TWIN_STATE_ENTRY}{A7F2_TWIN_BLOCK}"),
    )
    .unwrap();
    m.open_ai_panel();
    assert!(
        m.ai.providers.iter().any(|p| p.name == "Twin"),
        "the state twin still stands in the list"
    );
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Twin");
    assert!(
        cfg.selection_block.is_some(),
        "the twin resolves BLOCKED under the adopted block, not unblocked"
    );
    assert!(cfg.base_url.is_empty(), "the stand-in has no endpoint");
    assert_eq!(m.state_ai.blocked.len(), 1, "the block was adopted");
}

/// A7f.2 intent preservation: A's unlanded pick
/// and model override (authored in memory, never
/// flushed) survive the open-time reload, win
/// their fields against B's on-disk values, and
/// land afterwards through the ordinary flush —
/// while B's own landed change (a new fallback
/// provider) is adopted and never clobbered.
#[test]
fn a7f2_reopen_preserves_unlanded_intent_and_adopts_foreign_changes() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let alpha_beta_toml = format!(
        "{A7F2_ALPHA_TOML}\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"b/1\"\n"
    );
    let (_home, mut m, state_path) = a7f2_panel(
        "a7f2-intent",
        &alpha_beta_toml,
        "ai_provider = \"Alpha\"\n",
    );
    // A's unlanded intent: a pick and a model
    // override, authored in memory only.
    m.state_ai.provider = Some("Beta".to_string());
    m.state_ai.set_model("Beta", "beta/model-x");
    // B lands its own change: a fallback provider
    // in state; its on-disk pick stays Alpha.
    std::fs::write(
        &state_path,
        "ai_provider = \"Alpha\"\n\n[[ai_providers]]\nname = \"Gamma\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"g/1\"\n",
    )
    .unwrap();
    m.open_ai_panel();
    // Intent re-applied over the adopted slice;
    // B's provider adopted alongside.
    assert_eq!(
        m.state_ai.provider.as_deref(),
        Some("Beta"),
        "the unlanded pick wins its field"
    );
    assert_eq!(m.state_ai.model_for("Beta"), Some("beta/model-x"));
    assert!(
        m.state_ai.providers.iter().any(|p| p.name == "Gamma"),
        "B's fallback provider was adopted"
    );
    // Resolution consumed the reconciled slice.
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Beta");
    assert_eq!(cfg.model, "beta/model-x");
    // The intent lands through the ordinary
    // machinery, against the adopted basis, and
    // B's provider is not clobbered by the landing.
    m.flush_state_on_exit();
    let text = std::fs::read_to_string(&state_path).unwrap();
    assert!(text.contains("ai_provider = \"Beta\""), "{text}");
    assert!(text.contains("beta/model-x"), "{text}");
    assert!(
        text.contains("\"Gamma\""),
        "B's provider survives A's landing:\n{text}"
    );
}

/// A7f.2 safeguards S1/S2 at the reconcile: A's
/// unlanded intent names Twin (pick + model
/// override); B has since REMOVED Twin and
/// recorded the block. The reconcile must not
/// restore Twin's definition (adoption is the
/// only source of definitions) and must not
/// recreate Twin's model override; the re-applied
/// pick is safe because the adopted block makes
/// resolution the blocked stand-in — and nothing
/// of Twin's definition or override is written
/// back by the exit flush.
#[test]
fn a7f2_reopen_filters_intent_against_fresh_removals_and_blocks() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m, state_path) = a7f2_panel(
        "a7f2-filters",
        A7F2_ALPHA_TOML,
        &format!("ai_provider = \"Alpha\"\n{A7F2_TWIN_STATE_ENTRY}"),
    );
    // A's unlanded intent names Twin.
    m.state_ai.provider = Some("Twin".to_string());
    m.state_ai.set_model("Twin", "twin/m-x");
    // B removes Twin (definition gone) and records
    // the block; B's landed pick is Alpha.
    std::fs::write(
        &state_path,
        format!("ai_provider = \"Alpha\"\n{A7F2_TWIN_BLOCK}"),
    )
    .unwrap();
    m.open_ai_panel();
    assert!(
        m.state_ai.providers.is_empty(),
        "S1: Twin's definition was not restored"
    );
    assert_eq!(m.state_ai.blocked.len(), 1, "the fresh block was adopted");
    assert_eq!(
        m.state_ai.model_for("Twin"),
        None,
        "S2: no model override recreated for the removed provider"
    );
    // The pick intent stands, but under the
    // adopted block it resolves to the stand-in —
    // it cannot resurrect or un-block Twin.
    assert_eq!(m.state_ai.provider.as_deref(), Some("Twin"));
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Twin");
    assert!(cfg.selection_block.is_some(), "the pick resolves blocked");
    assert!(cfg.base_url.is_empty());
    // The exit flush lands only the pick; no
    // definition, no override, block intact.
    m.flush_state_on_exit();
    let text = std::fs::read_to_string(&state_path).unwrap();
    assert!(!text.contains("[[ai_providers]]"), "no definition restored:\n{text}");
    assert!(!text.contains("twin/m-x"), "no override recreated:\n{text}");
    assert!(text.contains("[[ai_blocked]]"), "the block stands:\n{text}");
}

/// A7f.2 safeguard S3: the state file becomes
/// unreadable-as-TOML between attach and open.
/// The open fails closed: the failure is announced
/// in the transcript, the session's config is the
/// blocked stand-in (no stale resolution sends),
/// and the failure is not sticky — repairing the
/// file and re-opening resolves normally.
#[test]
fn a7f2_reopen_fails_closed_when_the_state_file_cannot_be_read_reliably() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m, state_path) = a7f2_panel(
        "a7f2-fail-closed",
        A7F2_ALPHA_TOML,
        "ai_provider = \"Alpha\"\n",
    );
    // B (or an accident) corrupts the state file.
    std::fs::write(&state_path, "not [valid toml").unwrap();
    m.open_ai_panel();
    assert!(m.ai.open, "the panel still opens — the switcher stays reachable");
    assert!(
        m.ai.state_unreliable.is_some(),
        "the failure is recorded on the panel"
    );
    let notices = ai_notices(&m);
    assert!(
        notices.iter().any(|n| n.contains("could not be re-read reliably")),
        "the failure is announced, not silent: {notices:?}"
    );
    let cfg = m.ai.session.config().expect("a config is applied");
    assert!(
        cfg.selection_block.is_some(),
        "the only config is the blocked stand-in — no stale send is possible"
    );
    assert!(cfg.base_url.is_empty(), "the stand-in has no endpoint");
    // Not sticky: repair the file, re-open, and
    // resolution is the real provider again.
    std::fs::write(&state_path, "ai_provider = \"Alpha\"\n").unwrap();
    m.open_ai_panel();
    assert!(m.ai.state_unreliable.is_none(), "a successful read clears the failure");
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Alpha");
    assert!(cfg.selection_block.is_none(), "the real provider resolves again");
}

/// A7f.2: a state file ABSENT at open is not a
/// reliability failure — the empty slice is the
/// truth (the checked read's NotFound case), the
/// open proceeds, and resolution falls back to
/// the ai.toml provider with no failure notice.
#[test]
fn a7f2_reopen_treats_an_absent_state_file_as_empty_not_unreliable() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m, state_path) = a7f2_panel(
        "a7f2-absent",
        A7F2_ALPHA_TOML,
        "ai_provider = \"Alpha\"\n",
    );
    std::fs::remove_file(&state_path).unwrap();
    m.open_ai_panel();
    assert!(m.ai.state_unreliable.is_none(), "absence is not a failure");
    let notices = ai_notices(&m);
    assert!(
        !notices.iter().any(|n| n.contains("could not be re-read")),
        "no failure is announced: {notices:?}"
    );
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Alpha");
    assert!(cfg.selection_block.is_none());
}

/// A7f.2 no-op case: nothing changed on disk
/// between attach and open — the reconcile adopts
/// exactly what the panel already held, writes
/// nothing, and the open behaves as before.
#[test]
fn a7f2_reopen_with_no_disk_change_is_a_no_op() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let alpha_beta_toml = format!(
        "{A7F2_ALPHA_TOML}\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"b/1\"\n"
    );
    let (_home, mut m, state_path) =
        a7f2_panel("a7f2-noop", &alpha_beta_toml, "ai_provider = \"Beta\"\n");
    let before = std::fs::read_to_string(&state_path).unwrap();
    let held = m.state_ai.clone();
    m.open_ai_panel();
    assert_eq!(m.state_ai, held, "the held slice is unchanged");
    assert_eq!(
        m.state_ai_known.as_ref(),
        Some(&held),
        "known and working still agree"
    );
    assert_eq!(
        std::fs::read_to_string(&state_path).unwrap(),
        before,
        "the open wrote nothing"
    );
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Beta");
    assert!(cfg.selection_block.is_none());
}

/// Open the panel on Alpha in a staged home and
/// return everything a W2 case needs.
fn a8d_open_panel(
    tag: &str,
    url: &str,
) -> (ConfigHome, Model, std::path::PathBuf) {
    let (home, mut m, state_path) =
        a7f2_panel(tag, &a8d_toml(url), "ai_provider = \"Alpha\"\n");
    m.open_ai_panel();
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Alpha");
    assert_eq!(cfg.base_url, url);
    assert!(cfg.selection_block.is_none());
    (home, m, state_path)
}

/// The refusal assertions every changed case
/// shares: no dispatch, no recorded request, and
/// a notice naming the change.
fn a8d_assert_refused(
    m: &Model,
    bodies: &Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    wording: &str,
) {
    assert!(!m.ai.streaming(), "the refused send never dispatched");
    assert!(
        lock_unpoisoned(bodies).is_empty(),
        "zero requests reached the stub"
    );
    let notices = ai_notices(m);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("sending refused") && n.contains(wording)),
        "a notice names the change ({wording}): {notices:?}"
    );
}

#[test]
fn a8d_send_refuses_when_the_provider_was_removed_and_blocked() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unreachable"])]);
    let (home, mut m, state_path) = a8d_open_panel("a8d-removed", &url);
    // B removes Alpha (its definition leaves
    // ai.toml) and records the removal block.
    home.write_ai_toml(
        "[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"b/1\"\napi_key_env = \"\"\n",
    );
    std::fs::write(
        &state_path,
        "ai_provider = \"Alpha\"\n\n[[ai_blocked]]\nname = \"Alpha\"\nreason = \"provider \\\"Alpha\\\" was removed\"\n",
    )
    .unwrap();
    a8d_send(&mut m);
    a8d_assert_refused(&m, &bodies, "was removed or is now blocked");
    // The refusal leaves the panel in the
    // post-removal truth: the installed config is
    // now the blocked stand-in, not re-armed with
    // the stale resolution.
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Alpha");
    assert!(cfg.selection_block.is_some(), "the stand-in is installed");
    assert!(cfg.base_url.is_empty(), "the stand-in has no endpoint");
}

#[test]
fn a8d_send_refuses_when_the_selection_moved_to_another_provider() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unreachable"])]);
    let (_home, mut m, state_path) = a8d_open_panel("a8d-selection", &url);
    // B selects Beta instead.
    std::fs::write(&state_path, "ai_provider = \"Beta\"\n").unwrap();
    a8d_send(&mut m);
    a8d_assert_refused(&m, &bodies, "the selected provider changed");
}

#[test]
fn a8d_send_refuses_when_the_endpoint_path_changed() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unreachable"])]);
    let (home, mut m, _state_path) = a8d_open_panel("a8d-endpoint", &url);
    // B re-points Alpha: same origin, new path —
    // the full endpoint is compared, not the
    // origin alone.
    home.write_ai_toml(&a8d_toml(&format!("{url}/v2")));
    a8d_send(&mut m);
    a8d_assert_refused(&m, &bodies, "the endpoint for \"Alpha\" changed");
}

#[test]
fn a8d_send_refuses_when_the_auth_method_changed() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unreachable"])]);
    let (home, mut m, _state_path) = a8d_open_panel("a8d-auth", &url);
    home.write_ai_toml(&format!(
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\nmodel = \"a/1\"\nauth = \"env\"\napi_key_env = \"ALPHA_KEY\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"b/1\"\napi_key_env = \"\"\n"
    ));
    a8d_send(&mut m);
    a8d_assert_refused(&m, &bodies, "the authentication method for \"Alpha\" changed");
}

#[test]
fn a8d_send_refuses_when_the_credential_reference_changed() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unreachable"])]);
    // Alpha's auth is pinned to "none", so its key
    // reference (the env var name) can change
    // without the method changing with it.
    let (home, mut m, state_path) = a7f2_panel(
        "a8d-credential",
        &format!(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\nmodel = \"a/1\"\nauth = \"none\"\napi_key_env = \"\"\n"
        ),
        "ai_provider = \"Alpha\"\n",
    );
    let _ = &state_path;
    m.open_ai_panel();
    let cfg = m.ai.session.config().expect("a config is applied");
    assert_eq!(cfg.provider_name, "Alpha");
    home.write_ai_toml(&format!(
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\nmodel = \"a/1\"\nauth = \"none\"\napi_key_env = \"ALPHA_KEY\"\n"
    ));
    a8d_send(&mut m);
    a8d_assert_refused(&m, &bodies, "the credential reference for \"Alpha\" changed");
}

#[test]
fn a8d_send_refuses_when_the_model_changed() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unreachable"])]);
    let (home, mut m, _state_path) = a8d_open_panel("a8d-model", &url);
    home.write_ai_toml(&a8d_toml(&url).replace("model = \"a/1\"", "model = \"a/2\""));
    a8d_send(&mut m);
    a8d_assert_refused(&m, &bodies, "the model for \"Alpha\" changed");
}

#[test]
fn a8d_send_proceeds_when_only_an_unrelated_provider_changed() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Alpha answers."])]);
    let (home, mut m, _state_path) = a8d_open_panel("a8d-unrelated", &url);
    // B changes only Beta's model: the comparison
    // is field-scoped to the selected provider's
    // resolution, so Alpha's turn is unaffected.
    home.write_ai_toml(&a8d_toml(&url).replace("model = \"b/1\"", "model = \"b/2\""));
    a8d_send(&mut m);
    assert!(m.ai.streaming(), "the send dispatched normally");
    ai_wait_idle(&mut m);
    assert_eq!(lock_unpoisoned(&bodies).len(), 1, "exactly one request went out");
    assert_eq!(ai_answers(&m), vec!["Alpha answers.".to_string()]);
}

#[test]
fn a8d_send_proceeds_when_nothing_changed() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Alpha answers."])]);
    let (_home, mut m, _state_path) = a8d_open_panel("a8d-unchanged", &url);
    a8d_send(&mut m);
    assert!(m.ai.streaming(), "the gate passed and the send dispatched");
    ai_wait_idle(&mut m);
    assert_eq!(lock_unpoisoned(&bodies).len(), 1);
    assert_eq!(ai_answers(&m), vec!["Alpha answers.".to_string()]);
    let notices = ai_notices(&m);
    assert!(
        !notices.iter().any(|n| n.contains("sending refused")),
        "no freshness refusal on the unchanged path: {notices:?}"
    );
}

#[test]
fn a8d_send_fails_closed_when_the_state_file_becomes_unreadable() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["unreachable"])]);
    let (_home, mut m, state_path) = a8d_open_panel("a8d-unreadable", &url);
    // B (or an accident) corrupts the state file
    // while the panel is open.
    std::fs::write(&state_path, "not [valid toml").unwrap();
    a8d_send(&mut m);
    assert!(!m.ai.streaming(), "the send never dispatched");
    assert!(lock_unpoisoned(&bodies).is_empty(), "zero requests reached the stub");
    assert!(
        m.ai.state_unreliable.is_some(),
        "the failure is recorded on the panel"
    );
    let notices = ai_notices(&m);
    assert!(
        notices.iter().any(|n| n.contains("could not be re-read reliably")),
        "the failure is announced, not silent: {notices:?}"
    );
    let cfg = m.ai.session.config().expect("a config is applied");
    assert!(
        cfg.selection_block.is_some(),
        "the only config is the blocked stand-in — no stale send is possible"
    );
    assert!(cfg.base_url.is_empty());
}
