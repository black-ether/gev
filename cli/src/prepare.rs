use std::ffi::OsString;
use std::path::Path;

use gev_ai::client::{AiConfig, AiProviders};
use gev_ai::gevcard::{installed_store_with_backend, StorageBackend};
use gev_ai::session::Refusal;

use crate::ask::{deliver_plain, run_turn, Turn, CLI_SYSTEM_PROMPT};
use crate::diagnostics::Diagnostics;
use crate::embedded::{run_one_shot, ShellAsk};
use crate::prompt::{Prompt, SecretSetup};
use crate::recording::Setting;
use crate::setup::{
    ensure_model, first_run, key_resolution_text, prompt_for_key, Store,
};

pub(super) mod shell_scope;

pub(super) fn env_get(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
}

/// The checked fresh read of the AI slice is
/// gev-ai's own public loader (A8b):
/// `aistate::load_from_path_checked` — the one
/// definition of "read reliably" (absent = the
/// empty slice is the truth; UTF-8 + parseable
/// TOML = its tolerant slice; anything else is
/// unreliable), shared with the editor's reconcile
/// discipline (A7f.2 S3). The A8a.1 local mirror of
/// that discipline is retired in its favour: it
/// could not reach the document-level TOML-validity
/// class through the public surface, and now it
/// does not have to.

pub(super) fn refusal_text(refusal: Refusal) -> String {
    match refusal {
        Refusal::TurnActive => "a provider request is already active".into(),
        Refusal::ReplayRequiresReset => {
            "start a new conversation to change the provider, model or SHELL capability".into()
        }
        Refusal::ContextTooLarge => "the request exceeds the conversation context bound".into(),
        Refusal::NoConfig => "no provider configuration resolved".to_string(),
        Refusal::NoKey => {
            "the selected provider's API key is not available (its environment \
             variable is not set)"
                .to_string()
        }
        Refusal::CredentialAbsent => {
            "the selected provider's stored credential is not in the credential \
             store — run gev in a terminal to be prompted for it, or add it in \
             gev-editor"
                .to_string()
        }
        Refusal::StoreUnavailable => {
            "the credential store is unavailable, so the stored credential \
             cannot be read"
                .to_string()
        }
        Refusal::StoreDenied => "the credential store refused access".to_string(),
        Refusal::StoreCancelled => "credential access was cancelled".to_string(),
        Refusal::StoreIntegrity => {
            "the credential store's data is not trustworthy".to_string()
        }
        Refusal::OriginMismatch => {
            "the provider's endpoint no longer matches the stored credential's \
             bound origin — the credential was withheld and nothing was sent"
                .to_string()
        }
        Refusal::InsecureDestination => {
            "the provider's endpoint is not HTTPS; a stored credential is never \
             sent over plain HTTP"
                .to_string()
        }
        Refusal::ExecutionActive => {
            "a shell execution is still active; wait for it to finish or cancel it".to_string()
        }
        Refusal::NoModel => {
            "the selected provider has no model chosen — pick one in gev-editor"
                .to_string()
        }
        Refusal::SelectedProviderRejected => {
            "the selected provider is blocked and will not be sent to".to_string()
        }
    }
}

/// Everything before the turn: configuration,
/// first-run setup when needed, the checked slice
/// load, resolution, the provider-driven key gate
/// and the model step. On success the resolved
/// config and the installed store are ready for
/// the session; on failure the exit code is
/// returned and every refusal has been announced.
/// Invocation-local selection (A8f): the
/// `--provider` / `--model` flags. They steer THIS
/// invocation's resolution and nothing else — no
/// state is written for them (the state file's
/// bytes are unchanged by an override ask, pinned
/// at binary level), and they ride the existing
/// resolution, so the block semantics are the
/// engine's, not a parallel path.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Selection {
    pub(super) provider: Option<String>,
    pub(super) model: Option<String>,
    /// The C1 per-invocation profile selection
    /// (`--profile <name>`): a NAME only. Resolution
    /// happens where the executing runtime's config
    /// authority lives (embedded: here; daemon: the
    /// daemon, protocol v8) — never a resolved config.
    #[serde(default)]
    pub(super) profile: Option<String>,
    /// The invocation-level `-a`/`--agent` override. It
    /// applies only to ordinary embedded asks (the route
    /// rejects daemon/command combinations) and enables
    /// effective SHELL without changing any profile or
    /// persisted state. Skipped on the daemon wire so the
    /// protocol shape is unchanged.
    #[serde(skip, default)]
    pub(super) agent: bool,
}

impl Selection {
    /// The no-override selection (the test flows'
    /// spelling of the standing selection).
    #[cfg(test)]
pub(super)     const NONE: Selection = Selection {
        provider: None,
        model: None,
        profile: None,
        agent: false,
    };

    fn active(&self) -> bool {
        self.provider.is_some() || self.model.is_some() || self.profile.is_some()
    }
}

/// Resolve the invocation's config: with no
/// provider override, the established
/// `resolve_for_use` over the checked slice (a
/// `--model` override then replaces the resolved
/// model for this invocation). With a provider
/// override, the merged set resolves with the
/// named provider as the explicit selection —
/// `AiProviders::resolve`'s own walk, so a name
/// under a removal block or an auth rejection
/// resolves to the blocked stand-in and refuses
/// in `prepare` exactly as a blocked selection
/// does; the override never lifts a block and
/// never falls through to a substitute. A name
/// that is none of those — not listed, not
/// blocked, not rejected — is an unknown provider:
/// an error, not a fallthrough.
pub(super) fn resolve_selection(
    providers: &AiProviders,
    slice: &gev_ai::aistate::AiSlice,
    sel: &Selection,
    profiles_dir: &Path,
) -> Result<AiConfig, String> {
    // C1: the profile regime is decided first. The
    // default profile takes the legacy walk below,
    // byte-for-byte; a named profile takes the closed
    // resolution in gev-ai and never reaches it.
    let profile_name = gev_ai::profile::active_profile_name(
        slice,
        gev_ai::profile::Frontend::Cli,
        sel.profile.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    let profile = gev_ai::profile::load_profile(profiles_dir, &profile_name)
        .map_err(|e| e.to_string())?;
    let mut cfg = if !profile.is_default() {
        let base = gev_ai::profile::resolve_profile_config(providers, slice, &profile)?;
        gev_ai::profile::apply_profile_overrides(
            providers,
            slice,
            &profile,
            &base,
            sel.provider.as_deref(),
            sel.model.as_deref(),
        )?
    } else if let Some(name) = &sel.provider {
        let merged = providers.merged_with_state(slice);
        let known = merged.provider_named(name).is_some()
            || merged
                .selection_blocks
                .iter()
                .any(|b| &b.provider_name == name)
            || merged.auth_rejections.iter().any(|r| &r.name == name);
        if !known {
            return Err(format!(
                "no provider named '{name}' is configured — see `gev model \
                 list`. Nothing was sent."
            ));
        }
        let model_override = sel.model.as_deref().or_else(|| slice.model_for(name));
        merged.resolve(Some(name), model_override)
    } else {
        let mut cfg = providers.resolve_for_use(slice);
        if let Some(model) = &sel.model {
            cfg.model = model.clone();
        }
        cfg
    };
    if sel.agent {
        cfg.capabilities.shell = true;
    }
    Ok(cfg)
}

pub(super) fn prepare(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
    sel: &Selection,
) -> Result<(AiConfig, Option<Store>, Option<String>), i32> {
    let prepared = prepare_for_backend(prompt, ai_path, state_path, sel)?;
    Ok((prepared.config, prepared.store, prepared.log_dir))
}

pub(super) struct PreparedAsk {
    pub(super) config: AiConfig,
    pub(super) store: Option<Store>,
    pub(super) log_dir: Option<String>,
    secret_setup: SecretSetup,
    keyring_touched: bool,
}

/// Embedded preparation: the invoking process resolves the
/// configuration it will itself execute under. Daemon-mode asks do
/// not come through here at all — the daemon is the executing
/// runtime and resolves for itself (PG2); the client prepares
/// nothing for it beyond the document and the log setting.
pub(super) fn prepare_for_backend(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
    sel: &Selection,
) -> Result<PreparedAsk, i32> {
    if !ai_path.exists() {
        if !prompt.interactive() {
            eprintln!(
                "gev: no provider is configured yet (no ai.toml at {}). \
                 First-run setup needs a terminal — run gev in a terminal \
                 once, or configure a provider in gev-editor.",
                ai_path.display()
            );
            return Err(1);
        }
        if let Some(code) = first_run(prompt, ai_path, state_path) {
            return Err(code);
        }
    }
    let slice = match state_path {
        Some(path) => match gev_ai::aistate::load_from_path_checked(path) {
            Ok(slice) => slice,
            Err(reason) => {
                eprintln!(
                    "gev: the AI state file at {} could not be read reliably \
                     ({reason}); refusing to ask over stale security state. \
                     Fix or remove the file, or open gev-editor.",
                    path.display()
                );
                return Err(1);
            }
        },
        None => gev_ai::aistate::AiSlice::default(),
    };

    let providers = AiProviders::load_from(ai_path);
    // Resolve recording from the effective config after setup. The destination
    // is a top-level provider setting and preserves an explicit blank.
    let log_dir_cfg = providers.log_dir.clone();
    let profiles_dir = ai_path
        .parent()
        .map(|d| d.join("profiles"))
        .unwrap_or_default();
    let mut cfg: AiConfig = match resolve_selection(&providers, &slice, sel, &profiles_dir) {
        Ok(cfg) => cfg,
        Err(message) => {
            eprintln!("gev: {message}");
            return Err(1);
        }
    };

    if let Some(block) = &cfg.selection_block {
        eprintln!(
            "gev: the selected provider '{}' is blocked: {}. Nothing was \
             sent. Repair the provider or select another in gev-editor.",
            block.provider_name, block.reason
        );
        return Err(1);
    }
    // The installed credential store, when the
    // persisted gevcard policy selects one. A
    // policy that cannot be loaded is a named
    // failure, never a silent keyless send.
    let mut installed = match installed_store_with_backend(ai_path) {
        Ok(installed) => installed,
        Err(e) => {
            eprintln!("gev: the credential store policy could not be loaded: {e}");
            return Err(1);
        }
    };
    let uses_keyring = |installed: &Option<(StorageBackend, Store)>| {
        installed.as_ref().is_some_and(|(backend, _)| *backend == StorageBackend::Keyring)
    };
    let mut keyring_touched = uses_keyring(&installed);

    // The provider-driven key gate: only a genuinely
    // ABSENT stored credential prompts (the A6g
    // rule). Every other resolution class reports
    // as itself and never re-prompts.
    let resolution = gev_ai::client::resolve_key_live(
        &cfg, installed.as_ref().map(|(_, store)| &**store),
    );
    use gev_ai::client::KeyResolution;
    // Absence, in the editor's exact sense (A6g
    // follow-up 2): the store holds no such
    // credential (CredentialAbsent), OR no backend
    // has been chosen yet — `installed_store` is
    // Ok(None) under `storage = "auto"` with no
    // persisted pointer, resolution reports
    // StoreUnavailable, and nothing has ever been
    // stored, so the truthful class is absence and
    // the provider-driven prompt applies. A
    // StoreUnavailable WITH a store installed (or
    // an uninstallable policy) keeps its own class
    // and never prompts.
    let absent = resolution == KeyResolution::CredentialAbsent
        || (resolution == KeyResolution::StoreUnavailable
            && cfg.auth == gev_ai::client::AuthMethod::Stored
            && installed.is_none());
    match resolution {
        KeyResolution::Key(_) | KeyResolution::NoKey => {}
        _ if absent => {
            if !prompt.interactive() {
                eprintln!(
                    "gev: {}. Setup needs a terminal — run gev in a \
                     terminal once to be prompted for the key, or add it \
                     in gev-editor. Nothing was sent.",
                    refusal_text(Refusal::CredentialAbsent)
                );
                return Err(1);
            }
            prompt_for_key(prompt, ai_path, &cfg)?;
            // Re-resolve against a freshly installed
            // store: the setup may have persisted the
            // backend pointer the first install read
            // before it existed.
            installed = match installed_store_with_backend(ai_path) {
                Ok(installed) => installed,
                Err(e) => {
                    eprintln!(
                        "gev: the credential store policy could not be loaded: {e}"
                    );
                    return Err(1);
                }
            };
            keyring_touched |= uses_keyring(&installed);
            let again = gev_ai::client::resolve_key_live(
                &cfg, installed.as_ref().map(|(_, store)| &**store),
            );
            match again {
                KeyResolution::Key(_) | KeyResolution::NoKey => {}
                other => {
                    eprintln!("gev: {}", key_resolution_text(other));
                    return Err(1);
                }
            }
        }
        KeyResolution::Missing => {
            eprintln!(
                "gev: {} Set {} in your shell, or switch {} to a stored key \
                 in gev-editor (open the provider's edit form and cycle Auth \
                 to stored) — gev never converts an env provider on its own.",
                refusal_text(Refusal::NoKey),
                cfg.api_key_env,
                cfg.provider_name
            );
            return Err(1);
        }
        other => {
            eprintln!("gev: {}", key_resolution_text(other));
            return Err(1);
        }
    }

    let store = installed.map(|(_, store)| store);
    if cfg.model.trim().is_empty() {
        if sel.active() {
            // An invocation override cannot save a model pick.
            eprintln!("gev: {}", refusal_text(Refusal::NoModel));
            return Err(1);
        }
        ensure_model(prompt, state_path, &mut cfg, store.as_ref())?;
    }

    Ok(PreparedAsk {
        config: cfg,
        store,
        log_dir: log_dir_cfg,
        secret_setup: prompt.secret_setup(),
        keyring_touched,
    })
}

/// The plain-words name of a freshness change
/// (A8d), for the pre-dispatch refusal: what
/// changed, in the terms the user can act on.
pub(super) fn freshness_change_text(
    change: gev_ai::client::FreshnessChange,
    installed: &AiConfig,
    fresh: &AiConfig,
) -> String {
    use gev_ai::client::FreshnessChange;
    match change {
        FreshnessChange::ProfileChanged => format!(
            "the active profile changed (now '{}'); nothing was sent",
            fresh.profile_name
        ),
        FreshnessChange::ProviderBlocked => format!(
            "the selected provider '{}' was removed or is now blocked",
            installed.provider_name
        ),
        FreshnessChange::ProviderChanged => format!(
            "the selected provider changed from '{}' to '{}'",
            installed.provider_name, fresh.provider_name
        ),
        FreshnessChange::EndpointChanged => format!(
            "the endpoint for '{}' changed from {} to {}",
            installed.provider_name, installed.base_url, fresh.base_url
        ),
        FreshnessChange::AuthChanged => format!(
            "the authentication method for '{}' changed",
            installed.provider_name
        ),
        FreshnessChange::CredentialChanged => format!(
            "the credential reference for '{}' changed",
            installed.provider_name
        ),
        FreshnessChange::ModelChanged => format!(
            "the model for '{}' changed from {} to {}",
            installed.provider_name, installed.model, fresh.model
        ),
        FreshnessChange::CapabilitiesChanged => format!(
            "the capabilities for profile '{}' changed from shell {} to shell {}",
            installed.profile_name,
            installed.capabilities.shell,
            fresh.capabilities.shell
        ),
    }
}

/// A8d (W2): the CLI's pre-dispatch freshness
/// check. `prepare` resolved `installed` at the
/// start of this invocation — but the interactive
/// setup it may have run (key entry, model
/// discovery and pick) can take minutes, and
/// another process can change the configuration
/// in that gap. Immediately before the turn is
/// dispatched, this re-resolves from FRESH state
/// (the checked slice load — fail closed on an
/// unreliable read — a fresh `ai.toml` load, the
/// one snapshot assembly through
/// `resolve_for_use`) and compares the
/// freshness fields and effective capabilities
/// (`freshness_change`). Any
/// difference refuses before dispatch: nothing is
/// transmitted, the fresh values are never
/// silently adopted for this turn, and the
/// recovery is explicit — re-run, since each
/// invocation resolves fresh anyway.
pub(super) fn verify_fresh_before_dispatch(
    ai_path: &Path,
    state_path: Option<&Path>,
    installed: &AiConfig,
    sel: &Selection,
    scope: Option<&gev_ai::exec::ExecScope>,
) -> Result<(), i32> {
    check_fresh_before_dispatch(ai_path, state_path, installed, sel, scope).map_err(|error| {
        eprintln!("gev: {}", error.detail);
        1
    })
}

#[derive(Debug)]
pub(super) struct FreshnessError {
    detail: String,
    pub(super) safe: &'static str,
}

pub(super) fn check_fresh_before_dispatch(
    ai_path: &Path,
    state_path: Option<&Path>,
    installed: &AiConfig,
    sel: &Selection,
    scope: Option<&gev_ai::exec::ExecScope>,
) -> Result<(), FreshnessError> {
    let names = fresh_dispatch_snapshot(ai_path, state_path, installed, sel, scope.is_some())?;
    if let Some(scope) = scope {
        use gev_ai::exec::env_names_equal;
        if !names.is_ok_and(|names| {
            names.len() == scope.credential_vars.len()
                && names.iter().all(|name| scope.credential_vars.iter().any(|n| env_names_equal(name, n)))
        }) {
            const REASON: &str = "shell credential exclusions changed or could not be verified; nothing was sent. Run gev again under the current configuration.";
            return Err(FreshnessError { detail: REASON.to_owned(), safe: REASON });
        }
    }
    Ok(())
}

/// The ordinary comparison and the optional exclusion coverage read the same
/// provider text and state document. Ordinary dispatch still tolerates the
/// provider reader's default and checks state and selection as before.
fn fresh_dispatch_snapshot(
    ai_path: &Path,
    state_path: Option<&Path>,
    installed: &AiConfig,
    sel: &Selection,
    check_names: bool,
) -> Result<Result<Vec<OsString>, &'static str>, FreshnessError> {
    let state = match state_path {
        Some(path) => match gev_ai::aistate::read_document_checked(path) {
            Ok(state) => state,
            Err(reason) => {
                return Err(FreshnessError {
                    detail: format!(
                        "the AI state file at {} could not be read reliably \
                         ({reason}); refusing to ask over stale security state. \
                         Fix or remove the file, or open gev-editor. Nothing \
                         was sent.",
                        path.display()
                    ),
                    safe: "the AI state file could not be read reliably. Nothing was sent. Fix or remove it, then run gev again.",
                });
            }
        },
        None => None,
    };
    let slice = state.as_ref().map(gev_ai::aistate::parse_ai_value).unwrap_or_default();
    let (providers, file_names) = if check_names {
        std::fs::read_to_string(ai_path).ok()
            .and_then(|text| AiProviders::from_toml_str_with_credential_names(&text))
            .map_or_else(
                || (AiProviders::default(), None),
                |(providers, names)| (providers, Some(names)),
            )
    } else {
        (AiProviders::load_from(ai_path), None)
    };
    // The fresh resolution re-applies the
    // invocation's own selection (A8f): the gate
    // compares like with like, so an override is
    // not itself flagged as a change — but an
    // override target that has vanished or been
    // blocked since `prepare` refuses here, as
    // any freshness change does.
    let profiles_dir = ai_path
        .parent()
        .map(|d| d.join("profiles"))
        .unwrap_or_default();
    let fresh = match resolve_selection(&providers, &slice, sel, &profiles_dir) {
        Ok(cfg) => cfg,
        Err(e) => {
            // E1 (§11.4): name the ACTUAL failure. The
            // previous text discarded the error and
            // blamed a provider that may never have
            // been the problem — a profile deleted
            // mid-invocation (or turned malformed) was
            // reported as "the provider '' ... is no
            // longer configured".
            return Err(FreshnessError {
                detail: format!(
                    "the configuration selected for this invocation no \
                     longer resolves: {e} — nothing was sent. Run gev \
                     again to ask under the current configuration."
                ),
                safe: "the configuration selected for this invocation no longer resolves. Nothing was sent. Run gev again.",
            });
        }
    };
    if let Some(change) = gev_ai::client::freshness_change(installed, &fresh) {
        use gev_ai::client::FreshnessChange::*;
        let safe = match change {
            ProfileChanged => "the active profile changed. Nothing was sent. Run gev again.",
            ProviderBlocked => "the selected provider was removed or blocked. Nothing was sent. Run gev again.",
            ProviderChanged => "the selected provider changed. Nothing was sent. Run gev again.",
            EndpointChanged => "the provider endpoint changed. Nothing was sent. Run gev again.",
            AuthChanged => "the provider authentication method changed. Nothing was sent. Run gev again.",
            CredentialChanged => "the provider credential reference changed. Nothing was sent. Run gev again.",
            ModelChanged => "the selected model changed. Nothing was sent. Run gev again.",
            CapabilitiesChanged => "the effective capabilities changed. Nothing was sent. Run gev again.",
        };
        return Err(FreshnessError {
            detail: format!(
                "{} since this invocation resolved its configuration — \
                 nothing was sent. Run gev again to ask under the current \
                 configuration.",
                freshness_change_text(change, installed, &fresh)
            ),
            safe,
        });
    }
    if !check_names {
        return Ok(Ok(Vec::new()));
    }
    let names = file_names
        .ok_or("provider definitions could not be checked")
        .and_then(|names| {
            gev_ai::client::shell_credential_names(&names, state.as_ref(), &slice, &fresh)
                .ok_or("state provider definitions could not be checked")
        });
    Ok(names)
}

/// The ordinary embedded ask reaches this boundary after provider setup and
/// document construction. Only effective SHELL can request a process owner.
pub(super) fn dispatch_after_prepare(
    turn: &Turn,
    prepared: PreparedAsk,
    log: bool,
    ai_path: &Path,
    state_path: Option<&Path>,
    sel: &Selection,
) -> i32 {
    use shell_scope::ShellPreparation;

    let scope = match shell_scope::prepare(&prepared, ai_path, state_path, sel) {
        Ok(ShellPreparation::Disabled) => {
            return deliver_plain(dispatch_plain_after_prepare(
                turn, &prepared.config, prepared.store, prepared.log_dir.as_deref(),
                log, ai_path, state_path, sel,
            ));
        }
        Ok(ShellPreparation::Ineligible(reason)) => Err(reason),
        Ok(ShellPreparation::Ready(scope)) => Ok(scope),
        Err(error) => {
            Diagnostics::finish_note(Diagnostics::stderr(), format!("gev: {}\n", error.safe));
            return 1;
        }
    };
    let logging = Setting::resolve(
        &prepared.config, gev_ai::context::HostPromptKind::Cli, log,
        prepared.log_dir.as_deref(), &env_get,
    );
    let message = turn.first_message(prepared.config.context_policy);
    let config = prepared.config.clone();
    run_one_shot(
        ShellAsk {
            config: prepared.config,
            store: prepared.store,
            logging,
            prompt: CLI_SYSTEM_PROMPT,
            question: &turn.question,
            message,
            target: &turn.target,
        },
        scope,
        Diagnostics::stderr(),
        |scope| check_fresh_before_dispatch(ai_path, state_path, &config, sel, scope)
            .map_err(|error| error.safe),
        std::io::stdout(),
    )
}

pub(super) fn dispatch_plain_after_prepare(
    turn: &Turn,
    cfg: &AiConfig,
    store: Option<Store>,
    log_dir_cfg: Option<&str>,
    log: bool,
    ai_path: &Path,
    state_path: Option<&Path>,
    sel: &Selection,
) -> Result<String, i32> {
    verify_fresh_before_dispatch(ai_path, state_path, cfg, sel, None)?;
    let announce = format!("gev: asking {} ({})…", cfg.provider_name, cfg.model);
    run_turn(
        turn,
        cfg,
        store,
        log_dir_cfg,
        log,
        &announce,
        CLI_SYSTEM_PROMPT,
        gev_ai::context::HostPromptKind::Cli,
        || verify_fresh_before_dispatch(ai_path, state_path, cfg, sel, None),
    )
}
