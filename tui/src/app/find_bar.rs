//! The find bar: the app-level search layer over
//! the matching engine in `crate::find`.
//!
//! Two scopes: the whole file in view mode, the edit
//! buffer in edit mode. This module owns the bar
//! itself (opening, closing, its keys, its layout and
//! button hit regions), the match computation for
//! both scopes and the cycling/jumping between
//! matches, and the recomputes that keep the scopes
//! honest as the buffer, the file and the view
//! change around a live search. The routers that
//! feed events here — `Model::handle_key` and
//! `Model::handle_mouse`, which also serve editing,
//! the AI panel and navigation — stay in `app`;
//! only the bar layer they dispatch to lives here.

use std::collections::HashMap;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::model::{self, Node, Path, RowKind};

use super::Model;

/// A clickable button in the find bar (see
/// `Model::bar_layout`): ▲ previous match, ▼ next match,
/// ✕ close-and-clear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BarButton {
    Prev,
    Next,
    Close,
}

/// The find bar rendered for one width: the line to draw,
/// the query cursor's cell column (when it fits), and the
/// buttons' hit regions as bar-local cell ranges.
pub(super) struct BarLayout {
    pub(super) line: Line<'static>,
    pub(super) cursor_col: Option<usize>,
    pub(super) hits: Vec<(BarButton, usize, usize)>,
}

impl Model {

    /// The find half of the debounced refresh: buffer
    /// edits leave the edit-scope matches stale (marked
    /// in `rebuild`); once the same 125 ms debounce has
    /// elapsed, recompute them against the live buffer.
    /// The current match is clamped to the same position
    /// when it survives — the cursor and selection are
    /// NOT moved (the user may be mid-edit elsewhere in
    /// the buffer; the next cycle keypress re-selects).
    pub(super) fn refresh_find_if_due(&mut self) {
        let due = self
            .search
            .edit_stale_since
            .is_some_and(|t| t.elapsed() >= crate::edit::REHIGHLIGHT_DEBOUNCE);
        if !due {
            return;
        }
        self.search.edit_stale_since = None;
        if self.edit.is_none() || self.search.query.is_empty() {
            self.search.edit_matches.clear();
            self.search.edit_current = None;
            return;
        }
        let old = self
            .search
            .edit_current
            .and_then(|i| self.search.edit_matches.get(i).copied());
        self.search.edit_matches = self.compute_edit_matches();
        self.search.edit_current = crate::find::clamp_current(&self.search.edit_matches, old);
        if let Some(edit) = &self.edit {
            self.search.edit_version = edit.version;
        }
        self.rebuild();
    }

    // ------------------------------------------------
    // Find (see `crate::find` for the matching engine).
    // Two scopes: the whole file in view mode, the edit
    // buffer in edit mode. The search bar owns the keys
    // while it is open; in view mode `n`/`N` keep cycling
    // after it closes with Esc (the ✕ button is the only
    // close that clears the search).
    // ------------------------------------------------

    /// Mark the edit-scope matches stale when the buffer
    /// has moved past the version they were computed
    /// from; `refresh_find_if_due` recomputes them on
    /// the re-highlight debounce.
    pub(super) fn note_find_staleness(&mut self) {
        if self.search.query.is_empty() {
            return;
        }
        if let Some(edit) = &self.edit {
            if edit.version != self.search.edit_version
                && self.search.edit_stale_since.is_none()
            {
                self.search.edit_stale_since = Some(Instant::now());
            }
        }
    }

    /// The edit-scope overlay for `EditState::render_block`:
    /// one (start, end, is-current) list per buffer line.
    pub(super) fn edit_search_lines(&self) -> Vec<Vec<(usize, usize, bool)>> {
        let Some(edit) = &self.edit else {
            return Vec::new();
        };
        let mut out: Vec<Vec<(usize, usize, bool)>> =
            (0..edit.lines.len()).map(|_| Vec::new()).collect();
        for (i, m) in self.search.edit_matches.iter().enumerate() {
            if let Some(slot) = out.get_mut(m.line) {
                slot.push((m.start, m.end, Some(i) == self.search.edit_current));
            }
        }
        out
    }

    /// The view-scope overlay map (1-based line → raw
    /// ranges), or None when there is nothing to overlay:
    /// no query, or an edit session is up (the buffer
    /// scope owns highlighting then).
    pub(super) fn view_search_map(&self) -> Option<HashMap<usize, Vec<(usize, usize, bool)>>> {
        if self.edit.is_some() || self.search.query.is_empty() {
            return None;
        }
        let mut map: HashMap<usize, Vec<(usize, usize, bool)>> = HashMap::new();
        for (i, m) in self.search.matches.iter().enumerate() {
            map.entry(m.line + 1)
                .or_default()
                .push((m.start, m.end, Some(i) == self.search.current));
        }
        Some(map)
    }

    /// The compact reveal exception: in compact mode the
    /// current match's line renders despite compact when
    /// it is a root gap line (no top-level section of the
    /// active tree covers it).
    pub(super) fn compact_reveal_line(&self) -> Option<usize> {
        if !self.compact || self.edit.is_some() {
            return None;
        }
        let cur = self.search.current?;
        let line_no = self.search.matches.get(cur)?.line + 1;
        let covered = self.active_nodes().iter().any(|node| {
            let s = model::section_at(self.active_sections(), &node.head);
            s.start_line <= line_no && line_no <= s.end_line
        });
        if covered {
            None
        } else {
            Some(line_no)
        }
    }

    pub(super) fn compute_view_matches(&self) -> Vec<crate::find::Match> {
        let texts: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        crate::find::find_all(&texts, &self.search.query)
    }

    fn compute_edit_matches(&self) -> Vec<crate::find::Match> {
        let Some(edit) = &self.edit else {
            return Vec::new();
        };
        let texts: Vec<&str> = edit.lines.iter().map(|l| l.text.as_str()).collect();
        crate::find::find_all(&texts, &self.search.query)
    }

    /// Recompute the view scope; the current match
    /// becomes the first at or after `anchor`.
    pub(super) fn recompute_view_matches(&mut self, anchor: (usize, usize)) {
        self.search.matches = self.compute_view_matches();
        self.search.current =
            crate::find::at_or_after(&self.search.matches, anchor.0, anchor.1);
    }

    /// Recompute the edit scope (and stamp the buffer
    /// version it was computed from).
    fn recompute_edit_matches(&mut self, anchor: (usize, usize)) {
        self.search.edit_matches = self.compute_edit_matches();
        self.search.edit_current =
            crate::find::at_or_after(&self.search.edit_matches, anchor.0, anchor.1);
        if let Some(edit) = &self.edit {
            self.search.edit_version = edit.version;
        }
        self.search.edit_stale_since = None;
    }

    /// The chain of section paths (outermost first) of
    /// the active tree containing `line_no` — the match's
    /// owner chain. Empty for a root gap line.
    fn containing_chain(&self, line_no: usize) -> Vec<Path> {
        let sections = self.active_sections();
        let mut chain = Vec::new();
        let mut level: &[Node] = self.active_nodes();
        loop {
            let Some(node) = level.iter().find(|n| {
                let s = model::section_at(sections, &n.head);
                s.start_line <= line_no && line_no <= s.end_line
            }) else {
                break;
            };
            chain.push(node.head.clone());
            level = &node.children;
        }
        chain
    }

    /// Jump to view-scope match `idx`: expand its whole
    /// owner chain (ancestors AND the containing section
    /// itself), rebuild, land the selection on the
    /// match's line — its body/root row when one renders,
    /// else the containing section's header row — and
    /// scroll it into view.
    pub(super) fn goto_match(&mut self, idx: usize) {
        let Some(m) = self.search.matches.get(idx).copied() else {
            return;
        };
        self.search.current = Some(idx);
        let line_no = m.line + 1;
        let chain = self.containing_chain(line_no);
        for head in &chain {
            self.expanded.insert(head.clone());
        }
        self.rebuild();
        let on_line = self.rows.iter().position(|r| match &r.kind {
            RowKind::Body { line_no: n, .. } | RowKind::RootLine { line_no: n } => {
                *n == line_no
            }
            _ => false,
        });
        let target = on_line.or_else(|| {
            chain.last().and_then(|head| {
                self.rows.iter().position(|r| {
                    matches!(&r.kind, RowKind::Section { head: h, .. } if h == head)
                })
            })
        });
        if let Some(i) = target {
            self.selected = i;
        }
        self.ensure_selected_visible();
    }

    /// Move the edit cursor onto edit-scope match `idx`
    /// and select the matched span, so typing replaces
    /// it (the editor's ordinary selection machinery).
    fn select_edit_match(&mut self, idx: usize) {
        let Some(m) = self.search.edit_matches.get(idx).copied() else {
            return;
        };
        self.search.edit_current = Some(idx);
        if let Some(edit) = &mut self.edit {
            edit.mouse_extend((m.line, m.start), (m.line, m.end));
        }
    }

    /// Cycle the active scope by `dir` (+1 / −1),
    /// wrapping around. With the bar closed in view mode
    /// each jump announces `find: k/N` on the status line
    /// (the house style); with no matches it announces
    /// `find: no matches` instead.
    pub(super) fn cycle_match(&mut self, dir: isize) {
        if self.search.query.is_empty() {
            return;
        }
        if self.edit.is_some() {
            let n = self.search.edit_matches.len();
            if n == 0 {
                return;
            }
            let next = match self.search.edit_current {
                Some(c) => (c as isize + dir).rem_euclid(n as isize) as usize,
                None => {
                    if dir > 0 {
                        0
                    } else {
                        n - 1
                    }
                }
            };
            self.select_edit_match(next);
            self.rebuild();
            self.ensure_selected_visible();
            return;
        }
        let n = self.search.matches.len();
        if n == 0 {
            if !self.search.bar_open {
                self.status = Some("find: no matches".to_string());
            }
            return;
        }
        let next = match self.search.current {
            Some(c) => (c as isize + dir).rem_euclid(n as isize) as usize,
            None => {
                if dir > 0 {
                    0
                } else {
                    n - 1
                }
            }
        };
        self.goto_match(next);
        if !self.search.bar_open {
            self.status = Some(format!("find: {}", self.search.counter(false)));
        }
    }

    /// Open the search bar. The anchor is the current
    /// match when a search is already live (continuity),
    /// else the position the bar opens from (the selected
    /// row's line in view mode, the edit cursor in edit
    /// mode); a live query recomputes from the anchor and
    /// jumps, exactly as if it had just been typed.
    pub(super) fn open_find_bar(&mut self) {
        self.edit_drag = None;
        if self.edit.is_some() {
            self.search.anchor = self
                .search
                .edit_current
                .and_then(|i| self.search.edit_matches.get(i).copied())
                .map(|m| (m.line, m.start))
                .unwrap_or_else(|| {
                    self.edit
                        .as_ref()
                        .map_or((0, 0), |e| (e.cursor_line, e.cursor_col))
                });
            if !self.search.query.is_empty() {
                let anchor = self.search.anchor;
                self.recompute_edit_matches(anchor);
                if let Some(cur) = self.search.edit_current {
                    self.select_edit_match(cur);
                }
            }
        } else {
            self.search.anchor = self
                .search
                .current
                .and_then(|i| self.search.matches.get(i).copied())
                .map(|m| (m.line, m.start))
                .unwrap_or_else(|| (self.selected_line().saturating_sub(1), 0));
            if !self.search.query.is_empty() {
                let anchor = self.search.anchor;
                self.recompute_view_matches(anchor);
                if let Some(cur) = self.search.current {
                    self.goto_match(cur);
                }
            }
        }
        self.search.bar_open = true;
        self.search.bar_cursor = self.search.query.chars().count();
        self.rebuild();
        self.ensure_selected_visible();
    }

    /// Close the search bar. `clear` is the ✕ button:
    /// the search goes away entirely. A plain close (Esc)
    /// keeps a view-mode search live for `n`/`N` and
    /// announces where it stands; in edit mode the cursor
    /// simply stays on the current match.
    pub(super) fn close_find_bar(&mut self, clear: bool) {
        if clear {
            self.search.clear();
        } else {
            self.search.bar_open = false;
            if self.edit.is_none() && !self.search.query.is_empty() {
                self.status = Some(format!("find: {}", self.search.counter(false)));
            }
        }
        self.rebuild();
        self.ensure_selected_visible();
    }

    /// After the file's lines were re-adopted (a save):
    /// recompute both find scopes against the new state —
    /// the view scope clamped to the old current match's
    /// position, the edit scope (when a fresh buffer
    /// continues the session) re-anchored at its cursor.
    pub(super) fn recompute_search_after_adoption(&mut self) {
        if self.search.query.is_empty() {
            return;
        }
        let old = self
            .search
            .current
            .and_then(|i| self.search.matches.get(i).copied());
        self.search.matches = self.compute_view_matches();
        self.search.current = crate::find::clamp_current(&self.search.matches, old);
        let edit_anchor = self
            .edit
            .as_ref()
            .map(|e| (e.cursor_line, e.cursor_col, e.version));
        match edit_anchor {
            Some((line, col, version)) => {
                self.search.edit_matches = self.compute_edit_matches();
                self.search.edit_current =
                    crate::find::at_or_after(&self.search.edit_matches, line, col);
                self.search.edit_version = version;
            }
            None => {
                self.search.edit_matches.clear();
                self.search.edit_current = None;
            }
        }
        self.search.edit_stale_since = None;
    }

    /// A query edit (typing, deletion, paste): recompute
    /// the active scope from the anchor — the current
    /// match's position when one is live, so editing the
    /// query keeps the reader where they are — and jump
    /// to the first match at or after it.
    pub(super) fn search_query_changed(&mut self) {
        if self.edit.is_some() {
            let anchor = self
                .search
                .edit_current
                .and_then(|i| self.search.edit_matches.get(i).copied())
                .map(|m| (m.line, m.start))
                .unwrap_or(self.search.anchor);
            self.recompute_edit_matches(anchor);
            if let Some(cur) = self.search.edit_current {
                self.select_edit_match(cur);
            }
        } else {
            let anchor = self
                .search
                .current
                .and_then(|i| self.search.matches.get(i).copied())
                .map(|m| (m.line, m.start))
                .unwrap_or(self.search.anchor);
            self.recompute_view_matches(anchor);
            if let Some(cur) = self.search.current {
                self.goto_match(cur);
            }
        }
        self.rebuild();
        self.ensure_selected_visible();
    }

    /// Insert one character into the query at the bar
    /// cursor (char indices throughout, like the editor).
    pub(super) fn bar_insert(&mut self, c: char) {
        let chars: Vec<char> = self.search.query.chars().collect();
        let at = self.search.bar_cursor.min(chars.len());
        let mut next: Vec<char> = chars[..at].to_vec();
        next.push(c);
        next.extend_from_slice(&chars[at..]);
        self.search.query = next.into_iter().collect();
        self.search.bar_cursor = at + 1;
    }

    /// Delete from the query: `dir` −1 is Backspace (the
    /// char before the cursor), +1 is Delete (the char at
    /// it). True when the query changed.
    fn bar_delete(&mut self, dir: isize) -> bool {
        let chars: Vec<char> = self.search.query.chars().collect();
        let cursor = self.search.bar_cursor.min(chars.len());
        let at = if dir < 0 {
            if cursor == 0 {
                return false;
            }
            cursor - 1
        } else {
            if cursor >= chars.len() {
                return false;
            }
            cursor
        };
        let mut next: Vec<char> = chars[..at].to_vec();
        next.extend_from_slice(&chars[at + 1..]);
        self.search.query = next.into_iter().collect();
        self.search.bar_cursor = at;
        true
    }

    /// The bar owns the keys while it is open: printable
    /// characters edit the query, the editing keys move
    /// within it, ↑/↓ and Enter/Shift+Enter cycle, Esc
    /// closes (keeping a view-mode search). Everything
    /// else is inert.
    pub(super) fn handle_bar_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Esc => self.close_find_bar(false),
            KeyCode::Enter => self.cycle_match(if shift { -1 } else { 1 }),
            KeyCode::Down => self.cycle_match(1),
            KeyCode::Up => self.cycle_match(-1),
            KeyCode::Backspace => {
                if self.bar_delete(-1) {
                    self.search_query_changed();
                }
            }
            KeyCode::Delete => {
                if self.bar_delete(1) {
                    self.search_query_changed();
                }
            }
            KeyCode::Left => {
                self.search.bar_cursor = self.search.bar_cursor.saturating_sub(1);
            }
            KeyCode::Right => {
                let n = self.search.query.chars().count();
                self.search.bar_cursor = (self.search.bar_cursor + 1).min(n);
            }
            KeyCode::Home => self.search.bar_cursor = 0,
            KeyCode::End => {
                self.search.bar_cursor = self.search.query.chars().count();
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                self.bar_insert(c);
                self.search_query_changed();
            }
            _ => {}
        }
        false
    }

    /// The search bar's layout at `width` cells: the
    /// `find:` label, the query (windowed around the text
    /// cursor when it overflows, with `…` clips), the
    /// counter, and the ▲ ▼ ✕ buttons. One pure layout
    /// shared by the draw and the mouse hit test, so the
    /// buttons' hit regions are exactly what renders.
    pub(super) fn bar_layout(&self, width: usize) -> BarLayout {
        let ui = self.theme.ui();
        let badge_style = Style::default().fg(Color::Black).bg(ui.accent);
        let label_style = Style::default().fg(ui.accent).add_modifier(Modifier::BOLD);
        let counter = self.search.counter(self.edit.is_some());
        let badges: [(BarButton, &str); 3] = [
            (BarButton::Prev, "▲"),
            (BarButton::Next, "▼"),
            (BarButton::Close, "✕"),
        ];
        let badge_text = |glyph: &str| format!(" {glyph} ");
        let badges_w: usize =
            badges.iter().map(|(_, g)| badge_text(g).width()).sum::<usize>()
                + (badges.len() - 1);
        let counter_part = if counter.is_empty() {
            String::new()
        } else {
            format!("{counter}  ")
        };
        let label = "find: ";
        // One cell always separates the query from what
        // follows it (the counter, or the buttons).
        let avail = width
            .saturating_sub(label.width() + counter_part.width() + badges_w + 1);
        let chars: Vec<char> = self.search.query.chars().collect();
        let widths: Vec<usize> = chars
            .iter()
            .map(|c| UnicodeWidthChar::width(*c).unwrap_or(0))
            .collect();
        let total: usize = widths.iter().sum();
        let cursor = self.search.bar_cursor.min(chars.len());
        let (ws, we) = if total <= avail {
            (0, chars.len())
        } else {
            // Window around the cursor, grown outward;
            // two cells stay reserved for the `…` clips.
            let budget = avail.saturating_sub(2);
            let (mut ws, mut we) = (cursor, cursor);
            let mut used = 0usize;
            loop {
                let mut grew = false;
                if ws > 0 && used + widths[ws - 1] <= budget {
                    ws -= 1;
                    used += widths[ws];
                    grew = true;
                }
                if we < chars.len() && used + widths[we] <= budget {
                    used += widths[we];
                    we += 1;
                    grew = true;
                }
                if !grew {
                    break;
                }
            }
            (ws, we)
        };
        let mut spans: Vec<Span> = Vec::new();
        let mut col = 0usize;
        spans.push(Span::styled(label.to_string(), label_style));
        col += label.width();
        if ws > 0 {
            spans.push(Span::raw("…"));
            col += 1;
        }
        let cursor_col = col + widths[ws..cursor.min(we)].iter().sum::<usize>();
        spans.push(Span::raw(chars[ws..we].iter().collect::<String>()));
        col += widths[ws..we].iter().sum::<usize>();
        if we < chars.len() {
            spans.push(Span::raw("…"));
            col += 1;
        }
        if counter_part.is_empty() {
            spans.push(Span::raw(" "));
            col += 1;
        } else {
            col += counter_part.width();
            spans.push(Span::styled(
                counter_part,
                Style::default().fg(Color::DarkGray),
            ));
        }
        let mut hits = Vec::new();
        for (i, (button, glyph)) in badges.iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw(" "));
                col += 1;
            }
            let text = badge_text(glyph);
            let w = text.width();
            hits.push((*button, col, col + w));
            spans.push(Span::styled(text, badge_style));
            col += w;
        }
        BarLayout {
            line: Line::from(spans),
            cursor_col: (cursor_col < width).then_some(cursor_col),
            hits,
        }
    }

    /// The bar button under a terminal cell, if any (the
    /// bar is the first row inside the frame).
    pub(super) fn bar_button_at(&self, column: u16, row: u16) -> Option<BarButton> {
        if !self.search.bar_open {
            return None;
        }
        let inset = if self.framed() { 1u16 } else { 0 };
        if row != self.area.y + inset {
            return None;
        }
        let width = self.area.width.saturating_sub(inset * 2) as usize;
        let layout = self.bar_layout(width);
        let col = (column as usize).checked_sub((self.area.x + inset) as usize)?;
        layout
            .hits
            .iter()
            .find(|(_, s, e)| col >= *s && col < *e)
            .map(|(b, _, _)| *b)
    }
}
