//! Provider and model selectors: the switcher dropdown, model
//! discovery and its cache, the manual model-entry prompt and
//! their rendering. Split out of `ai_panel.rs`; the panel
//! keeps its state.

use super::*;

use super::config::{PendingSelect, key_setup_hint};
use super::providers::{PROVIDER_PRESETS, test_arm_pinned};

/// Which list the switcher dropdown is showing
/// (follow-up 4, Jojo: "make add provider a drop
/// down menu; make the model selection a separate
/// drop down menu after it"): the switcher is
/// THREE lists behind one widget — the provider
/// list, the model list for the active provider,
/// and the add-provider preset menu. Tab (or →)
/// moves provider → model, Tab (or ←) moves back;
/// the preset menu is reached from the provider
/// list's "+ add provider…" row and Esc returns
/// to the provider list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum DropMode {
    Providers,
    Models,
    Presets,
}

/// The switcher dropdown's state: which list it
/// shows, a filter typed over the model list, and
/// the selected row's index into the item list
/// (see `Model::dropdown_items`).
#[derive(Debug)]
pub(in crate::app) struct AiDropdown {
    pub(in crate::app) mode: DropMode,
    filter: String,
    selected: usize,
}

/// One selectable row of the switcher dropdown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) enum DropItem {
    /// A provider (index into `AiPanel::providers`).
    Provider(usize),
    /// The "+ add provider…" row (provider list):
    /// opens the preset menu.
    AddProvider,
    /// The "replace key" row (follow-up 3): shown
    /// only while the ACTIVE provider is a Stored
    /// one — Enter/click opens its masked
    /// credential entry in replace mode.
    ReplaceKey,
    /// A model (index into the active provider's
    /// fetched list).
    Model(usize),
    /// The current effective model, shown alone when
    /// the fetch failed.
    CurrentModel,
    /// A preset in the add-provider menu
    /// (follow-up 4): an index into
    /// `PROVIDER_PRESETS`. Only presets that are
    /// NOT already set up ever appear.
    Preset(usize),
    /// The preset menu's "Custom…" row: opens the
    /// reduced custom add form.
    CustomAdd,
    /// The model list's "type a model name…" row
    /// (follow-up 4): shown when discovery failed
    /// or offered nothing — opens the single-field
    /// manual model entry.
    ManualModel,
}

/// The manual model-entry prompt's state
/// (follow-up 4): one text field, opened from the
/// model dropdown when discovery could not supply
/// a list. Confirming saves the typed model
/// through the same per-provider persistence a
/// model pick uses.
#[derive(Debug)]
pub(in crate::app) struct ModelEntryForm {
    text: String,
    cursor: usize,
}

impl Model {
    /// Start a `GET /models` fetch for the active
    /// provider, unless this session already has its
    /// list (or one is in flight).
    pub(super) fn ai_fetch_models(&mut self) {
        let Some(provider) = self.ai.providers.get(self.ai.active_provider) else {
            return;
        };
        let provider = provider.clone();
        if self.ai.models_cache.iter().any(|(n, _)| n == &provider.name) {
            return;
        }
        if self.ai.models_for.as_deref() == Some(provider.name.as_str()) {
            return;
        }
        // A stored provider's fetch resolves through
        // the installed store and runs under the
        // stored-auth transport discipline (A6e-E4:
        // the discovery request carries the
        // credential too, so its redirects are not
        // followed either).
        let key = self.ai_provider_key_for(&provider);
        let (tx, rx) = std::sync::mpsc::channel();
        if provider.auth == ai::AuthMethod::Stored {
            ai::spawn_models_stored(provider.base_url.clone(), key, tx);
        } else {
            ai::spawn_models(provider.base_url.clone(), key, tx);
        }
        self.ai.models_rx = Some(rx);
        self.ai.models_for = Some(provider.name);
    }

    /// Drain a finished model-list fetch into the
    /// session cache (called on every event-loop
    /// iteration, streaming or not).
    pub(super) fn poll_ai_models(&mut self) {
        let Some(rx) = self.ai.models_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                if let Some(name) = self.ai.models_for.take() {
                    self.ai.models_cache.push((name, result));
                }
                self.ai_dropdown_clamp();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.ai.models_rx = Some(rx);
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                if let Some(name) = self.ai.models_for.take() {
                    self.ai.models_cache.push((
                        name,
                        Err("the model list request ended unexpectedly".to_string()),
                    ));
                }
                self.ai_dropdown_clamp();
            }
        }
    }

    /// The active provider's fetched model list, when
    /// the fetch succeeded.
    pub(super) fn ai_models_ok(&self) -> Option<&Vec<ai::ModelInfo>> {
        let provider = self.ai.providers.get(self.ai.active_provider)?;
        match self.ai.models_cache.iter().find(|(n, _)| n == &provider.name) {
            Some((_, Ok(list))) => Some(list),
            _ => None,
        }
    }

    /// The active provider's fetch error, when it
    /// failed.
    pub(super) fn ai_models_err(&self) -> Option<&str> {
        let provider = self.ai.providers.get(self.ai.active_provider)?;
        match self.ai.models_cache.iter().find(|(n, _)| n == &provider.name) {
            Some((_, Err(e))) => Some(e.as_str()),
            _ => None,
        }
    }

    /// The dropdown's current list (follow-up 4):
    /// the provider list unless a dropdown is open
    /// in another mode.
    pub(super) fn dropdown_mode(&self) -> DropMode {
        self.ai
            .dropdown
            .as_ref()
            .map(|d| d.mode)
            .unwrap_or(DropMode::Providers)
    }

    /// Whether any provider is set up at all: the
    /// model dropdown exists only then, and the
    /// chip shows "-/-" for its model segment
    /// while none is (follow-up 4).
    pub(super) fn has_provider(&self) -> bool {
        !self.ai.providers.is_empty()
    }

    /// Whether a real preset (an index into
    /// `PROVIDER_PRESETS` other than Custom) is
    /// already set up (follow-up 4): a provider in
    /// the effective list carries its name OR its
    /// endpoint. A set-up preset never appears in
    /// the preset menu — there is no menu path
    /// that ends in "provider already exists".
    pub(super) fn preset_is_setup(&self, preset: usize) -> bool {
        let Some(preset) = PROVIDER_PRESETS.get(preset) else {
            return false;
        };
        if preset.base_url.is_empty() {
            return false;
        }
        self.ai.providers.iter().any(|p| {
            p.name == preset.name
                || p.base_url.trim_end_matches('/') == preset.base_url.trim_end_matches('/')
        })
    }

    /// The preset menu's rows (follow-up 4): every
    /// real preset that is NOT already set up,
    /// then "Custom…" — always present, even when
    /// every preset is set up.
    pub(super) fn preset_menu_items(&self) -> Vec<DropItem> {
        let mut items: Vec<DropItem> = (0..PROVIDER_PRESETS.len())
            .filter(|i| !PROVIDER_PRESETS[*i].base_url.is_empty() && !self.preset_is_setup(*i))
            .map(DropItem::Preset)
            .collect();
        items.push(DropItem::CustomAdd);
        items
    }

    /// The dropdown's selectable rows for its
    /// current mode (follow-up 4):
    /// - Providers: every provider, the
    ///   add-provider row, and the replace-key row
    ///   (Stored active provider only, follow-up 3).
    /// - Models: the active provider's models that
    ///   match the filter; a failed fetch
    ///   contributes the current model plus the
    ///   manual-entry row; a pending one
    ///   contributes none (the status line says
    ///   "loading…").
    /// - Presets: the preset menu (see
    ///   `preset_menu_items`).
    pub(in crate::app) fn dropdown_items(&self) -> Vec<DropItem> {
        match self.dropdown_mode() {
            DropMode::Providers => {
                let mut items: Vec<DropItem> = (0..self.ai.providers.len())
                    .map(DropItem::Provider)
                    .collect();
                items.push(DropItem::AddProvider);
                if let Some(active) = self.ai.providers.get(self.ai.active_provider) {
                    if active.auth == ai::AuthMethod::Stored && !active.credential.is_empty() {
                        items.push(DropItem::ReplaceKey);
                    }
                }
                items
            }
            DropMode::Models => {
                if !self.has_provider() {
                    return Vec::new();
                }
                let mut items = Vec::new();
                if let Some(models) = self.ai_models_ok() {
                    let filter = self
                        .ai
                        .dropdown
                        .as_ref()
                        .map(|d| d.filter.to_lowercase())
                        .unwrap_or_default();
                    for (i, m) in models.iter().enumerate() {
                        if filter.is_empty() || m.id.to_lowercase().contains(&filter) {
                            items.push(DropItem::Model(i));
                        }
                    }
                    if models.is_empty() {
                        items.push(DropItem::ManualModel);
                    }
                } else if self.ai_models_err().is_some() {
                    items.push(DropItem::CurrentModel);
                    items.push(DropItem::ManualModel);
                }
                items
            }
            DropMode::Presets => self.preset_menu_items(),
        }
    }

    /// Keep the dropdown's selection inside its item
    /// list (the list moves under it: filters, fetches,
    /// provider switches).
    pub(super) fn ai_dropdown_clamp(&mut self) {
        let len = self.dropdown_items().len();
        if let Some(d) = &mut self.ai.dropdown {
            d.selected = if len == 0 {
                0
            } else {
                d.selected.min(len - 1)
            };
        }
    }

    /// Open the switcher on a given list, or switch
    /// the open switcher to it (follow-up 4). The
    /// selection lands on the list's natural first
    /// row: the active provider, the current model,
    /// the first menu entry. Opening the model list
    /// kicks off discovery for the active provider.
    pub(super) fn ai_open_dropdown(&mut self, mode: DropMode) {
        let selected = match mode {
            DropMode::Providers => self.ai.active_provider,
            DropMode::Models => {
                let items = self.model_items_for_open();
                items
                    .iter()
                    .position(|i| matches!(i, DropItem::Model(_) | DropItem::CurrentModel))
                    .unwrap_or(0)
            }
            DropMode::Presets => 0,
        };
        self.ai.dropdown = Some(AiDropdown {
            mode,
            filter: String::new(),
            selected,
        });
        if mode == DropMode::Models {
            self.ai_fetch_models();
            // The fetch may have been cached already;
            // recompute the landing row against the
            // real item list.
            let items = self.dropdown_items();
            if let Some(d) = &mut self.ai.dropdown {
                d.selected = items
                    .iter()
                    .position(|i| matches!(i, DropItem::Model(_) | DropItem::CurrentModel))
                    .unwrap_or(0);
            }
        }
    }

    /// The model list's items as they would be with
    /// the dropdown in Models mode (the landing-row
    /// computation in `ai_open_dropdown`).
    pub(super) fn model_items_for_open(&self) -> Vec<DropItem> {
        if !self.has_provider() {
            return Vec::new();
        }
        let mut items = Vec::new();
        if let Some(models) = self.ai_models_ok() {
            for i in 0..models.len() {
                items.push(DropItem::Model(i));
            }
            if models.is_empty() {
                items.push(DropItem::ManualModel);
            }
        } else if self.ai_models_err().is_some() {
            items.push(DropItem::CurrentModel);
            items.push(DropItem::ManualModel);
        }
        items
    }

    /// Move the open switcher to another list
    /// (follow-up 4: Tab/→ and Tab/← in the
    /// dropdown). The model list refuses to open
    /// while no provider is set up — it says so
    /// instead of opening an empty list. Switching
    /// lists never lifts a selection block: only
    /// an explicit provider selection does.
    pub(super) fn ai_switch_dropdown_mode(&mut self, mode: DropMode) {
        if mode == DropMode::Models && !self.has_provider() {
            self.ai_notice(
                "no provider is set up yet — add one first (the + add provider… row)"
                    .to_string(),
            );
            return;
        }
        self.ai_open_dropdown(mode);
    }

    /// Open or close the PROVIDER dropdown (the
    /// panel chip's provider segment and Ctrl+P
    /// both land here; follow-up 4 split the
    /// switcher — the model list has its own
    /// toggle). While a request streams, switching
    /// is disabled — the status line says why.
    pub(in crate::app) fn ai_toggle_dropdown(&mut self) {
        if self.ai.form.is_some() || self.ai.credential_form.is_some() || self.ai.model_entry.is_some() {
            return;
        }
        if self.ai.dropdown.is_some() {
            self.ai.dropdown = None;
            return;
        }
        if self.ai.streaming() {
            self.status = Some(
                "model switching is disabled while a request is streaming — Esc cancels it"
                    .to_string(),
            );
            return;
        }
        self.ai_open_dropdown(DropMode::Providers);
    }

    /// Open or close the MODEL dropdown (the chip's
    /// model segment; follow-up 4). It exists only
    /// once a provider is set up — with none, the
    /// chip shows "-/-" and this says why instead
    /// of opening.
    pub(in crate::app) fn ai_toggle_model_dropdown(&mut self) {
        if self.ai.form.is_some() || self.ai.credential_form.is_some() || self.ai.model_entry.is_some() {
            return;
        }
        if self.ai.dropdown.as_ref().map(|d| d.mode) == Some(DropMode::Models) {
            self.ai.dropdown = None;
            return;
        }
        if self.ai.streaming() {
            self.status = Some(
                "model switching is disabled while a request is streaming — Esc cancels it"
                    .to_string(),
            );
            return;
        }
        if !self.has_provider() {
            self.ai_notice(
                "no provider is set up yet — set one up first (Ctrl+P, then + add provider…)"
                    .to_string(),
            );
            return;
        }
        self.ai_open_dropdown(DropMode::Models);
    }

    /// Switch the active provider: record the
    /// choice through the management layer (A6g
    /// step 2 — the pick write and the removal-
    /// block lift it may carry are one management
    /// operation; the panel never touches the
    /// block records itself), re-resolve the
    /// config, and load its models (the dropdown
    /// stays open on the provider's row).
    ///
    /// The session-side selection stands whatever
    /// the write's outcome (the historical
    /// preference behaviour): a Pending write is
    /// retried on the poll path and its failure is
    /// announced if it never lands; a Failed write
    /// is announced at once. When no management
    /// paths exist the pick keeps the historical
    /// in-memory + preference-write path.
    /// The C1 scoped provider selection (§9.3): the
    /// write lands in the active profile file via
    /// gev-ai's `record_selection` (a provider switch
    /// clears the profile's model — C1.1), with the
    /// one shared-infra side effect the legacy path
    /// has: an explicit selection lifts the name's
    /// removal block, through the state transaction.
    /// The state slice's pick is NEVER written here.
    /// Returns false when the profile write could not
    /// be made (no profiles dir) so the caller can
    /// fall back to session-only behavior.
    pub(super) fn ai_scoped_select(&mut self, name: &str, state_path: &std::path::Path) -> bool {
        let Some(dir) = Self::profiles_dir() else {
            return false;
        };
        let profile_name = self.ai.profile.name.clone();
        // E2: the profile write lands FIRST; the
        // block lift follows only on its success (the
        // reversed order left the block lifted when
        // the profile write failed, silently
        // unblocking a provider whose selection never
        // landed).
        if let Err(e) = gev_ai::profile::record_selection(&dir, &profile_name, name, None) {
            self.ai_notice(format!(
                "the selection of {name} for profile '{profile_name}' could not be saved: {e}"
            ));
            return true;
        }
        // The lift is computed from the slice INSIDE
        // the state transaction (E1), never from this
        // panel's earlier load.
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
            Ok((_, lifted)) => {
                if lifted {
                    self.ai_reload_state();
                }
                lifted
            }
            Err(e) => {
                let detail = match e {
                    gev_ai::aistate::StateTxError::Failed(e) => e.to_string(),
                    gev_ai::aistate::StateTxError::Aborted(never) => match never {},
                };
                // The selection DID land; only the
                // lift failed, so the provider remains
                // blocked — say exactly that, and
                // refresh so the panel shows the
                // blocked truth.
                self.ai_reresolve();
                self.ai_notice(format!(
                    "{name} selected for profile '{profile_name}', but the removal \
                     block against it could not be lifted: {detail} — it remains \
                     blocked until the lift succeeds; select it again to retry"
                ));
                return true;
            }
        };
        // Refresh the resolution through the one
        // path, so the installed config is the
        // resolver's result for the updated profile.
        self.ai_reresolve();
        if lifted {
            self.ai_notice(format!(
                "{name} selected for profile '{profile_name}' — its removal block is lifted"
            ));
        } else {
            self.ai_notice(format!(
                "{name} selected for profile '{profile_name}'"
            ));
        }
        true
    }

    /// The C1 scoped model pick, through the shared
    /// `record_model_pick` (E2/N2): a pick for the
    /// profile's own provider is written into the
    /// profile (provider+model together when the
    /// profile omits its provider); a pick for any
    /// other provider is session-only and announced
    /// as unsaved (a model is bound to its provider,
    /// C1.1 — it cannot be recorded against the
    /// profile's provider, and global state is never
    /// written under a named profile). Returns true
    /// when the pick was handled under the profile
    /// regime.
    pub(super) fn ai_scoped_pick_model(&mut self, name: &str, id: &str) -> bool {
        if !self.ai_named_profile() {
            return false;
        }
        // E2/N2: the ONE shared model-pick persistence
        // operation decides the association from the
        // profile file's contents inside its locked
        // transaction — the panel's loaded copy of the
        // profile (the previous decision input) can be
        // stale against a concurrent provider switch.
        if let Some(dir) = Self::profiles_dir() {
            use gev_ai::profile::ModelPick;
            match gev_ai::profile::record_model_pick(&dir, &self.ai.profile.name, name, id) {
                Ok(ModelPick::ModelOnly) => {
                    self.ai_reresolve();
                    self.ai_notice(format!("model switched to {id} ({name})"));
                    return true;
                }
                Ok(ModelPick::ProviderAndModel) => {
                    self.ai_reresolve();
                    self.ai_notice(format!(
                        "model switched to {id} ({name}) — saved to profile '{}'",
                        self.ai.profile.name
                    ));
                    return true;
                }
                Ok(ModelPick::DifferentProvider { .. }) => {
                    // Session-only pick: fall through to
                    // the pending-override path below.
                }
                Err(e) => {
                    self.ai_notice(format!(
                        "the model choice could not be saved to profile '{}': {e}",
                        self.ai.profile.name
                    ));
                    return true;
                }
            }
        }
        {
            if let Some(provider) = self.ai.providers.get(self.ai.active_provider).cloned() {
                let mut cfg = ai::config_for(
                    &provider,
                    Some(id),
                    &self.ai.system_extra,
                    self.ai.context_policy,
                );
                cfg.profile_name = self.ai.profile.name.clone();
                // C2: a run-only pick rebuilds the
                // config from parts; the profile's
                // capabilities ride along, as its
                // name does — never a frontend switch.
                cfg.capabilities = if self.ai_named_profile() {
                    self.ai.profile.capabilities
                } else {
                    ai::Capabilities { shell: true }
                };
                self.ai.session.set_config(cfg);
            }
            // The pick stands for the NEXT turn only:
            // the freshness gate reapplies it over the
            // adopted profile resolution and consumes
            // it, rather than the gate silently
            // reverting an announced switch (E1).
            self.ai.pending_override = Some((name.to_string(), Some(id.to_string())));
            self.ai_notice(format!(
                "model switched to {id} ({name}) for the next ask only — {name} is not profile '{}' provider, so nothing was saved",
                self.ai.profile.name
            ));
        }
        true
    }

    pub(super) fn ai_switch_provider(&mut self, idx: usize) {
        if idx >= self.ai.providers.len() {
            return;
        }
        self.ai.active_provider = idx;
        let name = self.ai.providers[idx].name.clone();
        match self.manage_paths() {
            Some((ai_path, state_path)) if self.ai_named_profile() => {
                // C1 scoped write (§9.3): the selection
                // lands in the profile, never in the
                // state pick. The session-side selection
                // below stands on the panel's index, as
                // the legacy path's stands on its write.
                self.ai_scoped_select(&name, &state_path);
                let _ = ai_path;
            }
            Some((ai_path, state_path)) => {
                match gev_ai::manage::select_provider(&ai_path, &state_path, &name) {
                    gev_ai::manage::SelectOutcome::Landed {
                        lifted_block,
                        durability_uncertain,
                    } => {
                        self.ai_reload_state();
                        if lifted_block {
                            self.ai_notice(format!(
                                "{name} selected — its removal block is lifted"
                            ));
                        }
                        if durability_uncertain {
                            self.ai_notice(format!(
                                "the selection of {name} was saved — durability unconfirmed"
                            ));
                        }
                    }
                    gev_ai::manage::SelectOutcome::Pending { .. } => {
                        self.ai.pending_select = Some(PendingSelect {
                            name: name.clone(),
                            attempts: 0,
                        });
                        self.ai_notice(format!(
                            "selecting {name} — saving the choice is still unconfirmed; it will be retried"
                        ));
                    }
                    gev_ai::manage::SelectOutcome::Failed(failure) => {
                        self.ai_notice(format!(
                            "the selection of {name} could not be saved: {failure}"
                        ));
                    }
                }
            }
            None => {
                // Under a named profile there is no
                // global pick to write: the selection
                // stands on the panel's index alone.
                if !self.ai_named_profile() {
                    self.state_ai.provider = Some(name.clone());
                    self.persist_state();
                }
            }
        }
        // The explicit selection supersedes an
        // armed block on this name in the session,
        // whatever the write's outcome (the disk
        // lift is the management layer's, reported
        // above; a selection of a DIFFERENT name
        // disarms through ai_apply_provider's
        // moved-on rule, as before).
        if !self.ai_named_profile() {
            self.state_ai.provider = Some(name.clone());
        }
        if self
            .ai
            .selection_block
            .as_ref()
            .is_some_and(|b| b.provider_name == name)
        {
            self.ai.selection_block = None;
        }
        self.ai_apply_provider();
        // The provider-driven credential check
        // (A6g completion): selecting a stored
        // provider whose credential is absent opens
        // the masked key entry instead of fetching
        // models keylessly and noticing. Other
        // classes (store down, origin mismatch, an
        // Env offer) report inside the check and
        // the switch continues as before.
        if self.ai_maybe_prompt_credential(idx) {
            return;
        }
        self.ai_fetch_models();
        if let Some(d) = &mut self.ai.dropdown {
            if d.mode == DropMode::Providers {
                d.selected = idx;
            }
        }
        if let Some(cfg) = self.ai.session.config().cloned() {
            if cfg.wants_key() && self.ai_key_for(&cfg).is_none() {
                self.ai_notice(format!(
                    "{name}: key not set — {}",
                    key_setup_hint(&cfg)
                ));
            } else if cfg.model.trim().is_empty() {
                self.ai_notice(format!(
                    "{name}: no model chosen yet — pick one below"
                ));
            }
        }
    }

    /// Pick a model for the active provider: the choice
    /// is remembered per provider in state (it beats
    /// `ai.toml`'s model until changed) and the
    /// dropdown closes.
    pub(super) fn ai_pick_model(&mut self, model_idx: usize) {
        let Some(models) = self.ai_models_ok() else {
            return;
        };
        let Some(info) = models.get(model_idx) else {
            return;
        };
        let id = info.id.clone();
        let Some(provider) = self.ai.providers.get(self.ai.active_provider) else {
            return;
        };
        let name = provider.name.clone();
        if self.ai_scoped_pick_model(&name, &id) {
            self.ai.dropdown = None;
            return;
        }
        self.state_ai.set_model(&name, &id);
        self.persist_state();
        self.ai_apply_provider();
        self.ai.dropdown = None;
        self.ai_notice(format!("model switched to {id} ({name})"));
    }

    /// Keys while the switcher dropdown is open: it
    /// owns them all. The dropdown is one of three
    /// lists (follow-up 4): Tab/→ moves provider →
    /// model, Tab/← moves back, Esc in the preset
    /// menu returns to the provider list (Esc
    /// elsewhere closes, as Ctrl+P does everywhere).
    /// The operation keys (Del, Ctrl+T) are
    /// provider-list operations; in the other lists
    /// they say so instead of acting on a provider
    /// the user is not looking at.
    pub(super) fn handle_dropdown_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let mode = self.dropdown_mode();
        // The operation keys (A6g steps 3–4) run
        // first: they manage their own arm state.
        // Every other key disarms both armed
        // operations before it is handled.
        match key.code {
            KeyCode::Delete => {
                self.ai.test_arm = None;
                self.ai.test_arm_shown = None;
                if mode != DropMode::Providers {
                    self.ai_notice(
                        "provider operations live in the provider list — Tab switches lists"
                            .to_string(),
                    );
                } else if let Some(idx) = self.dropdown_target_provider() {
                    self.ai_remove_provider(idx);
                } else {
                    // No provider under the selected
                    // row (the "+ add provider…" row):
                    // say so instead of silently
                    // doing nothing (follow-up 3).
                    self.ai_notice("select a provider row to remove it".to_string());
                }
                return false;
            }
            KeyCode::Char('t' | 'T') if ctrl => {
                self.ai.remove_arm = None;
                self.ai.remove_arm_shown = None;
                if mode != DropMode::Providers {
                    self.ai_notice(
                        "provider operations live in the provider list — Tab switches lists"
                            .to_string(),
                    );
                } else if let Some(idx) = self.dropdown_target_provider() {
                    self.ai_test_connection(idx, "Ctrl+T");
                } else {
                    // No provider under the selected
                    // row (the "+ add provider…" row):
                    // say so instead of silently
                    // doing nothing (follow-up 3,
                    // manual feedback: "Ctrl+T does
                    // nothing").
                    self.ai_notice(
                        "select a provider row to test its connection".to_string(),
                    );
                }
                return false;
            }
            _ => {}
        }
        // Navigation does NOT disarm (follow-up 3):
        // arrowing to re-check the row an operation
        // is armed on must not cancel the
        // confirmation — with the old disarm-on-any-
        // key, Del → arrow → Del re-armed forever
        // and read as completely broken. List
        // switches (Tab/←/→) do not disarm either —
        // they are navigation in the same sense.
        // Every other key still disarms both arms.
        if !matches!(
            key.code,
            KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right
        ) {
            self.ai.remove_arm = None;
            self.ai.remove_arm_shown = None;
            self.ai.test_arm = None;
            self.ai.test_arm_shown = None;
        }
        match key.code {
            KeyCode::Esc => {
                if mode == DropMode::Presets {
                    // The preset menu is a submenu of
                    // the provider list: Esc steps
                    // back to it rather than closing.
                    self.ai_open_dropdown(DropMode::Providers);
                } else {
                    self.ai.dropdown = None;
                }
            }
            KeyCode::Char('p' | 'P') if ctrl => self.ai.dropdown = None,
            KeyCode::Tab | KeyCode::Right => {
                match mode {
                    DropMode::Providers => self.ai_switch_dropdown_mode(DropMode::Models),
                    DropMode::Models => self.ai_switch_dropdown_mode(DropMode::Providers),
                    DropMode::Presets => self.ai_switch_dropdown_mode(DropMode::Providers),
                }
            }
            KeyCode::BackTab | KeyCode::Left => {
                match mode {
                    DropMode::Models => self.ai_switch_dropdown_mode(DropMode::Providers),
                    DropMode::Providers => self.ai_switch_dropdown_mode(DropMode::Models),
                    DropMode::Presets => self.ai_switch_dropdown_mode(DropMode::Providers),
                }
            }
            KeyCode::Up => {
                if let Some(d) = &mut self.ai.dropdown {
                    d.selected = d.selected.saturating_sub(1);
                }
            }
            KeyCode::Down => {
                let len = self.dropdown_items().len();
                if let Some(d) = &mut self.ai.dropdown {
                    d.selected = (d.selected + 1).min(len.saturating_sub(1));
                }
            }
            KeyCode::Enter => {
                let items = self.dropdown_items();
                let selected = self.ai.dropdown.as_ref().map(|d| d.selected);
                match selected.and_then(|s| items.get(s).copied()) {
                    Some(item) => self.ai_dropdown_enter(item),
                    None => {}
                }
            }
            KeyCode::Backspace => {
                if mode == DropMode::Models {
                    if let Some(d) = &mut self.ai.dropdown {
                        d.filter.pop();
                    }
                    self.ai_dropdown_refilter_select();
                }
            }
            KeyCode::Char(c) if !ctrl => {
                match mode {
                    DropMode::Models => {
                        if let Some(d) = &mut self.ai.dropdown {
                            d.filter.push(c);
                        }
                        self.ai_dropdown_refilter_select();
                    }
                    DropMode::Providers => {
                        // Typing in the provider list
                        // is a model search (the
                        // combined list's old
                        // behaviour): it switches to
                        // the model list with the
                        // typed filter.
                        if self.has_provider() {
                            self.ai_open_dropdown(DropMode::Models);
                            if let Some(d) = &mut self.ai.dropdown {
                                d.filter.push(c);
                            }
                            self.ai_dropdown_refilter_select();
                        }
                    }
                    DropMode::Presets => {}
                }
            }
            _ => {}
        }
        false
    }

    /// Open the manual model-entry prompt (the
    /// model list's "type a model name…" row;
    /// follow-up 4), prefilled with the current
    /// effective model so the common case is an
    /// edit, not a retype.
    pub(super) fn ai_open_model_entry(&mut self) {
        let current = self
            .ai
            .session
            .config()
            .map(|c| c.model.clone())
            .unwrap_or_default();
        self.ai.dropdown = None;
        let cursor = current.chars().count();
        self.ai.model_entry = Some(ModelEntryForm {
            text: current,
            cursor,
        });
    }

    /// Confirm the manual model entry: the typed
    /// model is saved for the active provider
    /// through the same per-provider persistence a
    /// model pick uses (`state_ai.set_model` +
    /// `persist_state`). An empty entry is a
    /// notice, not a save — it would clear the
    /// provider's model silently.
    pub(super) fn ai_model_entry_confirm(&mut self) {
        let Some(entry) = self.ai.model_entry.take() else {
            return;
        };
        let id = entry.text.trim().to_string();
        if id.is_empty() {
            self.ai_notice("no model was entered — nothing was saved".to_string());
            return;
        }
        let Some(provider) = self.ai.providers.get(self.ai.active_provider) else {
            return;
        };
        let name = provider.name.clone();
        if self.ai_scoped_pick_model(&name, &id) {
            return;
        }
        self.state_ai.set_model(&name, &id);
        self.persist_state();
        self.ai_apply_provider();
        self.ai_notice(format!("model switched to {id} ({name})"));
    }

    /// Keys while the manual model-entry prompt is
    /// open: it owns them all (text editing, Enter
    /// confirms, Esc cancels).
    pub(super) fn handle_model_entry_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.ai.model_entry = None,
            KeyCode::Enter => self.ai_model_entry_confirm(),
            KeyCode::Backspace => {
                if let Some(e) = &mut self.ai.model_entry {
                    if e.cursor > 0 {
                        let byte = e
                            .text
                            .char_indices()
                            .nth(e.cursor - 1)
                            .map(|(b, _)| b)
                            .unwrap_or(0);
                        e.text.remove(byte);
                        e.cursor -= 1;
                    }
                }
            }
            KeyCode::Delete => {
                if let Some(e) = &mut self.ai.model_entry {
                    let byte = e
                        .text
                        .char_indices()
                        .nth(e.cursor)
                        .map(|(b, _)| b)
                        .unwrap_or(e.text.len());
                    if byte < e.text.len() {
                        e.text.remove(byte);
                    }
                }
            }
            KeyCode::Left => {
                if let Some(e) = &mut self.ai.model_entry {
                    e.cursor = e.cursor.saturating_sub(1);
                }
            }
            KeyCode::Right => {
                if let Some(e) = &mut self.ai.model_entry {
                    let n = e.text.chars().count();
                    e.cursor = (e.cursor + 1).min(n);
                }
            }
            KeyCode::Home => {
                if let Some(e) = &mut self.ai.model_entry {
                    e.cursor = 0;
                }
            }
            KeyCode::End => {
                if let Some(e) = &mut self.ai.model_entry {
                    e.cursor = e.text.chars().count();
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(e) = &mut self.ai.model_entry {
                    let pos = e.cursor;
                    let byte = e
                        .text
                        .char_indices()
                        .nth(pos)
                        .map(|(b, _)| b)
                        .unwrap_or(e.text.len());
                    e.text.insert(byte, c);
                    e.cursor = pos + 1;
                }
            }
            _ => {}
        }
        false
    }

    /// Enter on a switcher-dropdown row — "open
    /// this row" (follow-up 3, manual feedback:
    /// edit belongs on Enter, not Ctrl+E). A
    /// provider row that is NOT active switches to
    /// it (the dropdown stays open, as a switch
    /// always has); a provider row that IS already
    /// active opens its edit form — so the setup
    /// flow is Enter (switch) → Enter again (edit).
    /// Model rows pick, the current-model row
    /// closes, the add row opens the add form, all
    /// as before. The mouse click dispatch shares
    /// this exact rule.
    pub(in crate::app) fn ai_dropdown_enter(&mut self, item: DropItem) {
        match item {
            DropItem::Provider(i) => {
                // The one exception to "active
                // opens edit": while a selection
                // block is armed, the panel is
                // showing a blocked stand-in, and an
                // explicit Enter on ANY provider row
                // is the selection that lifts the
                // block (the A6d follow-up / A6f-3
                // carried rule) — whether the row is
                // the blocked provider itself or the
                // listed provider the user moves to.
                // It is a selection, not an edit.
                if i == self.ai.active_provider && self.ai.selection_block.is_none() {
                    // A Stored active provider whose
                    // credential is absent gets its
                    // automatic key prompt first (the
                    // provider-driven rule — this is
                    // the §3 re-select flow); every
                    // other case (key present, Env
                    // offer reported, None) falls
                    // through to the edit form.
                    if !self.ai_maybe_prompt_credential(i) {
                        self.ai_open_edit_form(i);
                    }
                } else {
                    self.ai_switch_provider(i);
                }
            }
            DropItem::AddProvider => {
                // The add row opens the preset menu
                // (follow-up 4), not a form.
                self.ai_open_dropdown(DropMode::Presets);
            }
            DropItem::Preset(i) => self.ai_add_preset(i),
            DropItem::CustomAdd => self.ai_open_add_form(),
            DropItem::ReplaceKey => {
                let idx = self.ai.active_provider;
                self.ai_open_credential_form_inner(idx, false);
            }
            DropItem::Model(i) => self.ai_pick_model(i),
            DropItem::CurrentModel => self.ai.dropdown = None,
            DropItem::ManualModel => self.ai_open_model_entry(),
        }
    }

    /// A plain click on a switcher-dropdown row
    /// (follow-up 3): the mouse twin of Enter on
    /// that row — it routes through the same
    /// `ai_dropdown_enter` dispatch, so a click on
    /// an inactive provider switches (and the
    /// provider-driven credential prompt still
    /// fires) and a click on the active provider
    /// opens its edit form. Armed operations are
    /// disarmed first, exactly as a non-operation
    /// keypress in the dropdown disarms them.
    pub(in crate::app) fn ai_dropdown_click(&mut self, item: DropItem) {
        self.ai.remove_arm = None;
        self.ai.remove_arm_shown = None;
        self.ai.test_arm = None;
        self.ai.test_arm_shown = None;
        // Land the dropdown's selection on the
        // clicked row, as if the user had arrowed
        // to it before pressing Enter.
        if let Some(pos) = self.dropdown_items().iter().position(|i| *i == item) {
            if let Some(d) = &mut self.ai.dropdown {
                d.selected = pos;
            }
        }
        self.ai_dropdown_enter(item);
    }

    /// After a filter edit, land the selection on the
    /// first model row (or the first row at all): the
    /// row it was on may have been filtered away.
    pub(super) fn ai_dropdown_refilter_select(&mut self) {
        let items = self.dropdown_items();
        let first_model = items
            .iter()
            .position(|i| matches!(i, DropItem::Model(_)))
            .unwrap_or(0);
        if let Some(d) = &mut self.ai.dropdown {
            d.selected = first_model.min(items.len().saturating_sub(1));
        }
    }

    /// The provider an operation key in the
    /// dropdown acts on: the selected row's
    /// provider, or — when a model row of the
    /// active provider is selected — the active
    /// provider (its models are what the row
    /// belongs to). The add row has no provider.
    pub(super) fn dropdown_target_provider(&self) -> Option<usize> {
        let items = self.dropdown_items();
        let selected = self.ai.dropdown.as_ref().map(|d| d.selected)?;
        match items.get(selected).copied() {
            Some(DropItem::Provider(i)) => Some(i),
            Some(DropItem::Model(_))
            | Some(DropItem::CurrentModel)
            | Some(DropItem::ReplaceKey) => Some(self.ai.active_provider),
            _ => None,
        }
    }

    /// The panel's inner width at the current
    /// terminal size, or the last drawn width when
    /// the size was never initialized; `None` when
    /// neither is known (before any draw in a test
    /// harness — the real app seeds `term_size` at
    /// startup).
    pub(super) fn ai_panel_width(&self) -> Option<usize> {
        if self.term_size.0 > 0 {
            Some(
                (self.term_size.0 as usize)
                    .saturating_sub(if self.framed() { 2 } else { 0 }),
            )
        } else {
            self.ai.rect.map(|rect| rect.width as usize)
        }
    }

    /// Render the AI panel into `rect` (a top-bordered
    /// block at the content area's bottom): transcript,
    /// preview line, input. Returns the input cursor's
    /// terminal position. Records the panel rect and
    /// the thinking-header rows for the mouse handler.
    /// The switcher dropdown's display lines, windowed
    /// so the selected row stays visible: a header, the
    /// provider rows, the add row, a models status line
    /// when the list is loading / failed / filtered
    /// empty, then the model rows.
    /// Test-only convenience wrapper (production
    /// rendering uses `ai_dropdown_lines_and_hits`
    /// directly, for the click hits).
    #[cfg(test)]
    pub(in crate::app) fn ai_dropdown_lines(&self, ui: &crate::theme::UiTheme) -> Vec<Line<'static>> {
        self.ai_dropdown_lines_and_hits(ui).0
    }

    /// The dropdown's rendered lines plus its click
    /// hits: (line offset within the returned lines,
    /// dropdown item) for every selectable row —
    /// header and status lines carry no hit
    /// (follow-up 3).
    pub(super) fn ai_dropdown_lines_and_hits(
        &self,
        ui: &crate::theme::UiTheme,
    ) -> (Vec<Line<'static>>, Vec<(usize, DropItem)>) {
        let muted = Style::default().fg(Color::DarkGray);
        let selected_style = Style::default().fg(Color::Black).bg(ui.accent);
        let dropdown = self.ai.dropdown.as_ref();
        let filter = dropdown.map(|d| d.filter.clone()).unwrap_or_default();
        let selected = dropdown.map(|d| d.selected).unwrap_or(0);
        let items = self.dropdown_items();
        let active_name = self
            .ai
            .providers
            .get(self.ai.active_provider)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let mode = self.dropdown_mode();
        let mut header = match mode {
            DropMode::Providers => {
                format!(" providers · Enter open · Del remove · ^T test · Tab → models")
            }
            DropMode::Models => format!(" models for {active_name} · Tab → providers"),
            DropMode::Presets => {
                " add provider — pick a preset (its name + endpoint are handled for you), or Custom…"
                    .to_string()
            }
        };
        if mode == DropMode::Models && !filter.is_empty() {
            header.push_str(&format!(" · filter: {filter}"));
        }
        let mut rows: Vec<(Option<usize>, Line<'static>)> =
            vec![(None, Line::from(Span::styled(header, muted)))];
        // An armed operation shows ITSELF here
        // (follow-up 3, manual feedback: the arm
        // notice alone lands in the transcript
        // behind the dropdown, so a two-press
        // operation read as doing nothing). The
        // removal arm and the connection-test arm
        // are mutually exclusive.
        let arm_style = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        // The arm lines are wrapped at the panel
        // width (E2 blocker): a single unwrapped
        // row truncates mid-clause at any ordinary
        // width, the charge wording included. With
        // no known width (a direct call before any
        // draw) the line stays whole, as before.
        let arm_width = self.ai_panel_width();
        let push_arm = |rows: &mut Vec<(Option<usize>, Line<'static>)>, text: String| {
            match arm_width {
                Some(w) => {
                    for seg in render::wrap_text(&text, w.max(1)) {
                        rows.push((None, Line::from(Span::styled(seg, arm_style))));
                    }
                }
                None => rows.push((None, Line::from(Span::styled(text, arm_style)))),
            }
        };
        if let Some(name) = &self.ai.remove_arm {
            push_arm(
                &mut rows,
                format!(" press Del again to remove {name} — this cannot be undone"),
            );
        } else if let Some(name) = &self.ai.test_arm {
            let key_label = self.test_arm_key_label();
            push_arm(&mut rows, test_arm_pinned(&key_label, name));
        }
        // Header + arm lines are pinned above the
        // windowed list rows below (E2 blocker).
        let pinned_rows = rows.len();
        let mut status_shown = false;
        for (item_idx, item) in items.iter().enumerate() {
            if matches!(
                item,
                DropItem::Model(_) | DropItem::CurrentModel | DropItem::ManualModel
            ) && !status_shown
            {
                status_shown = true;
                if let Some(err) = self.ai_models_err() {
                    rows.push((
                        None,
                        Line::from(Span::styled(format!(" models: {err}"), muted)),
                    ));
                }
            }
            let style = if item_idx == selected {
                selected_style
            } else {
                Style::default()
            };
            let text = match item {
                DropItem::Provider(i) => {
                    let p = &self.ai.providers[*i];
                    let mut t = format!(" provider: {}", p.name);
                    if *i == self.ai.active_provider {
                        t.push_str(" (active)");
                    }
                    if p.wants_key() && self.ai_provider_key_for(p).is_none() {
                        t.push_str(" · key not set");
                    }
                    t
                }
                DropItem::AddProvider => " + add provider…".to_string(),
                DropItem::ReplaceKey => format!(" replace key — {active_name}"),
                DropItem::Model(i) => {
                    let mut t = String::new();
                    if let Some(m) = self.ai_models_ok().and_then(|list| list.get(*i)) {
                        t = format!(" {}", m.id);
                        // The shared gev-ai annotation
                        // (A8e follow-up 3): the same
                        // string the CLI picker renders,
                        // so the two hosts cannot drift.
                        // A model with nothing reported
                        // renders exactly as before.
                        if let Some(ann) = m.capability_annotation() {
                            t.push_str(&format!(" · {ann}"));
                        }
                        if m.free {
                            t.push_str(" · FREE");
                        }
                    }
                    t
                }
                DropItem::CurrentModel => {
                    let cur = self
                        .ai
                        .session
                        .config()
                        .map(|c| c.model.clone())
                        .unwrap_or_default();
                    format!(" {cur} (current)")
                }
                DropItem::Preset(i) => {
                    let preset = &PROVIDER_PRESETS[*i];
                    format!(" {} — {}", preset.name, preset.base_url)
                }
                DropItem::CustomAdd => {
                    " Custom… — your own name + endpoint".to_string()
                }
                DropItem::ManualModel => " type a model name…".to_string(),
            };
            rows.push((Some(item_idx), Line::from(Span::styled(text, style))));
        }
        if !status_shown && mode == DropMode::Models {
            if self.ai_models_err().is_none() && self.ai_models_ok().is_none() {
                rows.push((
                    None,
                    Line::from(Span::styled(" models: loading…".to_string(), muted)),
                ));
            } else if self.ai_models_ok().is_some()
                && !items.iter().any(|i| matches!(i, DropItem::Model(_)))
            {
                rows.push((
                    None,
                    Line::from(Span::styled(
                        format!(" models: no match for \"{filter}\""),
                        muted,
                    )),
                ));
            }
        }
        // Window the list rows around the selected
        // row, with the header and any arm lines
        // PINNED above the window (E2 blocker):
        // feedback the windowing scrolls past is
        // feedback the user never sees, and a
        // two-press operation's disclosure must
        // survive navigation exactly as it does in
        // the command suggestions.
        let visible = self.ai.last_visible.max(1);
        let pinned_shown = pinned_rows.min(visible);
        let body_visible = visible - pinned_shown;
        let split = pinned_rows.min(rows.len());
        let (pinned, body) = rows.split_at(split);
        let mut windowed: Vec<(Option<usize>, Line<'static>)> =
            pinned.iter().take(pinned_shown).cloned().collect();
        if body_visible > 0 {
            let total = body.len();
            let start = if total <= body_visible {
                0
            } else {
                let sel_row = body
                    .iter()
                    .position(|(idx, _)| *idx == Some(selected))
                    .unwrap_or(0);
                sel_row
                    .saturating_sub(body_visible - 1)
                    .min(total.saturating_sub(body_visible))
            };
            windowed.extend(body.iter().skip(start).take(body_visible).cloned());
        }
        let hits: Vec<(usize, DropItem)> = windowed
            .iter()
            .enumerate()
            .filter_map(|(off, (idx, _))| idx.map(|i| (off, items[i])))
            .collect();
        let lines = windowed.into_iter().map(|(_, line)| line).collect();
        (lines, hits)
    }

    /// Render the manual model-entry prompt into
    /// the panel's inner rect (follow-up 4): one
    /// text field for a model id, used when the
    /// endpoint's discovery failed or offered
    /// nothing. Returns the text cursor position.
    pub(super) fn render_model_entry(
        &self,
        frame: &mut Frame,
        inner: Rect,
        ui: &crate::theme::UiTheme,
    ) -> (u16, u16) {
        use unicode_width::UnicodeWidthChar as _;
        let entry = self.ai.model_entry.as_ref().expect("the prompt is open");
        let accent = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(Color::DarkGray);
        let provider = self
            .ai
            .providers
            .get(self.ai.active_provider)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let lines: Vec<Line<'static>> = vec![
            Line::from(Span::styled(
                format!(" model for {provider} — type a model name"),
                accent,
            )),
            Line::from(vec![
                Span::styled(" Model      : ".to_string(), accent),
                Span::raw(if entry.text.is_empty() {
                    "the model id, exactly as the provider names it".to_string()
                } else {
                    entry.text.clone()
                }),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                " Enter save this model · Esc cancel — discovery could not supply a list, so the name is typed instead of picked",
                muted,
            )),
        ];
        frame.render_widget(Paragraph::new(lines), inner);
        let before: usize = entry
            .text
            .chars()
            .take(entry.cursor)
            .map(|c| c.width().unwrap_or(0))
            .sum();
        (
            (inner.x + 14 + before as u16).min(inner.x + inner.width.saturating_sub(1)),
            (inner.y + 1).min(inner.y + inner.height.saturating_sub(1)),
        )
    }
}
