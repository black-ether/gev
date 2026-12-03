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

use crate::highlight::{self, FileHighlights};
use crate::model::{self, Node, Path, Row, RowKind};
use crate::outline;
use crate::theme::{LoadedTheme, Theme};

/// The interactive state (the Elm "model").
pub struct Model {
    /// The file's outline (owns the section tree).
    pub outline: FileOutline,
    /// The file's normalized source lines.
    pub lines: Vec<String>,
    /// The display tree over `outline.sections`.
    pub nodes: Vec<Node>,
    /// The header row text: the file path plus any status badges
    /// (fallback / degraded / unknown language / outline
    /// warning).
    pub header: String,
    /// Step 0.5 syntax highlighting for the file, computed
    /// once at open (`None` for languages without a grammar —
    /// those render plain, as in Step 0).
    pub highlights: Option<FileHighlights>,
    /// The highlight theme in effect (built-in defaults, or
    /// the user's `theme.toml` overrides resolved at
    /// startup). Header-row and body-row spans alike are
    /// painted through it — there is one palette.
    pub theme: Theme,
    /// The theme file existed but did not parse, so `theme`
    /// is entirely the defaults; the header line badges it.
    pub theme_invalid: bool,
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
        // No theme file is consulted here: the defaults
        // apply. `main` loads the real theme once at startup
        // and passes it to `with_theme`; tests therefore
        // never depend on the machine's `$HOME`.
        Model::with_theme(loaded, LoadedTheme::built_in())
    }

    pub fn with_theme(loaded: outline::Loaded, loaded_theme: LoadedTheme) -> Model {
        let outline::Loaded {
            outline,
            lines,
            tree_warning,
        } = loaded;
        let LoadedTheme {
            theme,
            source: _,
            invalid: theme_invalid,
        } = loaded_theme;
        let mut header = model::header_line(&outline, tree_warning.as_deref());
        if theme_invalid {
            header.push_str("  [theme: invalid, using defaults]");
        }
        let expanded = HashSet::new();
        // Verification is advisory (see `outline::finish`): a
        // warning only badges the header; the tree is built and
        // rendered exactly as for a clean outline.
        let nodes = model::build_tree(&outline.sections);
        // Highlighting is computed once, here at open; the
        // row builder only reads the finished spans, so
        // scrolling and folding never re-highlight.
        let highlights = highlight::highlight(&outline.lang, &lines);
        let rows = model::visible_rows_hl(
            &header,
            &outline.sections,
            &nodes,
            &lines,
            &expanded,
            highlights.as_ref(),
        );
        let selected = if rows.len() > 1 { 1 } else { 0 };
        Model {
            outline,
            lines,
            nodes,
            header,
            highlights,
            theme,
            theme_invalid,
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
        self.rows = model::visible_rows_hl(
            &self.header,
            &self.outline.sections,
            &self.nodes,
            &self.lines,
            &self.expanded,
            self.highlights.as_ref(),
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

/// One row as a ratatui line: a single span for plain rows;
/// for a highlighted body row, the text is cut at the span
/// boundaries — unstyled gaps (the gutter prefix included)
/// in the default style, styled runs in their group's style.
/// The selection's reverse video is added over every span,
/// coloured or not, exactly as it was over the plain row.
fn row_line(row: &Row, selected: bool, theme: &Theme) -> Line<'static> {
    let base = if selected {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default()
    };
    if row.spans.is_empty() {
        return Line::from(Span::styled(row.text.clone(), base));
    }
    // Character index → byte index into `row.text`.
    let mut byte_idx: Vec<usize> = row.text.char_indices().map(|(b, _)| b).collect();
    byte_idx.push(row.text.len());
    let text = &row.text;
    let mut spans: Vec<Span> = Vec::with_capacity(row.spans.len() * 2 + 1);
    let mut pos = 0usize; // in characters
    for &(s, e, group) in &row.spans {
        if s > pos {
            spans.push(Span::styled(text[byte_idx[pos]..byte_idx[s]].to_string(), base));
        }
        let style = if selected {
            theme.style(group).add_modifier(Modifier::REVERSED)
        } else {
            theme.style(group)
        };
        spans.push(Span::styled(text[byte_idx[s]..byte_idx[e]].to_string(), style));
        pos = e;
    }
    if pos < byte_idx.len() - 1 {
        spans.push(Span::styled(text[byte_idx[pos]..].to_string(), base));
    }
    Line::from(spans)
}

fn draw(frame: &mut Frame, model: &mut Model) {
    let area = frame.area();
    model.area = area;
    model.clamp_scroll();
    let h = area.height as usize;
    let end = (model.scroll + h).min(model.rows.len());
    let mut lines: Vec<Line> = Vec::with_capacity(end - model.scroll);
    for (i, row) in model.rows[model.scroll..end].iter().enumerate() {
        lines.push(row_line(
            row,
            model.scroll + i == model.selected,
            &model.theme,
        ));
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
        assert_eq!(
            model.rows[0].text,
            "probe.zzz  [unknown language: generic outline]"
        );
    }

    #[test]
    fn invalid_theme_file_badges_header_and_keeps_defaults() {
        let loaded_theme = crate::theme::load_from_str(
            "not [valid toml",
            Some(std::path::PathBuf::from("/tmp/theme.toml")),
        );
        let model = Model::with_theme(loaded_for("sample.rs", "fn main() {\n}\n"), loaded_theme);
        assert!(model.theme_invalid);
        assert_eq!(model.theme, crate::theme::Theme::built_in());
        assert_eq!(
            model.rows[0].text,
            "sample.rs  [theme: invalid, using defaults]"
        );
    }

    #[test]
    fn known_language_file_has_no_badge() {
        let model = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
        // The header is exactly the path, as the CLI prints it.
        assert_eq!(model.rows[0].text, "sample.rs");
    }

    #[test]
    fn invalid_outline_renders_tree_with_badge() {
        // Two overlapping sibling sections violate the partition
        // guarantee; no producer emits this exact shape, so build
        // it by hand. (Real producers do emit milder violations —
        // pp.ps1's overlapping chain-merge siblings — which is
        // why the policy is advisory.) Verification must still
        // run and surface the violation in the header, but the
        // tree renders: both sections appear as section rows,
        // not as a flat line list.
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
        assert_eq!(model.nodes.len(), 2);
        // Header + one section row per sibling — a tree, not the
        // old flat fallback (which showed one body row per line).
        assert_eq!(model.rows.len(), 3);
        assert_eq!(
            model.rows[0].text,
            "hand.rs  [outline: sibling sections overlap near L1]"
        );
        assert!(model.rows[1..]
            .iter()
            .all(|r| matches!(r.kind, RowKind::Section { .. })));
        assert_eq!(model.rows[1].text, "L1-2 | fn a() {");
        assert_eq!(model.rows[2].text, "L1-2 | fn a() {");
    }
}
