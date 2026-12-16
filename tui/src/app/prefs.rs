use std::path::PathBuf;
use std::time::Duration;

use gev_ai::aistate::{AiSlice, AiStateOp};
use gev_ai::persist::TransactOpts;
use gev_ai::statefile::StateCommit;
use crate::state::{PersistedState, StateError, StateOp, ViewerState};
use crate::theme::PresetId;

use super::{file_signature, Model, ViewKind};

/// The lock-wait budget for an ordinary preference
/// write (D-A6c-2): short, because the write rides
/// a keypress — contention past this leaves the
/// change pending for the event-loop retry rather
/// than stalling the editor.
const PREF_DEADLINE: Duration = Duration::from_millis(100);
/// The lock-wait budget for a strict write
/// (provider definitions): an explicit management
/// action, so it may wait properly.
const STRICT_DEADLINE: Duration = Duration::from_secs(2);
/// The lock-wait budget for the bounded final
/// attempt on normal exit, per class.
const EXIT_DEADLINE: Duration = Duration::from_millis(500);
/// The bounded pending-retry budget: poll-driven
/// attempts after the action that caused the
/// change, before the failure is disclosed and
/// the retries stop until the next change.
const MAX_PENDING_ATTEMPTS: u32 = 30;

/// Interpret the raw stored `[keybindings]` value against the
/// default registry: valid entries become effective overrides, invalid
/// / unsupported / conflicting entries are skipped with human-readable
/// issues (the stored table itself is left untouched).
pub(super) fn keymap_from_stored(
    raw: Option<&toml::Value>,
) -> (crate::keybindings::Keymap, Vec<String>) {
    use std::collections::BTreeMap;
    let mut issues: Vec<String> = Vec::new();
    let mut accepted = BTreeMap::new();
    let mut keymap = crate::keybindings::Keymap::new();
    let Some(value) = raw else {
        return (keymap, issues);
    };
    let Some(table) = value.as_table() else {
        issues.push("keybindings must be a table; stored value ignored".to_string());
        return (keymap, issues);
    };
    let mut entries: Vec<(&String, &toml::Value)> = table.iter().collect();
    entries.sort_by_key(|(k, _)| k.as_str());
    for (key, value) in entries {
        let Some(text) = value.as_str() else {
            issues.push(format!("keybinding {key:?}: value must be a string"));
            continue;
        };
        let Some((action, slot)) = crate::keybindings::Keymap::split_override_key(key) else {
            issues.push(format!("keybinding {key:?}: unknown action or binding slot"));
            continue;
        };
        match crate::keybindings::parse_chord(text) {
            Ok(chord) => match keymap.validate_assignment(action, &slot, chord) {
                Ok(()) => {
                    accepted.insert(key.clone(), chord);
                    keymap = crate::keybindings::Keymap::from_overrides(accepted.clone());
                }
                Err(reason) => issues.push(format!("keybinding {key:?} = {text:?}: {reason}")),
            },
            Err(e) => issues.push(format!("keybinding {key:?} = {text:?}: {e}")),
        }
    }
    (keymap, issues)
}

impl Model {
    /// Persist one keyboard-override operation through the shared
    /// locked state transaction, updating the effective keymap only
    /// on success. On failure nothing changes: both the previous
    /// effective binding and the persisted file stay as they were.
    pub(super) fn persist_keybinding_op(
        &mut self,
        op: StateOp,
    ) -> Result<Option<String>, String> {
        let Some(path) = self.state_path.clone() else {
            return Err("no state file is attached to this run".to_string());
        };
        let opts = TransactOpts::new(STRICT_DEADLINE);
        match crate::state::transact_state(&path, &opts, &[op]) {
            Ok(commit) => {
                let disclosure = Self::commit_disclosure(&commit);
                let (keymap, issues) = keymap_from_stored(commit.state.keybindings.as_ref());
                self.keybindings = keymap;
                self.keybinding_issues = issues;
                Ok(disclosure)
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// `c`: flip compact mode (root line rows shown or
    /// omitted). The selection stays on the same logical row
    /// where possible — the same anchor-and-relocate the
    /// fold rebuilds use; when the selected row itself is a
    /// root line row that compact mode removes, the selection
    /// stays at its (clamped) index. The toggle names itself
    /// in the status line (`compact: on` / `compact: off`),
    /// through the ordinary status mechanism: without it, on
    /// a file with no root line rows the keypress changes
    /// nothing visible and reads as a dead key.
    /// Adopt the theme set's active preset as the rendered
    /// theme: `theme`, `theme_invalid` and the header badge
    /// move together. Called after the active preset or
    /// the Custom slot changes (a `t` cycle, a live
    /// reload); the caller rebuilds.
    fn sync_theme_from_set(&mut self) {
        self.theme = self.theme_set.active_theme();
        self.theme_invalid = self.theme_set.active_invalid();
        self.refresh_header();
    }

    /// Attach the persisted viewer state (see
    /// `crate::state`): apply the stored choices over the
    /// startup ones and arm write-through persistence to
    /// `path`. `main` calls this for interactive runs
    /// only, after construction — `--dump` runs never
    /// reach it, so their output stays purely a function
    /// of their flags.
    ///
    /// Precedence: a stored preset wins when it is
    /// usable (a stored `Custom` with no theme file this
    /// run falls back to the startup selection — see
    /// `ThemeSet::try_set_active`); the stored compact
    /// value applies unless `compact_flag` (an explicit
    /// `--compact`) was passed, which overrides it for
    /// this run — and a flag that displaces a stored
    /// `false` persists the effective pair at once, like
    /// any other change. Attaching alone writes nothing:
    /// a run that changes nothing leaves no state file.
    pub fn attach_state(
        &mut self,
        path: Option<PathBuf>,
        stored: PersistedState,
        compact_flag: bool,
    ) {
        self.state_path = path;
        // Effective keybindings: validated stored overrides over the
        // built-in defaults; malformed/conflicting entries are skipped
        // visibly without rewriting the stored configuration.
        let (keymap, issues) = keymap_from_stored(stored.keybindings.as_ref());
        self.keybindings = keymap;
        self.keybinding_issues = issues.clone();
        if let Some(overlay) = self.shortcut_grid.as_mut() {
            overlay.refresh(&self.keybindings);
            overlay.set_issues(issues.clone());
        }
        if !self.keybinding_issues.is_empty() && self.status.is_none() {
            self.status = Some(format!(
                "keybindings: {} stored override(s) ignored — press ? for details",
                self.keybinding_issues.len()
            ));
        }
        // The reconciliation basis for the viewer
        // triple (A7f.1: per-field — see `state_ops`):
        // only a fully-stated file pins it; a partial
        // file means the next change writes the whole
        // effective triple.
        self.state_known = match (
            stored.preset.as_deref().and_then(PresetId::from_name),
            stored.compact,
            stored.comments,
        ) {
            (Some(preset), Some(compact), Some(comments)) => Some((preset, compact, comments)),
            _ => None,
        };
        // The AI slice the file holds, as parsed: the
        // panel's choices start from it, and it pins
        // what the next write must actually change.
        self.state_ai = stored.ai.clone();
        self.state_ai_known = Some(stored.ai);
        // Repository bar preference: absent means the default
        // (shown when metadata is available). Known mirrors the
        // effective value, so an untouched preference never
        // rewrites the historical state file.
        let repo_bar = stored.repo_bar.unwrap_or(true);
        self.repo_bar_enabled = repo_bar;
        self.repo_bar_known = Some(repo_bar);
        let chrome_bar = stored.chrome_bar.unwrap_or(true);
        self.chrome_bar_enabled = chrome_bar;
        self.chrome_bar_known = Some(chrome_bar);
        if let Some(preset) = stored.preset.as_deref().and_then(PresetId::from_name) {
            let before = self.theme_set.active();
            if self.theme_set.try_set_active(preset) && self.theme_set.active() != before {
                self.sync_theme_from_set();
                self.rebuild();
                self.ensure_selected_visible();
            }
        }
        if !compact_flag {
            if let Some(stored_compact) = stored.compact {
                if stored_compact != self.compact {
                    self.compact = stored_compact;
                    self.rebuild();
                    self.ensure_selected_visible();
                }
            }
        }
        // A stored comments choice applies only when this
        // file can honour it: the extraction must support
        // the language and find at least as many sections
        // as the `m` gate asks for. When it cannot, the
        // run starts in structure view and the state file
        // is left exactly as it was — the stored choice is
        // not rewritten away (the known triple above keeps
        // it), so the preference revives on a file where
        // it applies, exactly as a stored `Custom` preset
        // revives when its theme file returns.
        if stored.comments == Some(true) {
            self.ensure_comments();
            let applicable = self.comments.as_ref().is_some_and(|data| {
                data.stats.supported && data.stats.section_candidate_count >= 3
            });
            if applicable {
                self.set_view(ViewKind::Comments);
            }
        }
        if compact_flag && stored.compact == Some(false) {
            self.persist_state();
        }
    }

    /// The field-level changes the state file is
    /// owed, derived by diffing the effective state
    /// (the theme triple and `state_ai`) against
    /// the known state. Split by
    /// persistence class and, since A7b, by owner:
    /// provider *definitions* (the fallback list)
    /// are strict (AI owner); everything else —
    /// the view triple (viewer owner), the
    /// active-provider pick and the model
    /// overrides (AI owner) — is preference class.
    /// An unpinned known (a partially stated
    /// file at attach) diffs as "every field",
    /// which is how the historical
    /// complete-the-triple first write falls out.
    /// The diff *is* the pending set: it recomputes
    /// from the known/intended pair, so a failed
    /// write leaves exactly the unlanded fields
    /// outstanding — coalesced to the latest intent
    /// by construction, never a stale snapshot.
    ///
    /// "Known" here is a **per-field reconciliation
    /// basis**, not a snapshot of what the file
    /// currently holds (A7f.1): each field's known
    /// value is the value this process last
    /// reconciled for that field — at attach, at a
    /// reload, or by a committed op naming exactly
    /// that field (see `note_state_commit` /
    /// `note_ai_commit`). A field another process
    /// changed on disk stays at its old known
    /// value until a transaction names it or a
    /// reload adopts it, so the diff can only ever
    /// report changes this process authored.
    pub(super) fn state_ops(&self) -> (Vec<AiStateOp>, Vec<StateOp>, Vec<AiStateOp>) {
        let mut strict = Vec::new();
        let mut pref = Vec::new();
        let mut ai_pref = Vec::new();
        let triple = (
            self.theme_set.active(),
            self.compact,
            self.view == ViewKind::Comments,
        );
        if self.state_known != Some(triple) {
            let (kp, kc, km) = match self.state_known {
                Some((p, c, m)) => (Some(p), Some(c), Some(m)),
                None => (None, None, None),
            };
            if kp != Some(triple.0) {
                pref.push(StateOp::SetPreset(triple.0.name().to_string()));
            }
            if kc != Some(triple.1) {
                pref.push(StateOp::SetCompact(triple.1));
            }
            if km != Some(triple.2) {
                pref.push(StateOp::SetComments(triple.2));
            }
        }
        if self.repo_bar_known != Some(self.repo_bar_enabled) {
            pref.push(StateOp::SetRepoBar(self.repo_bar_enabled));
        }
        if self.chrome_bar_known != Some(self.chrome_bar_enabled) {
            pref.push(StateOp::SetChromeBar(self.chrome_bar_enabled));
        }
        if let Some(known_ai) = &self.state_ai_known {
            if known_ai.provider != self.state_ai.provider {
                ai_pref.push(AiStateOp::SetAiProvider(self.state_ai.provider.clone()));
            }
            for (name, model) in &self.state_ai.models {
                if known_ai.model_for(name) != Some(model.as_str()) {
                    ai_pref.push(AiStateOp::SetAiModel {
                        provider: name.clone(),
                        model: model.clone(),
                    });
                }
            }
            if known_ai.providers != self.state_ai.providers {
                strict.push(AiStateOp::SetAiProviders(self.state_ai.providers.clone()));
            }
        }
        (strict, pref, ai_pref)
    }

    /// Fold a committed viewer-owner transaction
    /// back into the known state, adopting **only
    /// the fields the transaction's ops named**
    /// (A7f.1): each op's field takes the value
    /// the op landed, at the op's granularity;
    /// every other field keeps its previous known
    /// value. Returns the disclosure the commit
    /// carries, if any — a recovery (a backup was
    /// taken) or an uncertain durability — for
    /// the caller to put on the status line.
    ///
    /// The pre-A7f.1 fold adopted `commit.state`
    /// wholesale — the fresh file contents with
    /// the ops applied — so a field another
    /// process had changed since this process's
    /// last read entered `known` while the
    /// working value stayed older, and the next
    /// diff derived an op this process never
    /// authored (a fold artefact: the A7F probes
    /// showed one process's compact toggle
    /// reverted by another's unrelated theme
    /// cycle). Per-op adoption makes that
    /// impossible: a field no op named cannot
    /// move in `known`, so it cannot diff.
    ///
    /// Since A7d each owner's commit carries only
    /// its own contents, so each commit folds
    /// only its own owner's known state (the AI
    /// owner's commits fold through
    /// `note_ai_commit`).
    fn note_state_commit(
        &mut self,
        commit: &StateCommit<ViewerState>,
        ops: &[StateOp],
    ) -> Option<String> {
        let (mut kp, mut kc, mut km) = match self.state_known {
            Some((p, c, m)) => (Some(p), Some(c), Some(m)),
            None => (None, None, None),
        };
        let mut kr = self.repo_bar_known;
        let mut kchrome = self.chrome_bar_known;
        for op in ops {
            match op {
                // The op's landed value, parsed the
                // way the working triple carries it;
                // an unusable name (not producible
                // from the panel's own cycle) leaves
                // the field unpinned rather than
                // adopting a value working lacks.
                StateOp::SetPreset(name) => kp = PresetId::from_name(name),
                StateOp::SetCompact(value) => kc = Some(*value),
                StateOp::SetComments(value) => km = Some(*value),
                StateOp::SetRepoBar(value) => kr = Some(*value),
                StateOp::SetChromeBar(value) => kchrome = Some(*value),
                // Keybinding ops ride direct transactions and are
                // folded through `persist_keybinding_op` instead of
                // the view-triple diff; they never move these fields.
                StateOp::SetKeybinding { .. }
                | StateOp::RemoveKeybinding { .. }
                | StateOp::ClearKeybindings => {}
            }
        }
        self.repo_bar_known = kr;
        self.chrome_bar_known = kchrome;
        self.state_known = match (kp, kc, km) {
            (Some(preset), Some(compact), Some(comments)) => {
                Some((preset, compact, comments))
            }
            _ => None,
        };
        Self::commit_disclosure(commit)
    }

    /// Fold a committed AI-owner transaction back
    /// into the known state, adopting **only the
    /// fields the transaction's ops named**, at
    /// each op's actual granularity (A7f.1): a
    /// model op acknowledges only that provider's
    /// entry in the known model map, never the
    /// whole map; a pick op only the pick; a
    /// providers op only the fallback list; a
    /// blocked op only the block list. Fields no
    /// op named keep their previous known values,
    /// so a foreign change to an untouched field
    /// is never adopted into `known` behind the
    /// working slice's back — the fold-artefact
    /// hazard of the pre-A7f.1 wholesale fold
    /// (see `note_state_commit`). The disclosure
    /// rule is the viewer owner's
    /// (`commit_disclosure`).
    fn note_ai_commit(
        &mut self,
        commit: &StateCommit<AiSlice>,
        ops: &[AiStateOp],
    ) -> Option<String> {
        // `state_ai_known` is pinned at attach, so
        // the base is the previous known slice; the
        // default base is defensive only (no AI
        // transaction can run while the slice is
        // unpinned — `state_ops` derives none).
        let mut known = self.state_ai_known.clone().unwrap_or_default();
        for op in ops {
            match op {
                AiStateOp::SetAiProvider(provider) => {
                    known.provider = provider.clone()
                }
                AiStateOp::SetAiModel { provider, model } => {
                    known.set_model(provider, model)
                }
                AiStateOp::RemoveAiModel { provider } => {
                    known.models.retain(|(name, _)| name != provider)
                }
                AiStateOp::SetAiProviders(providers) => {
                    known.providers = providers.clone()
                }
                AiStateOp::SetAiBlocked(blocked) => {
                    known.blocked = blocked.clone()
                }
                AiStateOp::SetProfileAssignment { frontend, name } => match frontend {
                    gev_ai::profile::Frontend::Cli => known.profile_cli = name.clone(),
                    gev_ai::profile::Frontend::Editor => {
                        known.profile_editor = name.clone()
                    }
                },
            }
        }
        self.state_ai_known = Some(known);
        Self::commit_disclosure(commit)
    }

    /// The disclosure a commit carries, whichever
    /// owner made it: a recovery (a backup was
    /// taken) or an uncertain durability.
    fn commit_disclosure<S>(commit: &StateCommit<S>) -> Option<String> {
        if let Some(backup) = &commit.backup {
            let name = backup
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "state.toml.bak".to_string());
            return Some(format!(
                "state file was corrupt — backed up to {name} and rewritten"
            ));
        }
        if commit.durability_uncertain {
            return Some("state saved — durability unconfirmed".to_string());
        }
        None
    }

    /// Attempt the outstanding state transactions:
    /// the strict class (when `include_strict`)
    /// and the preference class, each as ONE
    /// transaction applying its ops to the fresh
    /// file. Since A7b the preference class runs
    /// as one transaction per owner — the viewer's
    /// ops through `crate::state`, the AI owner's
    /// through `gev_ai::aistate` — both through the
    /// shared machinery, each applying only its
    /// owner's keys to the fresh file. Returns
    /// true when a disclosure was put on the
    /// status line (the exit path redraws once
    /// for it).
    ///
    /// Failure handling (D-A6c-2): a strict
    /// failure is disclosed and the diff stays
    /// outstanding (the next `persist_state`
    /// retries it — strict writes never silently
    /// downgrade to pending). A preference failure
    /// leaves the diff outstanding as
    /// dirty/pending: contention is retried
    /// through the event loop up to
    /// [`MAX_PENDING_ATTEMPTS`] attempts, a
    /// permanent failure discloses at once and
    /// stops the retries until the next explicit
    /// change. A commit with uncertain durability
    /// counts as persisted — it is folded into
    /// the known state like any commit, with its
    /// disclosure.
    fn flush_state(
        &mut self,
        include_strict: bool,
        strict_deadline: Duration,
        pref_deadline: Duration,
    ) -> bool {
        let Some(path) = self.state_path.clone() else {
            return false;
        };
        let (strict_ops, pref_ops, ai_pref_ops) = self.state_ops();
        let mut disclosed = false;
        if include_strict && !strict_ops.is_empty() {
            let opts = TransactOpts::new(strict_deadline);
            match gev_ai::aistate::transact_state(&path, &opts, &strict_ops) {
                Ok(commit) => {
                    if let Some(message) = self.note_ai_commit(&commit, &strict_ops) {
                        self.status = Some(message);
                        disclosed = true;
                    }
                }
                Err(e) => {
                    self.status = Some(format!("provider could not be saved: {e}"));
                    disclosed = true;
                }
            }
        }
        if !pref_ops.is_empty() {
            let opts = TransactOpts::new(pref_deadline);
            let result = crate::state::transact_state(&path, &opts, &pref_ops);
            if self.note_pref_result(result, |m, c| m.note_state_commit(c, &pref_ops)) {
                disclosed = true;
            }
        }
        if !ai_pref_ops.is_empty() {
            let opts = TransactOpts::new(pref_deadline);
            let result = gev_ai::aistate::transact_state(&path, &opts, &ai_pref_ops);
            if self.note_pref_result(result, |m, c| m.note_ai_commit(c, &ai_pref_ops)) {
                disclosed = true;
            }
        }
        disclosed
    }

    /// The preference-class posture, shared by the
    /// two owners' preference transactions (A7b:
    /// since the split, the viewer's preference ops
    /// and the AI owner's preference ops run as
    /// separate transactions through the shared
    /// machinery; the posture is one rule for
    /// both): a commit folds into the known state
    /// and clears the retry budget; contention
    /// counts toward the bounded retry budget and
    /// discloses only when it is exhausted; any
    /// other failure discloses at once and stops
    /// the retries until the next explicit change.
    /// Returns true when a disclosure was put on
    /// the status line.
    fn note_pref_result<S>(
        &mut self,
        result: Result<StateCommit<S>, StateError>,
        fold: impl FnOnce(&mut Self, &StateCommit<S>) -> Option<String>,
    ) -> bool {
        let mut disclosed = false;
        match result {
            Ok(commit) => {
                self.state_pending_attempts = 0;
                self.state_pending_stuck = false;
                if let Some(message) = fold(self, &commit) {
                    self.status = Some(message);
                    disclosed = true;
                }
            }
            Err(StateError::LockContended) => {
                self.state_pending_attempts += 1;
                if self.state_pending_attempts >= MAX_PENDING_ATTEMPTS {
                    self.state_pending_stuck = true;
                    self.status = Some(
                        "preferences could not be saved — the state file stayed busy"
                            .to_string(),
                    );
                    disclosed = true;
                }
            }
            Err(e) => {
                self.state_pending_stuck = true;
                self.status = Some(format!("preferences could not be saved: {e}"));
                disclosed = true;
            }
        }
        disclosed
    }

    /// Persist the effective state — when this run
    /// persists (see `attach_state`) and something
    /// actually moved since the file's known
    /// contents. Called by every user action that
    /// changes the triple or the AI slice; each
    /// call is one transaction per persistence
    /// class with changes outstanding. A fresh
    /// change also re-arms the pending-retry
    /// budget (see `flush_state`).
    pub(super) fn persist_state(&mut self) {
        if self.state_path.is_none() {
            return;
        }
        self.state_pending_attempts = 0;
        self.state_pending_stuck = false;
        self.flush_state(true, STRICT_DEADLINE, PREF_DEADLINE);
    }

    /// One event-loop retry of the outstanding
    /// preference diff (called on poll timeouts,
    /// the theme poll's cadence — no new thread,
    /// no scheduler). Strict writes do not ride
    /// the poll path: their 2-second deadline
    /// must never block the loop, and their
    /// failures were already disclosed at the
    /// action that caused them; the next
    /// `persist_state` retries them.
    pub(super) fn poll_state_pending(&mut self) {
        if self.state_path.is_none()
            || self.state_pending_stuck
            || self.state_pending_attempts >= MAX_PENDING_ATTEMPTS
        {
            return;
        }
        let (_, pref_ops, ai_pref_ops) = self.state_ops();
        if pref_ops.is_empty() && ai_pref_ops.is_empty() {
            return;
        }
        self.flush_state(false, STRICT_DEADLINE, PREF_DEADLINE);
    }

    /// The bounded final persistence attempt on
    /// normal exit: one transaction per class
    /// with [`EXIT_DEADLINE`] as the lock wait,
    /// whatever the retry budget says. The exit
    /// attempt is the last chance, so anything
    /// still outstanding afterwards is disclosed
    /// even when the flush itself stayed silent
    /// (a contention failure under the retry
    /// budget says nothing mid-session; at exit
    /// there is no later retry to wait for).
    /// Returns true when a disclosure was put on
    /// the status line — the caller redraws once,
    /// so the final frame (which stays on screen)
    /// carries it.
    pub(super) fn flush_state_on_exit(&mut self) -> bool {
        if self.state_path.is_none() {
            return false;
        }
        let mut disclosed = self.flush_state(true, EXIT_DEADLINE, EXIT_DEADLINE);
        let (strict_ops, pref_ops, ai_pref_ops) = self.state_ops();
        if !strict_ops.is_empty() || !pref_ops.is_empty() || !ai_pref_ops.is_empty() {
            if !disclosed {
                self.status =
                    Some("preferences could not be saved before exit".to_string());
            }
            disclosed = true;
        }
        disclosed
    }

    /// The `t` key (view mode): cycle the theme preset —
    /// the look swaps and redraws immediately — and name
    /// the preset landed on in the status line, through
    /// the ordinary status mechanism (the next real status
    /// message replaces it). In edit mode `t` never
    /// reaches here: it types the letter (see
    /// `handle_edit_key`).
    /// Toggle the AI panel chrome bar (the top border row that carries
    /// the session id, provider/model chip and status). The preference
    /// persists in editor-owned state.toml; hiding reclaims the row.
    pub(super) fn toggle_chrome_bar(&mut self) {
        self.chrome_bar_enabled = !self.chrome_bar_enabled;
        self.status = Some(format!(
            "chrome bar: {}",
            if self.chrome_bar_enabled { "on" } else { "off" }
        ));
        self.persist_state();
    }

    pub(super) fn cycle_theme(&mut self) {
        let preset = self.theme_set.cycle_next();
        self.status = Some(format!("theme: {}", preset.name()));
        self.sync_theme_from_set();
        self.rebuild();
        self.ensure_selected_visible();
        self.persist_state();
    }

    /// Set a specific theme preset (C3.2 settings):
    /// the `cycle_theme` operation with the target
    /// named instead of advanced to. Returns false
    /// when the preset is unusable (a `Custom` with
    /// no theme file this run) — nothing changes and
    /// nothing persists in that case.
    pub(super) fn set_theme_preset(&mut self, preset: PresetId) -> bool {
        if !self.theme_set.try_set_active(preset) {
            return false;
        }
        self.status = Some(format!("theme: {}", preset.name()));
        self.sync_theme_from_set();
        self.rebuild();
        self.ensure_selected_visible();
        self.persist_state();
        true
    }

    /// Record the editor's profile assignment (C3.2
    /// settings) through the ONE existing shared
    /// operation — `AiStateOp::SetProfileAssignment`
    /// over `gev_ai::aistate::transact_state`, the
    /// same write the CLI's `gev profile use` makes —
    /// folded back through `note_ai_commit` like any
    /// AI-owner commit. The working slice moves only
    /// on a committed write: a failed persistence
    /// leaves the assignment as it was and returns
    /// the failure for the caller to disclose (a
    /// change that did not save is never shown as
    /// saved). On success the returned `Ok` carries
    /// any commit disclosure (recovery / uncertain
    /// durability). The assignment names the NEXT
    /// conversation's profile; no live conversation's
    /// binding is touched here or by the op.
    pub(super) fn set_editor_profile_assignment(
        &mut self,
        name: Option<String>,
    ) -> Result<Option<String>, String> {
        let Some(path) = self.state_path.clone() else {
            return Err("no state file is attached to this run".to_string());
        };
        let ops = [AiStateOp::SetProfileAssignment {
            frontend: gev_ai::profile::Frontend::Editor,
            name: name.clone(),
        }];
        let opts = TransactOpts::new(PREF_DEADLINE);
        match gev_ai::aistate::transact_state(&path, &opts, &ops) {
            Ok(commit) => {
                let disclosure = self.note_ai_commit(&commit, &ops);
                self.state_ai.profile_editor = name;
                Ok(disclosure)
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// One live-reload poll of the theme file (called by
    /// the event loop on each poll timeout): stat the
    /// file, and when its signature moved, re-resolve it
    /// into the Custom slot. On `Custom` a change applies
    /// immediately (an invalid edit keeps the last good
    /// look and raises the badge; a deletion keeps the
    /// look and clears the badge); on a built-in preset
    /// the slot updates silently, so cycling to `Custom`
    /// lands on the fresh file. A file appearing where
    /// none existed joins the cycle from then on.
    pub fn poll_theme_file(&mut self) {
        let Some(path) = self.theme_path.clone() else {
            return;
        };
        let sig = file_signature(&path);
        if sig == self.theme_sig {
            return;
        }
        self.theme_sig = sig;
        let changed = match sig {
            None => self.theme_set.note_custom_deleted(),
            Some(_) => {
                let loaded = crate::theme::load_from_path(&path);
                self.theme_set.note_custom_reloaded(&loaded)
            }
        };
        if changed && self.theme_set.active() == PresetId::Custom {
            self.sync_theme_from_set();
            self.rebuild();
        }
    }
}
