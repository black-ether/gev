//! Edit session lifecycle: the session layer around
//! the editing engine.
//!
//! Entering and leaving edit mode, the save paths
//! (Ctrl+S save-and-stay, a create session's first
//! save), the discard and reload-offer confirm flows,
//! reload-from-disk, the save hash guard, and the
//! edit-mode key handling that drives them. The engine
//! itself — the buffer, cursor, selection and undo —
//! lives in `crate::edit`; everything here is `Model`
//! session semantics: which section is being edited,
//! what the file on disk may do to the buffer, and
//! when the session ends.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use rrg::tier2::LazyProfiles;

use crate::edit::{BufLine, EditState, LiveHighlights, Pending, EDIT_HINT};
use crate::highlight;
use crate::model::{self, Node, Path, RowKind};
use crate::outline;
use crate::rawfile::{RawFile, RawLine};

use super::{find_node, make_live, Model, ViewKind};

impl Model {
    /// The edit buffer's 1-based inclusive range for a
    /// section: its own range plus its trailing blank gap —
    /// blank lines after `end_line`, up to (not including)
    /// the next section's start anywhere in the tree. The
    /// gap before the first section stays unowned. Shared
    /// by edit entry and the save path, so a section's
    /// buffer range is computed exactly one way. (Also
    /// the A8i landing's yardstick: a selection block is
    /// editable exactly when it lies inside its edit
    /// home's range — see `app::ai_panel`.)
    pub(super) fn edit_range(&self, section: &rrg::model::Section) -> (usize, usize) {
        let mut start_lines = std::collections::HashSet::new();
        let mut stack: Vec<&rrg::model::Section> = self.outline.sections.iter().collect();
        while let Some(s) = stack.pop() {
            start_lines.insert(s.start_line);
            stack.extend(s.children.iter());
        }
        let mut gap_end = section.end_line;
        while gap_end < self.lines.len()
            && rrg::rules::is_blank(&self.lines[gap_end])
            && !start_lines.contains(&(gap_end + 1))
        {
            gap_end += 1;
        }
        (section.start_line, gap_end)
    }

    /// Build a fresh edit state over `section` (range from
    /// `edit_range`, lines and endings from the raw facts,
    /// cursor on buffer line `cursor_line`). `None` when
    /// the view has no file backing. (The A8i landing
    /// builds its draft through this same constructor —
    /// one buffer construction for hand edits and AI
    /// drafts alike.)
    pub(super) fn make_edit_state(
        &self,
        path: Path,
        section: &rrg::model::Section,
        depth: usize,
        cursor_line: usize,
    ) -> Option<EditState> {
        let raw = self.raw.as_ref()?;
        let (start_line, gap_end) = self.edit_range(section);
        let lines: Vec<BufLine> = raw.lines[start_line - 1..gap_end]
            .iter()
            .map(|l| BufLine {
                text: l.text.clone(),
                ending: l.ending,
            })
            .collect();
        let dominant = raw.dominant_ending();
        let above_ending = if start_line > 1 {
            Some(raw.lines[start_line - 2].ending)
        } else {
            None
        };
        Some(EditState::new(
            path,
            start_line,
            (start_line, gap_end),
            lines,
            cursor_line,
            0,
            depth,
            dominant,
            above_ending,
        ))
    }

    /// Drop expanded paths that no longer resolve in the
    /// current tree (after a save / reload re-parse).
    fn prune_expanded(&mut self) {
        // The active tree's head paths as an owned set, so
        // the retain below needs no borrow of the tree.
        let mut valid: HashSet<Path> = HashSet::new();
        let mut stack: Vec<&Node> = self.active_nodes().iter().collect();
        while let Some(node) = stack.pop() {
            valid.insert(node.head.clone());
            stack.extend(node.children.iter());
        }
        self.expanded.retain(|p| valid.contains(p));
    }

    /// Enter (view mode): open the selected row's section
    /// for editing in place. Resolution: a section title →
    /// that section (cursor at its start); a body line → its
    /// owner section, cursor on that line; a root gap line →
    /// the top-level section above the gap (trailing
    /// ownership), cursor on the gap line; the file-start
    /// gap and the file header do nothing.
    pub(super) fn enter_edit(&mut self) {
        // The comments view is view-only in this step: its
        // sections are synthetic (no edit-range machinery
        // keys on them), so Enter refuses with a notice
        // instead of entering a buffer it cannot save.
        if self.view == ViewKind::Comments {
            self.status = Some("editing isn't available in comments view yet".to_string());
            return;
        }
        let (path, entry_line): (Path, Option<usize>) = match &self.rows[self.selected].kind {
            RowKind::Section { head, .. } => (head.clone(), None),
            RowKind::Body { owner, line_no } => (owner.clone(), Some(*line_no)),
            RowKind::RootLine { line_no } => {
                let line_no = *line_no;
                let mut best: Option<(usize, Path)> = None;
                for node in &self.nodes {
                    let s = model::section_at(&self.outline.sections, &node.head);
                    if s.end_line < line_no
                        && best.as_ref().is_none_or(|(end, _)| s.end_line > *end)
                    {
                        best = Some((s.end_line, node.head.clone()));
                    }
                }
                match best {
                    Some((_, p)) => (p, Some(line_no)),
                    None => return,
                }
            }
            RowKind::FileHeader | RowKind::Edit { .. } => return,
        };
        let Some(node) = find_node(&self.nodes, &path) else {
            return;
        };
        // Edit the section the row DISPLAYS: the chain
        // head. A display node compresses a wrapper-link
        // chain into one row numbered by the head's start
        // line, with the head's body lines under it — so
        // the buffer must be the head section's range, or
        // Enter lands on the chain target's first line
        // instead of the displayed one (and the head's own
        // lines fall outside the buffer entirely). The
        // chain target stays a display concept (header
        // description, header comment); it is not the edit
        // target. (`path` is already the head path.)
        let depth = node.depth;
        let section = model::section_at(&self.outline.sections, &path);
        let start_line = section.start_line;

        if !self.can_edit_file() {
            return;
        }

        self.expanded.insert(path.clone());
        let cursor_line = entry_line.map(|n| n - start_line).unwrap_or(0);
        let section = model::section_at(&self.outline.sections, &path);
        if let Some(state) = self.make_edit_state(path, section, depth, cursor_line) {
            self.open_edit_state(state);
        }
    }

    fn can_edit_file(&mut self) -> bool {
        if self.raw.is_none() {
            self.status =
                Some("editing unavailable: this view has no file backing".to_string());
            return false;
        }
        let writable = match std::fs::metadata(&self.path) {
            Ok(meta) if !meta.permissions().readonly() => {
                // A probe only: open for writing and drop the
                // handle immediately — never truncate.
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&self.path)
                    .is_ok()
            }
            _ => false,
        };
        if !writable {
            self.read_only = true;
            self.refresh_header();
            self.status = Some("editing unavailable: file is read-only".to_string());
            self.rebuild();
            return false;
        }
        true
    }

    /// Start a whole-file draft for an outline selection that can cross sections.
    pub(super) fn delete_view_lines(&mut self, start: usize, end: usize) {
        if self.view == ViewKind::Comments {
            self.status = Some("editing isn't available in comments view yet".to_string());
            return;
        }
        if !self.can_edit_file() {
            return;
        }
        let raw = self.raw.as_ref().expect("checked file backing");
        if start == 0 || end < start || end > raw.lines.len() {
            return;
        }
        let mut state = EditState::new(
            Vec::new(),
            1,
            (1, raw.lines.len()),
            raw.lines
                .iter()
                .map(|line| BufLine {
                    text: line.text.clone(),
                    ending: line.ending,
                })
                .collect(),
            start - 1,
            0,
            1,
            raw.dominant_ending(),
            None,
        );
        state.delete_lines(start - 1, end - 1);
        self.clear_selection();
        self.open_edit_state(state);
    }

    fn open_edit_state(&mut self, state: EditState) {
        self.live = make_live(
            &self.outline.lang,
            self.lines.clone(),
            self.highlights.as_ref(),
            state.start_line,
            state.orig_range,
        );
        self.edit = Some(state);
        // A fresh buffer starts with an empty edit-scope
        // search, stamped at the buffer's own version.
        self.search.edit_matches.clear();
        self.search.edit_current = None;
        self.search.edit_stale_since = None;
        self.search.edit_version = 0;
        self.status = Some(EDIT_HINT.to_string());
        self.rebuild();
        self.ensure_selected_visible();
    }

    /// Leave edit mode, dropping the buffer; the selection
    /// lands on the edited section's header row if present.
    /// Returns true when the whole session should end:
    /// a create session has no view to return to, so
    /// leaving its buffer quits the viewer (nothing was
    /// ever written to disk for it).
    fn exit_edit(&mut self) -> bool {
        let Some(edit) = self.edit.take() else {
            return self.create;
        };
        self.edit_drag = None;
        self.last_edit_click = None;
        self.live = None;
        // The edit-scope search lapses with the session
        // (the view scope, computed from the file's
        // lines, is untouched — the buffer was dropped).
        self.search.edit_matches.clear();
        self.search.edit_current = None;
        self.search.edit_stale_since = None;
        self.search.bar_open = false;
        let path = edit.path.clone();
        self.status = None;
        self.cursor_pos = None;
        self.rebuild();
        if let Some(i) = self.rows.iter().position(
            |r| matches!(&r.kind, RowKind::Section { head, .. } if *head == path),
        ) {
            self.selected = i;
        }
        self.ensure_selected_visible();
        self.create
    }

    /// Esc inside edit mode: ask before discarding a
    /// dirty buffer; a clean buffer exits at once. Returns
    /// true when the session should end (see `exit_edit`).
    fn esc_edit(&mut self) -> bool {
        let dirty = self.edit.as_ref().is_some_and(|e| e.dirty);
        if dirty {
            if let Some(edit) = &mut self.edit {
                edit.pending = Some(Pending::Discard);
            }
            self.status =
                Some("Discard unsaved changes? y = discard · n/Esc = keep editing".to_string());
            false
        } else {
            self.exit_edit()
        }
    }

    /// Ctrl+C / Ctrl+X in edit mode (item 4): copy or cut
    /// the active selection to the terminal clipboard via
    /// OSC 52. Copy is pure selection state — the buffer,
    /// its dirty flag/version, and the selection itself are
    /// all preserved. Cut first records the exact payload,
    /// then deletes the selection through `EditState`'s
    /// ordinary one-mutation path. With no selection both
    /// are explicit no-ops: a status note, no payload, and
    /// no guessed line copy.
    fn copy_or_cut_selection(&mut self, cut: bool) {
        let text = if cut {
            self.edit.as_mut().and_then(|edit| edit.cut_selection())
        } else {
            self.edit.as_ref().and_then(|edit| edit.selected_text())
        };
        let Some(text) = text else {
            self.clipboard_payload = None;
            self.status = Some("nothing selected".to_string());
            return;
        };
        let count = text.chars().count();
        self.clipboard_payload = Some(text);
        self.status = Some(format!(
            "{} {count} chars",
            if cut { "cut" } else { "copied" }
        ));
        if cut {
            self.rebuild();
            self.ensure_selected_visible();
        }
    }

    /// Reload the file from disk, discarding the edit
    /// buffer (the `y` answer to a refused save's reload
    /// offer). On success the loaded file is adopted
    /// wholesale and edit mode closes; on failure the
    /// buffer stays exactly as it was.
    ///
    /// In a create session this is the abandon path of the
    /// first save's absent-baseline guard: there is no
    /// on-disk outline of *this* session's to reload, so
    /// "reload" means opening the now-existing file as an
    /// ordinary view session — the create state (and its
    /// `[new file]` badge) is dropped along with the
    /// unsaved buffer.
    fn reload_from_disk(&mut self) {
        match outline::process_file(&self.path, &LazyProfiles::new(None)) {
            Ok(loaded) => {
                let was_create = self.create;
                let outline::Loaded {
                    outline,
                    lines,
                    tree_warning,
                    raw,
                } = loaded;
                self.outline = outline;
                self.lines = lines;
                self.tree_warning = tree_warning;
                self.raw = raw;
                self.create = false;
                // The file changed: the comments cache and
                // its parked fold state describe the old
                // text, and an armed force press lapses.
                self.comments = None;
                self.parked_expanded.clear();
                self.comments_force = false;
                // The AI conversation's context describes
                // the old text too: reset it (the panel,
                // if open, keeps a notice that it happened).
                self.reset_ai_conversation();
                self.nodes = model::build_tree(&self.outline.sections);
                self.highlights = highlight::highlight_with_fallback(&self.outline.lang, &self.lines);
                self.refresh_header();
                self.prune_expanded();
                self.edit = None;
                self.edit_drag = None;
                self.last_edit_click = None;
                self.live = None;
                self.cursor_pos = None;
                self.status = Some(if was_create {
                    "opened the existing file — create buffer discarded".to_string()
                } else {
                    "reloaded from disk — edits discarded".to_string()
                });
                // Find: the file changed under the search —
                // recompute against the new text, clamping
                // the current match to its old position
                // when it survives. The edit scope lapses
                // with the session.
                self.search.edit_matches.clear();
                self.search.edit_current = None;
                self.search.edit_stale_since = None;
                if !self.search.query.is_empty() {
                    let old = self
                        .search
                        .current
                        .and_then(|i| self.search.matches.get(i).copied());
                    self.search.matches = self.compute_view_matches();
                    self.search.current =
                        crate::find::clamp_current(&self.search.matches, old);
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            Err(e) => {
                let reason = match e {
                    outline::LoadError::Failed(reason) => reason,
                    outline::LoadError::Skipped(notice) => notice,
                };
                if let Some(edit) = &mut self.edit {
                    edit.pending = None;
                }
                self.status = Some(format!("reload failed: {reason}"));
            }
        }
    }

    /// Ctrl+S in edit mode: save-and-stay.
    ///
    /// Hash guard first: the file is re-read and its hash
    /// compared with the hash captured at open / last save.
    /// A mismatch refuses the write and offers a reload
    /// (`Pending::Reload`) — the buffer is never written
    /// over someone else's change. When the guard passes,
    /// the buffer is spliced into a CLONE of the raw facts
    /// (so a failed write leaves the in-memory facts
    /// untouched), reconstructed, and written in place
    /// (truncate + write, never temp-file + rename). The
    /// written bytes are then re-parsed and adopted, and —
    /// the save-and-stay heart — if the edited section's
    /// index-path still resolves, edit mode continues on a
    /// fresh buffer over its new range; if it no longer
    /// resolves, the file is still saved and edit mode
    /// closes with a notice.
    /// Ctrl+S in a create session: the first save
    /// (Step 2 Stage 2).
    ///
    /// The create session's baseline is "file absent", so
    /// the guard is the mirror of `save_edit`'s hash guard:
    /// if the target exists on disk at save time, the save
    /// REFUSES — nothing is written — and offers the same
    /// `Pending::Reload` choice. Here "reload" (`y`) means
    /// abandoning the create buffer and opening the
    /// now-existing file as an ordinary view session (see
    /// `reload_from_disk`); any other key dismisses the
    /// refusal and keeps editing the unsaved buffer.
    ///
    /// The parent directory must exist: a missing parent
    /// fails the save with a status naming the directory
    /// (no directories are ever created), buffer intact.
    ///
    /// On success the buffer's bytes (each line's text
    /// joined with its own ending — a new line carries the
    /// OS-conventional default ending from Stage 1, no BOM,
    /// final newline exactly as typed) are written in place
    /// with the same `fs::write` as Step 1's save, and the
    /// session transitions to an ordinary view session by
    /// re-loading the just-written file through the normal
    /// load path (`outline::process_file` — the same path a
    /// normal open uses, raw facts and all), landing in
    /// VIEW mode with status `created`. If that re-load
    /// somehow fails on a file that was just written, the
    /// written bytes are adopted in memory instead (parsed
    /// via the published `outline_text` wrapper and
    /// `RawFile::parse`), so the session never stays a
    /// create session pointing at a file it just created.
    fn save_create(&mut self) {
        let Some(edit) = self.edit.as_ref() else {
            return;
        };
        let buffer_lines: Vec<RawLine> = edit
            .lines
            .iter()
            .map(|l| RawLine {
                text: l.text.clone(),
                ending: l.ending,
            })
            .collect();

        // Absent-baseline guard: the target must still be
        // absent. (`symlink_metadata`, so even a dangling
        // symlink counts as existing — never overwrite
        // anything the session did not create.)
        if std::path::Path::new(&self.path).symlink_metadata().is_ok() {
            if let Some(edit) = &mut self.edit {
                edit.pending = Some(Pending::Reload);
            }
            self.status = Some(
                "file now exists on disk — save refused · y = open existing file & discard buffer · n/Esc = keep editing"
                    .to_string(),
            );
            return;
        }

        // Parent check: the directory must already exist.
        if let Some(parent) = std::path::Path::new(&self.path).parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                self.status = Some(format!(
                    "save failed: parent directory does not exist: {}",
                    parent.display()
                ));
                return;
            }
        }

        // Write the buffer bytes in place.
        let new_raw = RawFile {
            bom: false,
            lines: buffer_lines,
            hash: String::new(),
        };
        let bytes = new_raw.reconstruct();
        if let Err(e) = std::fs::write(&self.path, &bytes) {
            self.status = Some(format!("save failed: {e}"));
            return;
        }

        // Transition: adopt the just-written file exactly
        // as a normal open would load it.
        let loaded = match outline::process_file(&self.path, &LazyProfiles::new(None)) {
            Ok(loaded) => loaded,
            Err(_) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let (outline, lines) =
                    outline::outline_loaded(&self.path, &bytes, &text, &LazyProfiles::new(None));
                let mut loaded = outline::finish(outline, lines);
                loaded.raw = Some(RawFile::parse(&bytes));
                loaded
            }
        };
        let outline::Loaded {
            outline,
            lines,
            tree_warning,
            raw,
        } = loaded;
        self.outline = outline;
        self.lines = lines;
        self.tree_warning = tree_warning;
        self.raw = raw;
        self.create = false;
        self.comments = None;
        self.parked_expanded.clear();
        self.comments_force = false;
        self.nodes = model::build_tree(&self.outline.sections);
        self.highlights = highlight::highlight_with_fallback(&self.outline.lang, &self.lines);
        self.refresh_header();
        self.expanded.clear();
        self.edit = None;
        self.edit_drag = None;
        self.last_edit_click = None;
        self.live = None;
        self.cursor_pos = None;
        self.status = Some("created".to_string());
        self.recompute_search_after_adoption();
        self.rebuild();
        // Land where a normal open lands: the first row
        // below the header.
        self.selected = if self.rows.len() > 1 { 1 } else { 0 };
        self.ensure_selected_visible();
    }

    fn save_edit(&mut self) {
        // A create session's Ctrl+S is the first save.
        if self.create {
            self.save_create();
            return;
        }
        let Some(edit) = self.edit.as_ref() else {
            return;
        };
        let (orig_range, path) = (edit.orig_range, edit.path.clone());
        let whole_file = path.is_empty();
        let buffer_lines: Vec<RawLine> = edit
            .lines
            .iter()
            .map(|l| RawLine {
                text: l.text.clone(),
                ending: l.ending,
            })
            .collect();

        // Hash guard first.
        let disk_bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.status = Some(format!("save failed: {e}"));
                return;
            }
        };
        let Some(raw) = self.raw.as_ref() else {
            self.status = Some("save failed: this view has no file backing".to_string());
            return;
        };
        if rrg::rules::fnv1a_hex(&disk_bytes) != raw.hash {
            if let Some(edit) = &mut self.edit {
                edit.pending = Some(Pending::Reload);
            }
            self.status = Some(
                "file changed on disk — save refused · y = reload & discard edits · n/Esc = keep editing"
                    .to_string(),
            );
            return;
        }

        // Splice on a clone, reconstruct, write in place.
        let mut new_raw = raw.clone();
        new_raw.splice(orig_range.0, orig_range.1, buffer_lines);
        let bytes = new_raw.reconstruct();
        if let Err(e) = std::fs::write(&self.path, &bytes) {
            self.status = Some(format!("save failed: {e}"));
            return;
        }
        self.raw = Some(new_raw);

        // Re-parse the written bytes and adopt the result.
        let text = match String::from_utf8(bytes.clone()) {
            Ok(text) => text,
            Err(_) => {
                // The splice only ever carries text the
                // pipeline already validated, so this is
                // unreachable in practice; fall back to a
                // full reload rather than guessing.
                self.reload_from_disk();
                return;
            }
        };
        let (outline, lines) =
            outline::outline_loaded(&self.path, &bytes, &text, &LazyProfiles::new(None));
        let loaded = outline::finish(outline, lines);
        self.outline = loaded.outline;
        self.lines = loaded.lines;
        self.tree_warning = loaded.tree_warning;
        self.comments = None;
        self.parked_expanded.clear();
        self.comments_force = false;
        self.nodes = model::build_tree(&self.outline.sections);
        self.highlights = highlight::highlight_with_fallback(&self.outline.lang, &self.lines);
        self.refresh_header();
        self.prune_expanded();

        // Save-and-stay: re-enter the same section on a
        // fresh buffer over its new range, if it survives.
        // The section is the chain head at `path`, exactly
        // as at entry (see `enter_edit`): the buffer is the
        // displayed section's range, never the chain
        // target's.
        let depth = find_node(&self.nodes, &path).map(|n| n.depth);
        match depth {
            Some(depth) => {
                let section = model::section_at(&self.outline.sections, &path);
                match self.make_edit_state(path.clone(), section, depth, 0) {
                    Some(mut state) => {
                        // The undo history crosses the
                        // save: the fresh buffer adopts the
                        // old buffer's stacks, so Ctrl+Z
                        // after a save can still step back
                        // over it (see `EditState::absorb_
                        // history`). `self.edit` still holds
                        // the old state at this point.
                        if let Some(old) = &mut self.edit {
                            state.absorb_history(old);
                        }
                        self.expanded.insert(path);
                        // The live provider's baseline is
                        // the new file state from here on.
                        let (start_line, orig_range) = (state.start_line, state.orig_range);
                        let lang = self.outline.lang.clone();
                        let file_lines = self.lines.clone();
                        if highlight::is_fallback_lang(&lang) {
                            // Static spans (see `make_live`):
                            // no live provider after a save
                            // either — the re-read above has
                            // already refreshed the at-open
                            // spans for the new file state.
                            self.live = None;
                        } else {
                            match &mut self.live {
                                Some(live) => live.rebaseline(
                                    lang,
                                    file_lines,
                                    self.highlights.as_ref(),
                                    start_line,
                                    orig_range,
                                ),
                                None => {
                                    self.live = Some(LiveHighlights::new(
                                        lang,
                                        file_lines,
                                        self.highlights.as_ref(),
                                        start_line,
                                        orig_range,
                                    ))
                                }
                            }
                        }
                        self.edit = Some(state);
                        self.status = Some("saved".to_string());
                    }
                    None => {
                        self.edit = None;
                        self.live = None;
                        self.status = Some("saved".to_string());
                    }
                }
            }
            None => {
                self.edit = None;
                self.live = None;
                self.cursor_pos = None;
                self.status = Some(if whole_file {
                    "saved".to_string()
                } else {
                    "saved — that section no longer exists in the new outline; edit closed"
                        .to_string()
                });
            }
        }
        // The save refreshed (or closed) the buffer: no
        // mouse gesture survives into it.
        self.edit_drag = None;
        self.last_edit_click = None;
        self.recompute_search_after_adoption();
        self.rebuild();
        self.ensure_selected_visible();
    }

    /// Ctrl+Z in edit mode: undo one unit of the edit
    /// buffer's history (see `EditState::undo`).
    ///
    /// A step that stays inside the buffer is just a
    /// restore. A step that CROSSES the save boundary —
    /// the buffer was clean and the restore makes it
    /// differ from the disk — is persisted through
    /// `save_edit` itself: an undo of a save is a guarded
    /// write like any other, so if the file changed on
    /// disk since the save, the hash guard refuses, the
    /// reload offer appears, and nothing is force-written
    /// (the buffer keeps the restored text, dirty, and
    /// the refusal is the status the user sees). When the
    /// guarded write lands and edit mode stays open, the
    /// status names the undo rather than a plain save.
    fn undo_edit(&mut self) {
        let Some(crossed) = self.edit.as_mut().and_then(|e| e.undo()) else {
            self.status = Some("nothing to undo".to_string());
            return;
        };
        if crossed {
            self.save_edit();
            if self.status.as_deref() == Some("saved")
                && self.edit.as_ref().is_some_and(|e| e.pending.is_none())
            {
                self.status = Some("undone — saved".to_string());
            }
        } else {
            self.status = Some("undone".to_string());
            self.rebuild();
            self.ensure_selected_visible();
        }
    }

    /// Ctrl+Shift+Z / Ctrl+Y in edit mode: redo one
    /// unit — the mirror of `undo_edit`, including the
    /// guarded write when the step crosses the save
    /// boundary (re-applying content the disk no longer
    /// holds).
    fn redo_edit(&mut self) {
        let Some(crossed) = self.edit.as_mut().and_then(|e| e.redo()) else {
            self.status = Some("nothing to redo".to_string());
            return;
        };
        if crossed {
            self.save_edit();
            if self.status.as_deref() == Some("saved")
                && self.edit.as_ref().is_some_and(|e| e.pending.is_none())
            {
                self.status = Some("redone — saved".to_string());
            }
        } else {
            self.status = Some("redone".to_string());
            self.rebuild();
            self.ensure_selected_visible();
        }
    }

    pub(super) fn handle_edit_key(&mut self, key: KeyEvent) -> bool {
        self.last_edit_click = None;
        // A pending reload offer (a refused save) swallows
        // all keys: `y` reloads and discards the buffer —
        // in a create session, it opens the now-existing
        // file and discards the create buffer (see
        // `reload_from_disk`); any other key keeps editing
        // with the buffer intact.
        if self.edit.as_ref().is_some_and(|e| e.pending == Some(Pending::Reload)) {
            // Clipboard keys are inert while a confirmation
            // is pending: they must not accidentally count
            // as the generic "any other key" dismissal below.
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && matches!(key.code, KeyCode::Char('c' | 'C' | 'x' | 'X'))
            {
                return false;
            }
            match key.code {
                KeyCode::Char('y') => self.reload_from_disk(),
                _ => {
                    if let Some(edit) = &mut self.edit {
                        edit.pending = None;
                    }
                    self.status = Some(EDIT_HINT.to_string());
                }
            }
            return false;
        }
        // A pending discard confirmation swallows all keys.
        if self.edit.as_ref().is_some_and(|e| e.pending == Some(Pending::Discard)) {
            match key.code {
                KeyCode::Char('y') => return self.exit_edit(),
                KeyCode::Char('n') | KeyCode::Esc => {
                    if let Some(edit) = &mut self.edit {
                        edit.pending = None;
                    }
                    self.status = Some(EDIT_HINT.to_string());
                }
                _ => {}
            }
            return false;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Esc => return self.esc_edit(),
            // Clipboard (item 4): Ctrl+C copies and
            // Ctrl+X cuts the selection via OSC 52.
            // Neither discards or exits; Esc remains the
            // discard path. The payload is emitted by the
            // event loop after the next frame (see
            // `take_clipboard_osc52`).
            KeyCode::Char('c' | 'C') if ctrl => self.copy_or_cut_selection(false),
            KeyCode::Char('x' | 'X') if ctrl => self.copy_or_cut_selection(true),
            KeyCode::Char('a' | 'A') if ctrl => {
                if let Some(edit) = &mut self.edit {
                    edit.mouse_extend((0, 0), edit.buffer_end());
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Char('s') if ctrl => self.save_edit(),
            // Undo / redo (the undo checkpoint). Ctrl+Z
            // undoes. Redo is Ctrl+Shift+Z or Ctrl+Y:
            // crossterm reports Ctrl+Shift+Z as Char('Z')
            // with CONTROL on terminals that fold the
            // shift into the char, and as Char('z') with
            // CONTROL|SHIFT on ones that report it as a
            // modifier — both shapes are matched, before
            // the plain Ctrl+Z arm. (Raw mode delivers
            // Ctrl+Z as a key event: no SIGTSTP.)
            KeyCode::Char('Z') if ctrl => self.redo_edit(),
            KeyCode::Char('z') if ctrl && shift => self.redo_edit(),
            KeyCode::Char('y') if ctrl => self.redo_edit(),
            KeyCode::Char('z') if ctrl => self.undo_edit(),
            // Find in this section (Ctrl+F; `/` types
            // text here, so it cannot open the bar).
            KeyCode::Char('f' | 'F') if ctrl => self.open_find_bar(),
            KeyCode::Enter => {
                if let Some(edit) = &mut self.edit {
                    edit.split();
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            // Backspace: with Ctrl it deletes back to the
            // word-left target (or the selection, when one
            // is active) — editing fine-tuning item 2.
            // Crossterm reports a modified Backspace as
            // KeyCode::Backspace with the CONTROL modifier,
            // which is the form handled here.
            KeyCode::Backspace => {
                if let Some(edit) = &mut self.edit {
                    if ctrl {
                        edit.delete_word_left();
                    } else {
                        edit.backspace();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Delete => {
                if let Some(edit) = &mut self.edit {
                    edit.delete_forward();
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            // Arrows / Home / End: with Shift they EXTEND
            // the text selection (anchor + active cursor);
            // without, they move and collapse it. The
            // collapse rules live on `EditState`'s moves.
            // With Ctrl the arrows move by WORDS (item 2):
            // Ctrl+Shift extends the selection word-wise,
            // plain Ctrl moves and collapses it.
            KeyCode::Left => {
                if let Some(edit) = &mut self.edit {
                    if ctrl && shift {
                        edit.move_word_left_extend();
                    } else if ctrl {
                        edit.move_word_left();
                    } else if shift {
                        edit.move_left_extend();
                    } else {
                        edit.move_left();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Right => {
                if let Some(edit) = &mut self.edit {
                    if ctrl && shift {
                        edit.move_word_right_extend();
                    } else if ctrl {
                        edit.move_word_right();
                    } else if shift {
                        edit.move_right_extend();
                    } else {
                        edit.move_right();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Up => {
                if let Some(edit) = &mut self.edit {
                    if shift {
                        edit.move_up_extend();
                    } else {
                        edit.move_up();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Down => {
                if let Some(edit) = &mut self.edit {
                    if shift {
                        edit.move_down_extend();
                    } else {
                        edit.move_down();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Home => {
                if let Some(edit) = &mut self.edit {
                    if shift {
                        edit.home_extend();
                    } else {
                        edit.home();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::End => {
                if let Some(edit) = &mut self.edit {
                    if shift {
                        edit.end_extend();
                    } else {
                        edit.end();
                    }
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                if let Some(edit) = &mut self.edit {
                    edit.insert_char(c);
                }
                self.rebuild();
                self.ensure_selected_visible();
            }
            _ => {}
        }
        false
    }
}
