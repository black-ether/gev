//! Text and JSON rendering of outlines and `get` output.
//!
//! Text outline format (spec):
//! ```text
//! src/parser.rs  rust  412L
//! L1-12  | imports
//! L14-30 | struct Parser   // Recursive-descent parser state.
//! L33-41 |   fn new(src: &str) -> Self
//! ```
//! Range-first, like the comment-section script: the range is a
//! flat left column, padded to the widest displayed range so the
//! `|` separator aligns; the depth indent (two spaces per level)
//! goes after the `|`, before the kind, so the structure shows in
//! the description. `(+N)` marks hidden
//! descendants when folded by the depth limit. Section ids (`[N]`)
//! appear only with `--ids`, after the separator, so the range
//! column stays aligned in both modes. `get` prints `  42 | code`
//! lines (`--raw` removes prefixes). `line` prints the outline
//! with the requested lines inlined as code directly under their
//! section, `>` on requested lines and `|` on context lines, so a
//! line is highlighted without leaving the outline view.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::model::{FileOutline, Section, Stats};
use crate::rules::{compute_hidden_counts, estimate_tokens, truncate};

/// Rendering options shared by text and JSON output.
#[derive(Debug, Clone, Copy)]
pub struct RenderOpts {
    /// Maximum outline depth (0 = file header only).
    pub depth: usize,
    /// Maximum signature/description length (Unicode scalars).
    pub sig_len: usize,
    /// Maximum attached-comment length (Unicode scalars).
    pub comment_len: usize,
    /// Auto-reduce depth so the outline fits within N tokens.
    pub max_tokens: Option<usize>,
    /// Show section ids (`[N]`) in the text outline. Off by
    /// default: the range-first layout reads like the
    /// comment-section script, and ids are only needed when
    /// addressing sections with `rrg get`.
    pub show_ids: bool,
}

/// Result of rendering one file's outline as text.
#[derive(Debug, Clone)]
pub struct RenderedText {
    /// Full text (including the `# depth reduced …` note when reduced).
    pub text: String,
    /// Depth actually used (may be below the requested depth).
    pub depth_used: usize,
    /// `(requested, used)` when the depth was reduced, else `None`.
    pub reduced: Option<(usize, usize)>,
}

/// Header line for one file: path, language, and line count, e.g.
/// `src/parser.rs  rust  412L`. The tier and content hash are not
/// shown here (the tier is in JSON output and `--stats`; the hash
/// is kept in the model for `rrg get --hash` staleness warnings).
pub fn render_header(outline: &FileOutline) -> String {
    format!(
        "{}  {}  {}L",
        outline.path,
        outline.lang,
        outline.total_lines,
    )
}

/// Compute hidden-descendant counts for every section id at a depth
/// limit, without mutating the outline.
fn hidden_map(sections: &[Section], depth_limit: usize) -> HashMap<usize, usize> {
    let mut cloned: Vec<Section> = sections.to_vec();
    compute_hidden_counts(&mut cloned, depth_limit);
    let mut map = HashMap::new();
    // Iterative: the old recursive walk overflowed on very deep
    // trees (same class of bug as the tier-3 recursion fixed in P4).
    let mut stack: Vec<&Section> = cloned.iter().collect();
    while let Some(s) = stack.pop() {
        map.insert(s.id, s.hidden_descendants);
        stack.extend(s.children.iter());
    }
    map
}

/// Render one file's outline as text at a fixed depth (no
/// max-tokens reduction). Always ends with a trailing newline.
fn render_at_depth(outline: &FileOutline, depth: usize, opts: &RenderOpts) -> String {
    let mut out = String::new();
    out.push_str(&render_header(outline));
    out.push('\n');
    if depth == 0 {
        return out;
    }
    let hidden = hidden_map(&outline.sections, depth);
    render_sections(&outline.sections, 1, depth, opts, &hidden, None, &mut out);
    out
}

/// One source line to inject inline after a section in `rrg line`.
#[derive(Debug, Clone)]
struct InlineLine {
    /// 1-based line number.
    line_no: usize,
    /// True for a requested (target) line, false for a context line.
    is_target: bool,
    /// The source line text, verbatim.
    text: String,
}

/// Code lines to inject after a section's outline line in `rrg line`,
/// keyed by section id, plus the line-number width for alignment.
struct InlineCtx<'a> {
    by_section: &'a HashMap<usize, Vec<InlineLine>>,
    num_width: usize,
}

/// Render one file's outline as text, injecting the given source
/// lines inline after the outline line of the deepest displayed
/// section containing each line. Used by `rrg line`: the outline
/// is the base view, and the requested lines (plus `--context`
/// lines around them) appear as code directly under their section,
/// marked `>` for requested lines and `|` for context lines, so a
/// line is highlighted without leaving the outline. The source
/// text is shown verbatim — comments included — whatever
/// `--no-comments` does to the outline. Always ends with a
/// trailing newline.
pub fn render_outline_text_with_lines(
    outline: &FileOutline,
    opts: &RenderOpts,
    source_lines: &[String],
    show: &[(usize, bool)],
) -> String {
    let mut out = String::new();
    out.push_str(&render_header(outline));
    out.push('\n');
    if opts.depth == 0 {
        return out;
    }
    let hidden = hidden_map(&outline.sections, opts.depth);
    let (by_section, num_width) =
        assign_inline_lines(&outline.sections, opts.depth, source_lines, show);
    let inline = InlineCtx { by_section: &by_section, num_width };
    render_sections(&outline.sections, 1, opts.depth, opts, &hidden, Some(&inline), &mut out);
    out
}

/// Assign each (line_no, is_target) to the deepest displayed
/// section containing it, and collect the source text. Lines that
/// fall in a gap (no displayed section contains them — a blank
/// line between sections, or a comment dropped by
/// `--no-comments`) attach to the nearest preceding displayed
/// section, or the first section when there is none, so the code
/// block stays together and in order. Returns the map keyed by
/// section id and the line-number width (digits of the largest
/// shown line).
fn assign_inline_lines(
    sections: &[Section],
    depth_limit: usize,
    source_lines: &[String],
    show: &[(usize, bool)],
) -> (HashMap<usize, Vec<InlineLine>>, usize) {
    // Displayed sections in pre-order: (id, start, end, depth).
    let mut displayed: Vec<(usize, usize, usize, usize)> = Vec::new();
    let mut stack: Vec<(&Section, usize)> = sections.iter().rev().map(|s| (s, 1)).collect();
    while let Some((s, d)) = stack.pop() {
        if d > depth_limit {
            continue;
        }
        displayed.push((s.id, s.start_line, s.end_line, d));
        stack.extend(s.children.iter().rev().map(|c| (c, d + 1)));
    }
    let num_width = show
        .iter()
        .map(|(n, _)| n.to_string().len())
        .max()
        .unwrap_or(1);
    let mut by_section: HashMap<usize, Vec<InlineLine>> = HashMap::new();
    if displayed.is_empty() {
        return (by_section, num_width);
    }
    for &(line_no, is_target) in show {
        // Deepest displayed section containing this line.
        let mut best: Option<(usize, usize)> = None; // (depth, id)
        for &(id, start, end, d) in &displayed {
            if start <= line_no && line_no <= end && best.map_or(true, |(bd, _)| d > bd) {
                best = Some((d, id));
            }
        }
        let id = match best {
            Some((_, id)) => id,
            None => {
                // Gap line: nearest preceding displayed section
                // (largest end < line_no), else the first section.
                let mut prev: Option<(usize, usize)> = None; // (end, id)
                for &(id, _, end, _) in &displayed {
                    if end < line_no && prev.map_or(true, |(pe, _)| end > pe) {
                        prev = Some((end, id));
                    }
                }
                match prev {
                    Some((_, id)) => id,
                    None => displayed[0].0,
                }
            }
        };
        let text = source_lines
            .get(line_no - 1)
            .cloned()
            .unwrap_or_default();
        by_section
            .entry(id)
            .or_default()
            .push(InlineLine { line_no, is_target, text });
    }
    (by_section, num_width)
}

/// First whitespace-delimited token of `s` and the trimmed rest.
fn first_token(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim_start()),
        None => (s, ""),
    }
}

/// Strip a redundant leading kind keyword from a description, for
/// text rendering only. The stored model, JSON output, and `get`
/// are unaffected: they keep the full description.
///
/// Rules (generic across tiers; no per-language keywords beyond
/// the kind-equality check and the small modifier list):
/// * a leading `}` (else/elseif/catch chains) is skipped;
/// * a leading visibility qualifier is skipped: `pub`, or
///   `pub(...)`, possibly spanning tokens (`pub(in crate::x)`);
/// * for kind `fn`, the modifiers `async`, `const`, `unsafe`,
///   `extern` (any order) are skipped, plus an ABI string after
///   `extern` (e.g. `"C"`);
/// * if the next token then equals the kind exactly, it is stripped
///   — but only when the remainder still contains a letter, so a bare
///   `param(` (remainder `(`) is left alone, and so is a statement
///   that merely starts with a word equal to its kind (e.g. kind
///   `code`, description `code = 5`, which would otherwise mangle
///   to `= 5`). The brief specified an alphanumeric remainder check;
///   the letter check is a deliberate strengthening of it for this
///   case, recorded in ASSUMPTIONS.md.
/// Otherwise the description is returned unchanged.
fn dedup_kind_prefix(kind: &str, desc: &str) -> String {
    let mut rest = desc;
    // Leading closing brace of an else/elseif/catch chain.
    let (tok, after) = first_token(rest);
    if tok == "}" {
        rest = after;
    }
    // Visibility qualifiers.
    loop {
        let (tok, after) = first_token(rest);
        if tok == "pub" {
            rest = after;
        } else if tok.starts_with("pub(") {
            if tok.ends_with(')') {
                rest = after;
            } else {
                // `pub(in ...)` spans tokens until the closing paren.
                let mut r = after;
                let mut closed = false;
                while !r.is_empty() {
                    let (t, a) = first_token(r);
                    r = a;
                    if t.ends_with(')') {
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return desc.to_string();
                }
                rest = r;
            }
        } else {
            break;
        }
    }
    // `fn` modifiers.
    if kind == "fn" {
        loop {
            let (tok, after) = first_token(rest);
            match tok {
                "async" | "const" | "unsafe" => rest = after,
                "extern" => {
                    rest = after;
                    // `extern "C" fn ...`: skip the ABI string too.
                    let (t, a) = first_token(rest);
                    if t.starts_with('"') {
                        rest = a;
                    }
                }
                _ => break,
            }
        }
    }
    // The kind keyword itself. For `fn`, the keyword varies by
    // language (`fn` in Rust, `func` in Go, `def` in Python,
    // `function` in JS/Lua/PHP/PowerShell), so all of them match —
    // otherwise `fn func foo()` / `fn def foo()` / `fn function
    // foo()` keep the duplication the exact-equality check was
    // meant to remove.
    let (tok, after) = first_token(rest);
    let matches = tok == kind
        || (kind == "fn" && matches!(tok, "func" | "def" | "function"));
    if matches && after.chars().any(|c| c.is_alphabetic()) {
        after.to_string()
    } else {
        desc.to_string()
    }
}

/// Range string for a section: `L{start}` for a single line,
/// `L{start}-{end}` otherwise.
fn range_str(s: &Section) -> String {
    if s.start_line == s.end_line {
        format!("L{}", s.start_line)
    } else {
        format!("L{}-{}", s.start_line, s.end_line)
    }
}

/// Widest range string among the sections that will be displayed
/// at a depth limit (pre-order, same walk as `render_sections`).
/// The range column is padded to this width so the `|` separator
/// aligns; the depth indent goes after the `|`, so it does not
/// affect the range column.
fn max_range_width(sections: &[Section], depth_limit: usize) -> usize {
    let mut max = 0;
    let mut stack: Vec<(&Section, usize)> =
        sections.iter().rev().map(|s| (s, 1)).collect();
    while let Some((s, d)) = stack.pop() {
        if d > depth_limit {
            continue;
        }
        max = max.max(range_str(s).chars().count());
        stack.extend(s.children.iter().rev().map(|c| (c, d + 1)));
    }
    max
}

/// Render sections pre-order at a depth limit. Iterative
/// (explicit stack): the old version recursed once per depth level,
/// so rendering a very deep tree at a large `-d` could overflow.
/// A section deeper than the limit is skipped along with its
/// subtree, exactly as before.
///
/// Layout is range-first, like the comment-section script: the
/// range is a flat left column, padded to the widest displayed
/// range, then ` | `, then the depth indent (two spaces per level)
/// and the kind and description — so the `|` aligns at one column
/// and the structure shows in the description. Ids are shown only
/// with `--ids` (after the separator, so the range column stays
/// aligned in both modes): `L14-95 | [3] fn helpText() string {`.
/// One item in the `render_sections` work stack: a section to
/// render, or a source line to inject inline under its section
/// (with the indent depth of the section it belongs to).
enum RenderItem<'a> {
    Section(&'a Section, usize),
    CodeLine(&'a InlineLine, usize),
}

fn render_sections(
    sections: &[Section],
    depth: usize,
    depth_limit: usize,
    opts: &RenderOpts,
    hidden: &HashMap<usize, usize>,
    inline: Option<&InlineCtx<'_>>,
    out: &mut String,
) {
    let width = max_range_width(sections, depth_limit);
    let num_width = inline.map(|c| c.num_width).unwrap_or(1);
    let mut stack: Vec<RenderItem<'_>> = sections
        .iter()
        .rev()
        .map(|s| RenderItem::Section(s, depth))
        .collect();
    while let Some(item) = stack.pop() {
        match item {
            RenderItem::Section(s, d) => {
                if d > depth_limit {
                    continue;
                }
                let indent = "  ".repeat(d - 1);
                let desc = truncate(&dedup_kind_prefix(&s.kind, &s.description), opts.sig_len);
                let range = range_str(s);
                let range_padded = format!("{}{}", range, " ".repeat(width - range.chars().count()));
                let mut line = if opts.show_ids {
                    format!("{range_padded} | {indent}[{}] {} {}", s.id, s.kind, desc)
                } else {
                    format!("{range_padded} | {indent}{} {}", s.kind, desc)
                };
                if let Some(&h) = hidden.get(&s.id) {
                    if h > 0 {
                        line.push_str(&format!(" (+{h})"));
                    }
                }
                if let Some(c) = &s.comment {
                    line.push_str(&format!("   // {}", truncate(c, opts.comment_len)));
                }
                out.push_str(&line);
                out.push('\n');
                // The section's own code lines and its children,
                // interleaved in source order so the output reads
                // top to bottom the way the file does: a line of
                // the section's own code that sits between two
                // children prints between them, not bunched up
                // under the section header.
                let mut items: Vec<(usize, RenderItem<'_>)> = Vec::new();
                if let Some(ctx) = inline {
                    if let Some(lines) = ctx.by_section.get(&s.id) {
                        for l in lines {
                            items.push((l.line_no, RenderItem::CodeLine(l, d)));
                        }
                    }
                }
                for c in &s.children {
                    items.push((c.start_line, RenderItem::Section(c, d + 1)));
                }
                items.sort_by_key(|(k, _)| *k);
                for (_, it) in items.into_iter().rev() {
                    stack.push(it);
                }
            }
            RenderItem::CodeLine(l, indent_depth) => {
                // Same `N > code` / `N | code` style as
                // `get`/`find`, indented one level under the
                // section the line belongs to.
                let mark = if l.is_target { '>' } else { '|' };
                let indent = "  ".repeat(indent_depth);
                out.push_str(&format!(
                    "{}{:>num_width$} {} {}\n",
                    indent, l.line_no, mark, l.text,
                    num_width = num_width
                ));
            }
        }
    }
}

/// Render one file's outline as text, reducing depth automatically
/// when `--max-tokens` would otherwise be exceeded. The reduction
/// note (`# depth reduced 3 -> 1 to fit 800 tokens`) is the first
/// line of the output when it happens.
pub fn render_outline_text(outline: &FileOutline, opts: &RenderOpts) -> RenderedText {
    let _span = crate::timing::Span::new("render-text");
    let mut depth_used = opts.depth;
    let mut text = render_at_depth(outline, depth_used, opts);
    if let Some(max) = opts.max_tokens {
        while estimate_tokens(&text) > max && depth_used > 0 {
            depth_used -= 1;
            text = render_at_depth(outline, depth_used, opts);
        }
        if depth_used < opts.depth {
            let note = format!(
                "# depth reduced {} -> {} to fit {} tokens\n",
                opts.depth, depth_used, max
            );
            return RenderedText {
                text: note + &text,
                depth_used,
                reduced: Some((opts.depth, depth_used)),
            };
        }
    }
    RenderedText { text, depth_used, reduced: None }
}

/// Prune a section tree to `depth_used` (top-level depth 1) and set
/// hidden-descendant counts for the pruned view. Used for JSON.
/// Iterative (explicit stack of levels): a 10,000-deep tree must
/// not overflow.
fn prune_for_json(sections: &[Section], depth_used: usize) -> Vec<Section> {
    let mut cloned: Vec<Section> = sections.to_vec();
    compute_hidden_counts(&mut cloned, depth_used);
    let mut stack: Vec<(&mut Vec<Section>, usize)> = vec![(&mut cloned, 1)];
    while let Some((level, depth)) = stack.pop() {
        for s in level.iter_mut() {
            if depth >= depth_used {
                s.children = Vec::new();
            } else {
                stack.push((&mut s.children, depth + 1));
            }
        }
    }
    cloned
}

fn section_json_value(s: &Section, children: Vec<Value>) -> Value {
    json!({
        "id": s.id,
        "kind": s.kind,
        "description": s.description,
        "start_line": s.start_line,
        "end_line": s.end_line,
        "comment": s.comment,
        "synthetic": s.synthetic,
        "hidden_descendants": s.hidden_descendants,
        "children": children,
    })
}

/// Build the JSON value for a section tree, bottom-up and
/// iterative: children are converted before their parents (ids are
/// dense pre-order, so a per-id vector holds the results) — a
/// 10,000-deep tree must not overflow.
fn section_json(s: &Section) -> Value {
    // Post-order listing.
    let mut order: Vec<&Section> = Vec::new();
    let mut stack: Vec<&Section> = vec![s];
    let mut max_id = 0;
    while let Some(n) = stack.pop() {
        max_id = max_id.max(n.id);
        order.push(n);
        stack.extend(n.children.iter());
    }
    let mut built: Vec<Option<Value>> = Vec::with_capacity(max_id + 1);
    built.resize_with(max_id + 1, || None);
    for n in order.iter().rev() {
        // Defensive: a child id missing from `built` (a malformed
        // tree with non-dense ids) is skipped instead of panicking.
        let children: Vec<Value> = n
            .children
            .iter()
            .filter_map(|c| built.get_mut(c.id).and_then(|v| v.take()))
            .collect();
        built[n.id] = Some(section_json_value(n, children));
    }
    built[s.id].take().unwrap_or(Value::Null)
}

/// Render one file's outline as a single-line JSON object: header
/// fields, the section tree pruned to `depth_used` (full tree when
/// the requested depth covers it), and stats. Descriptions and
/// comments are full (untruncated) here — machines truncate.
/// `depth_note` is `Some("reduced 3 -> 1 to fit 800 tokens")` when
/// max-tokens reduction applied.
pub fn render_outline_json(
    outline: &FileOutline,
    depth_used: usize,
    depth_requested: usize,
    depth_note: Option<String>,
) -> String {
    let mut obj = json!({
        "path": outline.path,
        "lang": outline.lang,
        "tier": outline.tier.label(),
        "hash": outline.hash,
        "total_lines": outline.total_lines,
        "depth_requested": depth_requested,
        "depth_used": depth_used,
        "sections": prune_for_json(&outline.sections, depth_used)
            .iter()
            .map(section_json)
            .collect::<Vec<_>>(),
        "stats": outline.stats,
    });
    if let Some(note) = depth_note {
        obj["depth_note"] = Value::String(note);
    }
    serde_json::to_string(&obj).unwrap_or_else(|_| "{}".to_string())
}

/// One per-file stats line for stderr:
/// `stats path: synthetic_gap=12.5% sections=23 depths=[5,12,6] …`
pub fn render_stats_line(path: &str, stats: &Stats) -> String {
    let depths = stats
        .sections_by_depth
        .iter()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "stats {path}: synthetic_gap={:.1}% sections={} depths=[{depths}] median_len={:.1} max_len={} splits={} merges={} tier={} error_regions={:.1}% parse={:.1}ms",
        stats.synthetic_gap_line_share * 100.0,
        stats.total_sections,
        stats.median_section_len,
        stats.max_section_len,
        stats.splits,
        stats.merges,
        stats.tier.label(),
        stats.error_region_line_share * 100.0,
        stats.parse_time_ms,
    )
}

/// Run-total stats line for stderr. The median is the median of the
/// per-file medians (see `Stats::aggregate`).
pub fn render_stats_total(stats: &Stats) -> String {
    render_stats_line("total", stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{assign_ids, FileOutline, Section, Stats, Tier};

    fn sample_outline() -> FileOutline {
        let mut root = Section::new(0, "fn", "fn main() {", 1, 10);
        let mut child = Section::new(0, "code", "let x = 1;", 2, 3);
        child.children = vec![Section::new(0, "code", "nested", 3, 3)];
        root.children = vec![child];
        let mut sections = vec![root, Section::new(0, "fn", "fn other() {}", 11, 11)];
        assign_ids(&mut sections);
        FileOutline {
            path: "src/main.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: 11,
            tier: Tier::Generic,
            hash: "9f3a1c".to_string(),
            sections,
            stats: Stats::default(),
        }
    }

    fn opts(depth: usize) -> RenderOpts {
        RenderOpts { depth, sig_len: 100, comment_len: 80, max_tokens: None, show_ids: false }
    }

    #[test]
    fn text_header_and_depth_folding() {
        let o = sample_outline();
        let r = render_outline_text(&o, &opts(1));
        assert!(r.text.starts_with("src/main.rs  rust  11L\n"));
        // Depth 1: both top-level sections, first folded with (+2).
        // The kind keyword is de-duplicated in text rendering:
        // `fn fn main() {` would repeat the kind, so it renders
        // as `fn main() {`. Ranges are range-first, padded to the
        // widest displayed range (`L1-10` here, so `L11` is padded).
        assert!(r.text.contains("L1-10 | fn main() {"));
        assert!(r.text.contains("(+2)"));
        assert!(r.text.contains("| fn other() {}"));
        assert!(!r.text.contains("let x = 1;"));
        let r2 = render_outline_text(&o, &opts(2));
        // Depth 2: the nested section's range is flat (no indent
        // before it); the depth indent goes after the `|`, so the
        // description is indented two spaces.
        assert!(r2.text.contains("L2-3  |   code let x = 1;"));
        assert!(r2.text.contains("|   code let x = 1;"));
        assert!(r2.text.contains("(+1)"));
        assert!(!r2.text.contains("nested"));
        let r3 = render_outline_text(&o, &opts(3));
        assert!(r3.text.contains("nested"));
        assert!(!r3.text.contains("(+"));
    }

    #[test]
    fn dedup_kind_prefix_strips_leading_keyword() {
        // (kind, description) -> rendered description.
        let cases: &[(&str, &str, &str)] = &[
            ("fn", "pub fn parse() -> Cli {", "parse() -> Cli {"),
            ("fn", "fn main() {", "main() {"),
            ("fn", "pub async fn fetch() {", "fetch() {"),
            ("fn", "pub unsafe extern \"C\" fn f() {", "f() {"),
            ("fn", "const fn make() -> u8 {", "make() -> u8 {"),
            // `fn` synonyms by language: Go `func`, Python `def`,
            // JS/Lua/PHP/PowerShell `function`.
            ("fn", "func NewParser(src string) *Parser {", "NewParser(src string) *Parser {"),
            ("fn", "func main() {", "main() {"),
            ("fn", "def __init__(self, src):", "__init__(self, src):"),
            ("fn", "def greet(name):", "greet(name):"),
            ("fn", "function Get-Greeting {", "Get-Greeting {"),
            ("fn", "function double(int $n): int {", "double(int $n): int {"),
            // Bare synonym alone is unchanged (no letter in remainder).
            ("fn", "func", "func"),
            ("enum", "pub enum TierOpt {", "TierOpt {"),
            ("struct", "pub struct OutlineOpts {", "OutlineOpts {"),
            ("struct", "pub(crate) struct Foo {", "Foo {"),
            ("struct", "pub(in crate::x) struct Bar {", "Bar {"),
            ("mod", "mod tests {", "tests {"),
            ("switch", "switch ($Command.ToLower()) {", "($Command.ToLower()) {"),
            ("if", "if ($configFilePath -and (Test-Path $configFilePath)) {", "($configFilePath -and (Test-Path $configFilePath)) {"),
            ("elseif", "} elseif (Test-Path $x) {", "(Test-Path $x) {"),
            ("else", "} else {", "} else {"),
            // Guard: bare `param(` must not become `(`.
            ("param", "param(", "param("),
            // Bare kind alone is unchanged.
            ("fn", "fn", "fn"),
            // Kinds whose descriptions never start with the keyword.
            ("comment", "// hello", "// hello"),
            ("comment", "#region T1|0.2 Initial Setup", "#region T1|0.2 Initial Setup"),
            ("code", "let x = 1;", "let x = 1;"),
            ("code", "code = 5", "code = 5"),
            ("imports", "use std::collections::HashSet;", "use std::collections::HashSet;"),
            // Kind word later in the line, not first: unchanged.
            ("fn", "x fn y", "x fn y"),
            ("fn", "call_fn(x)", "call_fn(x)"),
            // Unbalanced `pub(`: give up, return unchanged.
            ("struct", "pub(incomplete struct Foo", "pub(incomplete struct Foo"),
        ];
        for (kind, desc, want) in cases {
            assert_eq!(dedup_kind_prefix(kind, desc), *want, "kind={kind} desc={desc}");
        }
    }

    #[test]
    fn depth_zero_is_header_only() {
        let o = sample_outline();
        let r = render_outline_text(&o, &opts(0));
        assert_eq!(r.text, "src/main.rs  rust  11L\n");
    }

    fn opts_ids(depth: usize) -> RenderOpts {
        RenderOpts { depth, sig_len: 100, comment_len: 80, max_tokens: None, show_ids: true }
    }

    #[test]
    fn ids_stable_across_depths() {
        // Same ids at every depth: ids come from the complete tree.
        // Ids appear only with --ids, so this test renders with
        // show_ids on.
        let o = sample_outline();
        let r1 = render_outline_text(&o, &opts_ids(1));
        let r3 = render_outline_text(&o, &opts_ids(3));
        for id in ["[1]", "[2]", "[3]", "[4]"] {
            assert!(r3.text.contains(id), "depth 3 missing {id}");
        }
        assert!(r1.text.contains("[1]"));
        assert!(r1.text.contains("[4]"));
    }

    #[test]
    fn max_tokens_reduces_depth_and_notes_it() {
        let o = sample_outline();
        let full = render_outline_text(&o, &opts(3));
        let full_tokens = full.text.chars().count() / 4;
        let r = render_outline_text(
            &o,
            &RenderOpts { depth: 3, sig_len: 100, comment_len: 80, max_tokens: Some(full_tokens - 1), show_ids: false },
        );
        assert!(r.reduced.is_some());
        assert!(r.depth_used < 3);
        assert!(r.text.starts_with("# depth reduced 3 ->"));
        assert!(r.text.contains("to fit"));
    }

    #[test]
    fn json_round_trips_and_carries_tier() {
        let o = sample_outline();
        let s = render_outline_json(&o, 3, 3, None);
        let v: Value = serde_json::from_str(&s).expect("valid JSON");
        assert_eq!(v["path"], "src/main.rs");
        assert_eq!(v["tier"], "generic");
        assert_eq!(v["hash"], "9f3a1c");
        assert_eq!(v["sections"][0]["id"], 1);
        assert_eq!(v["sections"][0]["children"][0]["id"], 2);
        assert_eq!(v["sections"][0]["children"][0]["children"][0]["id"], 3);
    }

    #[test]
    fn unicode_truncation_in_render() {
        let mut s = Section::new(0, "fn", "你好世界🎉🎉🎉🎉", 1, 1);
        s.comment = Some("😀😀😀😀😀".to_string());
        let o = FileOutline {
            path: "x".to_string(),
            lang: "text".to_string(),
            total_lines: 1,
            tier: Tier::Generic,
            hash: "aaaaaa".to_string(),
            sections: vec![s],
            stats: Stats::default(),
        };
        let r = render_outline_text(&o, &RenderOpts { depth: 1, sig_len: 3, comment_len: 2, max_tokens: None, show_ids: false });
        assert!(r.text.contains("你好世…"));
        assert!(r.text.contains("// 😀😀…"));
    }

    #[test]
    fn stats_line_formats() {
        let mut st = Stats::default();
        st.total_sections = 23;
        st.sections_by_depth = vec![5, 12, 6];
        st.synthetic_gap_line_share = 0.125;
        let line = render_stats_line("a.rs", &st);
        assert!(line.contains("synthetic_gap=12.5%"));
        assert!(line.contains("sections=23"));
        assert!(line.contains("depths=[5,12,6]"));
    }
}
