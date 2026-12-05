use std::path::PathBuf;

use crate::state::PersistedState;
use crate::theme::PresetId;

use super::{file_signature, Model, ViewKind};

impl Model {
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
        // The triple the file is known to hold — only a
        // fully-stated file pins it; a partial file means
        // the next change writes the whole effective
        // triple.
        self.state_known = match (stored.preset, stored.compact, stored.comments) {
            (Some(preset), Some(compact), Some(comments)) => Some((preset, compact, comments)),
            _ => None,
        };
        // The AI slice the file holds, as parsed: the
        // panel's choices start from it, and it pins
        // what the next write must actually change.
        self.state_ai = stored.ai.clone();
        self.state_ai_known = Some(stored.ai);
        if let Some(preset) = stored.preset {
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

    /// Write the effective `(preset, compact, comments)`
    /// triple to the state file — when this run persists
    /// (see `attach_state`) and the triple actually moved
    /// since the file's known contents. Best-effort by
    /// construction (see `crate::state`): a failed write
    /// is swallowed and the triple still counts as known,
    /// so a broken state path costs at most one attempt
    /// per change, never a retry loop or a message.
    pub(super) fn persist_state(&mut self) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        let triple = (
            self.theme_set.active(),
            self.compact,
            self.view == ViewKind::Comments,
        );
        if self.state_known == Some(triple)
            && self.state_ai_known.as_ref() == Some(&self.state_ai)
        {
            return;
        }
        crate::state::save_full(&path, triple.0, triple.1, triple.2, &self.state_ai);
        self.state_known = Some(triple);
        self.state_ai_known = Some(self.state_ai.clone());
    }

    /// The `t` key (view mode): cycle the theme preset —
    /// the look swaps and redraws immediately — and name
    /// the preset landed on in the status line, through
    /// the ordinary status mechanism (the next real status
    /// message replaces it). In edit mode `t` never
    /// reaches here: it types the letter (see
    /// `handle_edit_key`).
    pub(super) fn cycle_theme(&mut self) {
        let preset = self.theme_set.cycle_next();
        self.status = Some(format!("theme: {}", preset.name()));
        self.sync_theme_from_set();
        self.rebuild();
        self.ensure_selected_visible();
        self.persist_state();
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
