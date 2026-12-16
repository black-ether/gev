use std::path::Path;

use gev_ai::client::{AiProviders, ModelInfo};

use crate::model_picker::model_picker;
use crate::prepare::env_get;
use crate::prompt::{Prompt, TerminalPrompt};
use crate::setup::{
    ensure_model, install_store, key_resolution_text, store_key_with_consent, store_ref,
};

// ---- The model surface (A8e) ---------------------
//
// `gev model` — provider and model settings, the
// CLI's whole configuration surface. Jojo's
// simplification of the A8 plan's §5.2 `gev
// config`: everything under that word was
// provider/model configuration, so one word names
// it, and the surface is exactly five forms —
// status (bare), list, use, add, rm, key. The
// fuller design's edit/test/credential verbs were
// dropped deliberately: rm + add covers edit, and
// discovery at add time plus the first real
// question covers test.
//
// Presentation only, by the programme's standing
// rule: every read resolves through the ONE
// assembly (AiProviders::load_from +
// merged_with_state / resolve_for_use over the
// checked slice), and every write goes through
// the shared manage/state transactions the editor
// drives — add_provider, select_provider,
// remove_provider, setup_credential (via the A8b
// flow's store_key_with_consent) and the
// SetAiModel state op. Nothing here edits ai.toml
// or state.toml directly, so the other host's
// state fields and removal blocks are preserved
// by construction. No secret value is ever
// printed: status and list show credential
// REFERENCES and resolution classes, never keys.

const MODEL_HELP: &str = "\
gev model — provider and model settings

USAGE:
    gev model                   open the provider picker (terminal)
                                or show the current provider (piped)
    gev model list              list providers and their models
    gev model use <name> [model]
                                switch to a provider (and set its model)
    gev model add               add a provider, interactively
    gev model rm <name>         remove a provider
    gev model key <name>        set a provider's stored key
";

pub(super) fn model(args: &[String]) -> i32 {
    let mut prompt = TerminalPrompt::new();
    let paths = gev_ai::paths::config_file_path_with(&env_get, "ai.toml").map(|ai| {
        let state = gev_ai::paths::config_file_path_with(&env_get, "state.toml");
        (ai, state)
    });
    model_command(
        args,
        &mut prompt,
        paths.as_ref().map(|(ai, state)| (ai.as_path(), state.as_deref())),
    )
}

/// The `gev model` route: shape first — help and
/// usage errors are decided without consulting any
/// path, so a malformed invocation is a usage error
/// in every environment — then the verb over the
/// resolved configuration paths. Split from `model`
/// so the verbs are testable in-process over staged
/// homes, through the same Prompt seam as the setup
/// flow.
pub(super) fn model_command(
    args: &[String],
    prompt: &mut dyn Prompt,
    paths: Option<(&Path, Option<&Path>)>,
) -> i32 {
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        print!("{MODEL_HELP}");
        return 0;
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Verb {
        Status,
        List,
        Use,
        Add,
        Rm,
        Key,
    }
    let verb = match args.first().map(String::as_str) {
        None => Verb::Status,
        Some("list") if args.len() == 1 => Verb::List,
        Some("use") if (2..=3).contains(&args.len()) => Verb::Use,
        Some("add") if args.len() == 1 => Verb::Add,
        Some("rm") if args.len() == 2 => Verb::Rm,
        Some("key") if args.len() == 2 => Verb::Key,
        _ => {
            eprint!("{MODEL_HELP}");
            return 2;
        }
    };
    // A name or model value is never a flag: a
    // `--` token in the argument positions is a
    // malformed invocation, not a provider name.
    if args.iter().skip(1).any(|a| a.starts_with("--")) {
        eprint!("{MODEL_HELP}");
        return 2;
    }
    let Some((ai_path, state_path)) = paths else {
        eprintln!(
            "gev: no configuration directory could be resolved (no home \
             directory), so no provider configuration can be loaded"
        );
        return 1;
    };
    match verb {
        // Bare `gev model`: the interactive picker
        // over a real terminal (A8e follow-up);
        // the plain status report everywhere else
        // (pipes, scripts, tests).
        Verb::Status => {
            if prompt.is_terminal() && ai_path.exists() {
                model_picker(prompt, ai_path, state_path)
            } else {
                model_status(prompt, ai_path, state_path)
            }
        }
        Verb::List => model_list(prompt, ai_path, state_path),
        Verb::Use => model_use(
            prompt,
            ai_path,
            state_path,
            &args[1],
            args.get(2).map(String::as_str),
        ),
        Verb::Add => model_add(prompt, ai_path, state_path),
        Verb::Rm => model_rm(prompt, ai_path, state_path, &args[1]),
        Verb::Key => model_key(prompt, ai_path, state_path, &args[1]),
    }
}

/// The checked fresh slice read for the model
/// verbs — the A7f.2 S3 discipline this host
/// already applies in `prepare`: an absent file is
/// the empty slice (the truth); anything
/// unreadable or unparseable fails closed with the
/// refusal announced. A verb that reports or
/// changes security-relevant state never works
/// over a slice it could not actually read.
pub(super) fn checked_slice(
    prompt: &mut dyn Prompt,
    state_path: Option<&Path>,
) -> Result<gev_ai::aistate::AiSlice, i32> {
    match state_path {
        Some(path) => match gev_ai::aistate::load_from_path_checked(path) {
            Ok(slice) => Ok(slice),
            Err(reason) => {
                prompt.note(&format!(
                    "gev: the AI state file at {} could not be read reliably \
                     ({reason}); fix or remove the file, or open gev-editor.",
                    path.display()
                ));
                Err(1)
            }
        },
        None => Ok(gev_ai::aistate::AiSlice::default()),
    }
}

fn no_config_note(prompt: &mut dyn Prompt, ai_path: &Path) {
    prompt.note(&format!(
        "gev: no provider is configured yet (no ai.toml at {}). Add one \
         with `gev model add`, or ask a question in a terminal and gev \
         will walk you through first-run setup.",
        ai_path.display()
    ));
}

/// `gev model` — the current provider, model and
/// authentication state, resolved through the one
/// assembly. (The endpoint is deliberately NOT
/// printed: Jojo's amendment 2 — the URL is messy
/// in a status report; name, model and auth state
/// are the report.) Read-only: the report is data
/// and goes to stdout; a blocked selection reports
/// as blocked and exits 1 (the configuration
/// cannot send as it stands).
pub(super) fn model_status(prompt: &mut dyn Prompt, ai_path: &Path, state_path: Option<&Path>) -> i32 {
    if !ai_path.exists() {
        no_config_note(prompt, ai_path);
        return 1;
    }
    let slice = match checked_slice(prompt, state_path) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let providers = AiProviders::load_from(ai_path);
    let cfg = providers.resolve_for_use(&slice);
    if let Some(block) = &cfg.selection_block {
        println!("provider: {} (blocked)", block.provider_name);
        println!("reason:   {}", block.reason);
        prompt.note(
            "gev: repair the provider, or select another with `gev model use <name>`.",
        );
        return 1;
    }
    println!("provider: {}", cfg.provider_name);
    println!(
        "model:    {}",
        if cfg.model.trim().is_empty() {
            "(no model chosen)"
        } else {
            &cfg.model
        }
    );
    // The authentication state, in the resolver's
    // own classes. Only a stored provider consults
    // the store; env and none resolve from the
    // definition and the environment alone.
    let store = if cfg.auth == gev_ai::client::AuthMethod::Stored {
        match install_store(ai_path) {
            Ok(store) => store,
            Err(e) => {
                println!("auth:     stored (credential {})", cfg.credential);
                prompt.note(&format!(
                    "gev: the credential store policy could not be loaded: {e}"
                ));
                return 1;
            }
        }
    } else {
        None
    };
    let resolution = gev_ai::client::resolve_key_live(&cfg, store_ref(store.as_ref()));
    use gev_ai::client::KeyResolution;
    let auth_state = match cfg.auth {
        gev_ai::client::AuthMethod::Stored => format!(
            "stored (credential {}) — {}",
            cfg.credential,
            key_resolution_text(resolution)
        ),
        gev_ai::client::AuthMethod::Env => match resolution {
            KeyResolution::Key(_) => format!("env — {} is set", cfg.api_key_env),
            KeyResolution::Missing => {
                format!("env — {} is not set", cfg.api_key_env)
            }
            _ => "env — no key is sent".to_string(),
        },
        gev_ai::client::AuthMethod::None => "none — no key is sent".to_string(),
    };
    println!("auth:     {auth_state}");
    0
}

/// `gev model list` — every provider in the
/// effective set (file definitions plus the
/// state's fallback definitions, through the one
/// assembly) with its effective model and auth
/// method; the current provider is marked `*`.
/// Read-only, stdout. Entries the parser rejected
/// are shown as `!` lines in the parser's own
/// wording — a rejected provider never silently
/// vanishes from the report.
fn model_list(prompt: &mut dyn Prompt, ai_path: &Path, state_path: Option<&Path>) -> i32 {
    if !ai_path.exists() {
        no_config_note(prompt, ai_path);
        return 1;
    }
    let slice = match checked_slice(prompt, state_path) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let file = AiProviders::load_from(ai_path);
    let merged = file.merged_with_state(&slice);
    // E1: the listing reflects the SELECTED profile
    // (the CLI's assignment), not unrelated legacy
    // state. Under a named profile the current
    // provider and the models shown are the
    // profile's resolution: its own provider/model,
    // definition models elsewhere — the remembered
    // pick and per-provider overrides are legacy
    // state the profile never reads.
    let active = match gev_ai::profile::active_profile_name(
        &slice,
        gev_ai::profile::Frontend::Cli,
        None,
    ) {
        Ok(name) => name,
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            return 1;
        }
    };
    let named = if active != gev_ai::profile::DEFAULT_PROFILE {
        let profiles_dir = ai_path
            .parent()
            .map(|d| d.join("profiles"))
            .unwrap_or_default();
        match gev_ai::profile::load_profile(&profiles_dir, &active) {
            Ok(profile) => Some(profile),
            Err(e) => {
                prompt.note(&format!("gev: {e}"));
                return 1;
            }
        }
    } else {
        None
    };
    let (cfg, profile_model): (gev_ai::client::AiConfig, Option<String>) = match &named {
        Some(profile) => match gev_ai::profile::resolve_profile_config(&file, &slice, profile) {
            Ok(cfg) => {
                let model = profile.model.clone();
                (cfg, model)
            }
            Err(e) => {
                prompt.note(&format!("gev: {e}"));
                return 1;
            }
        },
        None => (file.resolve_for_use(&slice), None),
    };
    if let Some(profile) = &named {
        println!(
            "profile '{}' is active for gev — the selection below is the profile's:",
            profile.name
        );
    }
    let current: Option<&str> = if cfg.selection_block.is_some() {
        None
    } else {
        Some(cfg.provider_name.as_str())
    };
    println!("providers:");
    for p in &merged.list {
        let marker = if Some(p.name.as_str()) == current { "*" } else { " " };
        let model = if named.is_some() {
            if Some(p.name.as_str()) == current {
                profile_model.as_deref().unwrap_or(p.model.as_str())
            } else {
                p.model.as_str()
            }
        } else {
            slice
                .model_for(&p.name)
                .filter(|m| !m.trim().is_empty())
                .unwrap_or(p.model.as_str())
        };
        let model = if model.trim().is_empty() {
            "(no model chosen)"
        } else {
            model
        };
        println!(
            "  {marker} {} — model {model} — auth {}",
            p.name,
            p.auth.as_str()
        );
    }
    if let Some(block) = &cfg.selection_block {
        println!(
            "  ! {} is the selected provider but is blocked: {}",
            block.provider_name, block.reason
        );
    }
    for err in &file.auth_errors {
        println!("  ! {err}");
    }
    0
}

/// `gev model use <name> [model]` — make a
/// provider current through the management
/// layer's explicit selection (the A6 semantics:
/// the pick moves, and a removal block recorded
/// against THAT name lifts in the same
/// transaction — name-scoped, exactly as
/// `select_provider` defines it). The optional
/// model rides the shared state transaction as a
/// SetAiModel op — the same op the ask's model
/// step persists its pick through (a model
/// selection is not a provider selection, and the
/// management layer keeps the two apart by
/// design).
pub(super) fn model_use(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
    name: &str,
    model: Option<&str>,
) -> i32 {
    if !ai_path.exists() {
        no_config_note(prompt, ai_path);
        return 1;
    }
    let Some(state_path) = state_path else {
        prompt.note(
            "gev: no state file location could be resolved, so the selection \
             cannot be saved.",
        );
        return 1;
    };
    let slice = match checked_slice(prompt, Some(state_path)) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let merged = AiProviders::load_from(ai_path).merged_with_state(&slice);
    if !merged.list.iter().any(|p| p.name == name) {
        prompt.note(&format!(
            "gev: no provider named '{name}' — see `gev model list`."
        ));
        return 1;
    }
    // C1 scoped write (§9.3): under a named profile the
    // selection lands in the profile file, never in
    // the global state slice. The one shared-infra
    // side effect kept from the legacy path is the
    // block lift: an explicit selection of a blocked
    // name lifts its removal block (the block list is
    // shared safety state, not a selection).
    let active = match gev_ai::profile::active_profile_name(
        &slice,
        gev_ai::profile::Frontend::Cli,
        None,
    ) {
        Ok(name) => name,
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            return 1;
        }
    };
    if active != gev_ai::profile::DEFAULT_PROFILE {
        let profiles_dir = ai_path
            .parent()
            .map(|d| d.join("profiles"))
            .unwrap_or_default();
        if let Err(e) = gev_ai::profile::load_profile(&profiles_dir, &active) {
            prompt.note(&format!("gev: {e}"));
            return 1;
        }
        // E2: the profile write lands FIRST; the
        // block lift follows only on its success.
        // (The order was reversed: a failed profile
        // write — e.g. the profile deleted between
        // the check above and the write — left the
        // removal block lifted although the selection
        // it belonged to never landed, silently
        // unblocking a provider nobody selected.)
        if let Err(e) = gev_ai::profile::record_selection(&profiles_dir, &active, name, model) {
            prompt.note(&format!("gev: the selection could not be saved: {e}"));
            return 1;
        }
        // The lift is computed from the slice INSIDE
        // the state transaction (E1): deciding from
        // this caller's earlier load could resurrect
        // blocks another process recorded meanwhile,
        // or drop ones it lifted.
        let name_owned = name.to_string();
        let lifted = match gev_ai::aistate::transact_state_with(
            state_path,
            &gev_ai::persist::TransactOpts::default(),
            |fresh| {
                let remaining: Vec<gev_ai::aistate::BlockedSelection> = fresh
                    .blocked
                    .iter()
                    .filter(|b| b.name != name_owned)
                    .cloned()
                    .collect();
                let lifted = remaining.len() != fresh.blocked.len();
                let ops = if lifted {
                    vec![gev_ai::aistate::AiStateOp::SetAiBlocked(remaining)]
                } else {
                    Vec::new()
                };
                Ok::<_, std::convert::Infallible>((ops, lifted))
            },
        ) {
            Ok((_, lifted)) => lifted,
            Err(e) => {
                let detail = match e {
                    gev_ai::aistate::StateTxError::Failed(e) => e.to_string(),
                    gev_ai::aistate::StateTxError::Aborted(never) => match never {},
                };
                // The selection DID land (above); only
                // the lift failed, so the provider
                // remains blocked — say exactly that.
                prompt.note(&format!(
                    "gev: '{name}' is now the provider for profile '{active}', but the \
                     removal block against it could not be lifted: {detail} — the \
                     provider remains blocked until the lift succeeds; run the \
                     selection again to retry it."
                ));
                return 1;
            }
        };
        if lifted {
            prompt.note(&format!(
                "gev: '{name}' is now the provider for profile '{active}' — and the \
                 removal block recorded against it is lifted by this \
                 explicit selection."
            ));
        } else {
            prompt.note(&format!(
                "gev: '{name}' is now the provider for profile '{active}'."
            ));
        }
        return 0;
    }
    use gev_ai::manage::SelectOutcome;
    match gev_ai::manage::select_provider(ai_path, state_path, name) {
        SelectOutcome::Landed { lifted_block, .. } => {
            if lifted_block {
                prompt.note(&format!(
                    "gev: '{name}' is now the current provider — and the \
                     removal block recorded against it is lifted by this \
                     explicit selection."
                ));
            } else {
                prompt.note(&format!("gev: '{name}' is now the current provider."));
            }
        }
        SelectOutcome::Pending { .. } => {
            prompt.note(
                "gev: the selection could not be written just now — another \
                 gev process is writing the state file. Nothing was \
                 changed; run it again.",
            );
            return 1;
        }
        SelectOutcome::Failed(failure) => {
            prompt.note(&format!("gev: the selection could not be saved: {failure}"));
            return 1;
        }
    }
    if let Some(model) = model {
        let ops = [gev_ai::aistate::AiStateOp::SetAiModel {
            provider: name.to_string(),
            model: model.to_string(),
        }];
        if let Err(e) = gev_ai::aistate::transact_state(
            state_path,
            &gev_ai::persist::TransactOpts::default(),
            &ops,
        ) {
            prompt.note(&format!(
                "gev: '{name}' is selected, but the model choice could not \
                 be saved: {e}"
            ));
            return 1;
        }
        prompt.note(&format!("gev: model {model} remembered for {name}."));
    }
    0
}

/// `gev model rm <name>` — remove a provider
/// through the management layer's removal, with
/// the A6 disclosure reported whole: what stands
/// under the name now, whether a block was
/// recorded, and the credential's fate (a removal
/// NEVER deletes a credential — it reports it
/// still-referenced or orphaned, and the orphan
/// stays stored until an explicit deletion).
pub(super) fn model_rm(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
    name: &str,
) -> i32 {
    if !ai_path.exists() {
        no_config_note(prompt, ai_path);
        return 1;
    }
    let Some(state_path) = state_path else {
        prompt.note(
            "gev: no state file location could be resolved, so the removal \
             cannot be recorded.",
        );
        return 1;
    };
    // The definition as it stands, captured before
    // the removal: the credential-fate report names
    // the reference, which the removal outcome
    // itself does not carry.
    let slice = gev_ai::aistate::load_from_path(state_path);
    let merged = AiProviders::load_from(ai_path).merged_with_state(&slice);
    let Some(provider) = merged.list.iter().find(|p| p.name == name) else {
        prompt.note(&format!(
            "gev: no provider named '{name}' — nothing was removed. See \
             `gev model list`."
        ));
        return 1;
    };
    let credential = provider.credential.clone();
    let outcome = gev_ai::manage::remove_provider(ai_path, state_path, name, None);
    use gev_ai::manage::{CredentialFate, EffectiveAftermath, RemoveDefinition};
    match outcome.definition {
        RemoveDefinition::Removed { home, .. } => {
            prompt.note(&format!(
                "gev: provider '{name}' removed (its definition lived in {home})."
            ));
        }
        RemoveDefinition::AlreadyApplied => {
            prompt.note(&format!(
                "gev: provider '{name}' is already absent — nothing was removed."
            ));
            return 1;
        }
        RemoveDefinition::NotFound { present_in } => {
            let where_ = present_in
                .map(|h| format!(" — it is defined in {h}"))
                .unwrap_or_default();
            prompt.note(&format!("gev: provider '{name}' was not removed{where_}."));
            return 1;
        }
        RemoveDefinition::Unmanaged { reason, .. } => {
            prompt.note(&format!(
                "gev: provider '{name}' could not be removed automatically: \
                 {reason} It still exists — edit ai.toml by hand to remove it."
            ));
            return 1;
        }
        RemoveDefinition::Failed(failure) => {
            prompt.note(&format!("gev: the removal failed: {failure}"));
            return 1;
        }
    }
    if let Some(backup) = &outcome.state_backup {
        prompt.note(&format!(
            "gev: the state file was malformed and was backed up to {} \
             before the removal proceeded.",
            backup.display()
        ));
    }
    if outcome.pick_cleared {
        prompt.note(
            "gev: it was the current provider; the selection was cleared with it.",
        );
    }
    if let Some(aftermath) = &outcome.aftermath {
        match aftermath {
            EffectiveAftermath::NoEffectiveChange => {}
            EffectiveAftermath::NameVacated => {
                prompt.note(&format!(
                    "gev: no other definition stands under the name '{name}' now."
                ));
            }
            EffectiveAftermath::Promoted { base_url, .. } => {
                prompt.note(&format!(
                    "gev: a different definition now stands under '{name}' \
                     ({base_url}) — that is where sends to that name would go."
                ));
            }
            EffectiveAftermath::DefaultRestored => {
                prompt.note(
                    "gev: the provider set is empty now — the built-in \
                     default (OpenRouter) stands in, as on a fresh install.",
                );
            }
        }
    }
    if outcome.selection_blocked {
        prompt.note(&format!(
            "gev: a block was recorded against '{name}': sends under that \
             name refuse until a provider is explicitly selected (`gev \
             model use <name>`)."
        ));
    }
    match &outcome.credential {
        CredentialFate::NotApplicable => {}
        CredentialFate::StillReferenced { by } => {
            prompt.note(&format!(
                "gev: the credential {credential} is still referenced by {} \
                 — it was NOT deleted.",
                by.join(", ")
            ));
        }
        CredentialFate::Orphaned => {
            prompt.note(&format!(
                "gev: the credential {credential} is no longer referenced \
                 by any provider. It remains stored — a removal never \
                 deletes a credential; delete it explicitly in gev-editor \
                 if you want it gone."
            ));
        }
    }
    0
}

/// `gev model key <name>` — set or replace a
/// stored provider's key: the masked prompt and
/// the management layer's setup wrapper, under
/// the established consent rules (the A8b flow's
/// `store_key_with_consent`, shared verbatim).
/// An env or keyless provider has no stored key
/// to set and is refused in plain terms — gev
/// never converts a provider's auth method on
/// its own.
pub(super) fn model_key(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
    name: &str,
) -> i32 {
    if !prompt.interactive() {
        prompt.note(&format!(
            "gev: setting a key needs a terminal — the key is typed with \
             input hidden. Run `gev model key {name}` in a terminal. \
             Nothing was stored."
        ));
        return 1;
    }
    if !ai_path.exists() {
        no_config_note(prompt, ai_path);
        return 1;
    }
    let slice = match checked_slice(prompt, state_path) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let merged = AiProviders::load_from(ai_path).merged_with_state(&slice);
    let Some(provider) = merged.list.iter().find(|p| p.name == name) else {
        prompt.note(&format!(
            "gev: no provider named '{name}' — see `gev model list`."
        ));
        return 1;
    };
    let provider = provider.clone();
    match provider.auth {
        gev_ai::client::AuthMethod::Stored => {}
        gev_ai::client::AuthMethod::Env => {
            prompt.note(&format!(
                "gev: '{name}' reads its key from the environment variable \
                 {} — there is no stored key to set. Set that variable in \
                 your shell instead.",
                provider.api_key_env
            ));
            return 1;
        }
        gev_ai::client::AuthMethod::None => {
            prompt.note(&format!(
                "gev: '{name}' sends no key — there is no stored key to set."
            ));
            return 1;
        }
    }
    let cfg = gev_ai::client::config_for(
        &provider,
        None,
        "",
        gev_ai::client::ContextPolicy::default(),
    );
    prompt.note(&format!(
        "gev: enter the new API key for '{name}' ({}). It is stored under \
         the credential {}, replacing any key already there.",
        provider.base_url, provider.credential
    ));
    let Some(key) = prompt.secret("API key (input hidden): ") else {
        prompt.note("gev: no key entered — nothing was stored.");
        return 1;
    };
    if key.is_empty() {
        prompt.note("gev: no key entered — nothing was stored.");
        return 1;
    }
    match store_key_with_consent(prompt, ai_path, &cfg, &key) {
        Ok(()) => 0,
        Err(code) => code,
    }
}

/// `gev model add` — add a provider interactively.
/// The flow is the A8b first-run custom flow's
/// components, invoked on demand: name → endpoint
/// → the masked key prompt → discovery and the
/// model pick — with the definition saved through
/// the management layer's add (which also selects
/// the new provider, the editor's add semantics).
/// There is NO auth-type question (A8e follow-up,
/// Jojo's amendment: the CLI never asks auth
/// type): a provider added here is Stored auth —
/// the A6g ordinary default — with a generated
/// credential id, and the key lands through
/// `store_key_with_consent`, inside which the
/// gevcard policy and plaintext-consent rules
/// apply exactly as before. Env and keyless
/// providers remain creatable in gev-editor and
/// via ai.toml. Needs a terminal; without one it
/// refuses before anything is written.
pub(super) fn model_add(prompt: &mut dyn Prompt, ai_path: &Path, state_path: Option<&Path>) -> i32 {
    if !prompt.interactive() {
        prompt.note(
            "gev: adding a provider needs a terminal — run `gev model \
             add` in a terminal. Nothing was created.",
        );
        return 1;
    }
    let Some(state_path) = state_path else {
        prompt.note(
            "gev: no state file location could be resolved, so the \
             provider cannot be saved.",
        );
        return 1;
    };
    let Some(name) = prompt
        .line("Provider name: ")
        .map(|s| s.trim().to_string())
    else {
        prompt.note("gev: setup cancelled — nothing was created.");
        return 1;
    };
    if name.is_empty() {
        prompt.note("gev: a provider name is required — nothing was created.");
        return 1;
    }
    // The Ollama profile (Jojo, 2026-12-11):
    // naming the profile takes the keyless path
    // below — the URL is the only question, no key
    // is ever asked. The name canonicalises so the
    // profile is one provider however it was typed.
    let ollama = name.eq_ignore_ascii_case("Ollama");
    let name = if ollama {
        "Ollama".to_string()
    } else {
        name
    };
    // A duplicate name is refused up front, in
    // plain terms; the management layer's own
    // duplicate refusal stands behind this as the
    // backstop for a race.
    let slice = gev_ai::aistate::load_from_path(state_path);
    let merged = AiProviders::load_from(ai_path).merged_with_state(&slice);
    if merged.list.iter().any(|p| p.name == name) {
        prompt.note(&format!(
            "gev: a provider named '{name}' already exists — remove it \
             first (`gev model rm {name}`) or pick another name. Nothing \
             was created."
        ));
        return 1;
    }
    let url_prompt = if ollama {
        format!(
            "Base URL (press Enter for {}): ",
            gev_ai::client::OLLAMA_BASE_URL
        )
    } else {
        "Base URL (e.g. https://example.com/v1): ".to_string()
    };
    let Some(base_url) = prompt
        .line(&url_prompt)
        .map(|s| s.trim().trim_end_matches('/').to_string())
    else {
        prompt.note("gev: setup cancelled — nothing was created.");
        return 1;
    };
    // For the profile, an empty answer takes the
    // local default — the URL is prefilled, not
    // required. Any other provider must name one.
    let base_url = if base_url.is_empty() && ollama {
        gev_ai::client::OLLAMA_BASE_URL.to_string()
    } else if base_url.is_empty() {
        prompt.note("gev: a base URL is required — nothing was created.");
        return 1;
    } else {
        base_url
    };
    // The key is asked BEFORE anything is created
    // (A8e follow-up): it is the flow's only
    // credential question, and cancelling it
    // cancels the whole add with nothing written.
    // The Ollama profile skips it entirely — there
    // is no key to ask for.
    let key = if ollama {
        String::new()
    } else {
        let Some(key) = prompt.secret("API key (input hidden): ") else {
            prompt.note("gev: setup cancelled — nothing was created.");
            return 1;
        };
        key
    };
    // The template lands first when there is no
    // configuration yet (the default provider and
    // the [gevcard] policy home) — the first-run
    // flow's shape, so an add on a clean home
    // leaves the same starting configuration the
    // ask's first run would.
    if !ai_path.exists() {
        gev_ai::client::ensure_template_at(ai_path);
    }
    let provider = if ollama {
        let mut provider = gev_ai::client::Provider::default_ollama();
        provider.base_url = base_url;
        provider
    } else {
        let credential = gev_ai::manage::generate_credential_id(ai_path, state_path, &name);
        gev_ai::client::Provider {
            name: name.clone(),
            base_url,
            model: String::new(),
            api_key_env: String::new(),
            auth: gev_ai::client::AuthMethod::Stored,
            credential,
        }
    };
    // E1: under a named profile the add must not
    // perform the legacy global activation (it
    // would move the remembered pick and clear
    // every removal block — legacy behavioral
    // state). The scoped add lands the definition
    // and lifts only this provider's own block;
    // the selection is then recorded into the
    // profile, so "added and selected" is true of
    // the profile the user is actually under.
    let active_profile = match gev_ai::profile::active_profile_name(
        &slice,
        gev_ai::profile::Frontend::Cli,
        None,
    ) {
        Ok(name) if name != gev_ai::profile::DEFAULT_PROFILE => Some(name),
        _ => None,
    };
    let outcome = match &active_profile {
        Some(_) => gev_ai::manage::add_provider_for_profile(ai_path, state_path, &provider),
        None => gev_ai::manage::add_provider(ai_path, state_path, &provider),
    };
    use gev_ai::manage::{AddDefinition, SelectionHalf};
    match &outcome.definition {
        AddDefinition::Appended { .. }
        | AddDefinition::StoredInState { .. }
        | AddDefinition::AlreadyCommitted => {}
        AddDefinition::Rejected(failure) => {
            prompt.note(&format!(
                "gev: the provider was not added: {failure:?} — nothing was created."
            ));
            return 1;
        }
        AddDefinition::Failed(failure) => {
            prompt.note(&format!(
                "gev: the provider could not be added: {failure} — nothing was created."
            ));
            return 1;
        }
    }
    if !matches!(outcome.selection, SelectionHalf::Landed { .. }) {
        prompt.note(
            "gev: the provider was added but could not be selected; select \
             it with `gev model use`, then ask again.",
        );
        return 1;
    }
    if let Some(profile_name) = &active_profile {
        let profiles_dir = ai_path
            .parent()
            .map(|d| d.join("profiles"))
            .unwrap_or_default();
        match gev_ai::profile::record_selection(&profiles_dir, profile_name, &name, None) {
            Ok(_) => {
                prompt.note(&format!(
                    "gev: provider {name} added and selected for profile '{profile_name}'."
                ));
            }
            Err(e) => {
                prompt.note(&format!(
                    "gev: provider {name} was added, but selecting it for profile \
                     '{profile_name}' could not be saved: {e} — select it with \
                     `gev model use {name}`."
                ));
                return 1;
            }
        }
    }
    if active_profile.is_none() {
        prompt.note(&format!("gev: provider {name} added and selected."));
    }
    if ollama {
        // The profile has no key step. The model
        // step still runs — discovery against the
        // local server is how its model is picked.
        let mut cfg = gev_ai::client::config_for(
            &provider,
            None,
            "",
            gev_ai::client::ContextPolicy::default(),
        );
        // Under a named profile the add just
        // recorded this provider INTO the profile:
        // name it on the config so the model step's
        // pick lands in the profile too (its scoped
        // write keys off `profile_name`).
        if let Some(profile_name) = &active_profile {
            cfg.profile_name = profile_name.clone();
        }
        if let Err(code) = ensure_model(prompt, Some(state_path), &mut cfg, None) {
            return code;
        }
        prompt.note(&format!(
            "gev: provider {name} is ready — ask with `gev \"question\"`."
        ));
        return 0;
    }
    // The key step: the key asked above lands
    // through the consent wrapper (the gevcard
    // policy decides the backend; plaintext needs
    // the terminal's explicit consent inside that
    // call). An empty key leaves the provider
    // configured but unauthenticated — the ask
    // route's provider-driven prompt will ask
    // again when the provider is used.
    if key.is_empty() {
        prompt.note(
            "gev: no key entered — the provider stays configured but \
             unauthenticated.",
        );
        return 1;
    }
    let cfg = gev_ai::client::config_for(
        &provider,
        None,
        "",
        gev_ai::client::ContextPolicy::default(),
    );
    if let Err(code) = store_key_with_consent(prompt, ai_path, &cfg, &key) {
        return code;
    }
    // Re-install the store: the setup may have
    // persisted the backend pointer the first
    // install read before it existed (the ask
    // route's own discipline in `prepare`).
    let store = match install_store(ai_path) {
        Ok(store) => store,
        Err(e) => {
            prompt.note(&format!(
                "gev: the credential store policy could not be loaded: {e}"
            ));
            return 1;
        }
    };
    // The model step: discovery first, manual
    // entry as the fallback — the same step the
    // ask runs for a model-less provider.
    let mut cfg = gev_ai::client::config_for(
        &provider,
        None,
        "",
        gev_ai::client::ContextPolicy::default(),
    );
    if let Err(code) = ensure_model(prompt, Some(state_path), &mut cfg, store.as_ref()) {
        return code;
    }
    prompt.note(&format!(
        "gev: provider {name} is ready — ask with `gev \"question\"`."
    ));
    0
}

/// One provider as the picker shows it — the same
/// assembly `model_list` prints (effective set
/// through `merged_with_state`, effective model,
/// the current provider marked, a blocked
/// selection shown distinctly).
pub(super) struct ProviderRow {
    pub(super) name: String,
    pub(super) model: String,
    pub(super) auth: gev_ai::client::AuthMethod,
    pub(super) current: bool,
    pub(super) blocked: bool,
}

/// The rows for the picker, over the checked
/// slice (the model verbs' fail-closed
/// discipline). The second element is the note
/// for a selection block whose name no longer
/// stands in the list at all (the vacated-name
/// shape): it has no row to mark, so it is
/// reported as a message instead.
pub(super) fn provider_rows(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
) -> Result<(Vec<ProviderRow>, Option<String>), i32> {
    let slice = checked_slice(prompt, state_path)?;
    let file = AiProviders::load_from(ai_path);
    let merged = file.merged_with_state(&slice);
    let cfg = file.resolve_for_use(&slice);
    let current: Option<&str> = if cfg.selection_block.is_some() {
        None
    } else {
        Some(cfg.provider_name.as_str())
    };
    let mut blocked_note = None;
    if let Some(block) = &cfg.selection_block {
        if !merged.list.iter().any(|p| p.name == block.provider_name) {
            blocked_note = Some(format!(
                "{} is the selected provider but is blocked: {}",
                block.provider_name, block.reason
            ));
        }
    }
    let rows = merged
        .list
        .iter()
        .map(|p| {
            let model = slice
                .model_for(&p.name)
                .filter(|m| !m.trim().is_empty())
                .unwrap_or(p.model.as_str());
            ProviderRow {
                name: p.name.clone(),
                model: if model.trim().is_empty() {
                    "(no model chosen)".to_string()
                } else {
                    model.to_string()
                },
                auth: p.auth,
                current: Some(p.name.as_str()) == current,
                blocked: cfg
                    .selection_block
                    .as_ref()
                    .map(|b| b.provider_name == p.name)
                    .unwrap_or(false),
            }
        })
        .collect();
    Ok((rows, blocked_note))
}

/// Discovery for one provider, the `ensure_model`
/// step's fetch in isolation: resolve the key
/// live, list the models under the stored-auth
/// redirect discipline when the provider is
/// Stored, plain otherwise.
pub(super) fn discover_models(
    ai_path: &Path,
    state_path: Option<&Path>,
    name: &str,
) -> Result<Vec<ModelInfo>, String> {
    let slice = match state_path {
        Some(path) => gev_ai::aistate::load_from_path(path),
        None => gev_ai::aistate::AiSlice::default(),
    };
    let merged = AiProviders::load_from(ai_path).merged_with_state(&slice);
    let Some(provider) = merged.list.iter().find(|p| p.name == name) else {
        return Err(format!("no provider named '{name}'"));
    };
    let cfg = gev_ai::client::config_for(
        provider,
        None,
        "",
        gev_ai::client::ContextPolicy::default(),
    );
    let store = install_store(ai_path)?;
    let key = gev_ai::client::resolve_key_live(&cfg, store_ref(store.as_ref())).into_key();
    if cfg.auth == gev_ai::client::AuthMethod::Stored {
        gev_ai::client::list_models_stored(&cfg.base_url, key.as_deref())
    } else {
        gev_ai::client::list_models(&cfg.base_url, key.as_deref())
    }
}
