use std::path::Path;

use gev_ai::client::AiConfig;
use gev_ai::session::Refusal;

use crate::prepare::refusal_text;
use crate::prompt::Prompt;

// ---- The setup flow (A8b) -------------------------
//
// The editor's A6g setup semantics in terminal
// form, over the SAME gev-ai operations the panel
// drives (manage::setup_credential / add_provider /
// select paths, gevcard's consent contract, the
// shared state transaction for the model pick).
// Nothing about authentication or provider
// management is re-implemented here: this layer
// asks the questions and reports the outcomes.

pub(super) type Store = std::sync::Arc<dyn gev_ai::client::CredentialStore>;

pub(super) fn store_ref(store: Option<&Store>) -> Option<&dyn gev_ai::client::CredentialStore> {
    store.map(|s| &**s)
}

pub(super) fn key_resolution_text(resolution: gev_ai::client::KeyResolution) -> String {
    use gev_ai::client::KeyResolution;
    match resolution {
        KeyResolution::Key(_) => "a key resolved".to_string(),
        KeyResolution::NoKey => "the provider needs no key".to_string(),
        KeyResolution::Missing => {
            "the provider's API key environment variable is not set".to_string()
        }
        KeyResolution::CredentialAbsent => refusal_text(Refusal::CredentialAbsent),
        KeyResolution::StoreUnavailable => refusal_text(Refusal::StoreUnavailable),
        KeyResolution::StoreDenied => refusal_text(Refusal::StoreDenied),
        KeyResolution::StoreCancelled => refusal_text(Refusal::StoreCancelled),
        KeyResolution::StoreIntegrity => refusal_text(Refusal::StoreIntegrity),
        KeyResolution::OriginMismatch => refusal_text(Refusal::OriginMismatch),
        KeyResolution::InsecureDestination => {
            refusal_text(Refusal::InsecureDestination)
        }
    }
}

pub(super) fn install_store(ai_path: &Path) -> Result<Option<Store>, String> {
    gev_ai::gevcard::installed_store(ai_path).map_err(|e| e.to_string())
}

/// Store `key` for `cfg`'s provider through the
/// management layer's setup wrapper — the CLI form
/// of the editor's shared `ai_store_key` step:
/// envelope construction under the endpoint-origin
/// binding, consent threading (Withheld first; only
/// the terminal consent question's own `y` retries
/// Approved), and the outcome classes reported as
/// themselves. `Ok(())` means a store landed
/// (complete, or partial-with-the-pointer-warning
/// announced); `Err(exit)` means the flow refuses
/// with that exit code and nothing further happens.
pub(super) fn store_key_with_consent(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    cfg: &AiConfig,
    key: &str,
) -> Result<(), i32> {
    use gev_ai::gevcard::{PlaintextConsent, SetupOutcome, SetupRefusal};
    if key.chars().any(|c| c.is_control()) {
        prompt.note(
            "gev: the key contains characters a credential cannot hold — nothing was stored.",
        );
        return Err(1);
    }
    let Some(origin) = gev_ai::client::endpoint_origin(&cfg.base_url) else {
        prompt.note(&format!(
            "gev: {}'s endpoint has no usable origin — the key cannot be bound to it, so nothing was stored.",
            cfg.provider_name
        ));
        return Err(1);
    };
    let envelope = match gev_ai::client::CredentialEnvelope::new(origin.canonical(), key.to_string())
    {
        Ok(envelope) => envelope,
        Err(e) => {
            prompt.note(&format!("gev: the key cannot be stored: {e}"));
            return Err(1);
        }
    };
    let mut consent = PlaintextConsent::Withheld;
    loop {
        match gev_ai::manage::setup_credential(ai_path, consent, &cfg.credential, &envelope) {
            Ok(SetupOutcome::Complete { report, .. }) => {
                let backend = match report.backend {
                    gev_ai::gevcard::StorageBackend::Keyring => "the keyring",
                    gev_ai::gevcard::StorageBackend::File => {
                        "the plaintext file backend (gevcard.toml)"
                    }
                };
                prompt.note(&format!(
                    "gev: key stored (credential {}, in {}).",
                    cfg.credential, backend
                ));
                return Ok(());
            }
            Ok(SetupOutcome::Partial {
                report,
                pointer_failure,
            }) => {
                let backend = match report.backend {
                    gev_ai::gevcard::StorageBackend::Keyring => "the keyring",
                    gev_ai::gevcard::StorageBackend::File => {
                        "the plaintext file backend (gevcard.toml)"
                    }
                };
                prompt.note(&format!(
                    "gev: the key was stored in {backend}, but the storage pointer could not be saved: {pointer_failure} — the credential may not be found until the [gevcard] policy in ai.toml is repaired."
                ));
                return Ok(());
            }
            Ok(SetupOutcome::Refused(SetupRefusal::PlaintextNotApproved)) => {
                // The one refusal that is a question,
                // not an answer: ask it, in the
                // terminal, with the plaintext fact
                // stated before the answer.
                prompt.note(
                    "gev: the credential would be stored in a PLAINTEXT file \
                     (gevcard.toml, beside ai.toml), protected only by your \
                     account's file permissions — no OS keyring storage \
                     applies for this configuration.",
                );
                if prompt.confirm("Store the key in the plaintext file? [y/N] ") {
                    consent = PlaintextConsent::Approved;
                    continue;
                }
                prompt.note(
                    "gev: consent declined — nothing was stored. The provider \
                     stays configured but unauthenticated; run gev in a \
                     terminal and approve, or add the key in gev-editor.",
                );
                return Err(1);
            }
            Ok(SetupOutcome::Refused(refusal)) => {
                prompt.note(&format!("gev: the credential was not stored: {refusal}"));
                return Err(1);
            }
            Err(failure) => {
                prompt.note(&format!(
                    "gev: the credential could not be saved: {failure}"
                ));
                return Err(1);
            }
        }
    }
}

/// The provider-driven key prompt (A6g's rule, CLI
/// form): a Stored provider whose credential is
/// ABSENT prompts; the stored key then resolves or
/// the flow refuses with the resolution's own
/// class. Callers have already established the
/// terminal is interactive.
pub(super) fn prompt_for_key(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    cfg: &AiConfig,
) -> Result<(), i32> {
    prompt.note(&format!(
        "gev: {} needs an API key before it can answer.",
        cfg.provider_name
    ));
    let Some(key) = prompt.secret("API key (input hidden): ") else {
        prompt.note(
            "gev: no key entered — the provider stays configured but unauthenticated.",
        );
        return Err(1);
    };
    if key.is_empty() {
        prompt.note(
            "gev: no key entered — the provider stays configured but unauthenticated.",
        );
        return Err(1);
    }
    store_key_with_consent(prompt, ai_path, cfg, &key)
}

/// First-run provider creation (no `ai.toml` yet):
/// the default OpenRouter template, the Ollama
/// profile (keyless, URL-first), or a Custom
/// provider with a user-supplied endpoint, added
/// and selected through the management layer.
/// Returns `Some(exit)` when the flow must stop.
pub(super) fn first_run(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
) -> Option<i32> {
    prompt.note("gev: no provider is configured yet — let's set one up.");
    let Some(choice) = prompt.line(
        "Provider — press Enter for OpenRouter (the default), type 'ollama' for a local Ollama, or 'custom' for your own endpoint: ",
    ) else {
        prompt.note("gev: setup cancelled — nothing was created.");
        return Some(1);
    };
    let choice = choice.trim().to_string();
    if choice.is_empty() {
        gev_ai::client::ensure_template_at(ai_path);
        prompt.note(&format!(
            "gev: created the default AI configuration ({} — provider: OpenRouter, stored key).",
            ai_path.display()
        ));
        return None;
    }
    if choice.eq_ignore_ascii_case("ollama") {
        // The Ollama profile (Jojo, 2026-12-11):
        // no key exists, so the URL is the only
        // question — Enter takes the local default.
        let Some(raw) = prompt.line(&format!(
            "Ollama base URL (press Enter for {}): ",
            gev_ai::client::OLLAMA_BASE_URL
        )) else {
            prompt.note("gev: setup cancelled — nothing was created.");
            return Some(1);
        };
        let trimmed = raw.trim().trim_end_matches('/');
        let mut provider = gev_ai::client::Provider::default_ollama();
        if !trimmed.is_empty() {
            provider.base_url = trimmed.to_string();
        }
        let Some(state_path) = state_path else {
            prompt.note(
                "gev: no state file location could be resolved, so the provider cannot be saved.",
            );
            return Some(1);
        };
        gev_ai::client::ensure_template_at(ai_path);
        return add_first_run_provider(prompt, ai_path, state_path, &provider);
    }
    if !choice.eq_ignore_ascii_case("custom") {
        prompt.note(
            "gev: answer 'ollama', 'custom', or press Enter for the default provider — nothing was created.",
        );
        return Some(1);
    }
    let Some(name) = prompt
        .line("Provider name: ")
        .map(|s| s.trim().to_string())
    else {
        prompt.note("gev: setup cancelled — nothing was created.");
        return Some(1);
    };
    if name.is_empty() {
        prompt.note("gev: a provider name is required — nothing was created.");
        return Some(1);
    }
    let Some(base_url) = prompt
        .line("Base URL (e.g. https://example.com/v1): ")
        .map(|s| s.trim().trim_end_matches('/').to_string())
    else {
        prompt.note("gev: setup cancelled — nothing was created.");
        return Some(1);
    };
    if base_url.is_empty() {
        prompt.note("gev: a base URL is required — nothing was created.");
        return Some(1);
    }
    let Some(state_path) = state_path else {
        prompt.note(
            "gev: no state file location could be resolved, so the provider cannot be saved.",
        );
        return Some(1);
    };
    // The template lands first (the default
    // provider and the [gevcard] policy home), then
    // the custom provider joins it through the
    // management layer and is selected by the add
    // itself — the editor's add semantics exactly.
    gev_ai::client::ensure_template_at(ai_path);
    let credential = gev_ai::manage::generate_credential_id(ai_path, state_path, &name);
    let provider = gev_ai::client::Provider {
        name: name.clone(),
        base_url,
        model: String::new(),
        api_key_env: String::new(),
        auth: gev_ai::client::AuthMethod::Stored,
        credential,
    };
    add_first_run_provider(prompt, ai_path, state_path, &provider)
}

/// Add a first-run provider through the management
/// layer and report the outcome in the first-run
/// flow's terms: the add itself selects the
/// provider (the editor's add semantics exactly).
/// Returns `Some(exit)` when the flow must stop.
fn add_first_run_provider(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: &Path,
    provider: &gev_ai::client::Provider,
) -> Option<i32> {
    let slice = gev_ai::aistate::load_from_path(state_path);
    let profile_name = gev_ai::profile::active_profile_name(
        &slice,
        gev_ai::profile::Frontend::Cli,
        None,
    )
    .unwrap_or_else(|_| gev_ai::profile::DEFAULT_PROFILE.to_string());
    let profiles_dir = ai_path
        .parent()
        .map(|dir| dir.join("profiles"))
        .unwrap_or_default();
    let outcome = gev_ai::manage::add_provider_for_profile(ai_path, state_path, provider);
    use gev_ai::manage::{AddDefinition, SelectionHalf};
    match &outcome.definition {
        AddDefinition::Appended { .. }
        | AddDefinition::StoredInState { .. }
        | AddDefinition::AlreadyCommitted => {}
        AddDefinition::Rejected(failure) => {
            prompt.note(&format!(
                "gev: the provider was not added: {failure:?} — nothing was created."
            ));
            return Some(1);
        }
        AddDefinition::Failed(failure) => {
            prompt.note(&format!(
                "gev: the provider could not be added: {failure} — nothing was created."
            ));
            return Some(1);
        }
    }
    if !matches!(outcome.selection, SelectionHalf::Landed { .. }) {
        prompt.note(
            "gev: the provider was added but could not be selected; select it in gev-editor, then ask again.",
        );
        return Some(1);
    }
    if let Err(e) =
        gev_ai::profile::record_selection(&profiles_dir, &profile_name, &provider.name, None)
    {
        prompt.note(&format!(
            "gev: the provider was added, but selecting it for profile '{profile_name}' \
             could not be saved: {e} — select it with `gev model use {}`.",
            provider.name
        ));
        return Some(1);
    }
    prompt.note(&format!(
        "gev: provider {} added and selected for profile '{profile_name}'.",
        provider.name
    ));
    None
}

/// The model step: a resolved provider with no
/// model yet gets one before the question proceeds
/// — automatic discovery first (the A6g rule), an
/// interactive pick from what discovery returns,
/// and manual entry as the fallback when discovery
/// fails or returns nothing. The pick persists
/// through the shared AI state transaction, so the
/// editor sees the same remembered model.
pub(super) fn ensure_model(
    prompt: &mut dyn Prompt,
    state_path: Option<&Path>,
    cfg: &mut AiConfig,
    store: Option<&Store>,
) -> Result<(), i32> {
    let key = gev_ai::client::resolve_key_live(cfg, store_ref(store)).into_key();
    prompt.note(&format!(
        "gev: provider {} has no model yet — fetching its model list…",
        cfg.provider_name
    ));
    let discovered = if cfg.auth == gev_ai::client::AuthMethod::Stored {
        gev_ai::client::list_models_stored(&cfg.base_url, key.as_deref())
    } else {
        gev_ai::client::list_models(&cfg.base_url, key.as_deref())
    };
    let model = match discovered {
        Ok(models) if !models.is_empty() => {
            if !prompt.interactive() {
                prompt.note(&format!(
                    "gev: {} — pick one in gev-editor, or run gev in a terminal to choose.",
                    refusal_text(Refusal::NoModel)
                ));
                return Err(1);
            }
            for (i, m) in models.iter().enumerate() {
                prompt.note(&format!("  {}  {}", i + 1, m.id));
            }
            let pick = prompt.line(&format!(
                "pick a model [1-{}, or Enter to skip]: ",
                models.len()
            ));
            match pick {
                Some(text) if !text.trim().is_empty() => {
                    match text.trim().parse::<usize>() {
                        Ok(n) if (1..=models.len()).contains(&n) => {
                            models[n - 1].id.clone()
                        }
                        _ => {
                            prompt.note(
                                "gev: that is not one of the listed models — no model was chosen.",
                            );
                            return Err(1);
                        }
                    }
                }
                _ => {
                    prompt.note(&format!(
                        "gev: {} — pick one in gev-editor, then ask again.",
                        refusal_text(Refusal::NoModel)
                    ));
                    return Err(1);
                }
            }
        }
        Ok(_) => {
            prompt.note("gev: model discovery returned no models — type a model name instead.");
            match manual_model(prompt, cfg) {
                Some(model) => model,
                None => return Err(1),
            }
        }
        Err(e) => {
            prompt.note(&format!(
                "gev: model discovery failed ({e}) — type a model name instead."
            ));
            match manual_model(prompt, cfg) {
                Some(model) => model,
                None => return Err(1),
            }
        }
    };
    let Some(state_path) = state_path else {
        prompt.note(
            "gev: no state file location could be resolved, so the model choice cannot be saved.",
        );
        return Err(1);
    };
    // C1 scoped write (§9.3) through the ONE shared
    // model-pick persistence operation (E2/N2): the
    // provider association is validated inside the
    // profile write transaction — a profile that
    // OMITS its provider gets provider+model written
    // together (the E1 CLI flow checked a stale load
    // and saved nothing for that shape, so the pick
    // looped forever against the freshness gate); a
    // profile naming a different provider makes the
    // pick run-only (C1.1).
    let profiles_dir = state_path
        .parent()
        .map(|d| d.join("profiles"))
        .unwrap_or_default();
    use gev_ai::profile::ModelPick;
    match gev_ai::profile::record_model_pick(
        &profiles_dir,
        &cfg.profile_name,
        &cfg.provider_name,
        &model,
    ) {
        Ok(ModelPick::ModelOnly) => {
            prompt.note(&format!(
                "gev: model {model} remembered for {} in profile '{}'.",
                cfg.provider_name, cfg.profile_name
            ));
        }
        Ok(ModelPick::ProviderAndModel) => {
            prompt.note(&format!(
                "gev: model {model} remembered for {} in profile '{}' — the \
                 profile named no provider, so {} is now written into it \
                 with the model.",
                cfg.provider_name, cfg.profile_name, cfg.provider_name
            ));
        }
        Ok(ModelPick::DifferentProvider { named }) => {
            prompt.note(&format!(
                "gev: model {model} chosen for {} for this run only — profile \
                 '{}' selects {named}, so nothing was saved.",
                cfg.provider_name, cfg.profile_name
            ));
        }
        Err(e) => {
            prompt.note(&format!("gev: the model choice could not be saved: {e}"));
            return Err(1);
        }
    }
    cfg.model = model;
    Ok(())
}

fn manual_model(prompt: &mut dyn Prompt, cfg: &AiConfig) -> Option<String> {
    if !prompt.interactive() {
        prompt.note(&format!(
            "gev: {} — pick one in gev-editor, or run gev in a terminal to enter one.",
            refusal_text(Refusal::NoModel)
        ));
        return None;
    }
    let entered = prompt.line("type a model name: ")?;
    let entered = entered.trim().to_string();
    if entered.is_empty() {
        prompt.note(&format!(
            "gev: {} — no model name was entered.",
            refusal_text(Refusal::NoModel)
        ));
        return None;
    }
    let _ = cfg;
    Some(entered)
}
