//! The Step 1 edit buffer: one section's lines (plus its
//! trailing blank gap), edited in place in the viewer.
//!
//! The buffer is line-space text paired with each line's own
//! on-disk ending (Policy B, Jojo 2026-12-04 — see
//! `rawfile`): untouched lines keep their exact endings, a
//! split keeps / takes endings by the rules on `split`, and
//! a join takes the lower line's ending. Columns are CHAR
//! indices into a line's text, never byte indices.
//!
//! Saving lives in `app` (`Model::save_edit`: hash guard,
//! splice, in-place write, re-parse, save-and-stay). The
//! buffer renders through `SpanProvider` — the seam Step
//! 1.5 (Feature 1) filled with live re-highlighting: a
//! `LiveHighlights` splices the buffer into the model's
//! full line set, re-runs the whole-file highlight engine
//! over the spliced text (never the fragment alone), and
//! serves the buffer's spans sliced out by line offset,
//! refreshed on a debounce after the last edit.
//!
//! Editing fine-tuning (2026-12-04) adds text selection:
//! an anchor (the fixed end) plus the cursor (the active
//! end), extended by Shift+arrows / Shift+Home / Shift+End
//! and consumed by typing, Enter, Backspace and Delete.
//! Selection is state, not text — moving it never dirties
//! the buffer or bumps the highlight version — and it
//! renders as a REVERSED overlay on the segment rows (see
//! `model::Row::reversed`), buffer text and highlight
//! spans untouched.
//!
//! Item 2 adds word operations on the same model:
//! VS Code-style word stops (see `word_left_target` /
//! `word_right_target` for the pinned semantics), plain
//! Ctrl+←/→ word movement, Ctrl+Shift+←/→ word-wise
//! selection extension, and Ctrl+Backspace deleting back
//! to the word-left target (or the selection, when one is
//! active). Word movement is selection movement: it never
//! dirties the buffer or bumps the version.
//!
//! Item 3 adds mouse support in edit mode: a click places
//! the cursor through the inverse of the render mapping
//! (`position_at_display` — gutter, tab expansion and
//! wrap segmentation accounted for), a drag extends the
//! selection from the press anchor, and a double-click
//! selects the maximal same-class run on the clicked line
//! (`run_range_at` — the item 2 classes, applied
//! line-locally). Mouse gestures are selection state,
//! exactly like the Shift+arrow ones: they never dirty
//! the buffer or bump the version.
//!
//! Item 4 adds clipboard payload extraction on the same
//! selection model: `selected_text` reconstructs exactly
//! the text a range covers, joining covered lines with
//! each line's own ending, and `cut_selection` returns
//! that payload while deleting the range as one mutation.
//!
//! The undo checkpoint (2026-12-08, pre-A8i) adds a real
//! undo/redo history: every text mutation records the
//! buffer state before it (snapshot-based; typing and
//! deletion runs coalesce, a paste is one grouped unit),
//! and the history is anchored to the buffer's on-disk
//! content so undo/redo can tell when a step crosses the
//! save boundary — the session layer (`app::edit_session`)
//! persists a crossing step through the same hash-guarded
//! save path as Ctrl+S. See the undo section below.

use std::time::{Duration, Instant};

use crate::highlight::{self, FileHighlights, LineSpan};
use crate::model::{self, Path, Row, RowKind};
use crate::rawfile::Ending;

/// One line of the edit buffer: its text (no terminator)
/// and the ending that follows it.
#[derive(Debug, Clone, PartialEq)]
pub struct BufLine {
    pub text: String,
    pub ending: Ending,
}

/// A confirmation the edit mode is waiting on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    /// Esc on a dirty buffer: discard the buffer and exit?
    Discard,
    /// The file changed on disk at save: reload (discard
    /// the buffer)?
    Reload,
}

/// The status line shown while editing.
pub const EDIT_HINT: &str = "EDIT — Ctrl+S save · Ctrl+Z undo · Esc exit";

/// The deepest the undo and redo stacks grow, in units.
/// A snapshot is one section's line set (plus cursor and
/// anchor): even a 2,000-line section at ~50 bytes a line
/// is ~100 KB, so the worst case is ~10 MB and a typical
/// section (a few hundred lines) keeps the whole history
/// near 1 MB. Depth is not a correctness concern, only a
/// memory bound.
pub const UNDO_DEPTH: usize = 100;

/// One undoable buffer state: the full line set plus the
/// cursor and the selection anchor, captured BEFORE a
/// mutation unit applies. Restoring one reproduces the
/// buffer exactly — text, per-line endings (Policy B
/// rides in the `BufLine`s), cursor and selection.
#[derive(Debug, Clone)]
struct Snapshot {
    lines: Vec<BufLine>,
    cursor_line: usize,
    cursor_col: usize,
    anchor: Option<(usize, usize)>,
}

/// The kind of a text mutation, for undo coalescing:
/// consecutive mutations of one run kind, with the
/// cursor exactly where the previous one left it and no
/// selection in play, merge into a single undo unit —
/// a typing burst is one undo, not one per keystroke.
/// `Other` (split, selection delete, word delete, cut)
/// never coalesces and breaks any run around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UndoKind {
    Insert,
    Backspace,
    DeleteForward,
    Other,
}

impl UndoKind {
    fn is_run(self) -> bool {
        matches!(
            self,
            UndoKind::Insert | UndoKind::Backspace | UndoKind::DeleteForward
        )
    }
}

/// The edit-mode state for one section.
#[derive(Debug, Clone)]
pub struct EditState {
    /// The section's chain-head index-path (the fold key).
    pub path: Path,
    /// 1-based file line where the buffer starts.
    pub start_line: usize,
    /// 1-based inclusive buffer range (section range plus
    /// trailing gap) in the coordinates of the file as
    /// loaded / last saved.
    pub orig_range: (usize, usize),
    pub lines: Vec<BufLine>,
    /// Buffer line index of the cursor.
    pub cursor_line: usize,
    /// Cursor column, as a CHAR index into the line's text.
    pub cursor_col: usize,
    /// The text selection's fixed end, as (buffer line,
    /// CHAR column); the cursor is the active end. `None`,
    /// or an anchor equal to the cursor, means no active
    /// selection. Set by the first Shift+move, cleared by
    /// any plain move or text mutation (the operations
    /// that consume a selection clear it themselves).
    anchor: Option<(usize, usize)>,
    pub dirty: bool,
    /// Bump count of text mutations (insert / split /
    /// backspace / delete that actually changed text).
    /// The live highlight provider keys its staleness off
    /// this: a version it has not refreshed for is stale.
    pub version: u64,
    pub pending: Option<Pending>,
    /// The section node's display depth (for indent).
    pub depth: usize,
    /// The file's dominant ending, if it has one.
    pub dominant: Option<Ending>,
    /// The ending of the file line just above the buffer
    /// range (`None` when the buffer starts at line 1, or
    /// that line's ending — which may itself be `None` only
    /// for a one-line file, impossible above a buffer).
    pub above_ending: Option<Ending>,
    /// Soft wrap (edit mode only): the layout the buffer
    /// was last rendered with — the gutter width and the
    /// terminal's column count (`0` = unknown, wrapping
    /// disabled and ↑/↓ keep their logical-line meaning).
    /// Set by the app on every rebuild (`set_layout`), it
    /// drives display-row ↑/↓ movement and the cursor's
    /// display mapping, so movement, rendering and the
    /// cursor always share one segmentation.
    layout_gutter: usize,
    layout_term: usize,
    /// Undo history, oldest first: one snapshot per undo
    /// unit, each captured before its unit's first
    /// mutation. Survives Ctrl+S via `absorb_history`
    /// (save-and-stay replaces this state wholesale).
    undo: Vec<Snapshot>,
    /// Redo history, oldest first: the states `undo`
    /// stepped back from, in the order `redo` replays
    /// them (the top is the next state to re-apply).
    redo: Vec<Snapshot>,
    /// The buffer's content as of entry / the last
    /// successful save — the on-disk content of this
    /// buffer's range, in buffer coordinates. `dirty`
    /// after an undo/redo is recomputed against this, and
    /// a step whose restore moves the buffer AWAY from
    /// this content while it started equal to it is a
    /// save-boundary crossing (see `undo`) — but only
    /// when `on_disk_saved` says this content was put
    /// there by a save, not merely read at entry.
    on_disk: Vec<BufLine>,
    /// Whether `on_disk` was established by a save in
    /// this session (set by `absorb_history` on the fresh
    /// post-save buffer) rather than by opening the file.
    /// Undoing a save is a guarded write; stepping away
    /// from the as-opened content is just editing, and
    /// must never write on its own.
    on_disk_saved: bool,
    /// Coalescing state: the kind of the last recorded
    /// mutation and where its cursor landed. A run-kind
    /// mutation starting exactly there merges into the
    /// same unit; anything else (a different kind, a
    /// moved cursor, a selection, an undo/redo, a save)
    /// starts a fresh unit.
    undo_kind: Option<UndoKind>,
    undo_cursor: (usize, usize),
    /// Paste grouping: while a group is open, every
    /// mutation records against the single snapshot taken
    /// at the group's first mutation, so one paste is one
    /// undo unit however many chars and splits it holds.
    group_open: bool,
    group_recorded: bool,
}

impl EditState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        path: Path,
        start_line: usize,
        orig_range: (usize, usize),
        lines: Vec<BufLine>,
        cursor_line: usize,
        cursor_col: usize,
        depth: usize,
        dominant: Option<Ending>,
        above_ending: Option<Ending>,
    ) -> EditState {
        EditState {
            path,
            start_line,
            orig_range,
            on_disk: lines.clone(),
            on_disk_saved: false,
            lines,
            cursor_line,
            cursor_col,
            anchor: None,
            dirty: false,
            version: 0,
            pending: None,
            depth,
            dominant,
            above_ending,
            layout_gutter: 0,
            layout_term: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            undo_kind: None,
            undo_cursor: (cursor_line, cursor_col),
            group_open: false,
            group_recorded: false,
        }
    }

    /// Record the layout the app is about to render with:
    /// the gutter (line-number column) width and the
    /// terminal's width in columns (`0` = unknown, which
    /// disables wrapping). Called on every rebuild.
    pub fn set_layout(&mut self, gutter: usize, term_cols: usize) {
        self.layout_gutter = gutter;
        self.layout_term = term_cols;
    }

    // ----- Undo / redo (the undo checkpoint) -----

    /// Capture the buffer's full undoable state.
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            lines: self.lines.clone(),
            cursor_line: self.cursor_line,
            cursor_col: self.cursor_col,
            anchor: self.anchor,
        }
    }

    /// Restore a captured state — lines, cursor and
    /// anchor. Dirty/version bookkeeping is the caller's:
    /// a mutation makes its own bump, and `undo`/`redo`
    /// recompute dirty against `on_disk`.
    fn restore(&mut self, snap: Snapshot) {
        self.lines = snap.lines;
        self.cursor_line = snap.cursor_line;
        self.cursor_col = snap.cursor_col;
        self.anchor = snap.anchor;
    }

    fn push_bounded(stack: &mut Vec<Snapshot>, snap: Snapshot) {
        stack.push(snap);
        if stack.len() > UNDO_DEPTH {
            stack.remove(0);
        }
    }

    /// Record the pre-mutation state for a mutation of
    /// `kind`, called BEFORE the mutation applies, and
    /// only when the mutation is certain to change text
    /// (a no-op keystroke records nothing). Applies the
    /// coalescing rules on `UndoKind`: a run-kind
    /// mutation that starts exactly where the previous
    /// one sealed, with no selection in play, joins that
    /// unit instead of pushing a new snapshot. Any real
    /// mutation clears the redo stack — the future it
    /// described no longer follows from this present.
    fn record(&mut self, kind: UndoKind) {
        if self.group_open {
            if !self.group_recorded {
                let snap = self.snapshot();
                Self::push_bounded(&mut self.undo, snap);
                self.group_recorded = true;
            }
            self.redo.clear();
            self.undo_kind = None;
            return;
        }
        let coalesce = self.undo_kind == Some(kind)
            && kind.is_run()
            && self.anchor.is_none()
            && self.cursor_pos() == self.undo_cursor;
        if !coalesce {
            let snap = self.snapshot();
            Self::push_bounded(&mut self.undo, snap);
        }
        self.redo.clear();
        self.undo_kind = Some(kind);
    }

    /// Seal a recorded mutation: remember where the
    /// cursor landed, so the next run-kind mutation can
    /// tell whether it continues this unit.
    fn seal_undo(&mut self) {
        self.undo_cursor = self.cursor_pos();
    }

    /// Open a mutation group: every mutation until
    /// `end_undo_group` records as ONE undo unit (the
    /// snapshot taken at the group's first mutation).
    /// Used by bracketed paste, whose text arrives as
    /// many insert/split calls but is one user gesture.
    pub fn begin_undo_group(&mut self) {
        self.group_open = true;
        self.group_recorded = false;
        self.undo_kind = None;
    }

    /// Close a mutation group (see `begin_undo_group`).
    pub fn end_undo_group(&mut self) {
        self.group_open = false;
        self.group_recorded = false;
        self.undo_kind = None;
        self.undo_cursor = self.cursor_pos();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Undo one unit. `None` when there is nothing to
    /// undo. Otherwise restores the unit's pre-state,
    /// recomputes `dirty` against the on-disk content,
    /// and returns whether the step CROSSED the save
    /// boundary: the buffer started equal to the disk,
    /// the disk content was put there by a save in this
    /// session (`on_disk_saved`), and the restore now
    /// differs from it — the disk no longer holds what
    /// the buffer shows, and the session layer persists
    /// a crossing step through the hash-guarded save
    /// path (an undo of a save is itself a guarded
    /// write). Stepping away from the as-opened content
    /// is NOT a crossing: nothing was saved, so there is
    /// nothing to un-save. A non-crossing step touches
    /// only the buffer.
    pub fn undo(&mut self) -> Option<bool> {
        let snap = self.undo.pop()?;
        let was_clean = self.lines == self.on_disk;
        let current = self.snapshot();
        Self::push_bounded(&mut self.redo, current);
        self.restore(snap);
        self.dirty = self.lines != self.on_disk;
        self.version += 1;
        self.undo_kind = None;
        Some(was_clean && self.dirty && self.on_disk_saved)
    }

    /// Redo one unit: the mirror of `undo`, including
    /// the save-boundary crossing report (re-applying a
    /// saved state the disk no longer holds is a guarded
    /// write too).
    pub fn redo(&mut self) -> Option<bool> {
        let snap = self.redo.pop()?;
        let was_clean = self.lines == self.on_disk;
        let current = self.snapshot();
        Self::push_bounded(&mut self.undo, current);
        self.restore(snap);
        self.dirty = self.lines != self.on_disk;
        self.version += 1;
        self.undo_kind = None;
        Some(was_clean && self.dirty && self.on_disk_saved)
    }

    /// Adopt the undo history of the buffer this state
    /// replaces. Save-and-stay builds a FRESH `EditState`
    /// over the saved section's new range; without this
    /// transfer the history would die at every Ctrl+S,
    /// and post-save undo — the point of the checkpoint —
    /// with it. The fresh state's `on_disk` is its own
    /// entry content (the bytes just written), set in
    /// `new`; only the two stacks move. Coalescing resets:
    /// a typing run never merges across a save.
    pub fn absorb_history(&mut self, old: &mut EditState) {
        self.undo = std::mem::take(&mut old.undo);
        self.redo = std::mem::take(&mut old.redo);
        self.undo_kind = None;
        // This state's entry content is the bytes the
        // save just wrote: the disk state is now a saved
        // state, and undo steps away from it cross the
        // save boundary.
        self.on_disk_saved = true;
    }

    /// The buffer's line count at entry (its original
    /// range, trailing gap included).
    pub fn orig_line_count(&self) -> usize {
        self.orig_range.1 + 1 - self.orig_range.0
    }

    /// Step 1.5 live renumbering: the live delta — how
    /// many lines the buffer has gained (positive) or
    /// lost (negative) since entry. Rows below the buffer
    /// display their numbers shifted by this amount while
    /// the edit session is open; stored ranges stay
    /// pre-edit until the save re-parse.
    pub fn delta(&self) -> isize {
        self.lines.len() as isize - self.orig_line_count() as isize
    }

    fn char_len(&self, line: usize) -> usize {
        self.lines[line].text.chars().count()
    }

    /// The ending a new line created at buffer index `at`
    /// takes (Policy B): the file's dominant ending if any,
    /// else the ending of the line above the insertion point
    /// (the buffer line above, else `above_ending`) if real,
    /// else LF.
    fn new_ending_at(&self, at: usize) -> Ending {
        if let Some(dominant) = self.dominant {
            return dominant;
        }
        let above = if at > 0 {
            Some(self.lines[at - 1].ending)
        } else {
            self.above_ending
        };
        match above {
            Some(ending) if ending.is_real() => ending,
            _ => Ending::Lf,
        }
    }

    // ----- Text selection (editing fine-tuning) -----

    fn cursor_pos(&self) -> (usize, usize) {
        (self.cursor_line, self.cursor_col)
    }

    /// The active selection as a normalized (start, end)
    /// pair of (buffer line, CHAR column) positions, start
    /// before end in buffer order; the range covers the
    /// chars from start up to (not including) end. `None`
    /// when there is no anchor or the anchor sits exactly
    /// on the cursor (an empty selection selects nothing).
    pub fn selection_range(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.anchor?;
        let cursor = self.cursor_pos();
        if anchor == cursor {
            return None;
        }
        Some(if anchor < cursor {
            (anchor, cursor)
        } else {
            (cursor, anchor)
        })
    }

    pub fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }

    /// Clamp a (buffer line, CHAR column) position to the
    /// buffer: the line into range, the column to that
    /// line's char length.
    fn clamp_pos(&self, pos: (usize, usize)) -> (usize, usize) {
        if self.lines.is_empty() {
            return (0, 0);
        }
        let line = pos.0.min(self.lines.len() - 1);
        (line, pos.1.min(self.char_len(line)))
    }

    /// The buffer's end position: the last line's end.
    pub fn buffer_end(&self) -> (usize, usize) {
        if self.lines.is_empty() {
            return (0, 0);
        }
        let last = self.lines.len() - 1;
        (last, self.char_len(last))
    }

    pub(crate) fn line_range_at(&self, line: usize) -> ((usize, usize), (usize, usize)) {
        let (line, _) = self.clamp_pos((line, 0));
        let end = if line + 1 < self.lines.len() {
            (line + 1, 0)
        } else {
            self.buffer_end()
        };
        ((line, 0), end)
    }

    /// Delete an inclusive range of logical lines as one undoable edit.
    pub(crate) fn delete_lines(&mut self, start: usize, end: usize) {
        if start > end || end >= self.lines.len() {
            return;
        }
        self.record(UndoKind::Other);
        self.anchor = None;
        self.lines.drain(start..=end);
        if self.lines.is_empty() {
            self.lines.push(BufLine {
                text: String::new(),
                ending: Ending::None,
            });
        }
        self.cursor_line = start.min(self.lines.len() - 1);
        self.cursor_col = 0;
        self.dirty = true;
        self.version += 1;
        self.seal_undo();
    }

    /// Mouse press (item 3): place the cursor at `pos`,
    /// collapsing any selection (the anchor clears). Pure
    /// cursor movement — no dirty, no version bump.
    pub fn mouse_place(&mut self, pos: (usize, usize)) {
        self.anchor = None;
        let pos = self.clamp_pos(pos);
        self.cursor_line = pos.0;
        self.cursor_col = pos.1;
    }

    /// Mouse drag (item 3): pin the selection's fixed end
    /// at `anchor` and move the active end (the cursor) to
    /// `pos`. Pure selection movement.
    pub fn mouse_extend(&mut self, anchor: (usize, usize), pos: (usize, usize)) {
        self.anchor = Some(self.clamp_pos(anchor));
        let pos = self.clamp_pos(pos);
        self.cursor_line = pos.0;
        self.cursor_col = pos.1;
    }

    /// The maximal run of one character class (the item 2
    /// classes: Word / Punct / Space) on the LINE of `pos`
    /// that contains the character at `pos` — or, when
    /// `pos` sits at the line's end, the character just
    /// before it. Line-local by design: a double-click
    /// selects what is under the pointer on that line,
    /// even though the word *targets* walk across lines.
    /// `None` on an empty line.
    pub fn run_range_at(&self, pos: (usize, usize)) -> Option<((usize, usize), (usize, usize))> {
        let (line, col) = self.clamp_pos(pos);
        let chars: Vec<char> = self.lines[line].text.chars().collect();
        if chars.is_empty() {
            return None;
        }
        let idx = if col < chars.len() {
            col
        } else {
            chars.len() - 1
        };
        let class = char_class(chars[idx]);
        let mut start = idx;
        while start > 0 && char_class(chars[start - 1]) == class {
            start -= 1;
        }
        let mut end = idx + 1;
        while end < chars.len() && char_class(chars[end]) == class {
            end += 1;
        }
        Some(((line, start), (line, end)))
    }

    /// Double-click (item 3): select the run at `pos`
    /// (see `run_range_at`) — the anchor lands on the
    /// run's start, the cursor on its end. On an empty
    /// line there is nothing to select: the cursor is
    /// simply placed. Returns the selected range.
    pub fn select_run_at(
        &mut self,
        pos: (usize, usize),
    ) -> Option<((usize, usize), (usize, usize))> {
        let range = self.run_range_at(pos);
        match range {
            Some((start, end)) => {
                self.anchor = Some(start);
                self.cursor_line = end.0;
                self.cursor_col = end.1;
            }
            None => self.mouse_place(pos),
        }
        range
    }

    /// Pin the anchor at the cursor if none is set (the
    /// first Shift+move of a selection gesture).
    fn anchor_here(&mut self) {
        if self.anchor.is_none() {
            self.anchor = Some(self.cursor_pos());
        }
    }

    /// Delete the chars of the normalized range
    /// [start, end): the surviving line is the head of
    /// start's line joined to the tail of end's line, and
    /// it takes END's line ending — the ending that
    /// followed the tail, the same rule a join follows
    /// (the merged line terminates with the last line's
    /// ending). The cursor lands on start. Dirty/version
    /// bookkeeping is the caller's job: the public
    /// operations fold the deletion into their own single
    /// bump.
    fn delete_range(&mut self, start: (usize, usize), end: (usize, usize)) {
        let head: String = self.lines[start.0]
            .text
            .chars()
            .take(start.1)
            .collect();
        let tail: String = self.lines[end.0]
            .text
            .chars()
            .skip(end.1)
            .collect();
        let ending = self.lines[end.0].ending;
        let merged = BufLine {
            text: format!("{head}{tail}"),
            ending,
        };
        self.lines.splice(start.0..=end.0, [merged]);
        self.cursor_line = start.0;
        self.cursor_col = start.1;
    }

    /// Delete the active selection, if any: the whole
    /// range goes (not one char), the anchor clears, and
    /// the deletion counts as one text mutation.
    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            return false;
        };
        self.record(UndoKind::Other);
        self.anchor = None;
        self.delete_range(start, end);
        self.dirty = true;
        self.version += 1;
        self.seal_undo();
        true
    }

    /// The exact text covered by the active selection.
    ///
    /// The payload is built from the buffer's own lines
    /// and per-line endings, never by re-deriving text from
    /// the rendered rows. Text on the first and last lines
    /// is clipped to the range; every covered line before
    /// the range's end line contributes its own ending, so
    /// a selection ending at the next line's first column
    /// includes that line break, with the ending the line
    /// actually has. No ending is invented after the end
    /// position: a selection that stops inside the last
    /// line carries no trailing ending.
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection_range()?;
        let mut text = String::new();
        for (offset, line) in self.lines[start.0..=end.0].iter().enumerate() {
            let line_idx = start.0 + offset;
            let from = if line_idx == start.0 { start.1 } else { 0 };
            let to = if line_idx == end.0 {
                end.1
            } else {
                line.text.chars().count()
            };
            text.extend(line.text.chars().skip(from).take(to - from));
            if line_idx < end.0 {
                text.push_str(
                    std::str::from_utf8(line.ending.bytes()).expect("line endings are ASCII"),
                );
            }
        }
        Some(text)
    }

    /// Cut the active selection: return its exact payload
    /// (see `selected_text`) and delete the range through
    /// the ordinary selection deletion, so the whole cut
    /// is exactly one dirty/version mutation.
    pub fn cut_selection(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        let version = self.version;
        if !self.delete_selection() {
            return None;
        }
        debug_assert_eq!(self.version, version + 1, "a cut bumps exactly once");
        Some(text)
    }

    /// Replace buffer lines `start_idx..=end_idx`
    /// (buffer coordinates) with `texts`, one `BufLine`
    /// per text — the bulk splice an AI draft lands
    /// through (A8i): the proposal takes the place of the
    /// selected lines inside the section's buffer, and
    /// from there the ordinary machinery (review, Ctrl+S,
    /// Esc, undo) owns it. The whole replace is ONE undo
    /// unit (`UndoKind::Other`): Ctrl+Z in the draft
    /// restores the pre-draft buffer, and after a save
    /// the absorbed history carries the unit across the
    /// save boundary like any other edit.
    ///
    /// Endings (Policy B, as pinned by the A8i plan):
    /// each inserted line takes the ending a line created
    /// at that point would take (`new_ending_at`'s rule —
    /// the file's dominant ending, else the ending of the
    /// line above, else LF) — EXCEPT the last inserted
    /// line, which inherits the last replaced line's
    /// ending exactly: that ending is the boundary
    /// between the range and what follows it (or, at the
    /// file's end, the final-newline state itself), so it
    /// is preserved, never re-derived. A `None` there
    /// stays `None`: a file without a trailing newline
    /// keeps not having one, byte-exactly.
    ///
    /// The cursor lands on the first replaced line, any
    /// in-buffer selection clears, and dirty/version move
    /// as for any single mutation. An empty `texts` or an
    /// out-of-range span is a no-op (the host checks the
    /// shape before calling; the engine stays total).
    pub fn replace_lines(&mut self, start_idx: usize, end_idx: usize, texts: &[String]) {
        if texts.is_empty() || start_idx > end_idx || end_idx >= self.lines.len() {
            return;
        }
        self.record(UndoKind::Other);
        self.anchor = None;
        let last_ending = self.lines[end_idx].ending;
        // The ending context above the range: the buffer
        // line above it, else the file line above the
        // buffer (`above_ending`), as in `new_ending_at`.
        let mut above: Option<Ending> = if start_idx > 0 {
            Some(self.lines[start_idx - 1].ending)
        } else {
            self.above_ending
        };
        let mut fresh: Vec<BufLine> = Vec::with_capacity(texts.len());
        for (i, text) in texts.iter().enumerate() {
            let ending = if i + 1 == texts.len() {
                last_ending
            } else if let Some(dominant) = self.dominant {
                dominant
            } else {
                match above {
                    Some(e) if e.is_real() => e,
                    _ => Ending::Lf,
                }
            };
            above = Some(ending);
            fresh.push(BufLine {
                text: text.clone(),
                ending,
            });
        }
        self.lines.splice(start_idx..=end_idx, fresh);
        self.cursor_line = start_idx;
        self.cursor_col = 0;
        self.dirty = true;
        self.version += 1;
        self.seal_undo();
    }

    /// Consume the active selection ahead of a text
    /// mutation (typing, Enter): the range is deleted and
    /// the anchor cleared, WITHOUT dirty/version
    /// bookkeeping — the mutation that follows makes its
    /// own single bump, so a replace counts once.
    fn consume_selection(&mut self) {
        if let Some((start, end)) = self.selection_range() {
            self.anchor = None;
            self.delete_range(start, end);
        } else {
            self.anchor = None;
        }
    }

    /// The selected CHAR range on buffer line `index`, in
    /// raw line coordinates (before tab expansion), when
    /// the selection covers part of that line: the whole
    /// line for a line strictly inside the range, the
    /// partial range on the boundary lines. An empty
    /// covered line (a blank line inside a multi-line
    /// selection) yields `None` — it has no cells to mark.
    fn line_selection(&self, index: usize) -> Option<(usize, usize)> {
        let (start, end) = self.selection_range()?;
        if index < start.0 || index > end.0 {
            return None;
        }
        let a = if index == start.0 { start.1 } else { 0 };
        let b = if index == end.0 {
            end.1
        } else {
            self.char_len(index)
        };
        (a < b).then_some((a, b))
    }

    pub fn insert_char(&mut self, c: char) {
        self.record(UndoKind::Insert);
        // Typing replaces the selection, if any.
        self.consume_selection();
        let line = &mut self.lines[self.cursor_line];
        let byte = line
            .text
            .char_indices()
            .nth(self.cursor_col)
            .map(|(b, _)| b)
            .unwrap_or(line.text.len());
        line.text.insert(byte, c);
        self.cursor_col += 1;
        self.dirty = true;
        self.version += 1;
        self.seal_undo();
    }

    /// Enter inside the buffer: split the cursor line at the
    /// cursor. Ending rules (Policy B): the head part keeps
    /// the line's ending E — if E is `None`, the head gets
    /// `new_ending()`; the tail part gets `None` if E was
    /// `None`, otherwise `new_ending()`.
    pub fn split(&mut self) {
        self.record(UndoKind::Other);
        // Enter replaces the selection, if any, then splits.
        self.consume_selection();
        let at = self.cursor_line;
        let e = self.lines[at].ending;
        let new_ending = self.new_ending_at(at);
        let text = self.lines[at].text.clone();
        let byte = text
            .char_indices()
            .nth(self.cursor_col)
            .map(|(b, _)| b)
            .unwrap_or(text.len());
        let (head, tail) = (text[..byte].to_string(), text[byte..].to_string());
        let (head_ending, tail_ending) = match e {
            Ending::None => (new_ending, Ending::None),
            _ => (e, new_ending),
        };
        self.lines[at] = BufLine {
            text: head,
            ending: head_ending,
        };
        self.lines.insert(
            at + 1,
            BufLine {
                text: tail,
                ending: tail_ending,
            },
        );
        self.cursor_line += 1;
        self.cursor_col = 0;
        self.dirty = true;
        self.version += 1;
        self.seal_undo();
    }

    pub fn backspace(&mut self) {
        // With a selection, Backspace deletes the whole
        // range, not one char.
        if self.delete_selection() {
            return;
        }
        // At the buffer start nothing can change: no
        // mutation, and no undo record either.
        if self.cursor_col == 0 && self.cursor_line == 0 {
            return;
        }
        self.record(UndoKind::Backspace);
        if self.cursor_col > 0 {
            let line = &mut self.lines[self.cursor_line];
            let byte = line
                .text
                .char_indices()
                .nth(self.cursor_col - 1)
                .map(|(b, _)| b)
                .expect("cursor_col - 1 is a char index");
            line.text.remove(byte);
            self.cursor_col -= 1;
            self.dirty = true;
            self.version += 1;
        } else if self.cursor_line > 0 {
            // Join onto the line above: the merged line's
            // ending is the LOWER line's ending.
            let lower = self.lines.remove(self.cursor_line);
            self.cursor_line -= 1;
            self.cursor_col = self.char_len(self.cursor_line);
            let upper = &mut self.lines[self.cursor_line];
            upper.text.push_str(&lower.text);
            upper.ending = lower.ending;
            self.dirty = true;
            self.version += 1;
        }
        self.seal_undo();
    }

    pub fn delete_forward(&mut self) {
        // With a selection, Delete removes the whole
        // range, not one char.
        if self.delete_selection() {
            return;
        }
        // At the buffer end nothing can change: no
        // mutation, and no undo record either.
        if self.cursor_col >= self.char_len(self.cursor_line)
            && self.cursor_line + 1 >= self.lines.len()
        {
            return;
        }
        self.record(UndoKind::DeleteForward);
        if self.cursor_col < self.char_len(self.cursor_line) {
            let line = &mut self.lines[self.cursor_line];
            let byte = line
                .text
                .char_indices()
                .nth(self.cursor_col)
                .map(|(b, _)| b)
                .expect("cursor_col is a char index");
            line.text.remove(byte);
            self.dirty = true;
            self.version += 1;
        } else if self.cursor_line + 1 < self.lines.len() {
            // Join the next line up: the merged line's
            // ending is the LOWER line's ending.
            let lower = self.lines.remove(self.cursor_line + 1);
            let cur = &mut self.lines[self.cursor_line];
            cur.text.push_str(&lower.text);
            cur.ending = lower.ending;
            self.dirty = true;
            self.version += 1;
        }
        self.seal_undo();
    }

    /// ←: with an active selection, collapse it to its
    /// START edge (the cursor lands there, no further
    /// movement); otherwise step one char left, as before
    /// (no wrap onto the line above). Any anchor is
    /// cleared either way.
    pub fn move_left(&mut self) {
        if let Some((start, _)) = self.selection_range() {
            self.anchor = None;
            self.cursor_line = start.0;
            self.cursor_col = start.1;
            return;
        }
        self.anchor = None;
        self.cursor_col = self.cursor_col.saturating_sub(1);
    }

    /// →: with an active selection, collapse it to its
    /// END edge; otherwise step one char right (no wrap
    /// onto the next line). Any anchor is cleared.
    pub fn move_right(&mut self) {
        if let Some((_, end)) = self.selection_range() {
            self.anchor = None;
            self.cursor_line = end.0;
            self.cursor_col = end.1;
            return;
        }
        self.anchor = None;
        let len = self.char_len(self.cursor_line);
        if self.cursor_col < len {
            self.cursor_col += 1;
        }
    }

    /// Shift+←: extend the selection one char left,
    /// CROSSING line boundaries (at a line's start, onto
    /// the end of the line above) — unlike the plain move,
    /// which never crosses. Selection movement is not a
    /// text mutation: no dirty, no version bump.
    pub fn move_left_extend(&mut self) {
        self.anchor_here();
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        } else if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.cursor_col = self.char_len(self.cursor_line);
        }
    }

    /// Shift+→: extend one char right, crossing onto the
    /// next line's start at a line end.
    pub fn move_right_extend(&mut self) {
        self.anchor_here();
        if self.cursor_col < self.char_len(self.cursor_line) {
            self.cursor_col += 1;
        } else if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.cursor_col = 0;
        }
    }

    /// ↑: move one DISPLAY row up — to the previous wrap
    /// segment of the cursor's line, or to the last segment
    /// of the line above — preserving the goal display
    /// column (the cursor's offset within its segment,
    /// clamped by a shorter target segment). With no wrap layout (the
    /// terminal width is unknown), or when nothing wraps,
    /// the segments are the lines themselves and this is
    /// exactly the logical-line move it always was. An
    /// active selection COLLAPSES first (the anchor
    /// clears, the cursor stays at its active end) and
    /// the move then happens — collapse-then-move.
    pub fn move_up(&mut self) {
        self.anchor = None;
        self.move_display_row(-1);
    }

    /// ↓: one display row down, as `move_up`.
    pub fn move_down(&mut self) {
        self.anchor = None;
        self.move_display_row(1);
    }

    /// Shift+↑ / Shift+↓: extend the selection by one
    /// display row — the same wrap-aware movement as the
    /// plain keys, so a selection stretches correctly
    /// across wrapped segments.
    pub fn move_up_extend(&mut self) {
        self.anchor_here();
        self.move_display_row(-1);
    }

    pub fn move_down_extend(&mut self) {
        self.anchor_here();
        self.move_display_row(1);
    }

    fn move_display_row(&mut self, dir: isize) {
        // Locate the cursor's display row within the whole
        // buffer block, and the block's display-row count.
        let gutter = self.layout_gutter;
        let mut cursor_row = 0usize;
        let mut total_rows = 0usize;
        for i in 0..self.lines.len() {
            let n = self.line_segments(i, gutter).len();
            if i == self.cursor_line {
                cursor_row = total_rows + self.cursor_segment(gutter).0;
            }
            total_rows += n;
        }
        let target = cursor_row as isize + dir;
        if target < 0 || target >= total_rows as isize {
            return; // top / bottom display row: no move
        }
        let target = target as usize;
        // The goal display column for this move is the
        // cursor's offset within its current segment: the
        // target segment is entered at the same offset,
        // clamped to the segment's length when it is
        // shorter (the clamp then re-aims the next move,
        // exactly as the logical-line move clamps the
        // column at a shorter line — the behaviour the
        // pre-wrap movement tests pin).
        let goal = self.cursor_segment(gutter).1;
        // Resolve the target display row back to a buffer
        // (line, segment), then to a char column: the
        // segment's start plus the goal, clamped to the
        // segment (a shorter segment or line end clamps;
        // the goal itself survives for the next move).
        let mut acc = 0usize;
        for i in 0..self.lines.len() {
            let segments = self.line_segments(i, gutter);
            if target < acc + segments.len() {
                let (start, end) = segments[target - acc];
                let pos = (start + goal).min(end.max(start));
                // A non-final segment's end is the next
                // segment's start: aiming at the goal on a
                // full segment may land exactly there, which
                // is the same char boundary.
                let pos = pos.min(self.expanded_len(i, gutter));
                self.cursor_line = i;
                self.cursor_col = expanded_pos_to_char(
                    &self.lines[i].text,
                    self.prefix_chars(i, gutter),
                    pos,
                );
                return;
            }
            acc += segments.len();
        }
    }

    /// Home / End: collapse any selection (the anchor
    /// clears), then jump to the logical line's start /
    /// end, as before.
    pub fn home(&mut self) {
        self.anchor = None;
        self.cursor_col = 0;
    }

    pub fn end(&mut self) {
        self.anchor = None;
        self.cursor_col = self.char_len(self.cursor_line);
    }

    // ----- Word operations (editing fine-tuning, item 2) -----

    /// The char just before position `pos`, looking across
    /// line boundaries (an empty line above is skipped: the
    /// char before it is the last char of the line above
    /// that). `None` at the buffer start.
    fn char_before(&self, pos: (usize, usize)) -> Option<char> {
        let (mut line, mut col) = pos;
        loop {
            if col > 0 {
                return self.lines[line].text.chars().nth(col - 1);
            }
            if line == 0 {
                return None;
            }
            line -= 1;
            col = self.char_len(line);
        }
    }

    /// The char just ahead of position `pos`, looking
    /// across line boundaries (empty lines below are
    /// skipped the same way). `None` at the buffer end.
    fn char_after(&self, pos: (usize, usize)) -> Option<char> {
        let (line, col) = pos;
        if col < self.char_len(line) {
            return self.lines[line].text.chars().nth(col);
        }
        (line + 1..self.lines.len()).find_map(|l| self.lines[l].text.chars().next())
    }

    /// Step one position back: the previous char boundary,
    /// or the end of the line above at a line start.
    /// `None` at the buffer start.
    fn step_back(&self, pos: (usize, usize)) -> Option<(usize, usize)> {
        let (line, col) = pos;
        if col > 0 {
            Some((line, col - 1))
        } else if line > 0 {
            Some((line - 1, self.char_len(line - 1)))
        } else {
            None
        }
    }

    /// Step one position forward: the next char boundary,
    /// or the next line's start at a line end. `None` at
    /// the buffer end.
    fn step_forward(&self, pos: (usize, usize)) -> Option<(usize, usize)> {
        let (line, col) = pos;
        if col < self.char_len(line) {
            Some((line, col + 1))
        } else if line + 1 < self.lines.len() {
            Some((line + 1, 0))
        } else {
            None
        }
    }

    /// The word-left target from `pos` (VS Code-style
    /// stops): skip any Space run immediately before the
    /// position, then skip the run of the class (Word or
    /// Punct) now before it — the target is that run's
    /// start. Mid-word this is the word's start; just after
    /// a word, its start; after spaces following a word,
    /// that word's start (the spaces are consumed). The
    /// walk crosses line boundaries: at a line start it
    /// continues into the previous line's last run. At the
    /// buffer start the target is the position itself.
    pub fn word_left_target(&self, pos: (usize, usize)) -> (usize, usize) {
        let mut p = pos;
        while let Some(c) = self.char_before(p) {
            if char_class(c) != CharClass::Space {
                break;
            }
            p = self.step_back(p).expect("a char before steps back");
        }
        if let Some(c) = self.char_before(p) {
            let class = char_class(c);
            while self.char_before(p).is_some_and(|c| char_class(c) == class) {
                p = self.step_back(p).expect("a char before steps back");
            }
        }
        p
    }

    /// The word-right target from `pos`: skip any Space
    /// run immediately ahead of the position, then skip
    /// the run of the class (Word or Punct) now ahead of
    /// it — the target is that run's END. From a word's
    /// start one step lands exactly on that word's end;
    /// repeated steps advance word by word. The walk
    /// crosses line boundaries: at a line end it continues
    /// into the next line. At the buffer end the target is
    /// the position itself.
    pub fn word_right_target(&self, pos: (usize, usize)) -> (usize, usize) {
        let mut p = pos;
        while let Some(c) = self.char_after(p) {
            if char_class(c) != CharClass::Space {
                break;
            }
            p = self.step_forward(p).expect("a char ahead steps forward");
        }
        if let Some(c) = self.char_after(p) {
            let class = char_class(c);
            while self.char_after(p).is_some_and(|c| char_class(c) == class) {
                p = self.step_forward(p).expect("a char ahead steps forward");
            }
        }
        p
    }

    /// Ctrl+←: move the cursor to the word-left target,
    /// collapsing any selection (the anchor clears; the
    /// target is computed from the cursor — the active
    /// end — as with every plain move). Not a mutation.
    pub fn move_word_left(&mut self) {
        self.anchor = None;
        let target = self.word_left_target(self.cursor_pos());
        self.cursor_line = target.0;
        self.cursor_col = target.1;
    }

    /// Ctrl+→: move the cursor to the word-right target,
    /// collapsing any selection. Not a mutation.
    pub fn move_word_right(&mut self) {
        self.anchor = None;
        let target = self.word_right_target(self.cursor_pos());
        self.cursor_line = target.0;
        self.cursor_col = target.1;
    }

    /// Ctrl+Shift+←: extend/shrink the selection's active
    /// end to the word-left target (the item 1 anchor
    /// machinery: the first extension pins the anchor, and
    /// the active end may cross it). Not a mutation.
    pub fn move_word_left_extend(&mut self) {
        self.anchor_here();
        let target = self.word_left_target(self.cursor_pos());
        self.cursor_line = target.0;
        self.cursor_col = target.1;
    }

    /// Ctrl+Shift+→: extend/shrink the selection's active
    /// end to the word-right target.
    pub fn move_word_right_extend(&mut self) {
        self.anchor_here();
        let target = self.word_right_target(self.cursor_pos());
        self.cursor_line = target.0;
        self.cursor_col = target.1;
    }

    /// Ctrl+Backspace: delete from the cursor back to the
    /// word-left target — through `delete_range`, so a
    /// cross-line delete merges head and tail with the
    /// LAST line's ending, exactly as a range delete does.
    /// With an active selection, the SELECTION is deleted
    /// instead (one mutation, as Backspace). At the buffer
    /// start (target == cursor) it is a no-op: no dirty,
    /// no version bump; a real delete bumps exactly once.
    pub fn delete_word_left(&mut self) {
        if self.delete_selection() {
            return;
        }
        self.anchor = None;
        let target = self.word_left_target(self.cursor_pos());
        if target == self.cursor_pos() {
            return;
        }
        self.record(UndoKind::Other);
        self.delete_range(target, self.cursor_pos());
        self.dirty = true;
        self.version += 1;
        self.seal_undo();
    }

    /// Shift+Home / Shift+End: extend the selection to
    /// the logical line's start / end.
    pub fn home_extend(&mut self) {
        self.anchor_here();
        self.cursor_col = 0;
    }

    pub fn end_extend(&mut self) {
        self.anchor_here();
        self.cursor_col = self.char_len(self.cursor_line);
    }

    /// The indent a buffer line renders with:
    /// `"  ".repeat(depth - 1)` for index 0 (where the
    /// section's header text sits) and `"  ".repeat(depth)`
    /// for the rest (where its body lines sit).
    fn indent_for(&self, index: usize) -> String {
        if index == 0 {
            "  ".repeat(self.depth.saturating_sub(1))
        } else {
            "  ".repeat(self.depth)
        }
    }

    /// The character count of a buffer line's rendered
    /// prefix (line number in the gutter column, marker
    /// slot, ` | `, indent) — the column its text starts
    /// at, and where tab expansion starts counting.
    fn prefix_chars(&self, index: usize, width: usize) -> usize {
        format!(
            "{:>width$}   | {}",
            self.start_line + index,
            self.indent_for(index),
            width = width
        )
        .chars()
        .count()
    }

    /// The text width available to a buffer line under the
    /// recorded layout: the terminal width minus its
    /// prefix. `None` when wrapping is disabled (terminal
    /// width unknown, or no room at all) — the line then
    /// renders as a single segment, as before this feature.
    fn avail_for(&self, index: usize, width: usize) -> Option<usize> {
        if self.layout_term == 0 {
            return None;
        }
        self.layout_term
            .checked_sub(self.prefix_chars(index, width))
            .filter(|avail| *avail > 0)
    }

    /// The tab-expanded display length of a buffer line
    /// (tabs counted from its row's start, as the renderer
    /// counts them).
    fn expanded_len(&self, index: usize, width: usize) -> usize {
        model::expand_tabs(
            &self.lines[index].text,
            self.prefix_chars(index, width),
        )
        .chars()
        .count()
    }

    /// A buffer line's wrap segmentation under the recorded
    /// layout: `[start, end)` ranges over its tab-expanded
    /// text (`model::wrap_ranges` — the same segmentation
    /// the renderer slices with). One segment covering the
    /// whole line when wrapping is disabled for it.
    fn line_segments(&self, index: usize, width: usize) -> Vec<(usize, usize)> {
        let len = self.expanded_len(index, width);
        match self.avail_for(index, width) {
            Some(avail) => model::wrap_ranges(len, avail),
            None => vec![(0, len)],
        }
    }

    /// The cursor's position within its line's wrap
    /// segmentation: `(segment index, offset within the
    /// segment)` in expanded display columns. The mapping
    /// goes through the same tab expansion the renderer
    /// uses. A cursor at the very end of a line whose
    /// expanded length is an exact multiple of the segment
    /// width stays on the last segment (offset = its full
    /// width) instead of pointing at a segment that does
    /// not exist.
    fn cursor_segment(&self, width: usize) -> (usize, usize) {
        let index = self.cursor_line;
        let prefix = self.prefix_chars(index, width);
        let before: String = self.lines[index]
            .text
            .chars()
            .take(self.cursor_col)
            .collect();
        let pos = model::expand_tabs(&before, prefix).chars().count();
        let segments = self.line_segments(index, width);
        if pos == self.expanded_len(index, width) && pos > 0 {
            let last = segments.len() - 1;
            return (last, pos - segments[last].0);
        }
        for (i, &(start, end)) in segments.iter().enumerate() {
            if pos < end || i == segments.len() - 1 {
                return (i, pos - start);
            }
        }
        unreachable!("segments cover the whole line")
    }

    /// One `Row` per buffer line — or, with soft wrap, one
    /// row per wrap SEGMENT of it: a line wider than the
    /// space the layout leaves for its text breaks into
    /// continuation rows (blank gutter, text continuing at
    /// the same left column; see
    /// `model::render_text_row_segments`). Every segment
    /// row carries the line's `RowKind::Edit` index, so the
    /// block's rows are the buffer's display rows in order.
    /// Display-only: the buffer lines themselves never
    /// change, and a save writes them byte-exact. Each
    /// segment row also carries the text selection's
    /// overlay range for its slice of the line
    /// (`Row::reversed`), so a selection renders across
    /// wrapped segments and multiple lines. `search` is
    /// the find overlay (see `crate::find`): one entry
    /// per buffer line, raw char ranges with their
    /// current flags, sliced per segment exactly like
    /// the selection; an empty slice means no search.
    pub fn render_block(
        &self,
        width: usize,
        provider: &SpanProvider,
        search: &[Vec<(usize, usize, bool)>],
    ) -> Vec<Row> {
        let mut rows = Vec::with_capacity(self.lines.len());
        for (index, line) in self.lines.iter().enumerate() {
            let segments = model::render_text_row_segments(
                self.start_line + index,
                width,
                &self.indent_for(index),
                &line.text,
                provider.spans_for(index),
                self.line_selection(index),
                search.get(index).map(Vec::as_slice).unwrap_or(&[]),
                self.layout_term,
            );
            rows.extend(
                segments
                    .into_iter()
                    .map(|(text, spans, reversed, search)| Row {
                        text,
                        kind: RowKind::Edit { index },
                        spans,
                        reversed,
                        search,
                    }),
            );
        }
        rows
    }

    /// The buffer cursor's display position within the
    /// rendered block: `(display-row offset within the
    /// block, display column within that row)`. The row
    /// offset counts wrap segments, so the app can place
    /// both the selection and the terminal cursor on the
    /// segment row the cursor actually sits on — the
    /// cursor is always on a rendered row, however long
    /// its line is.
    pub fn cursor_display_pos(&self, width: usize) -> (usize, usize) {
        let mut row = 0usize;
        for i in 0..self.cursor_line {
            row += self.line_segments(i, width).len();
        }
        let (segment, offset) = self.cursor_segment(width);
        (
            row + segment,
            self.prefix_chars(self.cursor_line, width) + offset,
        )
    }

    /// The display column of the buffer cursor within its
    /// rendered (segment) row: prefix chars + the cursor's
    /// offset within its wrap segment, the tab-expanded
    /// width of the buffer text before the cursor within
    /// the segment (tabs counted from the row's start, as
    /// the row renderer counts them).
    pub fn cursor_display_col(&self, width: usize) -> usize {
        self.cursor_display_pos(width).1
    }

    /// The inverse of the render mapping (item 3): the
    /// buffer position a screen cell maps to.
    /// `display_row` is the row's offset within the
    /// rendered buffer block (wrap segments counted, as
    /// `cursor_display_pos` counts them); `display_col` is
    /// the cell's column within that row, in the same
    /// coordinates `cursor_display_pos` returns (prefix
    /// chars + segment offset). The mapping accounts for
    /// the gutter/indent prefix (a cell inside it lands on
    /// the segment's start), tab expansion (a cell inside
    /// a tab's expansion lands just past the tab — the
    /// `expanded_pos_to_char` rule), and wrap segmentation
    /// (a continuation row maps into the same logical line
    /// at its segment's offset). A cell past a line's last
    /// character clamps to that line's end; a
    /// `display_row` below the block's last display row
    /// clamps to the buffer's end position.
    pub fn position_at_display(
        &self,
        width: usize,
        display_row: usize,
        display_col: usize,
    ) -> (usize, usize) {
        let mut acc = 0usize;
        for i in 0..self.lines.len() {
            let segments = self.line_segments(i, width);
            if display_row < acc + segments.len() {
                let (start, end) = segments[display_row - acc];
                let prefix = self.prefix_chars(i, width);
                let within = display_col
                    .saturating_sub(prefix)
                    .min(end.saturating_sub(start));
                let expanded = start + within;
                let col = expanded_pos_to_char(&self.lines[i].text, prefix, expanded);
                return (i, col);
            }
            acc += segments.len();
        }
        self.buffer_end()
    }
}

/// The character classes of the word-boundary model
/// (editing fine-tuning, item 2): `Word` is alphanumeric
/// or `_`, `Punct` is non-word non-whitespace, `Space` is
/// whitespace. Word stops are the runs of one class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Punct,
    Space,
}

fn char_class(c: char) -> CharClass {
    if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else if c.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Punct
    }
}

/// The char index in `text` whose tab-expanded position
/// (tabs counted from display column `start_col`, as the
/// renderer counts them) is `pos`: the char boundary at
/// exactly `pos` when one exists; a `pos` inside a tab's
/// expansion lands just past the tab; a `pos` past the end
/// clamps to the line's char length. The inverse of the
/// expansion `EditState::cursor_segment` maps through.
fn expanded_pos_to_char(text: &str, start_col: usize, pos: usize) -> usize {
    let mut col = start_col;
    let mut expanded = 0usize;
    for (i, ch) in text.chars().enumerate() {
        if expanded >= pos {
            return i;
        }
        let w = if ch == '\t' { 8 - (col % 8) } else { 1 };
        expanded += w;
        col += w;
        if expanded >= pos {
            return i + 1;
        }
    }
    text.chars().count()
}

/// How long after the last edit the live provider waits
/// before re-highlighting (Step 1.5, decision 6: whole-file
/// parses here measure ~13 ms p95, so a short idle debounce
/// keeps keystrokes free of highlight work while colour
/// settles almost immediately after typing stops).
pub const REHIGHLIGHT_DEBOUNCE: Duration = Duration::from_millis(125);

/// The live highlight state for one edit session (Step 1.5
/// Feature 1). Owns the baseline the buffer splices into —
/// the model's full in-memory line set as of edit entry /
/// last save — plus the spans of the most recent whole-file
/// highlight of the spliced text, sliced to the buffer's
/// lines. Before the first refresh the cache is the at-open
/// spans, exactly what Step 1 rendered, so entering edit
/// mode changes nothing visually until an edit lands.
#[derive(Debug, Clone)]
pub struct LiveHighlights {
    /// The file's language id (the highlight engine's key).
    lang: String,
    /// The model's full line set at edit entry / last save:
    /// the text the buffer's range is spliced into.
    file_lines: Vec<String>,
    /// 1-based file line where the buffer starts.
    start_line: usize,
    /// The buffer's range in `file_lines` coordinates
    /// (1-based inclusive), as of the baseline.
    orig_range: (usize, usize),
    /// Spans per buffer line, from the last refresh (or the
    /// at-open spans before it). Indexed by buffer index.
    cached: Vec<Vec<LineSpan>>,
    /// The buffer version `cached` was computed for.
    synced_version: u64,
    /// The newest buffer version `observe_version` has
    /// seen (so rebuilds that carry no new edit — cursor
    /// moves, resizes — never restart the debounce clock).
    seen_version: u64,
    /// An edit has landed that `cached` does not reflect.
    stale: bool,
    /// When the most recent unrefreshed edit landed (the
    /// debounce clock).
    last_edit: Option<Instant>,
}

impl LiveHighlights {
    pub fn new(
        lang: String,
        file_lines: Vec<String>,
        highlights: Option<&FileHighlights>,
        start_line: usize,
        orig_range: (usize, usize),
    ) -> LiveHighlights {
        let orig_count = orig_range.1 + 1 - orig_range.0;
        let cached: Vec<Vec<LineSpan>> = (0..orig_count)
            .map(|i| match highlights {
                Some(hl) => hl.line(start_line + i).to_vec(),
                None => Vec::new(),
            })
            .collect();
        LiveHighlights {
            lang,
            file_lines,
            start_line,
            orig_range,
            cached,
            synced_version: 0,
            seen_version: 0,
            stale: false,
            last_edit: None,
        }
    }

    /// Adopt a new baseline after a save (which re-parsed
    /// and rebuilt the model): the provider now splices
    /// into the new file state and serves its at-open spans
    /// until the next edit.
    pub fn rebaseline(
        &mut self,
        lang: String,
        file_lines: Vec<String>,
        highlights: Option<&FileHighlights>,
        start_line: usize,
        orig_range: (usize, usize),
    ) {
        *self = LiveHighlights::new(lang, file_lines, highlights, start_line, orig_range);
    }

    /// Note the buffer's current version: if it differs
    /// from the version the cache was computed for, the
    /// provider is stale and the debounce clock (re)starts
    /// at `now`. Called on every rebuild; a no-op when the
    /// version has not moved (cursor moves never stale it).
    pub fn observe_version(&mut self, version: u64, now: Instant) {
        if version == self.seen_version {
            return;
        }
        self.seen_version = version;
        if version != self.synced_version {
            // A new edit: mark stale and (re)start the
            // debounce clock — every further edit pushes
            // the deadline out by a full interval.
            self.stale = true;
            self.last_edit = Some(now);
        }
    }

    pub fn is_stale(&self) -> bool {
        self.stale
    }

    /// The remaining wait before a refresh is due, when one
    /// is pending (`None` when the cache is current). The
    /// event loop polls with this as its timeout.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        if !self.stale {
            return None;
        }
        let since = self.last_edit.unwrap_or(now);
        Some(REHIGHLIGHT_DEBOUNCE.saturating_sub(now.duration_since(since)))
    }

    /// Whether the debounce interval has elapsed since the
    /// last edit.
    pub fn due(&self, now: Instant) -> bool {
        self.wait(now) == Some(Duration::ZERO)
    }

    /// Re-highlight: splice `buffer_texts` into the full
    /// baseline line set, run the existing highlight engine
    /// over the WHOLE spliced text, and cache the buffer's
    /// slice of the result by line offset. A fragment-only
    /// highlight is never attempted — the fragment is not a
    /// valid file and context-dependent captures (an
    /// unterminated string or comment opened on one line
    /// colouring the next) would be wrong.
    ///
    /// Degradation: when the engine returns `None` — a
    /// language with no grammar (powershell / profile /
    /// markdown / unknown), or any parse/query failure —
    /// the previous spans are kept (resized to the buffer's
    /// current line count, new lines plain) and editing
    /// continues untouched.
    pub fn refresh(&mut self, buffer_texts: &[String], version: u64) {
        let mut full: Vec<String> =
            Vec::with_capacity(self.file_lines.len() + buffer_texts.len());
        full.extend_from_slice(&self.file_lines[..self.start_line - 1]);
        full.extend_from_slice(buffer_texts);
        let tail_start = self.orig_range.1.min(self.file_lines.len());
        full.extend_from_slice(&self.file_lines[tail_start..]);
        match highlight::highlight(&self.lang, &full) {
            Some(hl) => {
                let start = self.start_line - 1;
                self.cached = (0..buffer_texts.len())
                    .map(|i| hl.lines.get(start + i).cloned().unwrap_or_default())
                    .collect();
            }
            None => {
                self.cached.resize(buffer_texts.len(), Vec::new());
            }
        }
        self.synced_version = version;
        self.seen_version = version;
        self.stale = false;
        self.last_edit = None;
    }

    /// The cached spans of buffer line `index` (empty when
    /// the line carries no styling or is out of range).
    pub fn spans_for(&self, index: usize) -> &[LineSpan] {
        self.cached.get(index).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// The buffer's highlight-span source. Two modes behind
/// the one seam: the original static source (the at-open
/// spans of the lines the buffer started from — used when
/// no live session is attached, e.g. in unit tests) and
/// the Step 1.5 live source (`LiveHighlights`).
pub enum SpanProvider<'a> {
    Static {
        highlights: Option<&'a FileHighlights>,
        start_line: usize,
        orig_count: usize,
    },
    Live(&'a LiveHighlights),
}

impl<'a> SpanProvider<'a> {
    pub fn new(
        highlights: Option<&'a FileHighlights>,
        start_line: usize,
        orig_count: usize,
    ) -> SpanProvider<'a> {
        SpanProvider::Static {
            highlights,
            start_line,
            orig_count,
        }
    }

    pub fn live(live: &'a LiveHighlights) -> SpanProvider<'a> {
        SpanProvider::Live(live)
    }

    pub fn spans_for(&self, index: usize) -> &[LineSpan] {
        match self {
            SpanProvider::Static {
                highlights,
                start_line,
                orig_count,
            } => {
                if index < *orig_count {
                    match highlights {
                        Some(hl) => hl.line(start_line + index),
                        None => &[],
                    }
                } else {
                    &[]
                }
            }
            SpanProvider::Live(live) => live.spans_for(index),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(texts: &[(&str, Ending)], dominant: Option<Ending>) -> EditState {
        EditState::new(
            vec![0],
            1,
            (1, texts.len()),
            texts
                .iter()
                .map(|(t, e)| BufLine {
                    text: t.to_string(),
                    ending: *e,
                })
                .collect(),
            0,
            0,
            1,
            dominant,
            None,
        )
    }

    fn endings(e: &EditState) -> Vec<Ending> {
        e.lines.iter().map(|l| l.ending).collect()
    }

    fn texts(e: &EditState) -> Vec<&str> {
        e.lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn insert_char_is_char_based_and_sets_dirty() {
        let mut e = buf(&[("héllo", Ending::Lf)], None);
        assert!(!e.dirty);
        e.cursor_col = 2;
        e.insert_char('X');
        assert_eq!(texts(&e), vec!["héXllo"]);
        assert_eq!(e.cursor_col, 3);
        assert!(e.dirty);
    }

    #[test]
    fn split_of_lf_line_in_crlf_dominant_buffer() {
        // Head keeps its own Lf; the new tail line takes
        // the file's dominant CrLf.
        let mut e = buf(
            &[("abcd", Ending::Lf), ("z", Ending::CrLf)],
            Some(Ending::CrLf),
        );
        e.cursor_col = 2;
        e.split();
        assert_eq!(texts(&e), vec!["ab", "cd", "z"]);
        assert_eq!(
            endings(&e),
            vec![Ending::Lf, Ending::CrLf, Ending::CrLf]
        );
        assert_eq!((e.cursor_line, e.cursor_col), (1, 0));
        assert!(e.dirty);
    }

    #[test]
    fn split_of_final_none_ending_line() {
        // Head gets the dominant ending; the tail keeps
        // None (it is still the file's unterminated last
        // line).
        let mut e = buf(
            &[("ab", Ending::CrLf), ("cd", Ending::None)],
            Some(Ending::CrLf),
        );
        e.cursor_line = 1;
        e.cursor_col = 1;
        e.split();
        assert_eq!(texts(&e), vec!["ab", "c", "d"]);
        assert_eq!(
            endings(&e),
            vec![Ending::CrLf, Ending::CrLf, Ending::None]
        );
    }

    #[test]
    fn split_without_dominant_falls_back_to_line_above() {
        let mut e = buf(
            &[("ab", Ending::Cr), ("cd", Ending::Lf)],
            None,
        );
        e.cursor_line = 1;
        e.cursor_col = 1;
        e.split();
        // No dominant: the tail takes the ending of the
        // line above the insertion point (Cr).
        assert_eq!(endings(&e), vec![Ending::Cr, Ending::Lf, Ending::Cr]);
    }

    #[test]
    fn backspace_join_takes_lower_lines_ending() {
        let mut e = buf(
            &[("ab", Ending::Lf), ("cd", Ending::CrLf)],
            None,
        );
        e.cursor_line = 1;
        e.cursor_col = 0;
        e.backspace();
        assert_eq!(texts(&e), vec!["abcd"]);
        assert_eq!(endings(&e), vec![Ending::CrLf]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 2));
        assert!(e.dirty);
    }

    #[test]
    fn delete_join_takes_lower_lines_ending() {
        let mut e = buf(
            &[("ab", Ending::CrLf), ("cd", Ending::None)],
            None,
        );
        e.cursor_col = 2;
        e.delete_forward();
        assert_eq!(texts(&e), vec!["abcd"]);
        assert_eq!(endings(&e), vec![Ending::None]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 2));
        assert!(e.dirty);
    }

    #[test]
    fn backspace_and_delete_within_line() {
        let mut e = buf(&[("abc", Ending::Lf)], None);
        e.cursor_col = 2;
        e.backspace();
        assert_eq!(texts(&e), vec!["ac"]);
        assert_eq!(e.cursor_col, 1);
        e.delete_forward();
        assert_eq!(texts(&e), vec!["a"]);
        // At the very start / end of the buffer both are
        // no-ops (no line above / below to join).
        e.cursor_col = 0;
        e.backspace();
        assert_eq!(texts(&e), vec!["a"]);
        e.cursor_col = 1;
        e.delete_forward();
        assert_eq!(texts(&e), vec!["a"]);
    }

    #[test]
    fn movement_clamps_within_buffer_and_line() {
        let mut e = buf(
            &[("abc", Ending::Lf), ("x", Ending::Lf), ("de", Ending::Lf)],
            None,
        );
        e.cursor_col = 3;
        e.move_right(); // no wrap across lines
        assert_eq!((e.cursor_line, e.cursor_col), (0, 3));
        e.move_down(); // column clamps to the shorter line
        assert_eq!((e.cursor_line, e.cursor_col), (1, 1));
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (2, 1));
        e.move_down(); // bottom of the buffer
        assert_eq!((e.cursor_line, e.cursor_col), (2, 1));
        e.end();
        assert_eq!(e.cursor_col, 2);
        e.move_up();
        assert_eq!((e.cursor_line, e.cursor_col), (1, 1));
        e.home();
        assert_eq!(e.cursor_col, 0);
        e.move_left(); // no wrap to the line above
        assert_eq!((e.cursor_line, e.cursor_col), (1, 0));
        e.move_up();
        e.move_up(); // top of the buffer
        assert_eq!(e.cursor_line, 0);
        assert!(!e.dirty, "movement alone never dirties");
    }

    #[test]
    fn delta_tracks_splits_and_joins_against_the_original_count() {
        // Step 1.5: delta = current buffer lines − the
        // original range's line count (trailing gap
        // included in both).
        let mut e = buf(
            &[("ab", Ending::Lf), ("cd", Ending::Lf), ("", Ending::Lf)],
            None,
        );
        assert_eq!(e.orig_line_count(), 3);
        assert_eq!(e.delta(), 0);
        e.split();
        assert_eq!(e.delta(), 1);
        e.split();
        assert_eq!(e.delta(), 2);
        // Join back down through zero into negative.
        e.cursor_col = 0;
        e.backspace();
        assert_eq!(e.delta(), 1);
        e.backspace();
        assert_eq!(e.delta(), 0);
        e.cursor_line = 1;
        e.cursor_col = 0;
        e.backspace();
        assert_eq!(e.delta(), -1);
        // Pure text edits do not move the delta.
        e.insert_char('x');
        assert_eq!(e.delta(), -1);
    }

    #[test]
    fn render_block_numbers_and_indents_like_the_section() {
        let mut e = buf(
            &[("fn a() {", Ending::Lf), ("    x();", Ending::Lf)],
            None,
        );
        e.start_line = 10;
        e.depth = 2;
        let provider = SpanProvider::new(None, 10, 2);
        let rows = e.render_block(2, &provider, &[]);
        assert_eq!(rows.len(), 2);
        // Index 0 sits at the header's indent (depth - 1),
        // the rest at the body indent (depth).
        assert_eq!(rows[0].text, "10   |   fn a() {");
        // Indent (4) + the source line's own leading spaces (4).
        assert_eq!(rows[1].text, "11   |         x();");
        assert_eq!(rows[0].kind, RowKind::Edit { index: 0 });
        assert_eq!(rows[1].kind, RowKind::Edit { index: 1 });
        // Cursor display column: prefix (number, marker slot,
        // `|`, indent = 11 chars) + text before it.
        e.cursor_line = 1;
        e.cursor_col = 4;
        assert_eq!(e.cursor_display_col(2), 11 + 4);
    }

    // ----- Soft wrap (edit mode only) -----

    /// A depth-0 buffer (every line's prefix is the same:
    /// gutter 1 + 5 = 6 chars) laid out at `term` columns,
    /// so the available text width is `term - 6`.
    fn wrap_buf(texts: &[&str], term: usize) -> EditState {
        let mut e = EditState::new(
            vec![],
            1,
            (1, texts.len()),
            texts
                .iter()
                .map(|t| BufLine {
                    text: t.to_string(),
                    ending: Ending::Lf,
                })
                .collect(),
            0,
            0,
            0,
            None,
            None,
        );
        e.set_layout(1, term);
        e
    }

    fn wrap_rows(e: &EditState) -> Vec<Row> {
        let provider = SpanProvider::new(None, 1, e.lines.len());
        e.render_block(1, &provider, &[])
    }

    #[test]
    fn wrap_exact_width_does_not_wrap() {
        // Available width 10 (term 16 − prefix 6); a line
        // exactly 10 wide stays one row.
        let e = wrap_buf(&["0123456789"], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "1   | 0123456789");
    }

    #[test]
    fn wrap_width_plus_one_wraps_onto_a_blank_gutter_row() {
        let e = wrap_buf(&["0123456789X"], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].text, "1   | 0123456789");
        // Continuation: blank gutter (no number, no marker),
        // text at the same left column as the first segment.
        assert_eq!(rows[1].text, "      X");
        assert_eq!(rows[1].kind, RowKind::Edit { index: 0 });
    }

    #[test]
    fn wrap_long_unbroken_token_breaks_mid_word() {
        // A 25-char token with no spaces: 10 + 10 + 5,
        // broken mid-word — the segments reassemble into
        // the original line exactly.
        let line = "abcdefghijklmnopqrstuvwxy";
        let e = wrap_buf(&[line], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 3);
        let joined: String = rows
            .iter()
            .map(|r| r.text[6..].to_string())
            .collect::<Vec<_>>()
            .concat();
        assert_eq!(joined, line);
        assert_eq!(rows[2].text, "      uvwxy");
        // Display-only: the buffer line itself is untouched.
        assert_eq!(e.lines[0].text, line);
    }

    #[test]
    fn wrap_empty_line_is_one_segment() {
        let e = wrap_buf(&[""], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "1   | ");
    }

    #[test]
    fn wrap_tabbed_line_wraps_on_its_expanded_width() {
        // The tab starts at display column 6, so it expands
        // to 2 spaces (next 8-stop is 8): expanded width is
        // 2 + 8 = 10 — exactly the available width, no wrap.
        let e = wrap_buf(&["\t12345678"], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "1   |   12345678");
        // One more char: expanded width 11 wraps, and the
        // last segment is just that char.
        let e = wrap_buf(&["\t123456789"], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].text, "      9");
    }

    #[test]
    fn wrap_cursor_mapping_round_trips_including_the_very_end() {
        let line = "abcdefghijklmnopqrstuvwxy"; // 25 chars, segments 10/10/5
        let mut e = wrap_buf(&[line], 16);
        for col in 0..=25usize {
            e.cursor_col = col;
            let (row, display_col) = e.cursor_display_pos(1);
            let (segment, offset) = e.cursor_segment(1);
            assert_eq!(row, segment, "col {col}: block row is the segment");
            assert_eq!(display_col, 6 + offset, "col {col}");
            // Round-trip: the display position maps back to
            // exactly the char column it came from.
            let segments = e.line_segments(0, 1);
            let back = expanded_pos_to_char(line, 6, segments[segment].0 + offset);
            assert_eq!(back, col, "col {col} round-trips");
        }
        // The very end of the line: last segment, offset 5.
        e.cursor_col = 25;
        assert_eq!(e.cursor_display_pos(1), (2, 6 + 5));
        // A segment boundary: col 10 is the START of
        // segment 1, not the end of segment 0.
        e.cursor_col = 10;
        assert_eq!(e.cursor_display_pos(1), (1, 6));
        // End of a line whose length is an exact multiple
        // of the width stays on the last segment.
        let mut e = wrap_buf(&["01234567890123456789"], 16);
        e.cursor_col = 20;
        assert_eq!(e.cursor_display_pos(1), (1, 6 + 10));
    }

    #[test]
    fn wrap_up_down_move_by_display_rows_with_goal_column() {
        let mut e = wrap_buf(
            &["abcdefghijklmnopqrstuvwxy", "ab", "ABCDEFGHIJKLMNOPQRSTUVWXY"],
            16,
        );
        // Within the wrapped line: ↓ steps segment to
        // segment at the same segment offset (the goal).
        e.cursor_col = 7;
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 17));
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 25)); // last segment clamps at its end
        // Between lines: ↓ from the last segment lands on
        // the next line's first segment; the short line
        // clamps the column (and re-aims the goal, as the
        // logical move always has).
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (1, 2));
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (2, 2));
        // ↑ retraces display rows: last segment of the line
        // above, at the current offset.
        e.cursor_line = 1;
        e.cursor_col = 2;
        e.move_up();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 22));
        // Top and bottom display rows are hard stops.
        e.cursor_line = 0;
        e.cursor_col = 0;
        e.move_up();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 0));
        e.cursor_line = 2;
        e.cursor_col = 25;
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (2, 25));
        assert!(!e.dirty, "movement alone never dirties");
    }

    #[test]
    fn wrap_highlight_spans_slice_across_the_wrap_boundary() {
        // A 30-char string literal wraps 10/10/10; the
        // String span must be sliced at the boundaries and
        // continue, rebased, on every segment row.
        let line = "\"aaaaaaaaaaaaaaaaaaaaaaaaaaaa\"";
        assert_eq!(line.chars().count(), 30);
        let e = wrap_buf(&[line], 16);
        let hl = highlight::highlight("rust", &[line.to_string()])
            .expect("rust highlights");
        let provider = SpanProvider::new(Some(&hl), 1, 1);
        let rows = e.render_block(1, &provider, &[]);
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert!(
                row.spans
                    .iter()
                    .any(|&(s, en, g)| g == Group::String && s == 6 && en == 16),
                "segment row carries the String span across its full text: {:?}",
                row.spans
            );
        }
    }

    // ----- Editing fine-tuning: text selection -----

    #[test]
    fn selection_extends_by_char_within_and_across_lines() {
        let mut e = buf(
            &[("abc", Ending::Lf), ("de", Ending::Lf)],
            None,
        );
        e.cursor_col = 1;
        // Within the line.
        e.move_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 1), (0, 2))));
        e.move_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 1), (0, 3))));
        // Across the boundary: Shift+→ at a line end lands
        // on the next line's start (the plain move never
        // crosses).
        e.move_right_extend();
        assert_eq!((e.cursor_line, e.cursor_col), (1, 0));
        assert_eq!(e.selection_range(), Some(((0, 1), (1, 0))));
        e.move_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 1), (1, 1))));
        // Back left across the boundary: Shift+← at a
        // line's start lands on the previous line's end.
        e.move_left_extend();
        e.move_left_extend();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 3));
        // Shrinking back onto the anchor empties the
        // selection (the anchor itself is kept).
        e.move_left_extend();
        e.move_left_extend();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 1));
        assert_eq!(e.selection_range(), None);
        assert!(!e.has_selection());
        // Selection movement is not a text mutation.
        assert!(!e.dirty);
        assert_eq!(e.version, 0);
    }

    #[test]
    fn selection_extends_by_display_rows_across_a_wrap() {
        // One 25-char line, segments 10/10/5 (wrap_buf's
        // layout): Shift+↓ stretches the selection segment
        // by segment, at the same segment offset.
        let mut e = wrap_buf(&["abcdefghijklmnopqrstuvwxy", "ab"], 16);
        e.cursor_col = 3;
        e.move_down_extend();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 13));
        assert_eq!(e.selection_range(), Some(((0, 3), (0, 13))));
        e.move_down_extend();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 23));
        assert_eq!(e.selection_range(), Some(((0, 3), (0, 23))));
        // Off the last segment, onto the next line.
        e.move_down_extend();
        assert_eq!((e.cursor_line, e.cursor_col), (1, 2));
        assert_eq!(e.selection_range(), Some(((0, 3), (1, 2))));
        assert!(!e.dirty);
        assert_eq!(e.version, 0);
    }

    #[test]
    fn selection_home_end_extend_to_the_logical_lines_edges() {
        let mut e = buf(&[("hello", Ending::Lf)], None);
        e.cursor_col = 2;
        e.end_extend();
        assert_eq!(e.selection_range(), Some(((0, 2), (0, 5))));
        e.home_extend();
        // The anchor is still at 2; the cursor crossed it,
        // so the normalized range flips.
        assert_eq!(e.selection_range(), Some(((0, 0), (0, 2))));
        assert!(!e.dirty);
    }

    #[test]
    fn typing_replaces_a_single_line_selection_as_one_mutation() {
        let mut e = buf(&[("hello", Ending::Lf)], None);
        e.cursor_col = 1;
        e.move_right_extend();
        e.move_right_extend();
        e.move_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 1), (0, 4)))); // "ell"
        let version = e.version;
        e.insert_char('a');
        assert_eq!(texts(&e), vec!["hao"]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 2));
        assert!(!e.has_selection());
        assert!(e.dirty);
        assert_eq!(e.version, version + 1, "a replace counts once");
    }

    #[test]
    fn typing_replaces_a_multi_line_selection_and_the_merged_line_takes_the_last_lines_ending() {
        // CRLF / LF / None mixed buffer: the range delete
        // merges the first line's head with the last
        // line's tail, and the merged line terminates with
        // the LAST line's ending (None here).
        let mut e = buf(
            &[
                ("ab", Ending::CrLf),
                ("cd", Ending::Lf),
                ("ef", Ending::None),
            ],
            None,
        );
        e.cursor_col = 1;
        e.end_extend(); // (0,1)..(0,2)
        e.move_right_extend(); // cross to (1,0)
        e.end_extend(); // (1,2)
        e.move_right_extend(); // cross to (2,0)
        e.move_right_extend(); // (2,1)
        assert_eq!(e.selection_range(), Some(((0, 1), (2, 1))));
        e.insert_char('X');
        assert_eq!(texts(&e), vec!["aXf"]);
        assert_eq!(endings(&e), vec![Ending::None]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 2));
        assert!(e.dirty);
    }

    #[test]
    fn range_delete_merges_head_and_tail_with_the_last_lines_ending() {
        // The merged-line ending rule on its own: an LF
        // head line and a CRLF tail line merge into a line
        // ending CRLF.
        let mut e = buf(
            &[("ab", Ending::Lf), ("cd", Ending::CrLf)],
            None,
        );
        e.cursor_col = 1;
        e.move_right_extend(); // (0,2)
        e.move_right_extend(); // cross to (1,0)
        e.move_right_extend(); // (1,1)
        assert_eq!(e.selection_range(), Some(((0, 1), (1, 1))));
        assert!(e.delete_selection());
        assert_eq!(texts(&e), vec!["ad"]);
        assert_eq!(endings(&e), vec![Ending::CrLf]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 1));
        assert!(e.dirty);
        // No selection left: a second delete is a no-op.
        assert!(!e.delete_selection());
        assert_eq!(texts(&e), vec!["ad"]);
    }

    #[test]
    fn selected_text_uses_each_covered_lines_own_ending() {
        let mut e = buf(
            &[
                ("ab", Ending::CrLf),
                ("cd", Ending::Lf),
                ("ef", Ending::None),
            ],
            None,
        );
        e.mouse_extend((0, 1), (2, 1));
        assert_eq!(e.selected_text().as_deref(), Some("b\r\ncd\ne"));

        // Stopping at the next line's first column includes
        // the first line's own ending and nothing after it.
        e.mouse_extend((0, 0), (1, 0));
        assert_eq!(e.selected_text().as_deref(), Some("ab\r\n"));

        // A range inside one line never gains an ending.
        e.mouse_extend((1, 1), (1, 2));
        assert_eq!(e.selected_text().as_deref(), Some("d"));
    }

    #[test]
    fn cut_selection_returns_payload_and_deletes_as_one_mutation() {
        let mut e = buf(&[("ab", Ending::Lf), ("cd", Ending::CrLf)], None);
        e.mouse_extend((0, 1), (1, 1));
        let version = e.version;
        assert_eq!(e.cut_selection().as_deref(), Some("b\nc"));
        assert_eq!(texts(&e), vec!["ad"]);
        assert_eq!(endings(&e), vec![Ending::CrLf]);
        assert_eq!(e.version, version + 1, "a cut counts as one mutation");
        assert!(e.dirty);
        assert!(!e.has_selection());
        assert_eq!(e.cut_selection(), None, "no selection: no second cut");
        assert_eq!(e.version, version + 1);
    }

    #[test]
    fn enter_replaces_the_selection_then_splits() {
        let mut e = buf(&[("hello", Ending::Lf)], None);
        e.cursor_col = 1;
        e.move_right_extend();
        e.move_right_extend();
        e.move_right_extend();
        e.split();
        assert_eq!(texts(&e), vec!["h", "o"]);
        assert_eq!((e.cursor_line, e.cursor_col), (1, 0));
        assert!(!e.has_selection());
        assert!(e.dirty);
    }

    #[test]
    fn backspace_and_delete_remove_the_whole_range_not_one_char() {
        let mut e = buf(
            &[("abc", Ending::Lf), ("def", Ending::Lf)],
            None,
        );
        // Select (0,1)..(1,2) — "bc\nde" — and Backspace.
        e.cursor_col = 1;
        e.end_extend();
        e.move_right_extend();
        e.move_right_extend();
        e.move_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 1), (1, 2))));
        e.backspace();
        assert_eq!(texts(&e), vec!["af"]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 1));
        // Select the rest and Delete: same whole-range rule.
        e.end_extend();
        assert_eq!(e.selection_range(), Some(((0, 1), (0, 2))));
        e.delete_forward();
        assert_eq!(texts(&e), vec!["a"]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 1));
    }

    #[test]
    fn plain_arrows_collapse_the_selection_to_the_nearest_edge() {
        let mut e = buf(
            &[("abcde", Ending::Lf), ("fghij", Ending::Lf)],
            None,
        );
        // Extended rightward (anchor at the left): ←
        // collapses to the START edge without moving on.
        e.cursor_col = 1;
        e.move_right_extend();
        e.move_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 1), (0, 3))));
        e.move_left();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 1));
        assert!(!e.has_selection());
        // → collapses to the END edge.
        e.move_right_extend();
        e.move_right_extend();
        e.move_right();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 3));
        assert!(!e.has_selection());
        // Extended leftward (anchor at the right): the
        // edges are the same — ← to the start, → to the end.
        e.move_left_extend();
        e.move_left_extend();
        assert_eq!(e.selection_range(), Some(((0, 1), (0, 3))));
        e.move_left();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 1));
        e.move_right_extend();
        e.move_right_extend();
        e.move_right();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 3));
        // ↑ collapses (cursor stays at the active end)
        // and THEN moves: from line 1 the cursor lands on
        // line 0, selection gone.
        e.cursor_line = 1;
        e.cursor_col = 2;
        e.move_left_extend();
        assert_eq!(e.selection_range(), Some(((1, 1), (1, 2))));
        e.move_up();
        assert_eq!(e.cursor_line, 0);
        assert!(!e.has_selection());
        // Home collapses and jumps to the line start.
        e.cursor_line = 1;
        e.cursor_col = 3;
        e.move_left_extend();
        e.home();
        assert_eq!((e.cursor_line, e.cursor_col), (1, 0));
        assert!(!e.has_selection());
        assert!(!e.dirty, "collapses are movement, not mutation");
        assert_eq!(e.version, 0);
    }

    #[test]
    fn render_block_marks_exactly_the_selected_cells() {
        // No wrap layout: rows are the plain numbered rows
        // (gutter width 1; the prefix is the number, the
        // marker slot, ` | `, and the line's indent).
        let mut e = buf(
            &[("hello", Ending::Lf), ("world", Ending::Lf)],
            None,
        );
        let provider = SpanProvider::new(None, 1, 2);
        // Nothing selected: no overlay anywhere.
        let rows = e.render_block(1, &provider, &[]);
        assert!(rows.iter().all(|r| r.reversed.is_none()));
        // Select (0,2)..(1,3): line 0 is marked from char
        // 2 to its end, line 1 from its start to char 3 —
        // in row coordinates (prefix 6 + raw char offsets).
        e.cursor_col = 2;
        e.move_right_extend();
        e.move_right_extend();
        e.move_right_extend();
        e.move_right_extend(); // cross to (1,0)
        e.move_right_extend();
        e.move_right_extend();
        e.move_right_extend(); // (1,3)
        assert_eq!(e.selection_range(), Some(((0, 2), (1, 3))));
        let rows = e.render_block(1, &provider, &[]);
        // Line 0's prefix is 6 ("1   | ", header indent);
        // line 1's is 8 (the body indent adds two spaces).
        assert_eq!(rows[0].reversed, Some((6 + 2, 6 + 5)));
        assert_eq!(rows[1].reversed, Some((8, 8 + 3)));
        // The overlay never touches the row text.
        assert_eq!(rows[0].text, "1   | hello");
        assert_eq!(rows[1].text, "2   |   world");
    }

    #[test]
    fn selection_overlay_is_sliced_across_a_wrap() {
        // 25-char line, segments 10/10/5, prefix 6: select
        // chars [5, 22) — the overlay covers the tail of
        // segment 0, all of segment 1, and the head of
        // segment 2, each in that row's coordinates.
        let mut e = wrap_buf(&["abcdefghijklmnopqrstuvwxy"], 16);
        e.cursor_col = 5;
        for _ in 0..17 {
            e.move_right_extend();
        }
        assert_eq!(e.selection_range(), Some(((0, 5), (0, 22))));
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].reversed, Some((6 + 5, 6 + 10)));
        assert_eq!(rows[1].reversed, Some((6, 6 + 10)));
        assert_eq!(rows[2].reversed, Some((6, 6 + 2)));
    }

    // ----- Editing fine-tuning, item 3: mouse support -----

    #[test]
    fn mouse_position_maps_a_plain_line_and_clamps_past_its_end() {
        // No wrap layout: one segment per line; the prefix
        // is 6 chars (gutter 1), so display col 6 + n is
        // char n of the line.
        let e = buf(&[("abc", Ending::Lf), ("de", Ending::Lf)], None);
        assert_eq!(e.position_at_display(1, 0, 6), (0, 0));
        assert_eq!(e.position_at_display(1, 0, 8), (0, 2));
        // Past the last character: clamps to the line end.
        assert_eq!(e.position_at_display(1, 0, 100), (0, 3));
        // Inside the gutter: the line's start. (Line 1's
        // prefix is 8 chars — the body indent adds two —
        // so col 8 is its first text cell, col 9 the next.)
        assert_eq!(e.position_at_display(1, 1, 2), (1, 0));
        assert_eq!(e.position_at_display(1, 1, 8), (1, 0));
        assert_eq!(e.position_at_display(1, 1, 9), (1, 1));
        // Below the last display row: the buffer's end.
        assert_eq!(e.position_at_display(1, 99, 6), (1, 2));
        assert_eq!(e.buffer_end(), (1, 2));
    }

    #[test]
    fn mouse_position_maps_through_tab_expansion() {
        // The tab starts at display column 6, so it
        // expands to 2 spaces (next 8-stop is 8): the
        // expanded text is "  ab". A cell inside the tab's
        // expansion lands just past the tab (char 1, the
        // `expanded_pos_to_char` rule).
        let e = buf(&[("\tab", Ending::Lf)], None);
        assert_eq!(e.position_at_display(1, 0, 6), (0, 0));
        assert_eq!(e.position_at_display(1, 0, 7), (0, 1));
        assert_eq!(e.position_at_display(1, 0, 8), (0, 1)); // the 'a' cell: before it
        assert_eq!(e.position_at_display(1, 0, 9), (0, 2));
        assert_eq!(e.position_at_display(1, 0, 50), (0, 3)); // past the end clamps
    }

    #[test]
    fn mouse_position_maps_wrapped_segments_into_the_same_line() {
        // 25-char line, segments 10/10/5 (wrap_buf's
        // layout), prefix 6: a cell on a continuation row
        // maps into the same logical line at the segment's
        // offset.
        let e = wrap_buf(&["abcdefghijklmnopqrstuvwxy"], 16);
        assert_eq!(e.position_at_display(1, 0, 6 + 7), (0, 7));
        assert_eq!(e.position_at_display(1, 1, 6 + 3), (0, 13));
        assert_eq!(e.position_at_display(1, 2, 6 + 5), (0, 25));
        // The blank gutter of a continuation row maps to
        // that segment's start.
        assert_eq!(e.position_at_display(1, 1, 2), (0, 10));
        assert_eq!(e.position_at_display(1, 2, 0), (0, 20));
        // Past the last segment's end clamps to the line end.
        assert_eq!(e.position_at_display(1, 2, 100), (0, 25));
        // Below the block: the buffer's end.
        assert_eq!(e.position_at_display(1, 9, 6), (0, 25));
        // Round-trip: every char position's display cell
        // maps back to that same position.
        let mut e = e;
        for col in 0..=25usize {
            e.cursor_col = col;
            let (row, display_col) = e.cursor_display_pos(1);
            assert_eq!(
                e.position_at_display(1, row, display_col),
                (0, col),
                "col {col} round-trips through the mouse mapping"
            );
        }
    }

    #[test]
    fn mouse_place_and_extend_drive_the_selection_without_dirtying() {
        let mut e = buf(
            &[("abc", Ending::Lf), ("def", Ending::Lf)],
            None,
        );
        // A press places the cursor and collapses.
        e.mouse_place((0, 1));
        assert_eq!((e.cursor_line, e.cursor_col), (0, 1));
        assert!(!e.has_selection());
        // A drag pins the anchor at the press position and
        // follows with the active end, across lines.
        e.mouse_extend((0, 1), (1, 2));
        assert_eq!(e.selection_range(), Some(((0, 1), (1, 2))));
        // Dragging back across the anchor flips the range.
        e.mouse_extend((0, 1), (0, 0));
        assert_eq!(e.selection_range(), Some(((0, 0), (0, 1))));
        // Out-of-range positions clamp to the buffer.
        e.mouse_place((9, 99));
        assert_eq!((e.cursor_line, e.cursor_col), (1, 3));
        assert!(!e.has_selection());
        assert!(!e.dirty, "mouse gestures are selection state");
        assert_eq!(e.version, 0);
    }

    #[test]
    fn double_click_run_selection_covers_word_punct_and_space_runs() {
        let mut e = buf(&[("foo  bar.qux", Ending::Lf)], None);
        // A word: any cell of `bar` selects exactly `bar`.
        assert_eq!(e.select_run_at((0, 6)), Some(((0, 5), (0, 8))));
        assert_eq!(e.selection_range(), Some(((0, 5), (0, 8))));
        assert_eq!((e.cursor_line, e.cursor_col), (0, 8));
        // The punctuation run between the words.
        assert_eq!(e.select_run_at((0, 8)), Some(((0, 8), (0, 9))));
        // The whitespace run is a run too (the class rules).
        assert_eq!(e.select_run_at((0, 4)), Some(((0, 3), (0, 5))));
        // At the line's end, the run of the char before it.
        assert_eq!(e.select_run_at((0, 12)), Some(((0, 9), (0, 12))));
        // An empty line has no run: the cursor just lands.
        let mut e = buf(&[("", Ending::Lf), ("x", Ending::Lf)], None);
        assert_eq!(e.select_run_at((0, 0)), None);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 0));
        assert!(!e.has_selection());
        assert!(!e.dirty);
        assert_eq!(e.version, 0);
    }

    // ----- Editing fine-tuning, item 2: word operations -----

    /// The documented example line for the semantics
    /// table: `foo  bar_baz.qux()` — char columns:
    /// `foo` 0..3, spaces 3..5, `bar_baz` 5..12 (the `_`
    /// is a Word char), `.` 12..13 (Punct), `qux` 13..16,
    /// `()` 16..18 (one Punct run).
    const WORD_EXAMPLE: &str = "foo  bar_baz.qux()";

    #[test]
    fn word_left_semantics_table() {
        let e = buf(&[(WORD_EXAMPLE, Ending::Lf)], None);
        // (from, target): word-left skips any Space run
        // immediately before the cursor, then the run of
        // the class now before it, landing on its start.
        let cases: &[(usize, usize)] = &[
            (0, 0),   // buffer start: no-op
            (1, 0),   // mid-word -> the word's start
            (3, 0),   // just after a word -> its start
            (4, 0),   // inside the spaces: spaces consumed, then foo
            (5, 0),   // word start, after spaces -> previous word's start
            (9, 5),   // mid-word (past the `_`) -> the word's start
            (12, 5),  // just after bar_baz -> its start
            (13, 12), // just after the Punct run -> its start
            (14, 13), // mid-word -> qux's start
            (16, 13), // just after qux -> its start
            (17, 16), // inside the Punct run `()` -> its start
            (18, 16), // buffer end (after `()`) -> the Punct run's start
        ];
        for &(from, want) in cases {
            assert_eq!(
                e.word_left_target((0, from)),
                (0, want),
                "word-left from col {from}"
            );
        }
    }

    #[test]
    fn word_right_semantics_table() {
        let e = buf(&[(WORD_EXAMPLE, Ending::Lf)], None);
        // (from, target): word-right skips any Space run
        // immediately ahead, then the run of the class now
        // ahead, landing on its END — from a word's start
        // one step selects exactly that word.
        let cases: &[(usize, usize)] = &[
            (0, 3),   // word start -> exactly that word's end
            (1, 3),   // mid-word -> the word's end
            (3, 12),  // just after a word: spaces skipped, next word's end
            (4, 12),  // inside the spaces -> next word's end
            (5, 12),  // word start -> exactly bar_baz's end
            (9, 12),  // mid-word (past the `_`) -> the word's end
            (12, 13), // on the Punct run -> its end
            (13, 16), // word start -> exactly qux's end
            (14, 16), // mid-word -> the word's end
            (16, 18), // on the Punct run `()` -> its end (one run)
            (17, 18), // inside the Punct run -> its end
            (18, 18), // buffer end: no-op
        ];
        for &(from, want) in cases {
            assert_eq!(
                e.word_right_target((0, from)),
                (0, want),
                "word-right from col {from}"
            );
        }
        // Repeated presses from the start advance word by
        // word through every stop.
        let mut stops = vec![0];
        let mut p = (0, 0);
        while e.word_right_target(p) != p {
            p = e.word_right_target(p);
            stops.push(p.1);
        }
        assert_eq!(stops, vec![0, 3, 12, 13, 16, 18]);
        // And word-left walks the starts back.
        let mut stops = vec![18];
        let mut p = (0, 18);
        while e.word_left_target(p) != p {
            p = e.word_left_target(p);
            stops.push(p.1);
        }
        assert_eq!(stops, vec![18, 16, 13, 12, 5, 0]);
    }

    #[test]
    fn word_targets_cross_line_boundaries() {
        let e = buf(
            &[
                ("foo bar", Ending::Lf),
                ("  baz qux", Ending::Lf),
                ("next", Ending::Lf),
            ],
            None,
        );
        // At a line start, word-left continues into the
        // previous line's last run.
        assert_eq!(e.word_left_target((1, 0)), (0, 4));
        // From inside the next line's leading spaces it
        // consumes them and lands on the same run's start.
        assert_eq!(e.word_left_target((1, 2)), (0, 4));
        // At a line end, word-right continues into the
        // next line: leading spaces skipped, then the run.
        assert_eq!(e.word_right_target((0, 7)), (1, 5));
        // From the last word of a line, word-right lands
        // on the next line's first word's end.
        assert_eq!(e.word_right_target((1, 6)), (2, 4));
        // Buffer extremes are no-ops.
        assert_eq!(e.word_left_target((0, 0)), (0, 0));
        assert_eq!(e.word_right_target((2, 4)), (2, 4));
        // An empty line is crossed, not a stop.
        let e = buf(
            &[("ab", Ending::Lf), ("", Ending::Lf), ("cd", Ending::Lf)],
            None,
        );
        assert_eq!(e.word_right_target((0, 2)), (2, 2));
        assert_eq!(e.word_left_target((2, 0)), (0, 0));
    }

    #[test]
    fn ctrl_backspace_deletes_exactly_to_the_word_left_target() {
        // Within a line: mid-word deletes back to the
        // word's start, one mutation.
        let mut e = buf(&[(WORD_EXAMPLE, Ending::Lf)], None);
        e.cursor_col = 9;
        let version = e.version;
        e.delete_word_left();
        // Col 9 sits just past the `_` — a Word char, so
        // this is mid-word and the whole run back to the
        // word's start (5) goes: "bar_".
        assert_eq!(texts(&e), vec!["foo  baz.qux()"]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 5));
        assert!(e.dirty);
        assert_eq!(e.version, version + 1, "a word delete bumps once");
        // From just after the spaces: the spaces AND the
        // word before them go.
        e.delete_word_left();
        assert_eq!(texts(&e), vec!["baz.qux()"]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 0));
        // At the buffer start: a no-op, no further bump.
        let version = e.version;
        e.delete_word_left();
        assert_eq!(texts(&e), vec!["baz.qux()"]);
        assert_eq!(e.version, version);
    }

    #[test]
    fn ctrl_backspace_crosses_lines_and_the_merged_line_takes_the_last_lines_ending() {
        // Cursor at the second line's start: the delete
        // reaches into the line above (its last run plus
        // the join), and the merged line takes the LAST
        // (second) line's ending — CrLf here, not Lf.
        let mut e = buf(&[("foo bar", Ending::Lf), ("baz", Ending::CrLf)], None);
        e.cursor_line = 1;
        e.cursor_col = 0;
        e.delete_word_left();
        assert_eq!(texts(&e), vec!["foo baz"]);
        assert_eq!(endings(&e), vec![Ending::CrLf]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 4));
        assert!(e.dirty);
        assert_eq!(e.version, 1);
    }

    #[test]
    fn ctrl_backspace_with_a_selection_deletes_the_selection_instead() {
        let mut e = buf(&[("hello world", Ending::Lf)], None);
        e.cursor_col = 6;
        e.move_right_extend();
        e.move_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 6), (0, 8)))); // "wo"
        let version = e.version;
        e.delete_word_left();
        // Exactly the selection went — not the word-left
        // range from the cursor (which would have taken
        // "hello " too).
        assert_eq!(texts(&e), vec!["hello rld"]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 6));
        assert!(!e.has_selection());
        assert_eq!(e.version, version + 1);
    }

    #[test]
    fn ctrl_shift_right_selects_exactly_one_word_then_advances_word_by_word() {
        let mut e = buf(&[(WORD_EXAMPLE, Ending::Lf)], None);
        // From the word's start, one press selects exactly
        // that word.
        e.move_word_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 0), (0, 3))));
        let selected: String = e.lines[0].text.chars().take(3).collect();
        assert_eq!(selected, "foo", "exactly the first word is selected");
        // Repeated presses extend word by word.
        e.move_word_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 0), (0, 12))));
        e.move_word_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 0), (0, 13))));
        // Word movement/selection never dirties.
        assert!(!e.dirty);
        assert_eq!(e.version, 0);
    }

    #[test]
    fn ctrl_shift_left_shrinks_back_across_the_anchor() {
        let mut e = buf(&[(WORD_EXAMPLE, Ending::Lf)], None);
        e.cursor_col = 5;
        e.move_word_right_extend(); // anchor 5, active 12
        e.move_word_right_extend(); // active 13
        assert_eq!(e.selection_range(), Some(((0, 5), (0, 13))));
        // Shrinking back: the active end retreats word by
        // word toward the anchor...
        e.move_word_left_extend();
        assert_eq!(e.selection_range(), Some(((0, 5), (0, 12))));
        e.move_word_left_extend();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 5));
        assert_eq!(e.selection_range(), None, "back on the anchor: empty");
        // ...and past it: the selection flips, the anchor
        // stays at 5 and the range grows to the left.
        e.move_word_left_extend();
        assert_eq!(e.selection_range(), Some(((0, 0), (0, 5))));
        assert!(!e.dirty);
        assert_eq!(e.version, 0);
    }

    #[test]
    fn plain_ctrl_arrows_move_by_words_and_collapse_a_selection() {
        let mut e = buf(&[(WORD_EXAMPLE, Ending::Lf)], None);
        e.move_word_right();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 3));
        e.move_word_right();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 12));
        e.move_word_left();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 5));
        // With a selection, a plain Ctrl+arrow collapses
        // it and moves from the cursor (the active end).
        e.move_word_right_extend();
        assert_eq!(e.selection_range(), Some(((0, 5), (0, 12))));
        e.move_word_left();
        assert!(!e.has_selection());
        assert_eq!((e.cursor_line, e.cursor_col), (0, 5));
        assert!(!e.dirty);
        assert_eq!(e.version, 0);
    }

    // ----- Step 1.5 Feature 1: the live span provider -----

    use crate::highlight::Group;

    fn live_for(lang: &str, src: &str, range: (usize, usize)) -> LiveHighlights {
        let file_lines: Vec<String> = src.lines().map(str::to_string).collect();
        let hl = highlight::highlight(lang, &file_lines);
        LiveHighlights::new(
            lang.to_string(),
            file_lines,
            hl.as_ref(),
            range.0,
            range,
        )
    }

    #[test]
    fn live_spans_equal_engine_output_for_the_spliced_full_text() {
        // The buffer covers lines 2-3 of a 4-line file; the
        // provider must serve exactly what the highlight
        // engine produces for the spliced WHOLE text,
        // sliced by line offset — asserted against the
        // engine run directly on the expected splice.
        let src = "fn a() {\n    let s = \"hi\";\n    s\n}\n";
        let mut live = live_for("rust", src, (2, 3));
        let edited: Vec<String> = vec![
            "    let s = \"bye\";".to_string(),
            "    s.len()".to_string(),
        ];
        live.observe_version(1, Instant::now());
        assert!(live.is_stale());
        live.refresh(&edited, 1);
        let spliced: Vec<String> = vec![
            "fn a() {".to_string(),
            edited[0].clone(),
            edited[1].clone(),
            "}".to_string(),
        ];
        let engine = highlight::highlight("rust", &spliced).expect("rust highlights");
        for i in 0..edited.len() {
            assert_eq!(
                live.spans_for(i),
                engine.line(2 + i),
                "buffer line {i} spans must be the engine's, sliced by offset"
            );
        }
        // And they are not the stale at-open spans: the new
        // string literal is styled String on buffer line 0.
        assert!(live
            .spans_for(0)
            .iter()
            .any(|&(_, _, g)| g == Group::String));
    }

    #[test]
    fn live_edit_on_one_line_recolours_a_different_buffer_line() {
        // Whole-text context flows: opening a block
        // comment on buffer line 0 recolours buffer line 1
        // (a plain code line at open, its text untouched)
        // as comment.
        // A fragment-only or per-line highlight could never
        // produce this.
        let src = "fn a() {\n    x();\n    y();\n}\n";
        let mut live = live_for("rust", src, (1, 4));
        assert!(!live
            .spans_for(1)
            .iter()
            .any(|&(_, _, g)| g == Group::Comment));
        // The comment is opened on line 0 and closed on
        // the last line; lines 1-2 keep their exact text —
        // only the whole-file context changed. (An
        // UNTERMINATED block comment is an ERROR node in
        // the Rust grammar, not a comment capture, so the
        // closing line is part of the fixture.)
        let edited: Vec<String> = vec![
            "/* fn a() {".to_string(),
            "    x();".to_string(),
            "    y();".to_string(),
            "} */".to_string(),
        ];
        live.refresh(&edited, 1);
        let engine = highlight::highlight("rust", &edited).expect("rust highlights");
        for i in 0..edited.len() {
            assert_eq!(live.spans_for(i), engine.line(1 + i));
        }
        assert!(
            live.spans_for(1)
                .iter()
                .any(|&(_, _, g)| g == Group::Comment),
            "line 1 recoloured as comment by line 0's edit: {:?}",
            live.spans_for(1)
        );
    }

    #[test]
    fn live_debounce_state_marks_and_clears() {
        let src = "fn a() {}\n";
        let mut live = live_for("rust", src, (1, 1));
        let t0 = Instant::now();
        assert!(!live.is_stale());
        assert_eq!(live.wait(t0), None);
        // An edit marks the provider stale and starts the
        // debounce clock.
        live.observe_version(1, t0);
        assert!(live.is_stale());
        assert!(!live.due(t0));
        assert!(!live.due(t0 + REHIGHLIGHT_DEBOUNCE / 2));
        assert!(live.due(t0 + REHIGHLIGHT_DEBOUNCE));
        // A rebuild carrying no new version does NOT push
        // the deadline out; a further edit does.
        live.observe_version(1, t0 + REHIGHLIGHT_DEBOUNCE / 2);
        assert!(live.due(t0 + REHIGHLIGHT_DEBOUNCE));
        live.observe_version(2, t0 + REHIGHLIGHT_DEBOUNCE / 2);
        assert!(!live.due(t0 + REHIGHLIGHT_DEBOUNCE));
        assert!(live.due(t0 + REHIGHLIGHT_DEBOUNCE / 2 + REHIGHLIGHT_DEBOUNCE));
        // Refresh clears the stale state.
        live.refresh(&["fn a() {}".to_string()], 2);
        assert!(!live.is_stale());
        assert_eq!(live.wait(Instant::now()), None);
    }

    #[test]
    fn live_no_grammar_language_stays_unspanned_and_never_fails() {
        // PowerShell has no grammar: the engine returns
        // None, the provider keeps plain spans, and the
        // refresh still clears staleness (editing is never
        // disturbed).
        let src = "function Get-X {\n    1\n}\n";
        let mut live = live_for("powershell", src, (1, 3));
        live.observe_version(1, Instant::now());
        live.refresh(
            &[
                "function Get-Y {".to_string(),
                "    1".to_string(),
                "}".to_string(),
                "# extra".to_string(),
            ],
            1,
        );
        assert!(!live.is_stale());
        for i in 0..4 {
            assert!(live.spans_for(i).is_empty(), "line {i} unspanned");
        }
    }

    // ----- Undo / redo (the undo checkpoint) -----

    #[test]
    fn undo_restores_pre_mutation_text_cursor_and_endings() {
        let mut e = buf(
            &[("fn a() {", Ending::CrLf), ("}", Ending::CrLf)],
            Some(Ending::CrLf),
        );
        e.insert_char('x');
        e.split();
        assert_eq!(texts(&e), vec!["x", "fn a() {", "}"]);
        // The split is its own unit; the insert is another.
        assert_eq!(e.undo(), Some(false));
        assert_eq!(texts(&e), vec!["xfn a() {", "}"]);
        assert_eq!(e.undo(), Some(false));
        assert_eq!(texts(&e), vec!["fn a() {", "}"]);
        assert_eq!(
            endings(&e),
            vec![Ending::CrLf, Ending::CrLf],
            "Policy B endings ride in the snapshots"
        );
        assert_eq!((e.cursor_line, e.cursor_col), (0, 0));
        assert!(!e.dirty, "back at the on-disk content: clean");
        assert_eq!(e.undo(), None);
        // Redo replays both units, in order.
        assert_eq!(e.redo(), Some(false));
        assert_eq!(texts(&e), vec!["xfn a() {", "}"]);
        assert!(e.dirty);
        assert_eq!(e.redo(), Some(false));
        assert_eq!(texts(&e), vec!["x", "fn a() {", "}"]);
        assert_eq!(e.redo(), None);
    }

    #[test]
    fn typing_and_backspace_runs_coalesce_but_a_move_breaks_the_run() {
        let mut e = buf(&[("ab", Ending::Lf)], None);
        e.cursor_col = 2;
        for c in "cde".chars() {
            e.insert_char(c);
        }
        assert_eq!(texts(&e), vec!["abcde"]);
        // One undo for the whole three-char burst.
        assert_eq!(e.undo(), Some(false));
        assert_eq!(texts(&e), vec!["ab"]);
        assert_eq!(e.undo(), None);
        assert_eq!(e.redo(), Some(false));
        // A cursor move breaks the run: the next burst is
        // a separate unit.
        e.move_left();
        e.insert_char('X');
        e.insert_char('Y');
        assert_eq!(texts(&e), vec!["abcdXYe"]);
        assert_eq!(e.undo(), Some(false));
        assert_eq!(texts(&e), vec!["abcde"]);
        // Backspace runs coalesce the same way.
        e.end();
        e.backspace();
        e.backspace();
        assert_eq!(texts(&e), vec!["abc"]);
        assert_eq!(e.undo(), Some(false));
        assert_eq!(texts(&e), vec!["abcde"]);
    }

    #[test]
    fn a_new_mutation_clears_the_redo_stack() {
        let mut e = buf(&[("ab", Ending::Lf)], None);
        e.cursor_col = 2;
        e.insert_char('c');
        assert_eq!(e.undo(), Some(false));
        assert!(e.can_redo());
        e.insert_char('z');
        assert!(!e.can_redo());
        assert_eq!(e.redo(), None);
        assert_eq!(texts(&e), vec!["abz"]);
    }

    #[test]
    fn no_op_keystrokes_record_no_undo_unit() {
        let mut e = buf(&[("ab", Ending::Lf)], None);
        // Backspace at the buffer start, Delete at the
        // buffer end, Ctrl+Backspace at the start: all
        // no-ops, none may push an undo snapshot.
        e.backspace();
        e.cursor_col = 2;
        e.delete_forward();
        e.cursor_col = 0;
        e.delete_word_left();
        assert!(!e.can_undo());
        assert!(!e.dirty);
    }

    #[test]
    fn undo_stack_is_bounded_at_undo_depth() {
        let mut e = buf(&[("x", Ending::Lf)], None);
        // Distinct units: insert at column 0, then Home
        // moves the cursor off the seal position, so the
        // next insert cannot coalesce with the previous.
        for _ in 0..(UNDO_DEPTH + 10) {
            e.insert_char('a');
            e.home();
        }
        let mut undos = 0;
        while e.undo().is_some() {
            undos += 1;
        }
        assert_eq!(undos, UNDO_DEPTH);
    }

    #[test]
    fn crossing_is_reported_only_away_from_a_saved_state() {
        // Before any save, stepping away from the
        // as-opened content is plain editing: no crossing.
        let mut e = buf(&[("ab", Ending::Lf)], None);
        e.cursor_col = 2;
        e.insert_char('c');
        assert_eq!(e.undo(), Some(false));
        assert_eq!(e.redo(), Some(false));
        // Simulate save-and-stay: a fresh state over the
        // saved content absorbs the history, and its
        // on-disk anchor becomes a SAVED state.
        let mut e1 = buf(&[("ab", Ending::Lf)], None);
        e1.cursor_col = 2;
        e1.insert_char('c');
        let mut e2 = buf(&[("abc", Ending::Lf)], None);
        e2.absorb_history(&mut e1);
        assert!(e2.can_undo(), "the history crossed the save");
        // Undoing the save reports the crossing...
        assert_eq!(e2.undo(), Some(true));
        assert_eq!(texts(&e2), vec!["ab"]);
        assert!(e2.dirty);
        // The session layer now writes the restored
        // content through the save path; simulate that
        // write as another fresh state absorbing the
        // history, anchored on "ab" as a saved state.
        // Redoing the save from THERE crosses too.
        let mut e3 = buf(&[("ab", Ending::Lf)], None);
        e3.absorb_history(&mut e2);
        assert_eq!(e3.redo(), Some(true));
        assert_eq!(texts(&e3), vec!["abc"]);
        assert!(e3.dirty);
    }

    #[test]
    fn grouped_mutations_are_one_undo_unit() {
        let mut e = buf(&[("ab", Ending::Lf)], None);
        e.cursor_col = 2;
        e.begin_undo_group();
        e.insert_char('c');
        e.split();
        e.insert_char('d');
        e.end_undo_group();
        assert_eq!(texts(&e), vec!["abc", "d"]);
        assert_eq!(e.undo(), Some(false));
        assert_eq!(texts(&e), vec!["ab"]);
        assert_eq!(e.undo(), None);
    }

    #[test]
    fn replace_lines_splices_and_inherits_the_ranges_final_ending() {
        // CRLF-dominant buffer; the replaced range's
        // last line carries Lf. Non-final inserted
        // lines take the dominant ending; the final
        // inserted line inherits the replaced range's
        // own final ending (Lf) — the boundary to
        // what follows is preserved, not re-derived.
        let mut e = buf(
            &[
                ("fn a() {", Ending::CrLf),
                ("    x();", Ending::CrLf),
                ("}", Ending::Lf),
                ("tail", Ending::CrLf),
            ],
            Some(Ending::CrLf),
        );
        let version = e.version;
        e.replace_lines(
            1,
            2,
            &["    y();".to_string(), "    z();".to_string(), "}".to_string()],
        );
        assert_eq!(
            texts(&e),
            vec!["fn a() {", "    y();", "    z();", "}", "tail"]
        );
        assert_eq!(
            endings(&e),
            vec![
                Ending::CrLf,
                Ending::CrLf,
                Ending::CrLf,
                Ending::Lf,
                Ending::CrLf
            ]
        );
        assert_eq!((e.cursor_line, e.cursor_col), (1, 0));
        assert!(e.dirty);
        assert_eq!(e.version, version + 1, "one mutation, one bump");
    }

    #[test]
    fn replace_lines_at_the_buffer_end_preserves_a_none_ending() {
        // The range ends at the file's unterminated
        // last line: the last inserted line inherits
        // `None`, so the file keeps having no final
        // newline — byte-exactly.
        let mut e = buf(
            &[("fn a() {", Ending::Lf), ("}", Ending::None)],
            Some(Ending::Lf),
        );
        e.replace_lines(1, 1, &["    y();".to_string(), "}".to_string()]);
        assert_eq!(texts(&e), vec!["fn a() {", "    y();", "}"]);
        assert_eq!(
            endings(&e),
            vec![Ending::Lf, Ending::Lf, Ending::None]
        );
    }

    #[test]
    fn replace_lines_without_a_dominant_reads_the_line_above_then_the_inserted() {
        // No dominant ending: the first inserted line
        // takes the ending of the line above the
        // range (Cr); the next takes the first
        // inserted line's (Cr again) — each new line
        // reads the line above its own position.
        let mut e = buf(
            &[
                ("head", Ending::Cr),
                ("old", Ending::Lf),
                ("tail", Ending::Lf),
            ],
            None,
        );
        e.replace_lines(
            1,
            1,
            &["one".to_string(), "two".to_string(), "three".to_string()],
        );
        assert_eq!(texts(&e), vec!["head", "one", "two", "three", "tail"]);
        assert_eq!(
            endings(&e),
            vec![
                Ending::Cr,
                Ending::Cr,
                Ending::Cr,
                Ending::Lf,
                Ending::Lf
            ]
        );
    }

    #[test]
    fn replace_lines_is_one_undo_unit() {
        let mut e = buf(
            &[
                ("fn a() {", Ending::Lf),
                ("    x();", Ending::Lf),
                ("}", Ending::Lf),
            ],
            None,
        );
        e.replace_lines(1, 2, &["    y();".to_string()]);
        assert_eq!(texts(&e), vec!["fn a() {", "    y();"]);
        assert!(e.can_undo());
        // One undo restores the pre-replace buffer
        // whole — text and the clean flag alike.
        assert_eq!(e.undo(), Some(false));
        assert_eq!(texts(&e), vec!["fn a() {", "    x();", "}"]);
        assert!(!e.dirty, "back at the on-disk content: clean");
        assert_eq!(e.undo(), None, "the replace was a single unit");
        // And redo replays it as one step too.
        assert_eq!(e.redo(), Some(false));
        assert_eq!(texts(&e), vec!["fn a() {", "    y();"]);
    }

    #[test]
    fn replace_lines_noops_on_empty_texts_or_a_bad_span() {
        let mut e = buf(&[("ab", Ending::Lf), ("cd", Ending::Lf)], None);
        let version = e.version;
        e.replace_lines(0, 1, &[]);
        e.replace_lines(1, 0, &["x".to_string()]);
        e.replace_lines(0, 5, &["x".to_string()]);
        assert_eq!(texts(&e), vec!["ab", "cd"]);
        assert!(!e.dirty);
        assert_eq!(e.version, version);
        assert!(!e.can_undo(), "a no-op records no undo unit");
    }

    #[test]
    fn live_rebaseline_after_save_serves_the_new_files_spans() {
        let src = "fn a() {\n    x();\n}\n";
        let mut live = live_for("rust", src, (1, 3));
        live.refresh(
            &["fn a() {".into(), "    \"str\";".into(), "}".into()],
            7,
        );
        // The save adopted a new file state; the provider's
        // baseline is that state now (its at-open spans,
        // nothing stale).
        let new_src = "fn b() {\n    \"str\";\n}\n";
        let new_lines: Vec<String> = new_src.lines().map(str::to_string).collect();
        let new_hl = highlight::highlight("rust", &new_lines);
        live.rebaseline("rust".to_string(), new_lines, new_hl.as_ref(), 1, (1, 3));
        assert!(!live.is_stale());
        assert_eq!(live.spans_for(1), new_hl.as_ref().unwrap().line(2));
    }
}
