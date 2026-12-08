//! Mouse interaction: the press / drag state
//! machines behind rendered-text selection and the
//! edit-mode mouse handlers.
//!
//! A left-press in view mode or the AI panel is
//! recorded as a `PendingPress` and decided on the
//! way up — a drag past the threshold becomes a
//! rendered-text selection (the selection model
//! itself lives in `crate::textsel`; this module is
//! the app-level gesture layer over it), a plain
//! release performs the deferred click. In edit
//! mode, presses place the buffer cursor, a second
//! press on the same cell selects the run under the
//! pointer, and drags extend the buffer selection
//! from an `EditDrag` anchor. The router that feeds
//! events here — `Model::handle_mouse`, which also
//! serves the find bar and the AI panel — stays in
//! `app` beside `handle_key`; only the state
//! machines it dispatches to live here.

use std::time::{Duration, Instant};

use crossterm::event::MouseEvent;
use ratatui::layout::Rect;

use crate::model::{self, RowKind};

use super::Model;

/// An in-progress edit-mode mouse drag (item 3): the
/// press position is the selection's fixed end, and the
/// active end follows the pointer. When the gesture began
/// as a double-click, `word` holds the run it selected:
/// dragging then extends word-wise from that run (the
/// fixed end flips to whichever edge of the run the
/// pointer is extending away from).
#[derive(Debug, Clone, Copy)]
pub(super) struct EditDrag {
    anchor: (usize, usize),
    word: Option<((usize, usize), (usize, usize))>,
}

/// An in-progress left-press in view mode or the AI
/// panel (see `crate::textsel`): the press is recorded
/// on the way down, and what it *does* is decided on
/// the way up — a drag past the threshold becomes a
/// text selection and the click never happens, while
/// a plain release performs the click the press would
/// have performed on the way down before selections
/// existed (an outline section toggle, a thinking
/// header toggle). Row *selection* is not deferred:
/// it still lands on the press, exactly as before.
#[derive(Debug, Clone, Copy)]
pub(super) struct PendingPress {
    region: crate::textsel::SelRegion,
    column: u16,
    row: u16,
    /// The outline row index a release-click would act
    /// on (outline presses only).
    outline_idx: Option<usize>,
    /// The press landed on a section header's TITLE
    /// TEXT — past the gutter (the line-number column,
    /// the fold marker and the `|`; see `press_begin`)
    /// — rather than on the gutter itself. The two
    /// zones are the row's two click actions: the
    /// gutter is the fold control (its marker is the
    /// fold glyph), the title text is the section's
    /// name, and a click there selects the section.
    /// Always false for non-section rows.
    on_title_text: bool,
    /// The press is the second half of a double-click:
    /// its release must not re-act (the first click
    /// already did) — the old press-time suppression,
    /// carried to the release.
    suppressed: bool,
    down_at: Instant,
}

impl Model {
    fn edit_block_bounds(&self) -> Option<(usize, usize)> {
        let first = self
            .rows
            .iter()
            .position(|r| matches!(r.kind, RowKind::Edit { .. }))?;
        let last = self
            .rows
            .iter()
            .rposition(|r| matches!(r.kind, RowKind::Edit { .. }))?;
        Some((first, last))
    }

    /// Map a model row index + a column within that row to
    /// a buffer position (item 3), or `None` when the row
    /// is not the edit block's. A row index past the last
    /// model row (blank viewport space below the content)
    /// maps to the buffer's end position. With
    /// `clamp_to_block` (drags), a row outside the block
    /// clamps to the nearest block row instead of being
    /// ignored — a drag that strays over the surrounding
    /// outline rows still extends to the block's edge.
    fn edit_position_at(
        &self,
        row_idx: usize,
        col: usize,
        clamp_to_block: bool,
    ) -> Option<(usize, usize)> {
        let edit = self.edit.as_ref()?;
        let (first, last) = self.edit_block_bounds()?;
        if row_idx >= self.rows.len() {
            return Some(edit.buffer_end());
        }
        let idx = if matches!(self.rows[row_idx].kind, RowKind::Edit { .. }) {
            row_idx
        } else if clamp_to_block {
            if row_idx < first {
                first
            } else {
                last
            }
        } else {
            return None;
        };
        let width = model::gutter_width(self.lines.len(), edit.delta());
        Some(edit.position_at_display(width, idx - first, col))
    }

    /// Edit-mode left press (item 3): place the cursor in
    /// the buffer — or, on a second press on the same cell
    /// within ~350 ms, select the run under the pointer.
    /// Presses on the file header, the status line, rows
    /// outside the edit block, or anywhere outside the
    /// viewport are ignored; a press in blank space below
    /// the last model row lands on the buffer's end. While
    /// a confirmation is pending (discard / reload), the
    /// mouse is ignored entirely, exactly as the keyboard
    /// is swallowed by the prompt.
    pub(super) fn handle_edit_mouse_down(&mut self, m: MouseEvent) {
        if self.edit.as_ref().is_some_and(|e| e.pending.is_some()) {
            self.edit_drag = None;
            return;
        }
        let (content_x, content_y) = self.content_origin();
        if m.column < content_x || m.column >= content_x + self.content_width() {
            return;
        }
        let content_h = self.content_height();
        if m.row < content_y || m.row >= content_y + content_h as u16 {
            return; // above the content, or on the footer/border rows
        }
        let row_idx = self.first_rendered_index() + (m.row - content_y) as usize;
        let col = (m.column - content_x) as usize;
        let Some(pos) = self.edit_position_at(row_idx, col, false) else {
            self.edit_drag = None;
            return;
        };
        // Double-click: a second press on the same cell
        // within the window selects the run there.
        let now = Instant::now();
        if let Some((t, c, r)) = self.last_edit_click {
            if c == m.column && r == m.row && now.duration_since(t) < Duration::from_millis(350) {
                self.last_edit_click = None;
                let range = self.edit.as_mut().and_then(|e| e.select_run_at(pos));
                self.edit_drag = Some(EditDrag {
                    anchor: range.map_or(pos, |(start, _)| start),
                    word: range,
                });
                self.rebuild();
                return;
            }
        }
        self.last_edit_click = Some((now, m.column, m.row));
        if let Some(edit) = &mut self.edit {
            edit.mouse_place(pos);
        }
        self.edit_drag = Some(EditDrag {
            anchor: pos,
            word: None,
        });
        self.rebuild();
    }

    /// Edit-mode drag (item 3): the selection's active end
    /// follows the pointer, anchored at the press position
    /// (or extending word-wise from a double-click's run).
    /// Edge auto-scroll is event-driven and deliberately
    /// simple: a drag event reported above the viewport
    /// scrolls up one display row and targets the first
    /// visible row; one reported below the viewport
    /// (including over the status line) scrolls down one
    /// row and targets the last visible row. There is no
    /// timer — a pointer held still at the edge does not
    /// keep scrolling.
    pub(super) fn handle_edit_mouse_drag(&mut self, m: MouseEvent) {
        let Some(drag) = self.edit_drag else {
            return;
        };
        if self.edit.as_ref().is_some_and(|e| e.pending.is_some()) {
            return;
        }
        let (content_x, content_y) = self.content_origin();
        let content_h = self.content_height();
        let col = m.column.saturating_sub(content_x) as usize;
        let row_idx = if m.row < content_y {
            self.scroll_by(-1);
            self.first_rendered_index()
        } else if m.row >= content_y + content_h as u16 {
            self.scroll_by(1);
            self.first_rendered_index() + content_h - 1
        } else {
            self.first_rendered_index() + (m.row - content_y) as usize
        };
        let Some(pos) = self.edit_position_at(row_idx, col, true) else {
            return;
        };
        match drag.word {
            // Extending a double-click's run: word-wise —
            // the active end jumps to the run boundary on
            // the pointer's side, the run's other edge
            // becomes the fixed end; back inside the run,
            // the original selection is restored.
            Some((start, end)) => {
                let target = self.edit.as_ref().and_then(|e| e.run_range_at(pos));
                if pos < start {
                    let to = target.map_or(pos, |(s, _)| s);
                    if let Some(edit) = &mut self.edit {
                        edit.mouse_extend(end, to);
                    }
                } else if pos > end {
                    let to = target.map_or(pos, |(_, e)| e);
                    if let Some(edit) = &mut self.edit {
                        edit.mouse_extend(start, to);
                    }
                } else if let Some(edit) = &mut self.edit {
                    edit.mouse_extend(start, end);
                }
            }
            None => {
                if let Some(edit) = &mut self.edit {
                    edit.mouse_extend(drag.anchor, pos);
                }
            }
        }
        self.rebuild();
    }

    /// Forget any selection — a rendered-text
    /// selection and a title click's section
    /// selection alike (and the text extracted for
    /// it). Clicking elsewhere, scrolling, a
    /// keypress, or a mode/view switch all land
    /// here — the selection is a transient reading
    /// aid, not a state the viewer keeps.
    pub(super) fn clear_selection(&mut self) {
        self.selection = None;
        self.selection_section = None;
        self.selection_text.clear();
    }

    /// The section selection as a rendered-text
    /// selection over the section's VISIBLE span —
    /// its header row through the last rendered row
    /// that belongs to it (its own body rows and
    /// every descendant row, in row order) — for the
    /// draw: painted and text-extracted by exactly
    /// the machinery a drag selection uses, so the
    /// highlight and the Ctrl+C copy are the same
    /// REVERSED language. `first` is the first
    /// rendered row index and `rect` the outline's
    /// content rect; the span is clamped to the
    /// viewport (a section taller than the screen
    /// paints its visible part — its TARGET is the
    /// full range regardless; see
    /// `selection_target`). `None` when no section
    /// is selected or its header is not on screen.
    pub(super) fn section_text_selection(
        &self,
        first: usize,
        rect: Rect,
    ) -> Option<crate::textsel::TextSelection> {
        let head = self.selection_section.as_ref()?;
        let header = self.rows.iter().position(|r| {
            matches!(&r.kind, RowKind::Section { head: h, .. } if h == head)
        })?;
        if header < first || rect.width == 0 || rect.height == 0 {
            return None;
        }
        let mut last = header;
        for (i, row) in self.rows.iter().enumerate().skip(header + 1) {
            let belongs = match &row.kind {
                RowKind::Body { owner, .. } => {
                    owner.len() >= head.len() && owner[..head.len()] == head[..]
                }
                RowKind::Section { head: h, .. } => {
                    h.len() > head.len() && h[..head.len()] == head[..]
                }
                _ => false,
            };
            if !belongs {
                break;
            }
            last = i;
        }
        let bottom = first + rect.height as usize;
        if header >= bottom {
            return None;
        }
        let last = last.min(bottom - 1);
        Some(crate::textsel::TextSelection {
            region: crate::textsel::SelRegion::Outline,
            anchor: (rect.x, rect.y + (header - first) as u16),
            end: (
                rect.x + rect.width - 1,
                rect.y + (last - first) as u16,
            ),
        })
    }

    /// The screen rect a selection region is clamped
    /// to: the outline's content rect, or the AI
    /// panel's outer rect from the last draw.
    pub(super) fn selection_region_rect(
        &self,
        region: crate::textsel::SelRegion,
    ) -> Option<Rect> {
        match region {
            crate::textsel::SelRegion::Outline => {
                let (x, y) = self.content_origin();
                Some(Rect::new(
                    x,
                    y,
                    self.content_width(),
                    self.content_height() as u16,
                ))
            }
            crate::textsel::SelRegion::Panel => self.ai.outer_rect,
        }
    }

    /// Clamp a pointer position into a region's rect.
    fn clamp_to_region(
        &self,
        region: crate::textsel::SelRegion,
        column: u16,
        row: u16,
    ) -> (u16, u16) {
        let Some(r) = self.selection_region_rect(region) else {
            return (column, row);
        };
        if r.width == 0 || r.height == 0 {
            return (column, row);
        }
        (
            column.clamp(r.x, r.x + r.width - 1),
            row.clamp(r.y, r.y + r.height - 1),
        )
    }

    /// A left-press in view mode or the AI panel:
    /// record it as a `PendingPress` when it lands in a
    /// selectable region (the outline content, or the
    /// open panel). Returns true when the press was
    /// recorded (and so consumed). A press anywhere
    /// else falls through to the ordinary dispatch —
    /// and, like any click elsewhere, clears an
    /// existing selection (the caller does that).
    pub(super) fn press_begin(&mut self, column: u16, row: u16) -> bool {
        use crate::textsel::SelRegion;
        if self.search.bar_open {
            // The find bar owns the mouse while it is
            // open, exactly as before selections existed.
            return false;
        }
        if self.ai.open {
            if let Some(r) = self.ai.outer_rect {
                if column >= r.x
                    && column < r.x + r.width
                    && row >= r.y
                    && row < r.y + r.height
                {
                    self.press = Some(PendingPress {
                        region: SelRegion::Panel,
                        column,
                        row,
                        outline_idx: None,
                        on_title_text: false,
                        suppressed: false,
                        down_at: Instant::now(),
                    });
                    self.clear_selection();
                    return true;
                }
            }
        }
        let (ox, oy) = self.content_origin();
        let ow = self.content_width();
        let oh = self.content_height() as u16;
        if column < ox || column >= ox + ow || row < oy || row >= oy + oh {
            return false;
        }
        let idx = self.first_rendered_index() + (row - oy) as usize;
        if idx >= self.rows.len()
            || matches!(self.rows[idx].kind, RowKind::FileHeader)
        {
            return false;
        }
        // The double-click bookkeeping, as the old
        // press-time handler ran it: a second press on
        // the same row within 350 ms belongs to the
        // same click, and its release must not re-act.
        let now = Instant::now();
        let mut suppressed = false;
        if let Some((t, r)) = self.last_click {
            if r == idx && now.duration_since(t) < Duration::from_millis(350) {
                suppressed = true;
                self.last_click = None;
            }
        }
        // Which click zone of a section header the
        // press landed in: the header text is
        // `{number:>width} {marker} | {title…}`, so
        // the gutter spans columns `0..=width + 3`
        // (number, space, marker, space, `|`) and the
        // title text begins after it. Only section
        // rows have zones at all.
        let on_title_text =
            if matches!(self.rows[idx].kind, RowKind::Section { .. }) {
                let width = model::gutter_width(self.lines.len(), 0);
                (column - ox) as usize > width + 3
            } else {
                false
            };
        // Row selection still lands on the press,
        // exactly as before; only the section toggle is
        // deferred to the release, so a drag can
        // supersede the click entirely.
        self.selected = idx;
        self.press = Some(PendingPress {
            region: SelRegion::Outline,
            column,
            row,
            outline_idx: Some(idx),
            on_title_text,
            suppressed,
            down_at: now,
        });
        self.clear_selection();
        true
    }

    /// A left-drag: once the pointer crosses the drag
    /// threshold from the recorded press, the press
    /// becomes a text selection and its click is
    /// forgotten. Consumed whenever a press is live.
    pub(super) fn press_drag(&mut self, column: u16, row: u16) -> bool {
        let Some(p) = self.press else {
            return false;
        };
        let at = self.clamp_to_region(p.region, column, row);
        if let Some(sel) = &mut self.selection {
            sel.end = at;
            if p.region == crate::textsel::SelRegion::Outline {
                // The open panel's target follows the
                // selection as it grows (see
                // `ai_follow_selection`).
                self.ai_follow_selection();
            }
            return true;
        }
        if !crate::textsel::drag_crossed((p.column, p.row), at) {
            return true; // still just a press, so far
        }
        self.selection = Some(crate::textsel::TextSelection {
            region: p.region,
            anchor: (p.column, p.row),
            end: at,
        });
        if p.region == crate::textsel::SelRegion::Outline {
            self.ai_follow_selection();
        }
        true
    }

    /// A left-release: finalise a drag selection (it
    /// stays, for Ctrl+C), or perform the deferred
    /// click the press recorded. Consumed whenever a
    /// press was live.
    pub(super) fn press_end(&mut self, column: u16, row: u16) -> bool {
        let Some(p) = self.press.take() else {
            return false;
        };
        if self.selection.is_some_and(|s| s.region == p.region) {
            let at = self.clamp_to_region(p.region, column, row);
            if let Some(sel) = &mut self.selection {
                sel.end = at;
            }
            if p.region == crate::textsel::SelRegion::Outline {
                self.ai_follow_selection();
            }
            return true;
        }
        match p.region {
            crate::textsel::SelRegion::Outline => {
                if let Some(idx) = p.outline_idx {
                    if !self.ai.open && !p.suppressed {
                        self.last_click = Some((p.down_at, idx));
                    }
                    if let Some(RowKind::Section { head, .. }) =
                        self.rows.get(idx).map(|r| &r.kind)
                    {
                        let head = head.clone();
                        if p.on_title_text {
                            // The title text is the
                            // section's name: clicking
                            // it SELECTS the section
                            // (see `selection_section`)
                            // — with the panel open or
                            // closed, and never as a
                            // fold toggle.
                            self.selection_section = Some(head);
                        } else if !self.ai.open && !p.suppressed {
                            // The gutter — the fold
                            // marker's zone — keeps the
                            // click's original action,
                            // the fold toggle. While
                            // the AI panel is open it
                            // owns the clicks: an
                            // outline press there only
                            // ever served a possible
                            // drag (or, on the title
                            // text, the selection
                            // above).
                            self.toggle(&head);
                            self.ensure_selected_visible();
                        }
                    }
                }
                // The gesture has settled the outline
                // selection — a drag finalised above, a
                // title click's section selection, or a
                // plain click that cleared it at the
                // press: the open panel's target follows
                // (see `ai_follow_selection`).
                self.ai_follow_selection();
            }
            crate::textsel::SelRegion::Panel => {
                self.panel_click_release(column, row)
            }
        }
        true
    }

    /// A plain click released inside the AI panel: a
    /// click on the title row is the provider/model
    /// chip — it toggles the switcher dropdown; a click
    /// on a thinking header toggles that block. While
    /// the switcher dropdown is open, a click on a
    /// rendered row acts as Enter on that row; while
    /// the provider form is open, a click on a field
    /// row focuses or triggers it (A6g completion
    /// follow-up 3 — the hits were recorded at render
    /// time, the same pattern as the thinking hits).
    /// The credential form takes precedence over both
    /// and treats clicks as inert (its single key
    /// field needs no mouse). Only plain clicks land
    /// here at all: a drag became a text selection in
    /// `press_end` and never reaches this dispatch.
    fn panel_click_release(&mut self, column: u16, row: u16) {
        if self.ai.outer_rect.is_some_and(|r| row == r.y) {
            // The chip is two segments (follow-up 4):
            // the model segment opens the model
            // dropdown, anywhere else on the title
            // row opens the provider dropdown.
            if self
                .ai
                .chip_model_span
                .is_some_and(|(start, end)| column >= start && column < end)
            {
                self.ai_toggle_model_dropdown();
            } else {
                self.ai_toggle_dropdown();
            }
            return;
        }
        if self.ai.credential_form.is_some() {
            return;
        }
        if self.ai.model_entry.is_some() {
            return;
        }
        if self.ai.form.is_some() {
            if let Some(&(_, field)) = self
                .ai
                .form_hits
                .iter()
                .find(|(rw, _)| *rw == row)
            {
                self.ai_form_click(field, column);
            }
            return;
        }
        if self.ai.dropdown.is_some() {
            if let Some(&(_, item)) = self
                .ai
                .dropdown_hits
                .iter()
                .find(|(rw, _)| *rw == row)
            {
                self.ai_dropdown_click(item);
            }
            return;
        }
        if let Some(&(_, entry)) = self
            .ai
            .thinking_hits
            .iter()
            .find(|(rw, _)| *rw == row)
        {
            self.ai_toggle_thinking(entry);
        }
    }

    /// Ctrl+C with a rendered-text selection: hand the
    /// extracted text to the terminal as OSC 52 (via
    /// `clipboard_payload`, like the edit-mode copy)
    /// and report the count on the status line.
    pub(super) fn copy_rendered_selection(&mut self) {
        if self.selection_text.is_empty() {
            return;
        }
        let n = self.selection_text.chars().count();
        self.clipboard_payload = Some(self.selection_text.clone());
        self.status = Some(format!("copied {n} chars"));
    }
}
