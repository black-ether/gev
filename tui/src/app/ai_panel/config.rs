//! Profile and provider resolution: which C1 profile the panel
//! stands under, the config each resolution installs, the
//! open-time state reconcile and the send-time freshness gate.
//! Split out of `ai_panel.rs`; the panel keeps its state and
//! its open path.

use super::*;

/// A provider selection awaiting its
/// management-layer retry (see
/// `AiPanel::pending_select`).
#[derive(Debug)]
pub(in crate::app) struct PendingSelect {
    pub(super) name: String,
    pub(super) attempts: u32,
}

/// How a config's missing key gets fixed, worded for
/// its auth method (A6d): a `stored` provider is never
/// told to set an env var — it names the credential
/// reference and points at the store and its policy
/// (the store is live since A6e-E4; the precise
/// refusal class is worded at send time). An `env`
/// provider gets BOTH of its options in the one
/// notice (A6g completion follow-up 2): set the
/// variable in the shell, or switch the provider to
/// a stored key through its edit form — conversion
/// is an explicit choice, never silent, and existing
/// env providers are not migrated.
pub(super) fn key_setup_hint(cfg: &ai::AiConfig) -> String {
    match cfg.auth {
        ai::AuthMethod::Stored => format!(
            "its stored credential ({}) can't be read — check the gevcard credential store and the [gevcard] storage policy in ai.toml",
            cfg.credential
        ),
        _ => format!(
            "set {} in your shell, or switch this provider to a stored key (open it with Enter, cycle Auth to stored, save; the masked key prompt follows)",
            cfg.api_key_env
        ),
    }
}

/// The key-setup notice text for a config whose key
/// is missing: names the fix and the config file,
/// exactly as the Phase-1 status-line refusal did —
/// it now lives inside the panel.
pub(super) fn ai_setup_notice(cfg: &ai::AiConfig) -> String {
    let path = ai::ai_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "~/.config/gev/ai.toml".to_string());
    format!(
        "AI isn't set up for {}: {} (config: {path}) — or press Ctrl+P to switch provider",
        cfg.provider_name,
        key_setup_hint(cfg)
    )
}

impl Model {
    /// (Re)load the provider set from both homes,
    /// thread the state's removal blocks into it,
    /// resolve the effective config through the
    /// engine's one resolution, and apply it to
    /// the session. Used at panel open (a fresh
    /// load: an ai.toml edit takes effect) and
    /// after every management-layer operation the
    /// panel drives (A6g), so the working list,
    /// the active index, and the armed block
    /// always reflect what the operation left on
    /// disk. Returns the resolved config, the
    /// load's auth-rejection wordings, and the
    /// explicitly requested provider name (the
    /// remembered pick, else the config selector)
    /// for the caller's notices.
    /// The profiles directory beside `ai.toml`.
    pub(super) fn profiles_dir() -> Option<std::path::PathBuf> {
        ai::ai_path()
            .and_then(|p| p.parent().map(|d| d.join("profiles")))
    }

    /// Whether the panel currently stands under a
    /// named profile (C1 closed regime).
    pub(super) fn ai_named_profile(&self) -> bool {
        !self.ai.profile.name.is_empty() && !self.ai.profile.is_default()
    }

    /// Whether the panel stands under the profile
    /// regime: a named profile is bound, or a profile
    /// load failure is outstanding. In this regime the
    /// shared resolver's result is the only config the
    /// panel may install (see `resolved_cfg`).
    pub(super) fn ai_profile_regime(&self) -> bool {
        self.ai.profile_error.is_some() || self.ai_named_profile()
    }

    /// (Re)load the session's BOUND profile into
    /// panel state (C1.5): the first load binds the
    /// session to the editor's then-current
    /// assignment; every later load re-reads that
    /// same profile's CURRENT contents, whatever the
    /// assignment now says. A load failure is
    /// recorded as `profile_error` and the built-in
    /// stands in state only — resolution refuses
    /// through the blocked stand-in, never through
    /// the fallback.
    pub(super) fn ai_load_profile(&mut self) {
        // The editor passes no invocation name, so
        // this cannot fail (validation applies to
        // explicit names only); the assignment it
        // returns is still validated at load below.
        let name = match &self.ai.bound_profile {
            Some(bound) => bound.clone(),
            None => gev_ai::profile::active_profile_name(
                &self.state_ai,
                gev_ai::profile::Frontend::Editor,
                None,
            )
            .unwrap_or_else(|_| gev_ai::profile::DEFAULT_PROFILE.to_string()),
        };
        if self.ai.bound_profile.is_none() {
            self.ai.bound_profile = Some(name.clone());
        }
        let loaded = match Self::profiles_dir() {
            Some(dir) => gev_ai::profile::load_profile(&dir, &name),
            None if name == gev_ai::profile::DEFAULT_PROFILE => {
                Ok(gev_ai::profile::Profile::builtin_default())
            }
            None => Err(gev_ai::profile::ProfileError::Io(
                "no configuration location could be resolved".to_string(),
            )),
        };
        match loaded {
            Ok(profile) => {
                self.ai.profile = profile;
                self.ai.profile_error = None;
            }
            Err(e) => {
                self.ai.profile = gev_ai::profile::Profile::builtin_default();
                self.ai.profile_error = Some(e.to_string());
            }
        }
    }

    pub(super) fn ai_reresolve(&mut self) -> (ai::AiConfig, Vec<String>, Option<String>) {
        let parsed = ai::load_providers();
        // C1: the editor's assigned profile is loaded
        // first; under a named profile the behavioral
        // layer (selection, prompt, policy) comes from
        // it alone.
        self.ai_load_profile();
        // A6f-3 (carried requirement 4) via A7e:
        // the effective set is built from the
        // complete state snapshot through the
        // engine's one assembly — the snapshot's
        // fallback definitions merged in and its
        // removal blocks threaded as part of the
        // input, so the resolution below enforces
        // them through the same blocked stand-in as
        // an auth rejection and no step of that
        // threading is the panel's to remember (or
        // forget). The blocks' lifecycle
        // (set/cleared) remains the management
        // layer's; the panel's own block-LIFT rule
        // stays in `ai_apply_provider`.
        let merged = parsed.merged_with_state(&self.state_ai);
        self.ai.providers = merged.list.clone();
        self.ai.system_extra = merged.system_prompt_extra.clone();
        self.ai.context_policy = merged.context_policy;
        self.ai.log_dir_cfg = merged.log_dir.clone();
        // The name the user explicitly selected, when
        // either selection source names one: the
        // remembered choice wins over the config's
        // `provider` selector, matching resolution's
        // own order.
        let requested = self
            .state_ai
            .provider
            .clone()
            .or_else(|| merged.preferred.clone());
        // The active provider, by the engine's
        // resolution rule: the remembered choice,
        // else the config's `provider` selector, else
        // the first entry — located in the merged
        // list for the panel's index bookkeeping.
        // When the selected provider was rejected for
        // an invalid authentication definition the
        // resolution is the blocked stand-in (A6d
        // follow-up): its name is in no list, the
        // index falls back to 0 as bookkeeping only,
        // and the block is armed for
        // `ai_apply_provider` to apply.
        let selected = if let Some(error) = self.ai.profile_error.clone() {
            // D4: the bound profile cannot load — the
            // blocked stand-in carries the refusal,
            // naming the BOUND profile (the assignment
            // may since have moved; the session has
            // not); nothing falls back to legacy
            // resolution.
            let block = ai::SelectionBlock {
                provider_name: self
                    .ai
                    .bound_profile
                    .clone()
                    .unwrap_or_else(|| "profile".to_string()),
                reason: error,
            };
            self.ai.system_extra = String::new();
            ai::blocked_config(&block, "", self.ai.context_policy)
        } else if self.ai_named_profile() {
            match gev_ai::profile::resolve_profile_config(&parsed, &self.state_ai, &self.ai.profile) {
                Ok(cfg) => {
                    self.ai.system_extra = cfg.system_prompt_extra.clone();
                    self.ai.context_policy = cfg.context_policy;
                    cfg
                }
                Err(reason) => {
                    // The resolver refused (e.g. the
                    // profile names an undefined
                    // provider): the stand-in carries
                    // the PROFILE's own prompt layer
                    // and policy, never the legacy
                    // merged ones.
                    let block = ai::SelectionBlock {
                        provider_name: self.ai.profile.name.clone(),
                        reason,
                    };
                    let extra = self
                        .ai
                        .profile
                        .system_prompt_extra
                        .clone()
                        .unwrap_or_default();
                    let policy = self.ai.profile.context_policy.unwrap_or_default();
                    self.ai.system_extra = extra.clone();
                    self.ai.context_policy = policy;
                    ai::blocked_config(&block, &extra, policy)
                }
            }
        } else {
            merged.resolve(self.state_ai.provider.as_deref(), None)
        };
        if self.ai_profile_regime() {
            self.ai.resolved_cfg = Some(selected.clone());
        }
        self.ai.selection_block = selected.selection_block.clone();
        self.ai.active_provider = self
            .ai
            .providers
            .iter()
            .position(|p| p.name == selected.provider_name)
            .unwrap_or(0);
        self.ai_apply_provider();
        let auth_errors = merged
            .auth_errors
            .iter()
            .map(|e| e.to_string())
            .collect();
        (selected, auth_errors, requested)
    }

    /// Resolve the panel's effective config from the
    /// active provider plus the remembered per-provider
    /// model override — through the engine's one
    /// resolution implementation (`config_for`, the
    /// assembly half of `AiProviders::resolve`), so
    /// the panel and any other host resolve
    /// identically, the trimmed-override rule
    /// included (A6b).
    ///
    /// While a selection block is armed (A6d
    /// follow-up), the blocked stand-in is applied
    /// instead: no listed provider's config may take
    /// the session over, or a send would reach the
    /// substitute. The block lifts here only when
    /// the remembered selection has explicitly moved
    /// to another listed provider — a switch in the
    /// dropdown, or a provider added and selected in
    /// the form: both write the pick before applying,
    /// so the pick naming a different listed provider
    /// is exactly the superseding user action. A
    /// model pick for the displayed provider writes
    /// no pick and so never lifts it.
    pub(super) fn ai_apply_provider(&mut self) {
        // A7f.2 fail-closed (S3): the open-time
        // reconcile could not read the fresh state,
        // so no resolution from the stale slice may
        // install a sendable config — the blocked
        // stand-in is the only config, whatever the
        // pick does, until a successful reconcile or
        // reload clears the failure.
        if let Some(reason) = self.ai.state_unreliable.clone() {
            let name = self
                .state_ai
                .provider
                .clone()
                .or_else(|| {
                    self.ai
                        .providers
                        .get(self.ai.active_provider)
                        .map(|p| p.name.clone())
                })
                .unwrap_or_else(|| "provider".to_string());
            let block = ai::SelectionBlock {
                provider_name: name,
                reason,
            };
            let cfg = ai::blocked_config(
                &block,
                &self.ai.system_extra,
                self.ai.context_policy,
            );
            self.ai.session.set_config(cfg);
            return;
        }
        // C1 profile regime (E1 rework): the shared
        // resolver is authoritative. The panel
        // installs exactly the config the last
        // resolution produced — a real config or the
        // blocked stand-in — and NEVER rebuilds one
        // from its provider index, its state pick or
        // the legacy merged layers: that rebuild was
        // the substitution path behind B1 (a state
        // pick "moving on" from a missing profile's
        // block) and B2 (providers[0] standing in for
        // an undefined profile provider). Panel
        // gestures that change the desired selection
        // write through the profile first and refresh
        // the resolution (see `ai_refresh_resolved`),
        // so this stays a pure install.
        if self.ai_profile_regime() {
            if let Some(cfg) = self.ai.resolved_cfg.clone() {
                self.ai.session.set_config(cfg);
            }
            return;
        }
        if let Some(block) = self.ai.selection_block.clone() {
            let moved_on = self.state_ai.provider.as_deref().is_some_and(|pick| {
                pick != block.provider_name && self.ai.providers.iter().any(|p| p.name == pick)
            });
            if !moved_on {
                let cfg = ai::blocked_config(&block, &self.ai.system_extra, self.ai.context_policy);
                self.ai.session.set_config(cfg);
                return;
            }
            self.ai.selection_block = None;
        }
        let Some(provider) = self.ai.providers.get(self.ai.active_provider) else {
            return;
        };
        let provider = provider.clone();
        let mut cfg = ai::config_for(
            &provider,
            self.state_ai.model_for(&provider.name),
            &self.ai.system_extra,
            self.ai.context_policy,
        );
        cfg.capabilities.shell = true;
        self.ai.session.set_config(cfg);
    }

    /// Install the credential store the persisted
    /// storage policy selects (A6e-E4), mirroring
    /// `ai_log_ensure`: built once, at panel open,
    /// from the `[gevcard]` policy in ai.toml, and
    /// attached to the session, so every resolution
    /// in this host — sends, the model fetch, the
    /// "key not set" notices — goes through the
    /// engine's live path. A policy that cannot be
    /// read, or whose explicit value conflicts with
    /// the persisted pointer, is surfaced as a
    /// notice and nothing is installed: resolution
    /// then refuses safely (the store outcomes)
    /// until the policy is repaired — never a
    /// silent fallback to another backend.
    pub(super) fn ai_store_ensure(&mut self) {
        if self.ai.session.credential_store().is_some() {
            return;
        }
        let Some(path) = ai::ai_path() else {
            return;
        };
        match gev_ai::gevcard::installed_store(&path) {
            Ok(Some(store)) => self.ai.session.attach_store(store),
            Ok(None) => {}
            Err(e) => self.ai_notice(format!("ai.toml: {e}")),
        }
    }

    /// Whether no credential backend has been
    /// chosen yet: the session has no store
    /// installed AND the persisted policy installs
    /// none. Under `storage = "auto"` with no
    /// persisted pointer this is the state before
    /// any credential has ever been stored — the
    /// setup flow chooses the backend at the first
    /// store and persists the choice (E3). In that
    /// state a Stored provider's credential is not
    /// "unavailable": nothing exists that could
    /// hold it, so it is simply ABSENT, and the
    /// provider-driven prompt is the right response
    /// (A6g completion follow-up 2 — without this
    /// distinction, a clean configuration's first
    /// run reports the store unavailable and never
    /// prompts). A policy that cannot be read also
    /// installs nothing, but `installed_store` errs
    /// there: that IS the store-unavailable world,
    /// and this returns false for it.
    pub(super) fn ai_no_backend_chosen(&self) -> bool {
        if self.ai.session.credential_store().is_some() {
            return false;
        }
        let Some(path) = ai::ai_path() else {
            return false;
        };
        matches!(gev_ai::gevcard::installed_store(&path), Ok(None))
    }

    /// The two paths every management-layer
    /// operation needs (A6g): the config file (the
    /// management lock's anchor and the file home)
    /// and the state file (the fallback home and
    /// the selection records). `None` when either
    /// is unlocatable — the panel then keeps its
    /// historical in-memory behaviour for picks
    /// and cannot offer the management operations
    /// at all (their callers say so).
    pub(super) fn manage_paths(&self) -> Option<(PathBuf, PathBuf)> {
        let ai_path = ai::ai_path()?;
        // The attached state path only — the same
        // discipline `persist_state` follows (no
        // state attached, no state writes), so a
        // host that never attached state never
        // writes any.
        let state_path = self.state_path.clone()?;
        Some((ai_path, state_path))
    }

    /// Re-read the AI slice from the state file
    /// after a management-layer operation wrote it
    /// directly, adopting the result as both the
    /// working slice and the known slice (so the
    /// preference diff in `persist_state` starts
    /// from the truth the operation left). The
    /// panel's own outstanding preference writes
    /// are recomputed against the adopted slice by
    /// the usual diff.
    pub(super) fn ai_reload_state(&mut self) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        let fresh = gev_ai::aistate::load_from_path(&path);
        self.state_ai = fresh.clone();
        self.state_ai_known = Some(fresh);
        // A fresh adoption supersedes an open-time
        // reconcile failure (A7f.2): the slice this
        // reload adopted is the truth a management
        // operation just transacted on.
        self.ai.state_unreliable = None;
    }

    /// A7f.2: reload-and-reconcile the AI slice at
    /// panel open, before `ai_reresolve` builds on
    /// it — closing the W1 re-open window (A7E §1):
    /// the slice the panel held was loaded at state
    /// attach and refreshed only after its own
    /// writes, so another process's provider
    /// removal and selection block could be missed
    /// at a re-open, resurrecting a removed
    /// state-defined provider or resolving its
    /// unblocked twin.
    ///
    /// The reconcile, in order:
    /// 1. Compute the outstanding ops from the
    ///    current (known, working) pair. Since
    ///    A7f.1's per-op fold adoption, every op
    ///    this derivation reports is genuinely
    ///    authored intent in this process — the
    ///    fold-artefact source of non-intent ops
    ///    is removed, and no other source exists:
    ///    the working slice's fields are mutated
    ///    only by the pick/model writes (which the
    ///    diff reads) and by reloads (which adopt
    ///    known and working together). This is the
    ///    brief's S4 question in its post-A7f.1
    ///    form, verified against the machinery.
    /// 2. Fresh-read the slice through the checked
    ///    read (`read_ai_slice_checked`). If it
    ///    cannot be read reliably, fail closed
    ///    (S3): keep the stale slice untouched,
    ///    record the failure, announce it, and let
    ///    `ai_apply_provider` install only the
    ///    blocked stand-in — never resolve or send
    ///    from stale security state.
    /// 3. Adopt the fresh slice as both known and
    ///    working. The panel never authors
    ///    provider definitions or block records, so
    ///    adopting them wholesale from the fresh
    ///    file can restore nothing and overwrite
    ///    nothing: the fresh removals and blocks
    ///    arrive exactly as the other process left
    ///    them (S1).
    /// 4. Re-apply the outstanding preference
    ///    intent onto the adopted working slice, so
    ///    the diff machinery re-derives exactly
    ///    that intent against the new known slice
    ///    and the ordinary bounded retry / exit
    ///    flush lands it (S5). Local intent wins
    ///    same-field conflicts. Two filters guard
    ///    the re-application: a model override is
    ///    NOT recreated for a provider the fresh
    ///    state removed or blocks (S2); and a
    ///    derived `SetAiProviders` is never
    ///    re-applied — definitions come only from
    ///    the adoption in step 3 (S1). A re-applied
    ///    *pick* of a removed provider is safe by
    ///    construction: the adopted block is never
    ///    touched by a preference op, so resolution
    ///    still returns the blocked stand-in, and
    ///    the block lift remains the management
    ///    layer's explicit-selection rule.
    pub(super) fn ai_reconcile_state_at_open(&mut self) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        let fresh = match Self::read_ai_slice_checked(&path) {
            Ok(fresh) => fresh,
            Err(detail) => {
                let reason =
                    format!("the state file could not be re-read reliably ({detail})");
                self.ai.state_unreliable = Some(reason.clone());
                self.ai_notice(format!(
                    "{reason} — sending is blocked until it can be read; \
                     the panel is showing the last known state, which may be stale"
                ));
                return;
            }
        };
        self.ai.state_unreliable = None;
        // Step 1: outstanding intent, computed
        // against the pre-adoption pair.
        let (strict_ops, _viewer_ops, ai_pref_ops) = self.state_ops();
        // A derived providers write would be a
        // definition restore waiting to happen; it
        // cannot be authored intent (the panel
        // never authors definitions, and since
        // A7f.1 the fold cannot manufacture one),
        // so it is dropped by the adoption below,
        // never re-applied (S1).
        let _ = &strict_ops;
        // Step 4's filter (S2), applied while the
        // fresh slice is still in hand: what the
        // fresh world still defines, and what it
        // blocks. The file definitions are the same
        // load `ai_reresolve` is about to make.
        // The surviving intent is collected as owned
        // values, so the adoption below can move
        // the fresh slice freely.
        let file_providers = ai::load_providers();
        let mut reapply: Vec<gev_ai::aistate::AiStateOp> = Vec::new();
        for op in &ai_pref_ops {
            use gev_ai::aistate::AiStateOp;
            match op {
                AiStateOp::SetAiProvider(_) => reapply.push(op.clone()),
                AiStateOp::SetAiModel { provider, model } => {
                    let blocked =
                        fresh.blocked.iter().any(|b| &b.name == provider);
                    let defined = fresh.providers.iter().any(|p| &p.name == provider)
                        || file_providers.provider_named(provider).is_some();
                    if !blocked && defined {
                        reapply.push(AiStateOp::SetAiModel {
                            provider: provider.clone(),
                            model: model.clone(),
                        });
                    }
                }
                // Blocks and override-drops are the
                // management layer's writes, never
                // this derivation's intent; the
                // adoption already carries the fresh
                // truth for both.
                AiStateOp::SetAiBlocked(_)
                | AiStateOp::RemoveAiModel { .. }
                | AiStateOp::SetAiProviders(_)
                | AiStateOp::SetProfileAssignment { .. } => {}
            }
        }
        // Step 3: adopt fresh as known and working.
        self.state_ai = fresh.clone();
        self.state_ai_known = Some(fresh);
        // Step 4: re-apply the surviving intent.
        for op in &reapply {
            use gev_ai::aistate::AiStateOp;
            match op {
                AiStateOp::SetAiProvider(pick) => {
                    self.state_ai.provider = pick.clone();
                }
                AiStateOp::SetAiModel { provider, model } => {
                    self.state_ai.set_model(provider, model);
                }
                _ => {}
            }
        }
    }

    /// The checked fresh read the open-time
    /// reconcile (A7f.2, S3) is built on — the
    /// ordinary slice loads are infallible tolerant
    /// reads (any failure yields the empty slice),
    /// which cannot distinguish "no state" from
    /// "state unreadable"; this read can.
    /// "Reliably" is defined against the existing
    /// load taxonomy: the file is absent (the
    /// empty slice is the truth), or it reads as
    /// UTF-8 and parses as a TOML document (the
    /// per-field tolerance inside a parseable
    /// document is the established discipline, the
    /// same one the transaction machinery's parse
    /// applies). An I/O failure, invalid UTF-8, or
    /// a document that does not parse at all is
    /// unreliable: its security-relevant contents
    /// (definitions, blocks) cannot be known.
    pub(super) fn read_ai_slice_checked(
        path: &std::path::Path,
    ) -> Result<gev_ai::aistate::AiSlice, String> {
        use std::io::ErrorKind;
        match std::fs::read_to_string(path) {
            Ok(text) => {
                if text.trim().is_empty() {
                    return Ok(gev_ai::aistate::AiSlice::default());
                }
                if toml::from_str::<toml::Value>(&text).is_err() {
                    return Err("the file is not valid TOML".to_string());
                }
                Ok(gev_ai::aistate::parse_ai(&text))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                Ok(gev_ai::aistate::AiSlice::default())
            }
            Err(e) => Err(format!("{e}")),
        }
    }

    /// Retry an outstanding provider selection
    /// (A6g step 2) on the poll path, with the
    /// preference retry budget the state writer
    /// uses. A landed retry announces a block lift
    /// it carried; exhaustion or failure is
    /// announced as what it is — the selection was
    /// never saved, and a block it meant to lift
    /// still stands on disk.
    pub(super) fn poll_pending_select(&mut self) {
        let Some(mut pending) = self.ai.pending_select.take() else {
            return;
        };
        let Some((ai_path, state_path)) = self.manage_paths() else {
            self.ai.pending_select = Some(pending);
            return;
        };
        if self.ai_profile_regime() {
            // A pending selection under a named
            // profile retries through the scoped
            // write — never the global pick (E1).
            self.ai_scoped_select(&pending.name.clone(), &state_path);
            return;
        }
        match gev_ai::manage::select_provider(&ai_path, &state_path, &pending.name) {
            gev_ai::manage::SelectOutcome::Landed {
                lifted_block,
                durability_uncertain,
            } => {
                self.ai_reload_state();
                if lifted_block {
                    self.ai_notice(format!(
                        "{} selected — its removal block is lifted",
                        pending.name
                    ));
                }
                if durability_uncertain {
                    self.ai_notice(format!(
                        "the selection of {} was saved — durability unconfirmed",
                        pending.name
                    ));
                }
            }
            gev_ai::manage::SelectOutcome::Pending { .. } => {
                pending.attempts += 1;
                if pending.attempts >= 30 {
                    self.ai_notice(format!(
                        "the selection of {} could not be saved after repeated attempts — it is not recorded, and any block on it still stands",
                        pending.name
                    ));
                } else {
                    self.ai.pending_select = Some(pending);
                }
            }
            gev_ai::manage::SelectOutcome::Failed(failure) => {
                self.ai_notice(format!(
                    "the selection of {} could not be saved: {failure}",
                    pending.name
                ));
            }
        }
    }

    /// The key a config resolves to through the
    /// session's installed store (A6e-E4) — the
    /// live counterpart of `ai::resolve_key`, so
    /// the panel's key checks agree with what a
    /// send would resolve. Before the store is
    /// ensured (or when none is in force) this is
    /// exactly the store-less resolution.
    pub(super) fn ai_key_for(&self, cfg: &ai::AiConfig) -> Option<String> {
        ai::resolve_key_live(
            cfg,
            self.ai.session.credential_store().map(|s| s.as_ref()),
        )
        .into_key()
    }

    /// [`Model::ai_key_for`] for a bare provider
    /// (the model fetch and the switcher resolve
    /// providers before any config exists).
    pub(super) fn ai_provider_key_for(&self, provider: &ai::Provider) -> Option<String> {
        ai::resolve_provider_key_live(
            provider,
            self.ai.session.credential_store().map(|s| s.as_ref()),
        )
        .into_key()
    }

    /// A8d (W2): the send-time freshness gate. The
    /// panel's session config is a snapshot installed
    /// at open / last re-resolution; another process
    /// can since have removed the provider it names,
    /// blocked it, re-pointed its endpoint, changed
    /// its authentication or model — and the snapshot
    /// would still send. This gate runs at the top
    /// of EVERY `ai_send` — which is the panel's true
    /// dispatch boundary: both the first Enter and
    /// the cap-confirming second Enter pass through
    /// it, so the check sits after the last user
    /// confirmation and immediately before
    /// `Session::send` dispatches.
    ///
    /// The gate re-resolves from FRESH state — the
    /// checked slice read (A7f.2's reliability
    /// definition), a fresh `ai.toml` load, the one
    /// snapshot assembly (`merged_with_state`), and
    /// the panel's own two-step resolution shape —
    /// and compares the result against the installed
    /// config on the freshness fields and effective
    /// capabilities (`ai::freshness_change`). Any
    /// difference refuses the turn BEFORE dispatch: nothing is
    /// transmitted, the fresh values are never
    /// silently adopted for this turn, and the
    /// refusal names what changed. The panel then
    /// lands the fresh truth through the ordinary
    /// reconcile + re-resolve (the A7f.2 machinery),
    /// so the NEXT send goes under the current
    /// configuration. A state file that cannot be
    /// read reliably fails the gate closed (S3's
    /// rule, extended from open to send): the
    /// blocked stand-in is installed and the send
    /// refuses. A freshness refusal is not an absent
    /// credential: it never opens the key prompt.
    ///
    /// Two residual windows are accepted and named
    /// (docs/archive/checkpoints/A8D-RECOVERY.md): a change landing between this
    /// check and the request reaching the wire, and
    /// a change landing mid-turn (shell redispatches
    /// reuse the turn-start-verified config; the next
    /// turn catches it).
    ///
    /// Returns true when the send may proceed.
    pub(super) fn ai_freshness_gate(&mut self) -> bool {
        let Some(installed) = self.ai.session.config().cloned() else {
            return false;
        };
        // An installed blocked stand-in sends
        // nothing by construction — the engine's own
        // refusal stands, and there is no endpoint
        // for staleness to endanger. (This also
        // covers the state-unreliable posture, whose
        // only installed config is the stand-in.)
        // Under a NAMED profile the gate does not
        // take this shortcut: the fresh resolution
        // below decides — a profile repaired or
        // recreated since the stand-in was installed
        // recovers at this boundary, exactly as a
        // daemon session does (E1).
        // E3: the shortcut applies only while a
        // binding STANDS for the current
        // conversation. After a genuine reset the
        // binding is released and the installed
        // config belongs to the DISCARDED
        // conversation — checking it first pre-empts
        // the bind path below, so a stand-in carried
        // across the reset (its profile_name is
        // `default`, as blocked_config writes) would
        // govern a conversation it was never
        // installed for. Conversation identity is
        // the binding, not the previous
        // configuration's validity.
        if self.ai.bound_profile.is_some()
            && installed.selection_block.is_some()
            && installed.profile_name == gev_ai::profile::DEFAULT_PROFILE
        {
            return true;
        }
        // No state attached: there is no fresh slice
        // to read (the reconcile's own boundary), and
        // the held config is this process's only
        // truth.
        let Some(path) = self.state_path.clone() else {
            return true;
        };
        let fresh_slice = match Self::read_ai_slice_checked(&path) {
            Ok(fresh) => fresh,
            Err(detail) => {
                let reason =
                    format!("the state file could not be re-read reliably ({detail})");
                self.ai.state_unreliable = Some(reason.clone());
                self.ai_notice(format!(
                    "{reason} — this send was refused and nothing was sent: \
                     sending is blocked until the state file can be read, \
                     rather than sending under state that may be stale"
                ));
                // The stand-in is the only config
                // until a successful reconcile.
                self.ai_apply_provider();
                return false;
            }
        };
        // The panel's resolution shape over the
        // fresh inputs. Under a named profile the
        // fresh resolution re-reads THE SESSION'S
        // BOUND profile (C1.5: the installed config's
        // profile identity governs — a changed
        // assignment neither switches nor refuses
        // this session) through the closed regime;
        // under the default profile it is the legacy
        // shape below: build through the one
        // assembly, resolve the pick, then apply the
        // selected provider's remembered override —
        // exactly what `ai_reresolve` +
        // `ai_apply_provider` would install.
        let parsed = ai::load_providers();
        // E2/N1: no profile is BOUND — the previous
        // conversation was reset (or none has resolved
        // yet) and this send, in the still-open panel,
        // starts a new conversation. The installed
        // config belongs to the dead conversation and
        // does not govern: bind and resolve the
        // CURRENT assignment from the fresh slice and
        // adopt it wholesale (a new conversation has
        // no predecessor to freshness-compare
        // against). A named assignment that cannot
        // load refuses; a blocked resolution installs
        // its stand-in and the engine's refusal
        // stands, as at open.
        if self.ai.bound_profile.is_none() {
            let name = gev_ai::profile::active_profile_name(
                &fresh_slice,
                gev_ai::profile::Frontend::Editor,
                None,
            )
            .unwrap_or_else(|_| gev_ai::profile::DEFAULT_PROFILE.to_string());
            if name != gev_ai::profile::DEFAULT_PROFILE {
                let loaded = Self::profiles_dir()
                    .ok_or_else(|| "no configuration location could be resolved".to_string())
                    .and_then(|dir| {
                        gev_ai::profile::load_profile(&dir, &name).map_err(|e| e.to_string())
                    });
                let profile = match loaded {
                    Ok(profile) => profile,
                    Err(reason) => {
                        self.ai_notice(format!(
                            "profile '{name}' could not be loaded ({reason}) — this send was refused and nothing was sent"
                        ));
                        return false;
                    }
                };
                let cfg = match gev_ai::profile::resolve_profile_config(
                    &parsed,
                    &fresh_slice,
                    &profile,
                ) {
                    Ok(cfg) => cfg,
                    Err(reason) => {
                        let block = ai::SelectionBlock {
                            provider_name: profile.name.clone(),
                            reason,
                        };
                        ai::blocked_config(
                            &block,
                            &profile.system_prompt_extra.clone().unwrap_or_default(),
                            profile.context_policy.unwrap_or_default(),
                        )
                    }
                };
                self.ai.bound_profile = Some(name);
                self.ai.profile = profile;
                self.ai.system_extra = cfg.system_prompt_extra.clone();
                self.ai.context_policy = cfg.context_policy;
                self.ai.resolved_cfg = Some(cfg.clone());
                let merged = parsed.merged_with_state(&fresh_slice);
                self.ai.providers = merged.list.clone();
                if let Some(idx) = self
                    .ai
                    .providers
                    .iter()
                    .position(|p| p.name == cfg.provider_name)
                {
                    self.ai.active_provider = idx;
                }
                self.ai.session.set_config(cfg);
                return true;
            }
            // A default assignment: adopt the legacy
            // resolution computed from the fresh
            // slice (the same shape the legacy branch
            // below uses), bind the built-in, and let
            // the turn proceed — the dead
            // conversation's installed config takes no
            // part in the comparison.
            self.ai.bound_profile = Some(gev_ai::profile::DEFAULT_PROFILE.to_string());
            self.ai_load_profile();
            let merged = parsed.merged_with_state(&fresh_slice);
            let selected = merged.resolve(fresh_slice.provider.as_deref(), None);
            let cfg = if let Some(block) = &selected.selection_block {
                ai::blocked_config(block, &merged.system_prompt_extra, merged.context_policy)
            } else if let Some(provider) = merged.provider_named(&selected.provider_name) {
                let mut cfg = ai::config_for(
                    provider,
                    fresh_slice.model_for(&provider.name),
                    &merged.system_prompt_extra,
                    merged.context_policy,
                );
                cfg.capabilities.shell = true;
                cfg
            } else {
                let mut cfg = selected.clone();
                cfg.capabilities.shell = true;
                cfg
            };
            self.ai.providers = merged.list.clone();
            self.ai.system_extra = merged.system_prompt_extra.clone();
            self.ai.context_policy = merged.context_policy;
            if let Some(idx) = self
                .ai
                .providers
                .iter()
                .position(|p| p.name == cfg.provider_name)
            {
                self.ai.active_provider = idx;
            }
            self.ai.session.set_config(cfg);
            return true;
        }
        if installed.profile_name != gev_ai::profile::DEFAULT_PROFILE {
            // E1/B3 — the named regime's turn boundary:
            // re-resolve the session's BOUND profile
            // and ADOPT its fresh behavioral
            // configuration for this turn (provider,
            // model, prompt layer, policy — D5's
            // contents-at-the-boundary rule, the same
            // adoption the daemon performs per ask).
            // The security freshness contract is
            // preserved where it belongs: a fresh
            // resolution that errors refuses; a fresh
            // BLOCK refuses (the stand-in installs and
            // the engine's refusal stands); and a
            // definition-level change to the SAME
            // provider's endpoint, auth or credential
            // reference — shared infrastructure edited
            // outside this panel, not profile contents
            // — refuses exactly as the legacy gate
            // does. The assignment is never consulted:
            // the installed config's profile identity
            // governs (C1.5).
            let loaded = Self::profiles_dir()
                .ok_or_else(|| "no configuration location could be resolved".to_string())
                .and_then(|dir| {
                    gev_ai::profile::load_profile(&dir, &installed.profile_name)
                        .map_err(|e| e.to_string())
                })
                .and_then(|profile| {
                    gev_ai::profile::resolve_profile_config(&parsed, &fresh_slice, &profile)
                        .map(|cfg| (profile, cfg))
                });
            let (fresh_profile, fresh_cfg) = match loaded {
                Ok(pair) => pair,
                Err(reason) => {
                    self.ai_notice(format!(
                        "profile '{}' could not be re-read ({reason}) — this send was refused and nothing was sent",
                        installed.profile_name
                    ));
                    return false;
                }
            };
            if fresh_cfg.selection_block.is_some() {
                // The fresh truth is a refusal: install
                // the stand-in and let the engine's own
                // refusal stand for this send.
                self.ai.profile = fresh_profile;
                self.ai.resolved_cfg = Some(fresh_cfg.clone());
                self.ai.session.set_config(fresh_cfg);
                return true;
            }
            let security_change = match ai::freshness_change(&installed, &fresh_cfg) {
                None => None,
                Some(change) => match change {
                    ai::FreshnessChange::EndpointChanged
                    | ai::FreshnessChange::AuthChanged
                    | ai::FreshnessChange::CredentialChanged
                        if fresh_cfg.provider_name == installed.provider_name =>
                    {
                        Some(change)
                    }
                    ai::FreshnessChange::CapabilitiesChanged => Some(change),
                    _ => None,
                },
            };
            if let Some(change) = security_change {
                let what = match change {
                    ai::FreshnessChange::EndpointChanged => format!(
                        "the endpoint for \"{}\" changed from {} to {}",
                        installed.provider_name, installed.base_url, fresh_cfg.base_url
                    ),
                    ai::FreshnessChange::AuthChanged => format!(
                        "the authentication method for \"{}\" changed",
                        installed.provider_name
                    ),
                    ai::FreshnessChange::CredentialChanged => format!(
                        "the credential reference for \"{}\" changed",
                        installed.provider_name
                    ),
                    ai::FreshnessChange::CapabilitiesChanged => format!(
                        "the capabilities for profile \"{}\" changed from shell {} to shell {}",
                        installed.profile_name,
                        installed.capabilities.shell,
                        fresh_cfg.capabilities.shell
                    ),
                    _ => unreachable!("only security changes reach this diagnostic"),
                };
                self.ai_notice(format!(
                    "sending refused — nothing was sent: {what} outside this panel \
                     since its configuration was resolved. The panel now shows the \
                     current configuration; press Enter to send under it."
                ));
                self.ai_reconcile_state_at_open();
                self.ai_reresolve();
                return false;
            }
            // Adopt the fresh behavioral configuration
            // for this turn.
            self.ai.profile = fresh_profile.clone();
            self.ai.system_extra = fresh_cfg.system_prompt_extra.clone();
            self.ai.context_policy = fresh_cfg.context_policy;
            self.ai.resolved_cfg = Some(fresh_cfg.clone());
            let merged = parsed.merged_with_state(&fresh_slice);
            self.ai.providers = merged.list.clone();
            if let Some(idx) = self
                .ai
                .providers
                .iter()
                .position(|p| p.name == fresh_cfg.provider_name)
            {
                self.ai.active_provider = idx;
            }
            self.ai.session.set_config(fresh_cfg.clone());
            // A pending session-only pick applies to
            // exactly this turn, over the adopted
            // resolution, and is then consumed. E2:
            // a pick that has since become invalid —
            // its provider blocked or undefined in the
            // fresh state — REFUSES the turn and is
            // named in the notice; it is never
            // silently dropped while the turn sends
            // under the profile's provider instead
            // (that dispatched a question the user
            // believed was going elsewhere).
            if let Some((pname, pmodel)) = self.ai.pending_override.take() {
                match gev_ai::profile::apply_profile_overrides(
                    &parsed,
                    &fresh_slice,
                    &fresh_profile,
                    &fresh_cfg,
                    Some(&pname),
                    pmodel.as_deref(),
                ) {
                    Ok(cfg) if cfg.selection_block.is_none() => {
                        self.ai.session.set_config(cfg);
                    }
                    Ok(cfg) => {
                        let reason = cfg
                            .selection_block
                            .map(|b| b.reason)
                            .unwrap_or_else(|| "it is no longer selectable".to_string());
                        self.ai_notice(format!(
                            "the session-only pick of {pname} for this ask is no longer \
                             valid ({reason}) — this send was refused and nothing was \
                             sent; the pick is dropped, and the profile's own \
                             selection stands for the next ask"
                        ));
                        return false;
                    }
                    Err(reason) => {
                        self.ai_notice(format!(
                            "the session-only pick of {pname} for this ask is no longer \
                             valid ({reason}) — this send was refused and nothing was \
                             sent; the pick is dropped, and the profile's own \
                             selection stands for the next ask"
                        ));
                        return false;
                    }
                }
            }
            return true;
        }
        let fresh_cfg = {
            let merged = parsed.merged_with_state(&fresh_slice);
            let selected = merged.resolve(fresh_slice.provider.as_deref(), None);
            if let Some(block) = &selected.selection_block {
                ai::blocked_config(block, &merged.system_prompt_extra, merged.context_policy)
            } else if let Some(provider) = merged.provider_named(&selected.provider_name) {
                let mut cfg = ai::config_for(
                    provider,
                    fresh_slice.model_for(&provider.name),
                    &merged.system_prompt_extra,
                    merged.context_policy,
                );
                cfg.capabilities.shell = true;
                cfg
            } else {
                let mut cfg = selected.clone();
                cfg.capabilities.shell = true;
                cfg
            }
        };
        let Some(change) = ai::freshness_change(&installed, &fresh_cfg) else {
            return true;
        };
        let what = match change {
            ai::FreshnessChange::ProfileChanged => format!(
                "The active profile changed (now '{}'). Nothing was sent; ask again to use the new profile.",
                fresh_cfg.profile_name
            ),
            ai::FreshnessChange::ProviderBlocked => format!(
                "the selected provider \"{}\" was removed or is now blocked",
                installed.provider_name
            ),
            ai::FreshnessChange::ProviderChanged => format!(
                "the selected provider changed from \"{}\" to \"{}\"",
                installed.provider_name, fresh_cfg.provider_name
            ),
            ai::FreshnessChange::EndpointChanged => format!(
                "the endpoint for \"{}\" changed from {} to {}",
                installed.provider_name, installed.base_url, fresh_cfg.base_url
            ),
            ai::FreshnessChange::AuthChanged => format!(
                "the authentication method for \"{}\" changed",
                installed.provider_name
            ),
            ai::FreshnessChange::CredentialChanged => format!(
                "the credential reference for \"{}\" changed",
                installed.provider_name
            ),
            ai::FreshnessChange::ModelChanged => format!(
                "the model for \"{}\" changed from {} to {}",
                installed.provider_name, installed.model, fresh_cfg.model
            ),
            ai::FreshnessChange::CapabilitiesChanged => format!(
                "the capabilities for profile \"{}\" changed from shell {} to shell {}",
                installed.profile_name,
                installed.capabilities.shell,
                fresh_cfg.capabilities.shell
            ),
        };
        self.ai_notice(format!(
            "sending refused — nothing was sent: {what} outside this panel \
             since its configuration was resolved. The panel now shows the \
             current configuration; press Enter to send under it."
        ));
        // Land the fresh truth for the next send:
        // reconcile the held slice (A7f.2) and
        // re-resolve over it. This turn stays
        // refused — the fresh values are adopted for
        // the next turn only, never silently for
        // this one.
        self.ai_reconcile_state_at_open();
        self.ai_reresolve();
        false
    }
}
