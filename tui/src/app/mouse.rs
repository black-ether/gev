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
//! press on the same line selects that line, and drags extend the buffer selection
//! from an `EditDrag` anchor. The router that feeds
//! events here — `Model::handle_mouse`, which also
//! serves the find bar and the AI panel — stays in
//! `app` beside `handle_key`; only the state
//! machines it dispatches to live here.

use std::time::{Duration, Instant};

use crossterm::event::{KeyModifiers, MouseEvent};
use ratatui::layout::Rect;

use crate::model::{self, RowKind};

use super::Model;

/// Fixed drag anchor, plus the whole line selected by a double-click.
#[derive(Debug, Clone, Copy)]
pub(super) struct EditDrag {
    anchor: (usize, usize),
    line: Option<((usize, usize), (usize, usize))>,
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
    fold_gutter: bool,
    double_click: bool,
    range_anchor: Option<usize>,
    down_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ViewSelection {
    Rows { anchor: usize, end: usize },
    All,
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
    /// the buffer — or, on a second press on the same line
    /// within 350 ms, select the whole line.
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
        let now = Instant::now();
        if self.last_edit_click.is_some_and(|(time, line)| {
            line == pos.0 && now.duration_since(time) < Duration::from_millis(350)
        }) {
            self.last_edit_click = None;
            if let Some(edit) = &mut self.edit {
                let (start, end) = edit.line_range_at(pos.0);
                edit.mouse_extend(start, end);
                self.edit_drag = Some(EditDrag {
                    anchor: start,
                    line: Some((start, end)),
                });
            }
            self.rebuild();
            return;
        }
        self.last_edit_click = Some((now, pos.0));
        if let Some(edit) = &mut self.edit {
            edit.mouse_place(pos);
        }
        self.edit_drag = Some(EditDrag {
            anchor: pos,
            line: None,
        });
        self.rebuild();
    }

    /// Edit-mode drag (item 3): the selection's active end
    /// follows the pointer, anchored at the press position
    /// (or extending by whole lines after a double-click).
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
        if let Some(edit) = &mut self.edit {
            match drag.line {
                Some((start, end)) => {
                    let (target_start, target_end) = edit.line_range_at(pos.0);
                    if target_start < start {
                        edit.mouse_extend(end, target_start);
                    } else {
                        edit.mouse_extend(start, target_end);
                    }
                }
                None => edit.mouse_extend(drag.anchor, pos),
            }
        }
        self.rebuild();
    }

    pub(super) fn clear_selection(&mut self) {
        self.selection = None;
        self.view_selection = None;
        self.selection_text.clear();
    }

    pub(super) fn view_selection_anchor(&self) -> usize {
        match self.view_selection {
            Some(ViewSelection::Rows { anchor, .. }) => anchor,
            _ => self.selected,
        }
    }

    pub(super) fn select_view_rows(&mut self, anchor: usize, end: usize) {
        self.clear_selection();
        self.view_selection = Some(ViewSelection::Rows { anchor, end });
    }

    pub(super) fn extend_view_selection(&mut self, down: bool) {
        if matches!(self.rows[self.selected].kind, RowKind::Section { .. }) {
            let is_section = |row: &model::Row| matches!(row.kind, RowKind::Section { .. });
            let target = if down {
                self.rows[self.selected + 1..]
                    .iter()
                    .position(is_section)
                    .map(|offset| self.selected + 1 + offset)
            } else {
                self.rows[..self.selected].iter().rposition(is_section)
            };
            if let Some(target) = target {
                self.selected = target;
                self.ensure_selected_visible();
                return;
            }
        }
        self.move_selection(if down { 1 } else { -1 });
    }

    fn view_row_range(&self, row: &model::Row) -> Option<(usize, usize)> {
        match &row.kind {
            RowKind::Section { head, .. } => {
                let section = model::section_at(self.active_sections(), head);
                Some((section.start_line, section.end_line.max(section.start_line)))
            }
            RowKind::Body { line_no, .. } | RowKind::RootLine { line_no } => {
                Some((*line_no, *line_no))
            }
            _ => None,
        }
    }

    pub(super) fn view_selection_range(&self) -> Option<(usize, usize)> {
        match self.view_selection? {
            ViewSelection::All => (!self.lines.is_empty()).then_some((1, self.lines.len())),
            ViewSelection::Rows { anchor, end } => self
                .rows
                .get(anchor.min(end)..=anchor.max(end))?
                .iter()
                .filter_map(|row| self.view_row_range(row))
                .reduce(|(a, b), (c, d)| (a.min(c), b.max(d))),
        }
    }

    /// Convert the visible portion of a structural selection to screen cells.
    pub(super) fn section_text_selection(
        &self,
        first: usize,
        rect: Rect,
    ) -> Option<crate::textsel::TextSelection> {
        if rect.width == 0 || rect.height == 0 {
            return None;
        }
        let (start, end) = match self.view_selection? {
            ViewSelection::All => (1, self.rows.len().checked_sub(1)?),
            ViewSelection::Rows { anchor, end } => {
                let mut last = anchor.max(end);
                let (_, source_end) = self.view_selection_range()?;
                while self.rows.get(last + 1).is_some_and(|row| {
                    self.view_row_range(row).is_some_and(|(line, _)| line <= source_end)
                }) {
                    last += 1;
                }
                (anchor.min(end).max(1), last)
            }
        };
        let start = start.max(first);
        let end = end.min(first + rect.height as usize - 1);
        if start > end {
            return None;
        }
        Some(crate::textsel::TextSelection {
            region: crate::textsel::SelRegion::Outline,
            anchor: (rect.x, rect.y + (start - first) as u16),
            end: (rect.x + rect.width - 1, rect.y + (end - first) as u16),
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
    pub(super) fn press_begin(&mut self, event: MouseEvent) -> bool {
        let MouseEvent { column, row, modifiers, .. } = event;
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
                        fold_gutter: false,
                        double_click: false,
                        range_anchor: None,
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
        let now = Instant::now();
        let range_anchor = modifiers.contains(KeyModifiers::SHIFT)
            .then(|| self.view_selection_anchor());
        let fold_gutter = matches!(self.rows[idx].kind, RowKind::Section { .. })
            && (column - ox) as usize <= model::gutter_width(self.lines.len(), 0) + 3;
        let double_click = range_anchor.is_none()
            && self.last_click.is_some_and(|(time, index, gutter)| {
                index == idx && gutter == fold_gutter
                    && now.duration_since(time) < Duration::from_millis(350)
            });
        self.last_click = None;
        self.selected = idx;
        self.press = Some(PendingPress {
            region: SelRegion::Outline,
            column,
            row,
            outline_idx: Some(idx),
            fold_gutter,
            double_click,
            range_anchor,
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
                    if let Some(anchor) = p.range_anchor {
                        self.select_view_rows(anchor, idx);
                    } else if p.double_click {
                        if !p.fold_gutter {
                            self.select_view_rows(idx, idx);
                        }
                    } else {
                        self.last_click = Some((p.down_at, idx, p.fold_gutter));
                        if p.fold_gutter && !self.ai.open {
                            if let RowKind::Section { head, .. } = &self.rows[idx].kind {
                                self.toggle(&head.clone());
                                self.ensure_selected_visible();
                            }
                        }
                    }
                }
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
        if self.chrome_bar_enabled && self.ai.outer_rect.is_some_and(|r| row == r.y) {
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
        if self.view_selection == Some(ViewSelection::All) {
            self.selection_text = self.lines.join("\n");
        }
        if self.selection_text.is_empty() {
            return;
        }
        let n = self.selection_text.chars().count();
        self.clipboard_payload = Some(self.selection_text.clone());
        self.status = Some(format!("copied {n} chars"));
    }
}
