//! The interactive viewer: an Elm-style model / update / draw
//! loop on ratatui + crossterm.
//!
//! Display: the viewer renders into an inline region of the
//! terminal — no alternate screen, no new window. ratatui 0.30's
//! `Viewport::Inline` fixes its height at construction (there is
//! no public API to change it afterwards), and the plan requires
//! a content-adaptive height, so the region is managed directly
//! with `Viewport::Fixed`: anchored at the cursor row when the
//! program starts, resized as the content grows or shrinks, and
//! left in place on exit (the final frame stays in the
//! scrollback above the shell prompt). The visible behaviour is
//! the plan's inline viewport; only the mechanism differs.

use std::collections::HashSet;
use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::cursor::MoveTo;
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use crossterm::terminal::{self, ClearType};
use crossterm::ExecutableCommand;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{Frame, Terminal, TerminalOptions, Viewport};

use rrg::model::FileOutline;

use crate::model::{self, Node, Path, Row, RowKind};
use crate::outline;

/// The interactive state (the Elm "model").
pub struct Model {
    /// The file's outline (owns the section tree).
    pub outline: FileOutline,
    /// The file's normalized source lines.
    pub lines: Vec<String>,
    /// The display tree over `outline.sections` (empty in the
    /// flat fallback view).
    pub nodes: Vec<Node>,
    /// The header row text: the file path plus any status badges
    /// (fallback / degraded / unknown language / flat view).
    pub header: String,
    /// True when the outline failed verification: the rows are a
    /// flat line list and there is no tree to expand.
    pub flat: bool,
    /// Expanded sections, keyed by chain-head path.
    pub expanded: HashSet<Path>,
    /// The current visible rows (rebuilt whenever fold state
    /// changes — the single source of truth is tree + fold state).
    pub rows: Vec<Row>,
    /// Index of the selected row in `rows`.
    pub selected: usize,
    /// Index of the first row shown in the viewport.
    pub scroll: usize,
    /// The viewport rectangle in terminal coordinates.
    pub area: Rect,
    /// Last known terminal size (columns, rows).
    pub term_size: (u16, u16),
    /// Last left-click (time, row index), for treating a
    /// double-click as a single click (Step 0 has no distinct
    /// double-click action).
    last_click: Option<(Instant, usize)>,
}

impl Model {
    pub fn new(loaded: outline::Loaded) -> Model {
        let outline::Loaded {
            outline,
            lines,
            tree_error,
        } = loaded;
        let header = model::header_line(&outline, tree_error.as_deref());
        let flat = tree_error.is_some();
        let expanded = HashSet::new();
        // A tree that failed verification is never built or
        // rendered: the rows are a flat list of the file's lines.
        let (nodes, rows) = if flat {
            (Vec::new(), model::flat_rows(&header, &lines))
        } else {
            let nodes = model::build_tree(&outline.sections);
            let rows =
                model::visible_rows(&header, &outline.sections, &nodes, &lines, &expanded);
            (nodes, rows)
        };
        let selected = if rows.len() > 1 { 1 } else { 0 };
        Model {
            outline,
            lines,
            nodes,
            header,
            flat,
            expanded,
            rows,
            selected,
            scroll: 0,
            area: Rect::default(),
            term_size: (0, 0),
            last_click: None,
        }
    }

    /// The height cap: at most ~80% of the terminal height.
    fn cap(&self) -> u16 {
        ((self.term_size.1 as u32 * 4 / 5) as u16).max(1)
    }

    /// The viewport height the content currently wants.
    pub fn desired_height(&self) -> u16 {
        (self.rows.len() as u16).min(self.cap()).max(1)
    }

    fn rebuild(&mut self) {
        if self.flat {
            // Flat rows never change (there is no fold state);
            // only the selection/scroll clamps below apply.
            if self.selected >= self.rows.len() {
                self.selected = self.rows.len().saturating_sub(1);
            }
            self.clamp_scroll();
            return;
        }
        self.rows = model::visible_rows(
            &self.header,
            &self.outline.sections,
            &self.nodes,
            &self.lines,
            &self.expanded,
        );
        if self.selected >= self.rows.len() {
            self.selected = self.rows.len().saturating_sub(1);
        }
        self.clamp_scroll();
    }

    fn max_scroll(&self) -> usize {
        self.rows
            .len()
            .saturating_sub(self.area.height.max(1) as usize)
    }

    fn clamp_scroll(&mut self) {
        let max = self.max_scroll();
        if self.scroll > max {
            self.scroll = max;
        }
    }

    fn ensure_selected_visible(&mut self) {
        let h = self.area.height.max(1) as usize;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + h {
            self.scroll = self.selected + 1 - h;
        }
        self.clamp_scroll();
    }

    /// Move the selection by `delta` selectable rows (the file
    /// header row is not selectable).
    fn move_selection(&mut self, delta: isize) {
        if self.rows.len() <= 1 {
            return;
        }
        let mut idx = self.selected as isize;
        let step = delta.signum();
        for _ in 0..delta.abs() {
            let mut next = idx + step;
            while next > 0 && next < self.rows.len() as isize
                && matches!(self.rows[next as usize].kind, RowKind::FileHeader)
            {
                next += step;
            }
            if next < 1 || next >= self.rows.len() as isize {
                break;
            }
            idx = next;
        }
        self.selected = idx as usize;
        self.ensure_selected_visible();
    }

    fn select_first(&mut self) {
        if self.rows.len() > 1 {
            self.selected = 1;
            self.ensure_selected_visible();
        }
    }

    fn select_last(&mut self) {
        if !self.rows.is_empty() {
            self.selected = self.rows.len() - 1;
            self.ensure_selected_visible();
        }
    }

    fn page(&mut self, dir: isize) {
        let h = self.area.height.max(1) as isize;
        self.move_selection(dir * h);
    }

    fn toggle(&mut self, head: &Path) {
        if !self.expanded.remove(head) {
            self.expanded.insert(head.clone());
        }
        self.rebuild();
    }

    fn expand_selected(&mut self) {
        if let RowKind::Section { head, .. } = &self.rows[self.selected].kind {
            let head = head.clone();
            if self.expanded.insert(head) {
                self.rebuild();
            }
        }
    }

    fn collapse_selected(&mut self) {
        match &self.rows[self.selected].kind {
            RowKind::Section { head, depth } => {
                let head = head.clone();
                let depth = *depth;
                if self.expanded.remove(&head) {
                    self.rebuild();
                    return;
                }
                // Already collapsed: collapse the nearest expanded
                // ancestor and select its header row.
                if depth > 1 {
                    for i in (0..self.selected).rev() {
                        if let RowKind::Section {
                            head: h,
                            depth: d,
                        } = &self.rows[i].kind
                        {
                            if *d < depth {
                                let h = h.clone();
                                if self.expanded.remove(&h) {
                                    self.rebuild();
                                    self.selected = i;
                                    self.ensure_selected_visible();
                                }
                                return;
                            }
                        }
                    }
                }
            }
            RowKind::Body { owner, .. } => {
                // Collapse the owning section and select its
                // header row.
                let owner = owner.clone();
                if self.expanded.remove(&owner) {
                    self.rebuild();
                    if let Some(i) = self.rows.iter().position(
                        |r| matches!(&r.kind, RowKind::Section { head, .. } if *head == owner),
                    ) {
                        self.selected = i;
                        self.ensure_selected_visible();
                    }
                }
            }
            RowKind::FileHeader => {}
        }
    }

    fn scroll_by(&mut self, delta: isize) {
        let max = self.max_scroll() as isize;
        self.scroll = (self.scroll as isize + delta).clamp(0, max) as usize;
    }

    fn handle_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return true
            }
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp => self.page(-1),
            KeyCode::PageDown => self.page(1),
            KeyCode::Char('g') => self.select_first(),
            KeyCode::Char('G') => self.select_last(),
            KeyCode::Enter | KeyCode::Right => self.expand_selected(),
            KeyCode::Left => self.collapse_selected(),
            _ => {}
        }
        false
    }

    fn handle_mouse(&mut self, m: MouseEvent) {
        match m.kind {
            MouseEventKind::ScrollDown => self.scroll_by(3),
            MouseEventKind::ScrollUp => self.scroll_by(-3),
            MouseEventKind::Down(MouseButton::Left) => {
                let area = self.area;
                if m.column < area.x
                    || m.column >= area.right()
                    || m.row < area.y
                    || m.row >= area.bottom()
                {
                    return;
                }
                let idx = self.scroll + (m.row - area.y) as usize;
                if idx >= self.rows.len() {
                    return;
                }
                // A double-click is a single click in Step 0: a
                // second press on the same row within 350 ms is
                // the same click, not a second toggle.
                let now = Instant::now();
                if let Some((t, r)) = self.last_click {
                    if r == idx && now.duration_since(t) < Duration::from_millis(350) {
                        self.last_click = None;
                        return;
                    }
                }
                self.last_click = Some((now, idx));
                if matches!(self.rows[idx].kind, RowKind::FileHeader) {
                    return;
                }
                self.selected = idx;
                if let RowKind::Section { head, .. } = &self.rows[idx].kind {
                    let head = head.clone();
                    self.toggle(&head);
                    self.ensure_selected_visible();
                }
            }
            _ => {}
        }
    }
}

fn draw(frame: &mut Frame, model: &mut Model) {
    let area = frame.area();
    model.area = area;
    model.clamp_scroll();
    let h = area.height as usize;
    let end = (model.scroll + h).min(model.rows.len());
    let mut lines: Vec<Line> = Vec::with_capacity(end - model.scroll);
    for (i, row) in model.rows[model.scroll..end].iter().enumerate() {
        let style = if model.scroll + i == model.selected {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        lines.push(Line::from(Span::styled(row.text.clone(), style)));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

/// Scroll the whole terminal up by `n` lines (content moves into
/// the scrollback), to make room for a taller region.
fn scroll_terminal_up(out: &mut impl Write, n: u16) -> io::Result<()> {
    if n > 0 {
        out.execute(terminal::ScrollUp(n))?;
    }
    Ok(())
}

/// Adapt the viewport rectangle to the height the content wants:
/// grow (scrolling the terminal up when the region would run past
/// the bottom) or shrink (clearing the stale tail rows below the
/// new, shorter region).
fn adapt_height(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    model: &mut Model,
) -> io::Result<()> {
    let desired = model.desired_height();
    let cur = model.area;
    if desired == cur.height {
        return Ok(());
    }
    let (tw, th) = model.term_size;
    let mut out = io::stdout();
    if desired < cur.height {
        let area = Rect::new(cur.x, cur.y, tw, desired);
        terminal.resize(area)?;
        // The rows the taller region used to occupy, below the
        // new region, still hold the old frame's tail: clear them.
        out.execute(MoveTo(0, cur.y + desired))?;
        out.execute(terminal::Clear(ClearType::FromCursorDown))?;
        model.area = area;
    } else {
        let mut top = cur.y;
        if top + desired > th {
            let n = top + desired - th;
            // Scroll from the bottom row so the whole screen
            // (including our region) moves up by n.
            out.execute(MoveTo(0, th - 1))?;
            scroll_terminal_up(&mut out, n)?;
            top -= n;
        }
        let area = Rect::new(cur.x, top, tw, desired);
        terminal.resize(area)?;
        model.area = area;
    }
    Ok(())
}

/// Restores the terminal on drop: mouse capture off, raw mode
/// off, cursor visible. Idempotent — safe to run after an explicit
/// restore as well.
struct RestoreGuard;

impl Drop for RestoreGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = out.execute(event::DisableMouseCapture);
        let _ = out.execute(crossterm::cursor::Show);
        let _ = terminal::disable_raw_mode();
    }
}

/// Run the viewer until the user quits. The terminal is restored
/// on every exit path (quit, error, panic — the panic hook is
/// installed by `main`).
pub fn run(mut model: Model) -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let _guard = RestoreGuard;
    let mut out = io::stdout();
    out.execute(event::EnableMouseCapture)?;

    let (tw, th) = terminal::size()?;
    model.term_size = (tw, th);
    // Anchor the region at the cursor row (where the shell prompt
    // line is), as an inline viewport would.
    let (_, cy) = crossterm::cursor::position().unwrap_or((0, th.saturating_sub(1)));
    let h0 = model.desired_height();
    let mut top = cy;
    if top + h0 > th {
        let n = top + h0 - th;
        out.execute(MoveTo(0, th - 1))?;
        scroll_terminal_up(&mut out, n)?;
        top -= n;
    }
    let area = Rect::new(0, top, tw, h0);
    model.area = area;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )?;
    terminal.hide_cursor()?;

    let result = event_loop(&mut terminal, &mut model);

    // Leave the final frame in place and put the cursor on the
    // first row below it, so the shell prompt returns underneath
    // the outline.
    let bottom = model.area.bottom();
    let mut out = io::stdout();
    if bottom >= model.term_size.1 && model.term_size.1 > 0 {
        let _ = out.execute(MoveTo(0, model.term_size.1 - 1));
        let _ = write!(out, "\r\n");
        let _ = out.flush();
    } else {
        let _ = out.execute(MoveTo(0, bottom));
    }
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    model: &mut Model,
) -> io::Result<()> {
    loop {
        adapt_height(terminal, model)?;
        terminal.draw(|f| draw(f, model))?;
        match event::read()? {
            Event::Key(key) => {
                if key.kind == KeyEventKind::Release {
                    continue;
                }
                if model.handle_key(key) {
                    return Ok(());
                }
            }
            Event::Mouse(m) => model.handle_mouse(m),
            Event::Resize(w, h) => {
                model.term_size = (w, h);
                // Clamp the region into the new terminal size; the
                // height re-adapts at the top of the loop.
                let mut area = model.area;
                area.width = w;
                if area.height > h {
                    area.height = h.max(1);
                }
                if area.bottom() > h {
                    area.y = h.saturating_sub(area.height);
                }
                if area != model.area {
                    terminal.resize(area)?;
                    model.area = area;
                }
            }
            _ => {}
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RowKind;
    use crate::outline::{finish, outline_loaded};
    use rrg::model::{Section, Stats, Tier};

    fn loaded_for(display: &str, source: &str) -> outline::Loaded {
        let profiles = rrg::tier2::LazyProfiles::new(None);
        let (outline, lines) = outline_loaded(display, source.as_bytes(), source, &profiles);
        finish(outline, lines)
    }

    #[test]
    fn unknown_language_file_shows_badge() {
        let model = Model::new(loaded_for("probe.zzz", "hello\nworld\n"));
        assert!(!model.flat);
        assert_eq!(
            model.rows[0].text,
            "probe.zzz  [unknown language: generic outline]"
        );
    }

    #[test]
    fn known_language_file_has_no_badge() {
        let model = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        assert!(!model.flat);
        // The header is exactly the path, as the CLI prints it.
        assert_eq!(model.rows[0].text, "sample.rs");
    }

    #[test]
    fn invalid_outline_falls_back_to_flat_view() {
        // Two overlapping sibling sections violate the partition
        // guarantee; no producer emits this, so build it by hand.
        let lines: Vec<String> = vec!["fn a() {".into(), "}".into()];
        let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
        let outline = FileOutline {
            path: "hand.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: lines.len(),
            tier: Tier::Generic,
            hash: String::new(),
            sections: vec![
                Section::new("fn", "fn a() {", 1, 2),
                Section::new("fn", "fn a() {", 1, 2),
            ],
            stats,
            fallback_reason: None,
            lang_unknown: false,
        };
        let model = Model::new(finish(outline, lines));
        assert!(model.flat);
        assert!(model.nodes.is_empty());
        // Header + one plain row per source line, badge visible.
        assert_eq!(model.rows.len(), 3);
        assert_eq!(
            model.rows[0].text,
            "hand.rs  [invalid outline: flat view]"
        );
        assert!(model.rows[1..]
            .iter()
            .all(|r| matches!(r.kind, RowKind::Body { .. })));
        assert!(model.rows[1].text.ends_with("fn a() {"));
        assert!(model.rows[2].text.ends_with('}'));
    }
}
