//! Hand-rolled ANSI markdown renderer over pulldown-cmark events,
//! plus the gate that decides whether an answer should be rendered
//! at all. Written to be lifted into gev-cli as one module: the only
//! entry point Ether needs is `render_answer`.
//! Covers what LLM answers actually contain: headings, paragraphs,
//! lists (ordered/unordered/task), tables, code fences, quotes, rules,
//! and inline bold/italic/strike/code/links. No syntax highlighting
//! inside code blocks (that is the Full/syntect tier, not Lite).

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use unicode_width::UnicodeWidthChar;

/// Terminal cells a char occupies: CJK/emoji 2, combining marks
/// and control chars 0, everything else 1.
fn char_width(c: char) -> usize {
    UnicodeWidthChar::width(c).unwrap_or(0)
}

/// Prose cap for readability on wide terminals; narrower terminals win.
const MAX_WIDTH: usize = 100;

/// Render width: `COLUMNS` override, else the terminal's actual
/// width (crossterm, already a gev-cli dependency), capped at
/// MAX_WIDTH. Agent output is often far wider than the window
/// (wide tables, long code lines, URLs), so everything wraps to
/// this — see flush_table / flush_code.
fn detect_width() -> usize {
    if let Ok(v) = std::env::var("COLUMNS") {
        if let Ok(n) = v.trim().parse::<usize>() {
            if n >= 20 {
                return n.min(MAX_WIDTH);
            }
        }
    }
    match crossterm::terminal::size() {
        Ok((w, _)) if w >= 20 => (w as usize).min(MAX_WIDTH),
        _ => 88,
    }
}
const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const ITALIC: &str = "\x1b[3m";
const STRIKE: &str = "\x1b[9m";
const DIM: &str = "\x1b[2m";
const GREEN: &str = "\x1b[38;5;42m";
/// Deeper green for sub-headings, near gev's Energy #1BA44C.
const GREEN_DEEP: &str = "\x1b[38;5;35m";
const CODE_BG: &str = "\x1b[48;5;236m\x1b[38;5;223m";
const LINK: &str = "\x1b[4m\x1b[38;5;81m";

fn visible_len(s: &str) -> usize {
    let mut n = 0;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
                Some(']') => {
                    // OSC sequence, terminated by BEL or ST.
                    let mut prev = '\0';
                    for c in chars.by_ref() {
                        if c == '\x07' || (prev == '\x1b' && c == '\\') {
                            break;
                        }
                        prev = c;
                    }
                }
                _ => {}
            }
        } else {
            n += char_width(c);
        }
    }
    n
}

/// Split a styled word into chunks of at most `max` visible cells,
/// re-emitting its escape sequences at the start of each chunk so
/// styling survives the break (long URLs, paths, inline code).
fn split_styled(word: &str, max: usize) -> Vec<String> {
    if visible_len(word) <= max {
        return vec![word.to_string()];
    }
    let mut escapes = String::new();
    let mut chunks = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0;
    let mut chars = word.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            let mut seq = String::from(c);
            match chars.next() {
                Some('[') => {
                    seq.push('[');
                    for c in chars.by_ref() {
                        seq.push(c);
                        if c.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
                Some(']') => {
                    seq.push(']');
                    let mut prev = '\0';
                    for c in chars.by_ref() {
                        seq.push(c);
                        if c == '\x07' || (prev == '\x1b' && c == '\\') {
                            break;
                        }
                        prev = c;
                    }
                }
                Some(other) => seq.push(other),
                None => {}
            }
            escapes.push_str(&seq);
            cur.push_str(&seq);
            continue;
        }
        let w = char_width(c);
        if cur_w > 0 && cur_w + w > max {
            chunks.push(format!("{cur}{RESET}"));
            cur = escapes.clone();
            cur_w = 0;
        }
        cur.push(c);
        cur_w += w;
    }
    if cur_w > 0 || chunks.is_empty() {
        chunks.push(cur);
    }
    chunks
}

/// Word-wrap a styled string to `width`; ANSI codes ride along with
/// their words, and words longer than a line are hard-broken.
fn wrap(text: &str, first_prefix: &str, cont_prefix: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut prefix = first_prefix.to_string();
    let mut line = String::new();
    let mut line_w = visible_len(&prefix);
    for word in text.split_whitespace() {
        let avail = width.saturating_sub(visible_len(cont_prefix)).max(1);
        for piece in split_styled(word, avail) {
            let w = visible_len(&piece);
            if line_w + 1 + w > width && !line.is_empty() {
                lines.push(format!("{prefix}{line}"));
                prefix = cont_prefix.to_string();
                line = String::new();
                line_w = visible_len(&prefix);
            }
            if !line.is_empty() {
                line.push(' ');
                line_w += 1;
            }
            line.push_str(&piece);
            line_w += w;
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(format!("{prefix}{line}"));
    }
    lines
}

struct Renderer {
    width: usize,
    out: Vec<String>,
    inline: String,
    styles: Vec<&'static str>,
    heading: Option<HeadingLevel>,
    lists: Vec<Option<u64>>, // Some(next) = ordered
    item_prefix: Option<String>,
    quote_depth: usize,
    code: Option<(String, String)>, // (language, body)
    table: Option<Vec<Vec<String>>>,
    row: Vec<String>,
    in_cell: bool,
}

impl Renderer {
    fn new(width: usize) -> Self {
        Renderer {
            width,
            out: Vec::new(),
            inline: String::new(),
            styles: Vec::new(),
            heading: None,
            lists: Vec::new(),
            item_prefix: None,
            quote_depth: 0,
            code: None,
            table: None,
            row: Vec::new(),
            in_cell: false,
        }
    }

    fn restyle(&mut self) {
        self.inline.push_str(RESET);
        for s in &self.styles {
            self.inline.push_str(s);
        }
    }

    fn quote_prefix(&self) -> String {
        if self.quote_depth == 0 {
            String::new()
        } else {
            format!("{DIM}▐{RESET} ").repeat(self.quote_depth)
        }
    }

    fn flush_paragraph(&mut self) {
        let text = std::mem::take(&mut self.inline);
        if text.trim().is_empty() {
            return;
        }
        let quote = self.quote_prefix();
        let (first, cont) = match self.item_prefix.take() {
            Some(p) => {
                let cont = format!("{quote}{}", " ".repeat(visible_len(&p)));
                (format!("{quote}{p}"), cont)
            }
            None => {
                let indent = "  ".repeat(self.lists.len());
                (format!("{quote}{indent}"), format!("{quote}{indent}"))
            }
        };
        let in_list = !self.lists.is_empty();
        self.out.extend(wrap(text.trim(), &first, &cont, self.width));
        if !in_list {
            self.out.push(String::new());
        }
    }

    fn flush_heading(&mut self, level: HeadingLevel) {
        let text = std::mem::take(&mut self.inline);
        let color = if level == HeadingLevel::H1 { GREEN } else { GREEN_DEEP };
        self.out
            .push(format!("{BOLD}{color}{}{RESET}", text.trim()));
        if level == HeadingLevel::H1 {
            self.out.push(format!(
                "{DIM}{}{RESET}",
                "─".repeat(visible_len(text.trim()).min(self.width))
            ));
        }
        self.out.push(String::new());
    }

    fn flush_code(&mut self) {
        let (lang, body) = self.code.take().unwrap();
        let body = body.trim_end_matches('\n');
        if !lang.is_empty() {
            self.out.push(format!("{DIM}  {lang}{RESET}"));
        }
        // Wrap lines wider than the terminal, continuation aligned
        // under the code indent; background spans the full block.
        let avail = self.width.saturating_sub(4).max(10);
        let mut display: Vec<String> = Vec::new();
        for line in body.lines() {
            let line = &line.replace('\t', "    ");
            if visible_len(line) <= avail {
                display.push(line.to_string());
            } else {
                let indent: String = line.chars().take_while(|c| *c == ' ').collect();
                let mut rest = line.as_str();
                while visible_len(rest) > avail {
                    let mut acc = 0;
                    let cut = rest
                        .char_indices()
                        .find(|(_, c)| {
                            acc += char_width(*c);
                            acc > avail
                        })
                        .map(|(i, _)| i)
                        .unwrap_or(rest.len());
                    // Prefer breaking at the last space in range.
                    let cut = rest[..cut].rfind(' ').filter(|&i| i > avail / 2).unwrap_or(cut);
                    display.push(rest[..cut].to_string());
                    rest = rest[cut..].trim_start();
                }
                display.push(format!("{indent}  {rest}"));
            }
        }
        let w = display
            .iter()
            .map(|l| visible_len(l))
            .max()
            .unwrap_or(0)
            .min(avail);
        for line in &display {
            let pad = w.saturating_sub(visible_len(line));
            self.out
                .push(format!("  {CODE_BG} {line}{} {RESET}", " ".repeat(pad)));
        }
        self.out.push(String::new());
    }

    fn flush_table(&mut self) {
        let rows = self.table.take().unwrap();
        if rows.is_empty() {
            return;
        }
        let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        let mut widths = vec![0usize; cols];
        for row in &rows {
            for (i, cell) in row.iter().enumerate() {
                widths[i] = widths[i].max(visible_len(cell));
            }
        }
        // Fit the table to the terminal: shrink the widest columns
        // first, then wrap cell text inside the fitted widths.
        let budget = self.width.saturating_sub(cols * 3 + 1).max(cols * 6);
        while widths.iter().sum::<usize>() > budget {
            let widest = (0..cols).max_by_key(|&i| widths[i]).unwrap();
            if widths[widest] <= 6 {
                break;
            }
            widths[widest] -= 1;
        }
        let border = |l: &str, m: &str, r: &str| {
            let mut s = format!("{DIM}{l}");
            for (i, w) in widths.iter().enumerate() {
                s.push_str(&"─".repeat(w + 2));
                s.push_str(if i + 1 == cols { r } else { m });
            }
            s.push_str(RESET);
            s
        };
        self.out.push(border("┌", "┬", "┐"));
        for (ri, row) in rows.iter().enumerate() {
            let cell_lines: Vec<Vec<String>> = (0..cols)
                .map(|i| {
                    let cell = row.get(i).map(String::as_str).unwrap_or("");
                    wrap(cell, "", "", widths[i])
                })
                .collect();
            let height = cell_lines.iter().map(|c| c.len()).max().unwrap_or(1);
            for li in 0..height {
                let mut s = format!("{DIM}│{RESET}");
                for i in 0..cols {
                    let cell = cell_lines[i].get(li).map(String::as_str).unwrap_or("");
                    let pad = widths[i].saturating_sub(visible_len(cell));
                    if ri == 0 {
                        s.push_str(&format!(
                            " {BOLD}{cell}{RESET}{} {DIM}│{RESET}",
                            " ".repeat(pad)
                        ));
                    } else {
                        s.push_str(&format!(" {cell}{} {DIM}│{RESET}", " ".repeat(pad)));
                    }
                }
                self.out.push(s);
            }
            if ri == 0 {
                self.out.push(border("├", "┼", "┤"));
            }
        }
        self.out.push(border("└", "┴", "┘"));
        self.out.push(String::new());
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { level, .. } => self.heading = Some(level),
                Tag::BlockQuote(_) => self.quote_depth += 1,
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => {
                            info.split_whitespace().next().unwrap_or("").to_string()
                        }
                        CodeBlockKind::Indented => String::new(),
                    };
                    self.code = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    // Tight parent item text sits in `inline` unflushed
                    // when a nested list begins.
                    if !self.inline.trim().is_empty() {
                        self.flush_paragraph();
                    }
                    self.lists.push(start);
                }
                Tag::Item => {
                    let indent = "  ".repeat(self.lists.len() - 1);
                    let marker = match self.lists.last_mut() {
                        Some(Some(n)) => {
                            let m = format!("{n}. ");
                            *n += 1;
                            m
                        }
                        _ => format!("{GREEN}•{RESET} "),
                    };
                    self.item_prefix = Some(format!("{indent}{marker}"));
                }
                Tag::Table(_) => self.table = Some(Vec::new()),
                Tag::TableHead | Tag::TableRow => self.row = Vec::new(),
                Tag::TableCell => {
                    self.in_cell = true;
                    self.inline.clear();
                }
                Tag::Emphasis => {
                    self.styles.push(ITALIC);
                    self.inline.push_str(ITALIC);
                }
                Tag::Strong => {
                    self.styles.push(BOLD);
                    self.inline.push_str(BOLD);
                }
                Tag::Strikethrough => {
                    self.styles.push(STRIKE);
                    self.inline.push_str(STRIKE);
                }
                Tag::Link { dest_url, .. } => {
                    self.inline
                        .push_str(&format!("\x1b]8;;{dest_url}\x07{LINK}"));
                }
                Tag::Image { dest_url, .. } => {
                    self.inline.push_str(&format!("{DIM}[image: {dest_url}]{RESET}"));
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    if self.heading.is_none() {
                        self.flush_paragraph();
                    }
                }
                TagEnd::Heading(level) => {
                    self.heading = None;
                    self.flush_heading(level);
                }
                TagEnd::BlockQuote(_) => {
                    self.quote_depth = self.quote_depth.saturating_sub(1);
                }
                TagEnd::CodeBlock => self.flush_code(),
                TagEnd::List(_) => {
                    self.lists.pop();
                    if self.lists.is_empty() {
                        self.out.push(String::new());
                    }
                }
                TagEnd::Item => {
                    // Tight list items may not wrap content in Paragraph.
                    if !self.inline.trim().is_empty() {
                        self.flush_paragraph();
                    }
                    self.item_prefix = None;
                }
                TagEnd::Table => self.flush_table(),
                TagEnd::TableHead | TagEnd::TableRow => {
                    let row = std::mem::take(&mut self.row);
                    if let Some(t) = &mut self.table {
                        t.push(row);
                    }
                }
                TagEnd::TableCell => {
                    self.in_cell = false;
                    let cell = std::mem::take(&mut self.inline);
                    self.row.push(cell.trim().to_string());
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                    self.styles.pop();
                    self.restyle();
                }
                TagEnd::Link => {
                    self.inline.push_str("\x1b]8;;\x07");
                    self.restyle();
                }
                _ => {}
            },
            Event::Text(text) => {
                if let Some((_, body)) = &mut self.code {
                    body.push_str(&text);
                } else {
                    self.inline.push_str(&text);
                }
            }
            Event::Code(text) => {
                self.inline.push_str(&format!("{CODE_BG} {text} {RESET}"));
                for s in &self.styles {
                    self.inline.push_str(s);
                }
            }
            Event::SoftBreak => self.inline.push(' '),
            Event::HardBreak => self.inline.push('\n'),
            Event::Rule => {
                self.out
                    .push(format!("{DIM}{}{RESET}", "─".repeat(self.width)));
                self.out.push(String::new());
            }
            Event::TaskListMarker(checked) => {
                if let Some(p) = &mut self.item_prefix {
                    let mark = if checked { "☑" } else { "☐" };
                    *p = p.replace('•', mark);
                }
            }
            Event::FootnoteReference(name) => {
                self.inline.push_str(&format!("{DIM}[^{name}]{RESET}"));
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                if self.code.is_none() && !self.in_cell {
                    self.inline.push_str(&format!("{DIM}{}{RESET}", html.trim()));
                }
            }
            _ => {}
        }
    }
}


fn parser_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
}

/// Render markdown to styled terminal text at `width` columns.
/// Plain paragraphs pass through undecorated.
pub fn render_markdown(markdown: &str, width: usize) -> String {
    let mut renderer = Renderer::new(width);
    for event in Parser::new_ext(markdown, parser_options()) {
        renderer.event(event);
    }
    while renderer.out.last().is_some_and(|l| l.is_empty()) {
        renderer.out.pop();
    }
    renderer.out.join("\n")
}

/// Whether the parser finds anything worth styling. This is the
/// short-answer rule: a plain paragraph, a bare command, a path, a
/// number — no structure, no rendering, byte-identical output.
/// Parser events, not regexes, so `ls | grep x` is not a table and
/// `snake_case` is not emphasis.
fn has_structure(markdown: &str) -> bool {
    Parser::new_ext(markdown, parser_options()).any(|event| match event {
        Event::Start(tag) => matches!(
            tag,
            Tag::Heading { .. }
                | Tag::List(_)
                | Tag::Table(_)
                | Tag::CodeBlock(_)
                | Tag::BlockQuote(_)
                | Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. }
        ),
        Event::Code(_) | Event::Rule | Event::TaskListMarker(_) => true,
        _ => false,
    })
}

/// A lone short fenced block is usually a command the user wants to
/// copy: return its body verbatim, no label, no box.
fn lone_short_fence(markdown: &str) -> Option<String> {
    let trimmed = markdown.trim();
    let mut lines = trimmed.lines();
    let first = lines.next()?;
    if !first.starts_with("```") {
        return None;
    }
    let body: Vec<&str> = lines.collect();
    let (last, body) = body.split_last()?;
    if last.trim() != "```" || body.iter().any(|l| l.trim_start().starts_with("```")) {
        return None;
    }
    if body.len() <= 3 {
        Some(body.join("\n"))
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    /// Render on a terminal when the answer has structure.
    Auto,
    /// Render even when stdout is piped (testing, `| less -R`).
    #[allow(dead_code)] // no CLI flag yet; the gate tests pin it
    Always,
    /// Never render (`--raw`).
    Never,
}

/// The gate inputs, as data so the decision is unit-testable without
/// a terminal or environment.
#[derive(Debug, Clone, Copy)]
pub struct Gate {
    pub mode: RenderMode,
    pub stdout_is_tty: bool,
    pub no_color: bool,
    pub term_dumb: bool,
    pub width: usize,
}

impl Gate {
    pub fn from_env(mode: RenderMode) -> Gate {
        use std::io::IsTerminal;
        Gate {
            mode,
            stdout_is_tty: std::io::stdout().is_terminal(),
            no_color: std::env::var_os("NO_COLOR").is_some(),
            term_dumb: std::env::var("TERM").is_ok_and(|t| t == "dumb"),
            width: detect_width(),
        }
    }
}

/// The one entry point: given the committed final answer and the
/// gate, return exactly what should be written to stdout.
///
/// Rules, in order: `--raw` wins; in Auto, a pipe / redirect /
/// `NO_COLOR` / `TERM=dumb` stays raw so scripts see clean markdown;
/// a lone short fence returns its body for copying; bare JSON stays
/// raw; an answer with no markdown structure stays byte-identical;
/// everything else renders fitted to the terminal width. The raw
/// answer is never mutated — rendering is a view, the record keeps
/// the original.
pub fn render_answer(answer: &str, gate: &Gate) -> String {
    if gate.mode == RenderMode::Never {
        return answer.to_string();
    }
    if gate.mode == RenderMode::Auto && (!gate.stdout_is_tty || gate.no_color || gate.term_dumb) {
        return answer.to_string();
    }
    let trimmed = answer.trim();
    if trimmed.is_empty() {
        return answer.to_string();
    }
    if let Some(body) = lone_short_fence(answer) {
        return body;
    }
    if (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        return answer.to_string();
    }
    if !has_structure(answer) {
        return answer.to_string();
    }
    render_markdown(answer, gate.width)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(mode: RenderMode, tty: bool) -> Gate {
        Gate {
            mode,
            stdout_is_tty: tty,
            no_color: false,
            term_dumb: false,
            width: 80,
        }
    }

    #[test]
    fn short_plain_answer_is_verbatim() {
        let a = "Yes, use the second one.";
        assert_eq!(render_answer(a, &gate(RenderMode::Auto, true)), a);
    }

    #[test]
    fn bare_command_is_verbatim() {
        let a = "git rebase -i HEAD~3";
        assert_eq!(render_answer(a, &gate(RenderMode::Auto, true)), a);
        let b = "ls | grep foo";
        assert_eq!(render_answer(b, &gate(RenderMode::Auto, true)), b);
    }

    #[test]
    fn lone_short_fence_returns_body_for_copying() {
        let a = "```bash\ngit rebase -i HEAD~3\n```";
        assert_eq!(
            render_answer(a, &gate(RenderMode::Auto, true)),
            "git rebase -i HEAD~3"
        );
    }

    #[test]
    fn pipe_stays_raw_in_auto_but_renders_when_forced() {
        let a = "# Title\n\nSome **bold** text.";
        assert_eq!(render_answer(a, &gate(RenderMode::Auto, false)), a);
        assert!(render_answer(a, &gate(RenderMode::Always, false)).contains("\x1b["));
    }

    #[test]
    fn raw_mode_and_no_color_win() {
        let a = "# Title";
        assert_eq!(render_answer(a, &gate(RenderMode::Never, true)), a);
        let mut g = gate(RenderMode::Auto, true);
        g.no_color = true;
        assert_eq!(render_answer(a, &g), a);
    }

    #[test]
    fn structured_answer_renders_and_fits_width() {
        let a = "| A | B |\n|---|---|\n| a very long cell that must wrap inside the fitted column | b |";
        let out = render_answer(a, &gate(RenderMode::Auto, true));
        assert!(out.contains('┌'));
        for line in out.lines() {
            assert!(visible_len(line) <= 80, "line too wide: {line:?}");
        }
    }

    #[test]
    fn wide_glyphs_count_two_cells() {
        assert_eq!(visible_len("中文ab"), 6);
        assert_eq!(visible_len("e\u{301}"), 1); // combining accent
        assert_eq!(visible_len("🦀x"), 3);
    }

    #[test]
    fn cjk_table_and_paragraph_fit_width() {
        let a = "## 标题\n\n| 名称 | 说明 |\n|---|---|\n| 终端渲染 | 这是一个很长的中文单元格需要换行处理继续添加汉字让它超过可用宽度从而触发单元格内部换行 |\n\n这是一段很长的中文段落用来验证换行不会超出终端宽度限制继续添加更多汉字直到超过八十列为止啊啊啊";
        let out = render_answer(a, &gate(RenderMode::Auto, true));
        for line in out.lines() {
            assert!(visible_len(line) <= 80, "line too wide ({}): {line:?}", visible_len(line));
        }
        // Table borders align: every │ line has the same visible width.
        let widths: Vec<usize> = out.lines().filter(|l| l.contains('│')).map(visible_len).collect();
        assert!(widths.len() > 2 && widths.iter().all(|w| *w == widths[0]), "{widths:?}");
    }

    #[test]
    fn bare_json_is_verbatim() {
        let a = "{\"answer\": 42, \"ok\": true}";
        assert_eq!(render_answer(a, &gate(RenderMode::Auto, true)), a);
    }
}

/// Streaming renderer: feed answer deltas as they arrive, get back
/// rendered text for each *completed block*. Markdown cannot be
/// rendered token-by-token — a table's column widths, a fence's
/// end, a list's numbering are only known when the block closes —
/// so chunks accumulate until a safe block boundary, then that
/// block renders once, fitted to width, and enters scrollback for
/// good. Paragraphs appear paragraph-by-paragraph; tables and
/// fences appear whole. That is the honest streaming granularity.
///
/// The first block is held if it is a fence (it may turn out to be
/// a lone command, which the gate returns verbatim for copying) —
/// released as soon as more content arrives, or at `finish`.
#[allow(dead_code)] // kept for a future streaming-output setting; see INTEGRATION notes
pub struct StreamRenderer {
    gate: Gate,
    buffer: String,
    held_first: Option<String>,
    emitted_any: bool,
}

#[allow(dead_code)] // see StreamRenderer note above
impl StreamRenderer {
    pub fn new(gate: Gate) -> StreamRenderer {
        StreamRenderer {
            gate,
            buffer: String::new(),
            held_first: None,
            emitted_any: false,
        }
    }

    fn raw_mode(&self) -> bool {
        self.gate.mode == RenderMode::Never
            || (self.gate.mode == RenderMode::Auto
                && (!self.gate.stdout_is_tty || self.gate.no_color || self.gate.term_dumb))
    }

    /// Feed one delta; returns text ready to write (often empty
    /// while a block is still incomplete).
    pub fn push(&mut self, delta: &str) -> String {
        if self.raw_mode() {
            return delta.to_string();
        }
        self.buffer.push_str(delta);
        let mut out = String::new();
        while let Some(block) = extract_block(&mut self.buffer, false) {
            out.push_str(&self.emit(block, false));
        }
        out
    }

    /// Flush whatever remains at end of answer.
    pub fn finish(&mut self) -> String {
        if self.raw_mode() {
            return String::new();
        }
        let mut out = String::new();
        while let Some(block) = extract_block(&mut self.buffer, true) {
            out.push_str(&self.emit(block, true));
        }
        if let Some(held) = self.held_first.take() {
            // Nothing followed it: it was the whole answer.
            out.push_str(&render_answer(&held, &self.gate));
            out.push('\n');
        }
        out
    }

    fn emit(&mut self, block: String, _final: bool) -> String {
        if block.trim().is_empty() {
            return String::new();
        }
        if !self.emitted_any && self.held_first.is_none() && block.trim_start().starts_with("```")
        {
            self.held_first = Some(block);
            return String::new();
        }
        let mut out = String::new();
        if let Some(held) = self.held_first.take() {
            out.push_str(&render_markdown(&held, self.gate.width));
            out.push_str("\n\n");
            self.emitted_any = true;
        }
        // Per-block gate: structure-free blocks stay verbatim,
        // structured blocks render. (render_answer's whole-answer
        // rules — lone fence, bare JSON — are handled by the
        // first-block hold and by finish().)
        if has_structure(&block) {
            out.push_str(&render_markdown(&block, self.gate.width));
        } else {
            out.push_str(block.trim_end());
        }
        out.push_str("\n\n");
        self.emitted_any = true;
        out
    }
}

#[allow(dead_code)] // stream-variant helper
fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

#[allow(dead_code)] // stream-variant helper
fn is_table_line(line: &str) -> bool {
    line.trim_start().starts_with('|')
}

#[allow(dead_code)] // stream-variant helper
fn is_list_line(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") {
        return true;
    }
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    !digits.is_empty()
        && (t[digits.len()..].starts_with(". ") || t[digits.len()..].starts_with(") "))
}

#[allow(dead_code)] // stream-variant helper
fn starts_block(line: &str) -> bool {
    let t = line.trim_start();
    is_fence(line)
        || is_table_line(line)
        || is_list_line(line)
        || t.starts_with('#')
        || t.starts_with('>')
        || t == "---"
        || t == "***"
}

/// Cut the first complete block out of `buffer`, if one is complete.
/// A block is complete when a following line proves it ended (blank
/// line, a line that cannot belong to it, a closing fence) — the
/// proving line stays in the buffer. With `final`, whatever remains
/// is the last block. Long paragraphs flush early at a sentence
/// boundary so a wall of prose still streams.
#[allow(dead_code)] // stream-variant helper
fn extract_block(buffer: &mut String, final_: bool) -> Option<String> {
    // Skip leading blank lines between blocks.
    let trimmed_len = buffer.len() - buffer.trim_start_matches(['\n', '\r']).len();
    if trimmed_len > 0 {
        buffer.drain(..trimmed_len);
    }
    if buffer.trim().is_empty() {
        if final_ {
            buffer.clear();
        }
        return None;
    }
    // Complete lines with their end offsets; a trailing partial
    // line is not yet evidence of anything.
    let mut lines: Vec<(usize, &str)> = Vec::new(); // (end offset incl \n, text)
    let mut start = 0;
    for (i, c) in buffer.char_indices() {
        if c == '\n' {
            lines.push((i + 1, buffer[start..i].trim_end_matches('\r')));
            start = i + 1;
        }
    }
    let first = lines.first().map(|(_, l)| *l).unwrap_or("");
    let cut: Option<usize> = if is_fence(first) {
        // Until the closing fence line.
        lines
            .iter()
            .skip(1)
            .find(|(_, l)| is_fence(l))
            .map(|(end, _)| *end)
    } else if first.trim_start().starts_with('#') || first.trim() == "---" {
        lines.first().map(|(end, _)| *end)
    } else if is_table_line(first) {
        // Until a blank or non-table line proves the table ended.
        lines
            .iter()
            .skip(1)
            .find(|(_, l)| l.trim().is_empty() || !is_table_line(l))
            .map(|(end, _)| end - (l_len(buffer, *end)))
            .or_else(|| {
                // Buffer ends right after a table line + newline and
                // more may come: wait, unless final.
                None
            })
    } else if is_list_line(first) {
        // List lines, indented continuations, and blank lines that
        // are followed by more list. Ends at a blank line followed
        // by non-list, or an unindented non-list line.
        let mut end = None;
        for (idx, (off, l)) in lines.iter().enumerate().skip(1) {
            if l.trim().is_empty() {
                match lines.get(idx + 1) {
                    Some((_, next)) if is_list_line(next) || next.starts_with("  ") => {}
                    Some(_) => {
                        end = Some(*off);
                        break;
                    }
                    None => break, // wait for the proving line
                }
            } else if is_list_line(l) || l.starts_with("  ") || l.starts_with('\t') {
                continue;
            } else {
                end = Some(off - l_len(buffer, *off));
                break;
            }
        }
        end
    } else if first.trim_start().starts_with('>') {
        lines
            .iter()
            .skip(1)
            .find(|(_, l)| l.trim().is_empty() || !l.trim_start().starts_with('>'))
            .map(|(end, _)| end - l_len(buffer, *end))
    } else {
        // Paragraph: until a blank line or a line that starts a
        // new block.
        let mut end = None;
        for (off, l) in lines.iter().skip(1) {
            if l.trim().is_empty() {
                end = Some(*off);
                break;
            }
            if starts_block(l) {
                end = Some(off - l_len(buffer, *off));
                break;
            }
        }
        end.or_else(|| {
            // Long-paragraph early flush at a sentence boundary,
            // only when inline markers look balanced.
            if buffer.len() > 1200 {
                let upto = &buffer[..1200];
                if upto.matches("**").count() % 2 == 0 && upto.matches('`').count() % 2 == 0 {
                    if let Some(pos) = upto.rfind(". ") {
                        return Some(pos + 1);
                    }
                }
            }
            None
        })
    };
    match cut {
        Some(n) if n > 0 => Some(buffer.drain(..n).collect()),
        _ if final_ => Some(std::mem::take(buffer)),
        _ => None,
    }
}

/// Length in bytes of the line ending at `end` (including its \n),
/// so a cut can be placed *before* the proving line.
#[allow(dead_code)] // stream-variant helper
fn l_len(buffer: &str, end: usize) -> usize {
    let before = &buffer[..end - 1]; // exclude the \n itself
    match before.rfind('\n') {
        Some(prev) => end - prev - 1,
        None => end,
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;

    fn stream_gate() -> Gate {
        Gate {
            mode: RenderMode::Auto,
            stdout_is_tty: true,
            no_color: false,
            term_dumb: false,
            width: 80,
        }
    }

    #[test]
    fn char_by_char_chunks_render_whole_answer() {
        let answer = "# Title\n\nSome **bold** text here.\n\n- one\n- two\n\n| A | B |\n|---|---|\n| x | y |\n\nDone.\n";
        let mut sr = StreamRenderer::new(stream_gate());
        let mut out = String::new();
        for c in answer.chars() {
            out.push_str(&sr.push(&c.to_string()));
        }
        out.push_str(&sr.finish());
        assert!(out.contains("Title"), "{out}");
        assert!(out.contains('•'), "{out}");
        assert!(out.contains('┌'), "{out}");
        assert!(!out.contains("**"), "{out}");
        for line in out.lines() {
            assert!(visible_len(line) <= 80, "too wide: {line:?}");
        }
    }

    #[test]
    fn table_held_until_complete() {
        let mut sr = StreamRenderer::new(stream_gate());
        assert_eq!(sr.push("| A | B |\n|---|---|\n| x | y |\n"), "");
        let out = sr.push("\nAfter.\n");
        assert!(out.contains('┌'), "{out}");
    }

    #[test]
    fn lone_fence_held_then_returned_verbatim() {
        let mut sr = StreamRenderer::new(stream_gate());
        assert_eq!(sr.push("```bash\ngit status\n```\n"), "");
        assert_eq!(sr.finish(), "git status\n");
    }

    #[test]
    fn fence_followed_by_prose_renders_as_code_block() {
        let mut sr = StreamRenderer::new(stream_gate());
        let mut out = sr.push("```rust\nfn main() {}\n```\n\nExplanation.\n");
        out.push_str(&sr.finish());
        assert!(out.contains("fn main()"), "{out}");
        assert!(out.contains("Explanation."), "{out}");
    }

    #[test]
    fn raw_gate_streams_verbatim_immediately() {
        let mut g = stream_gate();
        g.mode = RenderMode::Never;
        let mut sr = StreamRenderer::new(g);
        assert_eq!(sr.push("# Ti"), "# Ti");
        assert_eq!(sr.push("tle"), "tle");
        assert_eq!(sr.finish(), "");
    }

    #[test]
    fn plain_paragraph_streams_verbatim() {
        let mut sr = StreamRenderer::new(stream_gate());
        let mut out = sr.push("Just a plain answer.\n\n");
        out.push_str(&sr.finish());
        assert_eq!(out, "Just a plain answer.\n\n");
    }
}
