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
use crate::rawfile::RawFile;
use crate::theme::{LoadedTheme, Theme};

/// The interactive state (the Elm "model").
pub struct Model {
    /// The file's path (a clone of `outline.path`), kept
    /// separately for Step 1's save path.
    pub path: String,
    /// The file's raw-byte facts, captured at open (see
    /// `outline::Loaded::raw`). Nothing reads them yet —
    /// Step 1's later stages splice and save through them.
    pub raw: Option<RawFile>,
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
    /// Compact mode: the root line rows (source lines that
    /// belong to no top-level section) are omitted, so the
    /// root level is sections only. Sub-level body lines are
    /// unaffected. Set at startup by `--compact`, toggled
    /// live by the `c` key.
    pub compact: bool,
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
        Model::with_options(loaded, loaded_theme, false)
    }

    /// `with_theme` plus the initial compact mode (the
    /// `--compact` startup flag; the `c` key toggles it live).
    pub fn with_options(
        loaded: outline::Loaded,
        loaded_theme: LoadedTheme,
        compact: bool,
    ) -> Model {
        let outline::Loaded {
            outline,
            lines,
            tree_warning,
            raw,
        } = loaded;
        let path = outline.path.clone();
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
        let rows = model::visible_rows_mode(
            &header,
            &outline.sections,
            &nodes,
            &lines,
            &expanded,
            compact,
            highlights.as_ref(),
        );
        let selected = if rows.len() > 1 { 1 } else { 0 };
        Model {
            path,
            raw,
            outline,
            lines,
            nodes,
            header,
            highlights,
            theme,
            theme_invalid,
            expanded,
            compact,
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
        self.rows = model::visible_rows_mode(
            &self.header,
            &self.outline.sections,
            &self.nodes,
            &self.lines,
            &self.expanded,
            self.compact,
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

    /// `c`: flip compact mode (root line rows shown or
    /// omitted). The selection stays on the same logical row
    /// where possible — the same anchor-and-relocate the
    /// fold rebuilds use; when the selected row itself is a
    /// root line row that compact mode removes, the selection
    /// stays at its (clamped) index.
    fn toggle_compact(&mut self) {
        let anchor = self.rows[self.selected].kind.clone();
        self.compact = !self.compact;
        self.rebuild();
        if let Some(i) = self.rows.iter().position(|r| r.kind == anchor) {
            self.selected = i;
        }
        self.ensure_selected_visible();
    }

    fn expand_selected(&mut self) {
        if let RowKind::Section { head, .. } = &self.rows[self.selected].kind {
            let head = head.clone();
            if self.expanded.insert(head) {
                self.rebuild();
            }
        }
    }

    /// `→`: reveal one deeper level of the section the
    /// selected row belongs to. On a collapsed section title
    /// this is the plain expand (the same as Enter); on an
    /// expanded title or a body line it expands all of that
    /// section's currently-collapsed *direct* children,
    /// revealing the next depth level inside it. A section
    /// with no collapsed direct children (a leaf, or all
    /// children already expanded) is a no-op — one press
    /// never expands more than one level. The selection
    /// stays on the same row.
    fn expand_deeper(&mut self) {
        let target: Path = match &self.rows[self.selected].kind {
            RowKind::Section { head, .. } => {
                if !self.expanded.contains(head) {
                    // Collapsed title: expand the section
                    // itself, exactly as before.
                    self.expand_selected();
                    return;
                }
                head.clone()
            }
            // A body line's section is the section that
            // directly owns the line.
            RowKind::Body { owner, .. } => owner.clone(),
            // A root line row has no owner section: → is a no-op.
            RowKind::RootLine { .. } => return,
            RowKind::FileHeader => return,
        };
        let Some(node) = find_node(&self.nodes, &target) else {
            return;
        };
        let child_heads: Vec<Path> = node.children.iter().map(|c| c.head.clone()).collect();
        // Expanding the children inserts rows below them,
        // which can shift the selected row's index (a body
        // line below a child section, say): remember the row
        // itself and re-locate it after the rebuild.
        let anchor = self.rows[self.selected].kind.clone();
        let mut changed = false;
        for h in child_heads {
            changed |= self.expanded.insert(h);
        }
        if changed {
            self.rebuild();
            if let Some(i) = self.rows.iter().position(|r| r.kind == anchor) {
                self.selected = i;
            }
            self.ensure_selected_visible();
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
            // A root line row has no owner section: ← is a no-op.
            RowKind::RootLine { .. } => {}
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
            KeyCode::Char('c') => self.toggle_compact(),
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp => self.page(-1),
            KeyCode::PageDown => self.page(1),
            KeyCode::Char('g') => self.select_first(),
            KeyCode::Char('G') => self.select_last(),
            KeyCode::Enter => self.expand_selected(),
            KeyCode::Right => self.expand_deeper(),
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

/// Find the display node with the given head path. Iterative
/// (explicit stack): the display tree can be as deep as the
/// section tree itself.
fn find_node<'a>(nodes: &'a [Node], head: &Path) -> Option<&'a Node> {
    let mut stack: Vec<&Node> = nodes.iter().collect();
    while let Some(n) = stack.pop() {
        if n.head == *head {
            return Some(n);
        }
        stack.extend(n.children.iter());
    }
    None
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
        assert_eq!(model.rows[1].text, "1 ▶ | fn a() {");
        assert_eq!(model.rows[2].text, "1 ▶ | fn a() {");
    }

    // ----- arrow-key folding: ← / → from any row -----

    /// A three-level nest, each section with body lines of
    /// its own: a (1–9) owns lines 2 and 9, b (3–8) owns 4
    /// and 8, c (5–7) owns 6 and 7.
    fn nested_model() -> Model {
        let src = "fn a() {\n    stmt_a;\n    fn b() {\n        stmt_b;\n        fn c() {\n            stmt_c;\n        }\n    }\n}\n";
        let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
        let c = Section::new("fn", "fn c() {", 5, 7);
        let mut b = Section::new("fn", "fn b() {", 3, 8);
        b.children = vec![c];
        let mut a = Section::new("fn", "fn a() {", 1, 9);
        a.children = vec![b];
        let sections = vec![a];
        let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
        let outline = FileOutline {
            path: "nested.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: lines.len(),
            tier: Tier::Generic,
            hash: String::new(),
            sections,
            stats,
            fallback_reason: None,
            lang_unknown: false,
        };
        Model::new(finish(outline, lines))
    }

    fn press(m: &mut Model, code: KeyCode) {
        let quit = m.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        assert!(!quit, "{code:?} must not quit");
    }

    fn expand(m: &mut Model, head: &[usize]) {
        m.expanded.insert(head.to_vec());
        m.rebuild();
    }

    fn select_section(m: &mut Model, head: &[usize]) {
        m.selected = m
            .rows
            .iter()
            .position(|r| matches!(&r.kind, RowKind::Section { head: h, .. } if h.as_slice() == head))
            .expect("section row is visible");
    }

    fn select_body(m: &mut Model, line_no: usize) {
        m.selected = m
            .rows
            .iter()
            .position(|r| matches!(&r.kind, RowKind::Body { line_no: n, .. } if *n == line_no))
            .expect("body row is visible");
    }

    fn selected_section_head(m: &Model) -> Option<Path> {
        match &m.rows[m.selected].kind {
            RowKind::Section { head, .. } => Some(head.clone()),
            _ => None,
        }
    }

    fn expanded_set(m: &Model) -> Vec<Path> {
        let mut v: Vec<Path> = m.expanded.iter().cloned().collect();
        v.sort();
        v
    }

    #[test]
    fn left_on_deep_body_line_collapses_innermost_section() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        expand(&mut m, &[0, 0]);
        expand(&mut m, &[0, 0, 0]);
        select_body(&mut m, 6); // stmt_c; — owned by c, two levels down
        press(&mut m, KeyCode::Left);
        // Only c collapsed, and the selection lands on its title.
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
        assert_eq!(selected_section_head(&m), Some(vec![0, 0, 0]));
    }

    #[test]
    fn left_on_expanded_title_collapses_that_section() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        expand(&mut m, &[0, 0]);
        select_section(&mut m, &[0, 0]);
        press(&mut m, KeyCode::Left);
        assert_eq!(expanded_set(&m), vec![vec![0]]);
        assert_eq!(selected_section_head(&m), Some(vec![0, 0]));
    }

    #[test]
    fn left_on_collapsed_title_collapses_its_parent() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        select_section(&mut m, &[0, 0]); // b, collapsed
        press(&mut m, KeyCode::Left);
        assert_eq!(expanded_set(&m), Vec::<Path>::new());
        assert_eq!(selected_section_head(&m), Some(vec![0]));
    }

    #[test]
    fn left_at_top_level_with_nothing_expanded_is_noop() {
        let mut m = nested_model();
        select_section(&mut m, &[0]);
        let rows_before = m.rows.len();
        press(&mut m, KeyCode::Left);
        assert!(m.expanded.is_empty());
        assert_eq!(m.rows.len(), rows_before);
        assert_eq!(selected_section_head(&m), Some(vec![0]));
    }

    #[test]
    fn right_on_collapsed_title_expands_it() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        select_section(&mut m, &[0, 0]);
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
        assert_eq!(selected_section_head(&m), Some(vec![0, 0]));
    }

    #[test]
    fn right_on_body_line_expands_owning_sections_children() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        // Line 9 is a's own body line *below* b's whole range:
        // expanding b inserts rows above it, so this also pins
        // that the selection stays on the same row, not the
        // same index.
        select_body(&mut m, 9);
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
        match &m.rows[m.selected].kind {
            RowKind::Body { line_no, owner } => {
                assert_eq!(*line_no, 9);
                assert_eq!(owner, &vec![0]);
            }
            other => panic!("selection must stay on the line-9 body row, got {other:?}"),
        }
    }

    #[test]
    fn right_on_nested_body_line_expands_that_sections_children() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        expand(&mut m, &[0, 0]);
        select_body(&mut m, 4); // stmt_b; — owned by b, not by a
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0], vec![0, 0, 0]]);
        match &m.rows[m.selected].kind {
            RowKind::Body { line_no, owner } => {
                assert_eq!(*line_no, 4);
                assert_eq!(owner, &vec![0, 0]);
            }
            other => panic!("selection must stay on the line-4 body row, got {other:?}"),
        }
    }

    #[test]
    fn right_pressed_twice_reveals_the_second_level() {
        let mut m = nested_model();
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Right); // a itself expands
        assert_eq!(expanded_set(&m), vec![vec![0]]);
        assert_eq!(selected_section_head(&m), Some(vec![0]));
        press(&mut m, KeyCode::Right); // a's children expand: b
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
        // The second level (c's title) is now visible, and the
        // selection never moved off a's title.
        assert!(m
            .rows
            .iter()
            .any(|r| matches!(&r.kind, RowKind::Section { head, .. } if *head == vec![0, 0, 0])));
        assert_eq!(selected_section_head(&m), Some(vec![0]));
        // A third press is a no-op: a's *direct* children are
        // all expanded (c is b's child, not a's).
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
    }

    #[test]
    fn right_on_expanded_title_expands_its_children() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
        assert_eq!(selected_section_head(&m), Some(vec![0]));
    }

    #[test]
    fn right_on_leaf_body_line_is_noop() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        expand(&mut m, &[0, 0]);
        expand(&mut m, &[0, 0, 0]);
        select_body(&mut m, 6); // owned by the leaf c
        let rows_before = m.rows.len();
        press(&mut m, KeyCode::Right);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0], vec![0, 0, 0]]);
        assert_eq!(m.rows.len(), rows_before);
        match &m.rows[m.selected].kind {
            RowKind::Body { line_no, .. } => assert_eq!(*line_no, 6),
            other => panic!("selection must stay on the line-6 body row, got {other:?}"),
        }
    }

    /// Two top-level sections with a one-blank-line gap
    /// (line 4) between them: the truthful root view is
    /// header, a's title, the numbered line-4 root row, b's
    /// title.
    fn two_root_model() -> Model {
        let src = "fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n";
        let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
        let sections = vec![
            Section::new("fn", "fn a() {", 1, 3),
            Section::new("fn", "fn b() {", 5, 7),
        ];
        let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
        let outline = FileOutline {
            path: "two.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: lines.len(),
            tier: Tier::Generic,
            hash: String::new(),
            sections,
            stats,
            fallback_reason: None,
            lang_unknown: false,
        };
        Model::new(finish(outline, lines))
    }

    #[test]
    fn root_line_row_is_navigable_and_fold_keys_are_noops_on_it() {
        let mut m = two_root_model();
        let gap = m
            .rows
            .iter()
            .position(|r| r.kind == (RowKind::RootLine { line_no: 4 }))
            .expect("root gap renders a numbered root line row");
        assert_eq!(m.rows[gap].text, "4   | ");
        // ↑/↓ land on it like any other row.
        m.selected = gap - 1;
        press(&mut m, KeyCode::Down);
        assert_eq!(m.selected, gap);
        press(&mut m, KeyCode::Down);
        assert_eq!(m.selected, gap + 1);
        press(&mut m, KeyCode::Up);
        assert_eq!(m.selected, gap);
        // Enter / → / ← on the owner-less row: no panic, no
        // fold change, selection stays put.
        let rows_before = m.rows.len();
        for code in [KeyCode::Enter, KeyCode::Right, KeyCode::Left] {
            press(&mut m, code);
            assert!(m.expanded.is_empty(), "{code:?} must not fold anything");
            assert_eq!(m.rows.len(), rows_before);
            assert_eq!(m.selected, gap);
            assert_eq!(m.rows[m.selected].kind, RowKind::RootLine { line_no: 4 });
        }
    }

    #[test]
    fn c_toggles_compact_mode_and_keeps_selection_on_its_row() {
        let mut m = two_root_model();
        assert!(!m.compact);
        // Rows: header, a, root line 4, b.
        assert_eq!(m.rows.len(), 4);
        // Select b's title, then toggle: the root line row
        // vanishes and the selection follows b's row.
        select_section(&mut m, &[1]);
        press(&mut m, KeyCode::Char('c'));
        assert!(m.compact);
        assert_eq!(m.rows.len(), 3);
        assert!(
            m.rows
                .iter()
                .all(|r| !matches!(r.kind, RowKind::RootLine { .. }))
        );
        assert_eq!(selected_section_head(&m), Some(vec![1]));
        // Toggling back restores the truthful root, selection
        // still on b.
        press(&mut m, KeyCode::Char('c'));
        assert!(!m.compact);
        assert_eq!(m.rows.len(), 4);
        assert_eq!(selected_section_head(&m), Some(vec![1]));
    }

    #[test]
    fn c_on_a_root_line_row_that_compact_removes_does_not_panic() {
        let mut m = two_root_model();
        m.selected = m
            .rows
            .iter()
            .position(|r| matches!(r.kind, RowKind::RootLine { .. }))
            .expect("root line row exists");
        press(&mut m, KeyCode::Char('c'));
        assert!(m.compact);
        // The anchored row is gone; the selection stays in
        // bounds on some other row.
        assert!(m.selected < m.rows.len());
        assert!(!matches!(m.rows[m.selected].kind, RowKind::RootLine { .. }));
    }

    #[test]
    fn enter_behaviour_is_unchanged() {
        let mut m = nested_model();
        expand(&mut m, &[0]);
        // Enter on an expanded title does NOT expand its
        // children (that is →'s new job).
        select_section(&mut m, &[0]);
        press(&mut m, KeyCode::Enter);
        assert_eq!(expanded_set(&m), vec![vec![0]]);
        // Enter on a body line is a no-op.
        select_body(&mut m, 2);
        press(&mut m, KeyCode::Enter);
        assert_eq!(expanded_set(&m), vec![vec![0]]);
        // Enter on a collapsed title still expands it.
        select_section(&mut m, &[0, 0]);
        press(&mut m, KeyCode::Enter);
        assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
    }
}
