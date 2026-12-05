//! Tree rendering: an ID-free tree view of an outline (`--tree`).
//!
//! The default numbered format exists for machine consumers: ids are
//! stable across depths so `rrg get` can address sections, and the E6
//! evaluation reads ids. The tree format is the human reading view: it
//! renders the same outline model (nodes with ranges and children) as
//! an indented tree with no ids, grouping sections under the author's
//! own `#region` / `#TAG|Title` markers and expanding small leaf
//! sections into one line per statement. It never changes the outline
//! tree itself — grouping, folding, and statement summaries are all
//! rendering decisions, derived by rule from the tree plus the file's
//! source lines (see the derivation rules in
//! `results/powershell-root-outline-experiment.md`, "Tree output mode").
//!
//! Shape (from the pp.ps1 reference):
//! ```text
//! PowerPath.ps1: A script for managing command and path bookmarks ...
//! │  L1-19  Header: © 2025 Black-Ether (JoJo), Apache License 2.0
//! │
//! ├── 0.1 Parameter Definition                          L1-82
//! │     L20     [CmdletBinding(DefaultParameterSetName = 'Default')]
//! │     L21     param( … )  (57 lines)
//! ```
//! Containers (nodes with displayed children) render label-first with
//! the range right-aligned; leaf lines render range-first. A collapsed
//! node with children shows ` (N children)` (N = direct children in
//! the outline tree); a collapsed childless declaration leaf shows
//! ` (N lines)`.

use std::collections::HashMap;

use crate::model::{FileOutline, Section};
use crate::output::{InlineLine, RenderOpts, RenderedText};
use crate::rules::{estimate_tokens, normalize_ws, truncate};

/// Maximum leaf span (lines) expanded into per-statement detail lines.
/// Minimum length (lines) of a leading comment run to become a Header
/// node. A one- or two-line leading comment stays an ordinary section.
const HEADER_MIN_LINES: usize = 3;

/// Cap for the range column on label-first lines, so one very long
/// title cannot push every range far to the right.
const TITLE_COL_CAP: usize = 64;

/// Inline source lines for `rrg line --tree`, keyed by section
/// address (the same map `assign_inline_lines` builds for the
/// numbered format). `None` is the plain `--tree` outline.
type InlineMap = HashMap<*const Section, Vec<InlineLine>>;

/// A display node: a group, a section, or a statement detail line.
#[derive(Debug, Clone)]
struct TNode {
    /// Left-hand text: title (containers/sections) or summary (details).
    label: String,
    /// Displayed line range, 1-based inclusive. Leaf section lines
    /// show only the declaration line; containers show the full span.
    start: usize,
    end: usize,
    /// True for detail lines (range-first layout); false for
    /// containers/sections (label-first, range right-aligned).
    detail: bool,
    /// Suffix after the range (containers/sections) or after the
    /// label (details). Kept for future use; currently always empty.
    suffix: String,
    children: Vec<TNode>,
}

impl TNode {
    fn leaf(label: &str, start: usize, end: usize) -> Self {
        TNode { label: label.to_string(), start, end, detail: true, suffix: String::new(), children: Vec::new() }
    }

    fn container(label: &str, start: usize, end: usize, children: Vec<TNode>) -> Self {
        TNode { label: label.to_string(), start, end, detail: false, suffix: String::new(), children }
    }
}

/// One emitted line: either already-formatted raw text (title line,
/// `│` separator, blank line) or a node line awaiting column layout.
enum OutLine {
    Raw(String),
    Node {
        prefix: String,
        detail: bool,
        label: String,
        range: String,
        suffix: String,
        /// Target width of the range field for detail lines (max range
        /// width among the sibling details, set at flatten time).
        range_field: usize,
    },
}

/// Render one file's outline as a tree, reducing depth automatically
/// when `--max-tokens` would otherwise be exceeded (same contract as
/// `render_outline_text`).
pub(crate) fn render_outline_tree(outline: &FileOutline, lines: &[String], opts: &RenderOpts, inline: Option<&InlineMap>) -> RenderedText {
    let _span = crate::timing::Span::new("render-tree");
    let mut depth_used = opts.depth;
    let mut text = render_tree_at_depth(outline, lines, depth_used, opts, inline);
    if let Some(max) = opts.max_tokens {
        while estimate_tokens(&text) > max && depth_used > 0 {
            depth_used -= 1;
            text = render_tree_at_depth(outline, lines, depth_used, opts, inline);
        }
        if depth_used < opts.depth {
            let note = format!("# depth reduced {} -> {} to fit {} tokens\n", opts.depth, depth_used, max);
            return RenderedText { text: note + &text, depth_used, reduced: Some((opts.depth, depth_used)) };
        }
    }
    RenderedText { text, depth_used, reduced: None }
}

/// Render comment sections as a simple tree (for `--tree` with
/// `--comments`): the `comments:` delimiter, then each section as
/// a branch line with the title label-first and the range
/// right-aligned — the tree renderer's visual language, but
/// without statement expansion or `#region` grouping (a comment
/// section's range is code, not statements to expand, and its
/// nesting already comes from the combined rule). Always ends
/// with a trailing newline; an empty section is just the
/// delimiter line.
pub fn render_comments_tree(sections: &[Section], depth: usize, sig_len: usize) -> String {
    let mut out = String::new();
    out.push_str(crate::output::COMMENTS_DELIMITER);
    out.push('\n');
    if depth == 0 || sections.is_empty() {
        return out;
    }
    struct Row {
        prefix: String,
        label: String,
        range: String,
    }
    let mut rows: Vec<Row> = Vec::new();
    // (section, depth, prefix, is_last), iterative so a deep
    // comment tree cannot overflow the call stack.
    let mut stack: Vec<(&Section, usize, String, bool)> = Vec::new();
    for (i, s) in sections.iter().enumerate().rev() {
        stack.push((s, 1, String::new(), i + 1 == sections.len()));
    }
    while let Some((s, d, prefix, is_last)) = stack.pop() {
        if d > depth {
            continue;
        }
        let branch = if is_last { "└── " } else { "├── " };
        rows.push(Row {
            prefix: format!("{prefix}{branch}"),
            label: truncate(&s.description, sig_len),
            range: range_str(s.start_line, s.end_line),
        });
        let child_prefix = format!("{prefix}{}", if is_last { "    " } else { "│   " });
        let n = s.children.len();
        for (i, c) in s.children.iter().enumerate().rev() {
            stack.push((c, d + 1, child_prefix.clone(), i + 1 == n));
        }
    }
    // Column for the range on label-first lines: widest
    // (prefix + label), capped, at least 2 spaces before the range.
    let title_col = rows
        .iter()
        .map(|r| r.prefix.chars().count() + r.label.chars().count())
        .max()
        .unwrap_or(0)
        .min(TITLE_COL_CAP);
    for row in rows {
        let used = row.prefix.chars().count() + row.label.chars().count();
        let pad = if used >= title_col { 2 } else { title_col - used + 2 };
        out.push_str(&row.prefix);
        out.push_str(&row.label);
        out.push_str(&" ".repeat(pad));
        out.push_str(&row.range);
        out.push('\n');
    }
    out
}

fn render_tree_at_depth(outline: &FileOutline, lines: &[String], depth: usize, opts: &RenderOpts, inline: Option<&InlineMap>) -> String {
    let mut out = String::new();
    out.push_str(&file_title(outline, lines, opts.show_comments));
    out.push('\n');
    if depth == 0 {
        return out;
    }
    let (header, top, grouped) = build_forest(outline, lines, depth, opts, inline);
    let mut flat: Vec<OutLine> = Vec::new();
    if let Some(h) = header {
        flat.push(OutLine::Node {
            prefix: "│  ".to_string(),
            detail: true,
            label: h.label,
            range: range_str(h.start, h.end),
            suffix: String::new(),
            range_field: range_str(h.start, h.end).chars().count(),
        });
        flat.push(OutLine::Raw("│".to_string()));
    }
    for (i, node) in top.iter().enumerate() {
        if i > 0 && grouped {
            flat.push(OutLine::Raw(String::new()));
        }
        flatten_node(node, String::new(), i + 1 == top.len(), 0, &mut flat, true);
    }
    // Column for the range on label-first lines: widest
    // (prefix + label), capped, at least 2 spaces before the range.
    let mut title_col = 0usize;
    for line in &flat {
        if let OutLine::Node { prefix, detail: false, label, .. } = line {
            title_col = title_col.max(prefix.chars().count() + label.chars().count());
        }
    }
    let title_col = title_col.min(TITLE_COL_CAP);
    for line in flat {
        match line {
            OutLine::Raw(text) => {
                out.push_str(&text);
                out.push('\n');
            }
            OutLine::Node { prefix, detail, label, range, suffix, range_field } => {
                if detail {
                    let pad = range_field.saturating_sub(range.chars().count()) + 2;
                    out.push_str(&prefix);
                    out.push_str(&range);
                    out.push_str(&" ".repeat(pad));
                    out.push_str(&label);
                    out.push_str(&suffix);
                    out.push('\n');
                } else {
                    let used = prefix.chars().count() + label.chars().count();
                    let pad = if used >= title_col { 2 } else { title_col - used + 2 };
                    out.push_str(&prefix);
                    out.push_str(&label);
                    out.push_str(&" ".repeat(pad));
                    out.push_str(&range);
                    out.push_str(&suffix);
                    out.push('\n');
                }
            }
        }
    }
    out
}

/// Flatten a display node (and its subtree) into emit lines.
/// `prefix` is the continuation prefix inherited from ancestors;
/// `is_last` says whether this node is its parent's last child;
/// `det_field` is the range-field width for detail lines (set by the
/// parent from its detail children; 0 for non-detail nodes). `top`
/// marks a top-level node: top-level leaves render label-first with
/// a branch (they are the tree's first level), never as detail lines.
fn flatten_node(node: &TNode, prefix: String, is_last: bool, det_field: usize, out: &mut Vec<OutLine>, top: bool) {
    if node.detail && !top {
        // Detail lines carry no branch of their own: they sit under
        // the parent's child prefix.
        out.push(OutLine::Node {
            prefix,
            detail: true,
            label: node.label.clone(),
            range: range_str(node.start, node.end),
            suffix: node.suffix.clone(),
            range_field: det_field,
        });
        return;
    }
    let branch = if is_last { "└── " } else { "├── " };
    let child_prefix = format!("{}{}", prefix, if is_last { "    " } else { "│   " });
    out.push(OutLine::Node {
        prefix: format!("{prefix}{branch}"),
        detail: false,
        label: node.label.clone(),
        range: range_str(node.start, node.end),
        suffix: node.suffix.clone(),
        range_field: 0,
    });
    // Detail children share one range field: the widest range among
    // this node's detail children.
    let det_width = node
        .children
        .iter()
        .filter(|c| c.detail)
        .map(|c| range_str(c.start, c.end).chars().count())
        .max()
        .unwrap_or(0);
    let n = node.children.len();
    for (i, child) in node.children.iter().enumerate() {
        let last = i + 1 == n;
        flatten_node(child, child_prefix.clone(), last, det_width, out, false);
    }
}

fn range_str(start: usize, end: usize) -> String {
    if start == end {
        format!("L{start}")
    } else {
        format!("L{start}-{end}")
    }
}

// ---------------------------------------------------------------------
// Titles, headers, markers.
// ---------------------------------------------------------------------

/// Clean a comment/marker into a display title: strip a leading `#`
/// or `//`, a leading `region` keyword, a leading `T<digits>|` tag
/// (the author's tier tag), and a trailing `#word` tag; any other
/// `|` becomes a space. Whitespace is collapsed. (R3)
pub fn clean_title(text: &str) -> String {
    let mut t = text.trim().to_string();
    if let Some(rest) = t.strip_prefix('#') {
        t = rest.trim().to_string();
    } else if let Some(rest) = t.strip_prefix("//") {
        // A doc comment `///` (or `////`) leaves slashes behind
        // after the `//` strip; drop them all.
        t = rest.trim_start_matches('/').trim().to_string();
    }
    // A `region` keyword only when it is a whole word (not the start
    // of e.g. `Regional`).
    if t == "region" || t.starts_with("region ") || t.starts_with("region\t") {
        t = t["region".len()..].trim().to_string();
    }
    // First `|`: a `T<digits>` tag is dropped, anything else (e.g.
    // `0.1|`) becomes a space.
    if let Some(pos) = t.find('|') {
        let tag = t[..pos].to_string();
        let rest = t[pos + 1..].trim().to_string();
        let is_t_tag =
            tag.len() >= 2 && tag.starts_with('T') && tag[1..].chars().all(|c| c.is_ascii_digit());
        t = if is_t_tag { rest } else { format!("{tag} {rest}") };
    }
    // Trailing `#word` tag (e.g. `#Config`).
    if let Some(pos) = t.rfind('#') {
        let after = &t[pos + 1..];
        if !after.is_empty() && after.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
            t = t[..pos].trim().to_string();
        }
    }
    collapse_ws(&t)
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// True when a comment (already cleaned) looks like a section title:
/// it starts with a digit (`0.3 Set Configuration`, `4.2 Fallback …`,
/// `1. Import …`). Used to tell member-title comments apart from
/// ordinary remarks.
fn is_title_comment(cleaned: &str) -> bool {
    cleaned.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
}

/// True when a raw comment line matches a group-marker pattern:
/// `#region …` or `#T<digits>|…`. Group markers are titles for
/// groups, never for member nodes (R3).
fn is_group_marker(raw: &str) -> bool {
    let t = raw.trim();
    let t = t.strip_prefix('#').unwrap_or(t).trim();
    if t.starts_with("region") {
        return true;
    }
    // `#T<digits>|…`
    if let Some(pos) = t.find('|') {
        let tag = &t[..pos];
        return tag.len() >= 2 && tag.starts_with('T') && tag[1..].chars().all(|c| c.is_ascii_digit());
    }
    false
}

/// The file title line: `<basename>: <description>`. The description
/// is the `Purpose:` line of the leading comment block, verbatim
/// (one trailing `.` stripped); else the first content line of that
/// block; else the basename alone. (R1)
fn file_title(outline: &FileOutline, lines: &[String], show_comments: bool) -> String {
    let base = outline
        .path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&outline.path)
        .to_string();
    // With comments dropped (the default) the title is just the
    // basename — the description comes from the leading comment
    // block, which is not shown.
    if !show_comments {
        return base;
    }
    let desc = leading_block(lines).and_then(|(start, end)| {
        for line in &lines[start - 1..end.min(lines.len())] {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("Purpose:") {
                let mut d = rest.trim().to_string();
                if d.ends_with('.') {
                    d.pop();
                }
                return Some(d);
            }
        }
        // Fallback: first non-empty content line of the block.
        // A shebang (`#!…`) is not a description.
        for line in &lines[start - 1..end.min(lines.len())] {
            let t = line.trim();
            if t.starts_with("#!") {
                continue;
            }
            let t = t.trim_start_matches(['#', '<', '>', '/', '*', ' ', '"', '\'']).trim();
            if !t.is_empty() && !t.starts_with("File:") {
                return Some(t.to_string());
            }
        }
        None
    });
    match desc {
        Some(d) => format!("{base}: {d}"),
        None => base,
    }
}

/// The leading comment block: (start, end) 1-based inclusive.
/// A run of comment/blank lines from line 1 — a `<# … #>`, `/* … */`,
/// `""" … """` / `''' … '''` block, or `#` / `//` line comments —
/// stopping at the first code line. Returns `None` when line 1 is
/// code. The end excludes trailing blank lines.
fn leading_block(lines: &[String]) -> Option<(usize, usize)> {
    let first = lines.first()?.trim();
    if first.is_empty() {
        return None;
    }
    let is_comment_start = first.starts_with("<#")
        || first.starts_with("/*")
        || first.starts_with("\"\"\"")
        || first.starts_with("'''")
        || first.starts_with('#')
        || first.starts_with("//");
    if !is_comment_start {
        return None;
    }
    // Walk the block: track block-comment nesting for <# #> and
    // /* */; line comments and blanks continue the run.
    let mut i = 0usize; // 0-based index into lines
    let mut block: Option<&str> = None; // closing delimiter, if inside one
    let mut last_content = 0usize;
    while i < lines.len() {
        let t = lines[i].trim();
        if let Some(close) = block {
            last_content = i + 1;
            if t.contains(close) {
                block = None;
            }
            i += 1;
            continue;
        }
        if t.is_empty() {
            i += 1;
            continue;
        }
        if t.starts_with("<#") {
            // A one-line `<# … #>` block does not open a run.
            if t[2..].contains("#>") {
                last_content = i + 1;
                i += 1;
                continue;
            }
            block = Some("#>");
            last_content = i + 1;
            i += 1;
            continue;
        }
        if t.starts_with("/*") {
            if t[2..].contains("*/") {
                last_content = i + 1;
                i += 1;
                continue;
            }
            block = Some("*/");
            last_content = i + 1;
            i += 1;
            continue;
        }
        if t.starts_with("\"\"\"") || t.starts_with("'''") {
            let q = &t[..3];
            if t[3..].contains(q) {
                last_content = i + 1;
                i += 1;
                continue;
            }
            block = Some(q);
            last_content = i + 1;
            i += 1;
            continue;
        }
        if t.starts_with('#') || t.starts_with("//") {
            // A group marker ends the header block: the marker line
            // is the first group's title, not header text (R2/R3).
            if is_group_marker(t) {
                break;
            }
            last_content = i + 1;
            i += 1;
            continue;
        }
        break;
    }
    if last_content < HEADER_MIN_LINES {
        return None;
    }
    Some((1, last_content))
}

/// The Header child node for the leading comment block, or `None`
/// when there is no qualifying block. Summary = `© <rest>` from a
/// `Copyright <rest>` line, plus `, <name> <version>` from a
/// `Licensed under the <name>, Version <version>` line; else the
/// first content line. (R2)
fn leading_header(lines: &[String]) -> Option<TNode> {
    let (start, end) = leading_block(lines)?;
    let mut copyright: Option<String> = None;
    let mut license: Option<String> = None;
    for line in &lines[start - 1..end.min(lines.len())] {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Copyright") {
            copyright = Some(format!("© {}", rest.trim()));
        }
        if let Some(rest) = t.strip_prefix("Licensed under the ") {
            // `Apache License, Version 2.0 (the "License");` -> `Apache License 2.0`
            let name = rest.split(',').next().unwrap_or(rest).trim();
            let version = rest
                .split("Version")
                .nth(1)
                .map(|v| v.trim().trim_matches(|c: char| !c.is_ascii_digit() && c != '.').to_string())
                .unwrap_or_default();
            license = Some(if version.is_empty() { name.to_string() } else { format!("{name} {version}") });
        }
    }
    let summary = match (copyright, license) {
        (Some(c), Some(l)) => Some(format!("{c}, {l}")),
        (Some(c), None) => Some(c),
        (None, Some(l)) => Some(l),
        (None, None) => None,
    };
    let summary = summary.or_else(|| {
        lines[start - 1..end.min(lines.len())]
            .iter()
            .filter(|l| !l.trim().starts_with("#!"))
            .map(|l| l.trim().trim_start_matches(['#', '<', '>', '/', '*', ' ', '"', '\'']).trim().to_string())
            .find(|t| !t.is_empty() && !t.starts_with("File:"))
    })?;
    Some(TNode {
        label: format!("Header: {summary}"),
        start,
        end,
        detail: true,
        suffix: String::new(),
        children: Vec::new(),
    })
}

/// A group marker found in the source lines.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MarkerKind {
    RegionOpen,
    PlainOpen,
    RegionClose,
}

#[derive(Debug, Clone)]
struct Marker {
    line: usize, // 1-based
    kind: MarkerKind,
    title: String, // cleaned title (empty for RegionClose)
}

/// Scan source lines for group markers (R3): `#region <tag>|<title>`
/// opens a region group, `#<tag>|<title>` with a `T<digits>` tag
/// opens a plain group, `#endregion` closes the innermost region.
/// Only unindented (column-0) markers create groups: indented
/// `#region` lines inside a block (e.g. inside a `switch`) are
/// nested regions, not top-level groups.
fn scan_markers(lines: &[String]) -> Vec<Marker> {
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with(|c: char| c.is_whitespace()) {
            continue;
        }
        let t = line.trim();
        if !t.starts_with('#') {
            continue;
        }
        let after_hash = t[1..].trim();
        if after_hash.starts_with("endregion") {
            out.push(Marker { line: i + 1, kind: MarkerKind::RegionClose, title: String::new() });
        } else if let Some(rest) = after_hash.strip_prefix("region") {
            out.push(Marker { line: i + 1, kind: MarkerKind::RegionOpen, title: clean_title(rest) });
        } else if let Some(pos) = after_hash.find('|') {
            let tag = &after_hash[..pos];
            if tag.len() >= 2 && tag.starts_with('T') && tag[1..].chars().all(|c| c.is_ascii_digit()) {
                out.push(Marker { line: i + 1, kind: MarkerKind::PlainOpen, title: clean_title(after_hash) });
            }
        }
    }
    out
}

/// A titled group: the author's own sectioning (R3).
#[derive(Debug, Clone)]
struct Group {
    title: String,
    region: bool,
    start: usize, // 1-based inclusive
    end: usize,   // 1-based inclusive
}

/// Tile the file into groups from the opener markers: the first group
/// starts at line 1, each later group at its marker line; each group
/// ends at the line before the next group's marker (the last group
/// ends at the end of the file). Region-close markers do not move
/// boundaries — they only confirm the region ends inside its group.
fn partition_groups(markers: &[Marker], total_lines: usize) -> Vec<Group> {
    let openers: Vec<&Marker> = markers
        .iter()
        .filter(|m| matches!(m.kind, MarkerKind::RegionOpen | MarkerKind::PlainOpen))
        .collect();
    if openers.is_empty() || total_lines == 0 {
        return Vec::new();
    }
    let mut groups = Vec::new();
    for (i, m) in openers.iter().enumerate() {
        let start = if i == 0 { 1 } else { m.line };
        let end = if i + 1 < openers.len() { openers[i + 1].line - 1 } else { total_lines };
        if end < start {
            continue;
        }
        groups.push(Group {
            title: m.title.clone(),
            region: matches!(m.kind, MarkerKind::RegionOpen),
            start,
            end,
        });
    }
    groups
}

// ---------------------------------------------------------------------
// Display-tree construction.
// ---------------------------------------------------------------------

/// Build the display forest: an optional Header node plus the
/// top-level nodes (groups, or bare sections when the file has no
/// author markers). Returns the header, the top nodes, and whether
/// the top level is grouped (blank separators go between groups
/// only, never between bare sections). `depth` is the requested
/// section-nesting depth.
fn build_forest(
    outline: &FileOutline,
    lines: &[String],
    depth: usize,
    opts: &RenderOpts,
    inline: Option<&InlineMap>,
) -> (Option<TNode>, Vec<TNode>, bool) {
    let total = outline.total_lines;
    let markers = scan_markers(lines);
    let groups = partition_groups(&markers, total);
    let header = if opts.show_comments { leading_header(lines) } else { None };
    let header_range = header.as_ref().map(|h| (h.start, h.end));
    let mut top: Vec<TNode> = Vec::new();
    if groups.is_empty() {
        let mut i = 0;
        while i < outline.sections.len() {
            let (nodes, used) = build_member(&outline.sections, i, lines, depth, 1, header_range, opts, inline);
            top.extend(nodes);
            i += used.max(1);
        }
    } else {
        for g in &groups {
            let members = build_group_members(g, &outline.sections, lines, depth, header_range, opts, inline);
            if members.is_empty() {
                continue;
            }
            let label = if g.region { format!("{} (region)", g.title) } else { g.title.clone() };
            top.push(TNode::container(&label, g.start, g.end, members));
        }
    }
    (header, top, !groups.is_empty())
}

/// Members of one group: the top-level sections whose declaration
/// line falls in the group's range, in source order.
fn build_group_members(
    g: &Group,
    sections: &[Section],
    lines: &[String],
    depth: usize,
    header_range: Option<(usize, usize)>,
    opts: &RenderOpts,
    inline: Option<&InlineMap>,
) -> Vec<TNode> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < sections.len() {
        let d = decl_line(&sections[i], lines);
        if d < g.start || d > g.end {
            i += 1;
            continue;
        }
        let (nodes, used) = build_member(sections, i, lines, depth, 1, header_range, opts, inline);
        out.extend(nodes);
        i += used.max(1);
    }
    out
}

/// First non-blank, non-comment line of a section (1-based), or the
/// section start when the section holds only comments/blanks.
fn decl_line(s: &Section, lines: &[String]) -> usize {
    for n in s.start_line..=s.end_line {
        if let Some(text) = lines.get(n - 1) {
            let t = text.trim();
            if !t.is_empty() && !t.starts_with('#') && !t.starts_with("//") {
                return n;
            }
        }
    }
    s.start_line
}

fn is_comment_line(text: &str) -> bool {
    let t = text.trim();
    t.starts_with('#')
        || t.starts_with("//")
        || t.starts_with("<#")
        || t.starts_with("/*")
        || t.starts_with("<!--")
}

/// True when a section is a `#region` / `#endregion` marker line:
/// consumed by its group, never shown as a node.
fn is_marker_section(s: &Section) -> bool {
    let t = s.description.trim();
    t.starts_with("#region") || t.starts_with("#endregion")
}

/// The attached comment of a section, when it is a member title:
/// cleaned text starting with a digit (`0.3 Set Configuration`,
/// `4.2 Fallback …`), and not a group marker. Group markers
/// (`#region …`, `#T<digits>|…`) are titles for groups, never for
/// member nodes (R3).
fn member_title(s: &Section) -> Option<String> {
    let raw = s.comment.as_ref()?;
    if is_group_marker(raw) {
        return None;
    }
    let cleaned = clean_title(raw);
    if is_title_comment(&cleaned) {
        Some(cleaned)
    } else {
        None
    }
}

/// Build one top-level section (at `sections[idx]`) into display
/// nodes. Returns the nodes and how many sections were consumed
/// (more than one when an if-chain merge absorbs following
/// elseif/else siblings).
#[allow(clippy::too_many_arguments)]
fn build_member(
    sections: &[Section],
    idx: usize,
    lines: &[String],
    depth: usize,
    cur_depth: usize,
    header_range: Option<(usize, usize)>,
    opts: &RenderOpts,
    inline: Option<&InlineMap>,
) -> (Vec<TNode>, usize) {
    let s = &sections[idx];
    if is_marker_section(s) {
        return (Vec::new(), 1);
    }
    if let Some((hs, he)) = header_range {
        if s.start_line >= hs && s.end_line <= he {
            return (Vec::new(), 1);
        }
        if s.start_line <= he && s.end_line > he {
            // Straddling the header end: only the post-header lines
            // survive, as statement detail lines (pp.ps1's
            // `[CmdletBinding]` line under group 0.1).
            let details = expand_lines_as_details(lines, he + 1, s.end_line, opts.show_comments);
            return (details, 1);
        }
    }
    if s.kind == "comment" {
        return (vec![TNode::leaf(&clean_title(&s.description), s.start_line, s.end_line)], 1);
    }
    // Comment-headed code leaf with an assignment-if, followed by
    // an elseif/else chain: merge into one conditional node (R4).
    if s.kind == "code" && heading_comment(s, lines).is_some() {
        if let Some(merged) = try_merge_conditional(sections, idx, lines) {
            return merged;
        }
    }
    (vec![build_section_node(s, lines, depth, cur_depth, opts, inline, "", None)], 1)
}

/// A section's inline lines, if `rrg line --tree` asked for any.
fn inline_lines_for<'a>(s: &Section, inline: Option<&'a InlineMap>) -> &'a [InlineLine] {
    match inline.and_then(|m| m.get(&(s as *const Section))) {
        Some(v) => v,
        None => &[],
    }
}

/// A section's inline lines as detail leaves, each (line_no, node).
/// The label carries the `>` (target) or `|` (context) marker ahead
/// of the verbatim source line; the range is the single line. The
/// tree's own detail layout (range-first, under the section's child
/// prefix) does the rest — no column alignment is needed here.
fn inline_detail_nodes(s: &Section, inline: Option<&InlineMap>) -> Vec<(usize, TNode)> {
    inline_lines_for(s, inline)
        .iter()
        .map(|l| {
            let mark = if l.is_target { '>' } else { '|' };
            (l.line_no, TNode::leaf(&format!("{mark} {}", l.text), l.line_no, l.line_no))
        })
        .collect()
}

/// A section's own declaration line: the first line in its range
/// whose whitespace-normalized text equals its description (the
/// description is that line, normalized). A section's range can
/// start above that line on a folded-in header comment, and a
/// parent and its first child can share that start — ordering
/// children by the range start would put the child ahead of a
/// parent's own declaration line. Falls back to the range start
/// for sections whose description matches no line (synthetic
/// groups).
fn own_start(s: &Section, lines: &[String]) -> usize {
    if s.description.is_empty() {
        return s.start_line;
    }
    (s.start_line..=s.end_line)
        .find(|&n| lines.get(n - 1).is_some_and(|l| normalize_ws(l) == s.description))
        .unwrap_or(s.start_line)
}

/// Merge child section nodes with a section's inline detail lines,
/// in source order (by each child's own declaration line, and each
/// inline line's number). An inline line sorts before a child
/// starting on the same line, matching the numbered format.
fn merge_inline(children: Vec<(usize, TNode)>, inline_nodes: Vec<(usize, TNode)>) -> Vec<TNode> {
    // Inline lines first, then children: the stable sort keeps an
    // inline line ahead of a child starting on the same line,
    // matching the numbered format.
    let mut items: Vec<(usize, TNode)> = inline_nodes;
    items.extend(children);
    items.sort_by_key(|(k, _)| *k);
    items.into_iter().map(|(_, n)| n).collect()
}

/// Mark detail lines that contain a requested (target) or context
/// line: prefix the label with `> ` / `| `. For childless
/// code/imports sections whose lines are already shown as details,
/// this is how the requested lines stand out instead of being
/// duplicated as extra nodes.
fn mark_inline_details(details: &mut [TNode], lines: &[InlineLine]) {
    for l in lines {
        let mark = if l.is_target { '>' } else { '|' };
        if let Some(d) = details.iter_mut().find(|d| d.start <= l.line_no && l.line_no <= d.end) {
            if !d.label.starts_with('>') && !d.label.starts_with('|') {
                d.label = format!("{mark} {}", d.label);
            }
        }
    }
}

/// Render one section as a display node (container or leaf line).
/// `prefix` is the compressed-path prefix built from wrapper links
/// above this section (empty when there are none); `head` is the
/// chain head's range, whose span the compressed row displays.
/// A wrapper link collapses into its single child at the same
/// display depth, extending the prefix with this wrapper's tree
/// title (condition paraphrase for `if` kinds, via
/// `section_title`) and keeping the outermost head's range — the
/// tree's half of the ONE shared promotion rule (Round D); the
/// text renderer resolves chains the same way. Children of a
/// rendered section start a fresh chain (empty prefix, no head).
fn build_section_node(
    s: &Section,
    lines: &[String],
    depth: usize,
    cur_depth: usize,
    opts: &RenderOpts,
    inline: Option<&InlineMap>,
    prefix: &str,
    head: Option<(usize, usize)>,
) -> TNode {
    if s.is_wrapper_link() {
        let child = &s.children[0];
        let mut prefix = prefix.to_string();
        // Same-line dedupe (same `start_line` proxy as the text
        // renderer): the child's description already carries that
        // line, so the wrapper's part is skipped.
        if s.start_line != child.start_line {
            let part = section_title(s, lines, opts);
            if prefix.is_empty() {
                prefix = part;
            } else {
                prefix = format!("{prefix} › {part}");
            }
        }
        let head = Some(head.unwrap_or((s.start_line, s.end_line)));
        return build_section_node(child, lines, depth, cur_depth, opts, inline, &prefix, head);
    }
    // Displayed range: the chain head's range when reached through
    // wrappers, else the section's own range.
    let (rstart, rend) = head.unwrap_or((s.start_line, s.end_line));
    let cend = extend_end(lines, rend);
    // A title formed from the section carries the compressed-path
    // prefix; titles formed from a comment do not get it twice
    // (the prefix is already on the container title).
    let title = |base: String| -> String {
        if prefix.is_empty() {
            base
        } else {
            format!("{prefix} › {base}")
        }
    };
    // A member-title comment makes the section a container titled by
    // the comment; the section itself is the first child (its own
    // declaration line, with no suffix of its own — the container
    // carries the collapse count), followed by its children when shown.
    if let Some(comment_title) = member_title(s) {
        let mut self_leaf = self_leaf_line(s, lines);
        self_leaf.suffix = String::new();
        let mut children: Vec<(usize, TNode)> = vec![(own_start(s, lines), self_leaf)];
        if cur_depth < depth {
            for c in &s.children {
                children.push((
                    own_start(c, lines),
                    build_section_node(c, lines, depth, cur_depth + 1, opts, inline, "", None),
                ));
            }
        }
        let children = merge_inline(children, inline_detail_nodes(s, inline));
        let node = TNode::container(&title(comment_title), rstart, cend, children);
            return node;
    }
    // A childless code/imports section headed by a comment becomes a
    // container titled by the comment, with one detail line per
    // statement inside it; a childless code/imports section with no
    // heading comment becomes a bare leaf (first statement + count).
    if s.children.is_empty() && (s.kind == "code" || s.kind == "imports") {
        // With comments dropped, a heading comment does not make
        // the section a container titled by that comment — it falls
        // through to the bare leaf, whose title comes from code.
        if opts.show_comments {
            if let Some(head_line) = heading_comment(s, lines) {
                let comment_title = clean_title(&lines[head_line - 1]);
                let mut details = expand_lines_as_details(lines, head_line + 1, s.end_line, opts.show_comments);
                mark_inline_details(&mut details, inline_lines_for(s, inline));
                return TNode::container(&title(comment_title), rstart, cend, details);
            }
        }
        let mut bare = build_bare_leaf(s, lines, opts.show_comments);
        if head.is_some() {
            bare.label = title(bare.label);
            bare.start = rstart;
            bare.end = rend;
        }
        let inline_nodes = inline_detail_nodes(s, inline);
        if inline_nodes.is_empty() {
            return bare;
        }
        // The container title is the section itself; the inline
        // lines are its children. (Keeping the bare leaf too would
        // show the first statement twice.)
        let children: Vec<TNode> = inline_nodes.into_iter().map(|(_, n)| n).collect();
        return TNode::container(&title(s.description.clone()), rstart, cend, children);
    }
    // Ordinary section: a container when its children are shown,
    // else a leaf line.
    if !s.children.is_empty() && cur_depth < depth {
        let label = title(section_title(s, lines, opts));
        let children: Vec<(usize, TNode)> = s
            .children
            .iter()
            .map(|c| {
                (
                    own_start(c, lines),
                    build_section_node(c, lines, depth, cur_depth + 1, opts, inline, "", None),
                )
            })
            .collect();
        let children = merge_inline(children, inline_detail_nodes(s, inline));
        return TNode::container(&label, rstart, cend, children);
    }
    let inline_nodes = inline_detail_nodes(s, inline);
    if inline_nodes.is_empty() {
        let mut leaf = self_leaf_line(s, lines);
        if head.is_some() {
            leaf.label = title(leaf.label);
            leaf.start = rstart;
            leaf.end = rend;
        }
        return leaf;
    }
    // The container title is the section itself; the inline lines
    // are its children. (Keeping the self-leaf too would show the
    // declaration twice, once summarized and once verbatim.)
    let children: Vec<TNode> = inline_nodes.into_iter().map(|(_, n)| n).collect();
    TNode::container(&title(section_title(s, lines, opts)), rstart, cend, children)
}

/// The heading comment of a childless section, if any: the
/// section's first non-blank line is a `#`/`//` comment line that
/// is not a group marker, and the section has no attached comment
/// (attached comments are member titles, handled separately).
/// Detected from the source lines, not from the model's `gap` flag:
/// profile sections carry the heading comment as their description
/// and are not gap leaves. Returns the comment's line number.
fn heading_comment(s: &Section, lines: &[String]) -> Option<usize> {
    if !s.children.is_empty() || s.comment.is_some() {
        return None;
    }
    let first = first_code_or_comment_line(s, lines)?;
    let text = lines.get(first - 1)?;
    if is_comment_line(text) && !is_group_marker(text) {
        Some(first)
    } else {
        None
    }
}

/// The section rendered as a single leaf line: its declaration
/// summary (condition paraphrase for if-kinds, folded declaration
/// otherwise), ranged on the declaration line only. (R5, R6)
fn self_leaf_line(s: &Section, _lines: &[String]) -> TNode {
    let decl = decl_line(s, _lines);
    let label = leaf_summary(s, _lines);
    let node = TNode::leaf(&label, decl, decl);
    node
}

/// Title of a section shown as a container: condition paraphrase for
/// if-kinds, else the description (truncated).
fn section_title(s: &Section, lines: &[String], opts: &RenderOpts) -> String {
    match s.kind.as_str() {
        "if" => simplify_condition(&condition_of(s, lines)),
        "elseif" => format!("elseif {}", simplify_condition(&condition_of(s, lines))),
        "else" => "else".to_string(),
        _ => truncate(&s.description, opts.sig_len),
    }
}

/// One-line summary of a section shown as a leaf line: condition
/// paraphrase for if-kinds (with the keyword dropped for `if`,
/// kept for `elseif`, bare for `else`), folded declaration
/// otherwise. (R5, R8)
fn leaf_summary(s: &Section, lines: &[String]) -> String {
    match s.kind.as_str() {
        "if" => simplify_condition(&condition_of(s, lines)),
        "elseif" => format!("elseif {}", simplify_condition(&condition_of(s, lines))),
        "else" => "else".to_string(),
        _ => fold_description(&s.description),
    }
}

/// The condition text of an if/elseif section: the text inside the
/// outer parens of its declaration line.
fn condition_of(s: &Section, lines: &[String]) -> String {
    let decl = decl_line(s, lines);
    let text = lines.get(decl - 1).map(|l| l.trim()).unwrap_or("");
    // Find the first '(' and its match.
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] != b'(' {
        i += 1;
    }
    if i >= bytes.len() {
        return text.to_string();
    }
    let mut depth = 0usize;
    let mut j = i;
    while j < bytes.len() {
        match bytes[j] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return text[i + 1..j].to_string();
                }
            }
            _ => {}
        }
        j += 1;
    }
    text[i + 1..].to_string()
}

/// Fold a declaration line at its last block opener: everything
/// before the last `{` (else last `(`), plus ` … ` and the closer.
/// `param(` -> `param( … )`; `switch ($X) {` -> `switch ($X) { … }`.
/// Openers inside strings or comments do not count: a `(` inside an
/// interpolated string such as `"…[$($x)]"` must not fold the line.
/// Lines without an opener outside strings are returned unchanged. (R5)
fn fold_description(desc: &str) -> String {
    let t = desc.trim();
    // A leading `}` closes the previous block (`} catch {`, `} else
    // {`): it is not part of this section's declaration.
    let t = t.strip_prefix('}').map(|s| s.trim()).unwrap_or(t);
    if let Some((pos, open)) = last_opener_outside_strings(t) {
        let head = t[..pos].trim_end();
        return if open == '{' {
            format!("{head} {{ … }}")
        } else {
            format!("{head}( … )")
        };
    }
    t.to_string()
}

/// Position and character of the last `{` outside strings/comments
/// in a line, else the last `(` outside strings/comments; `None`
/// when the line has neither. Tracks single/double-quoted strings
/// (backtick escape in double quotes, `''` escape in single quotes)
/// and stops at a `#` line comment.
fn last_opener_outside_strings(line: &str) -> Option<(usize, char)> {
    let chars: Vec<char> = line.chars().collect();
    // Byte offset of each char index, for slicing.
    let mut byte_of: Vec<usize> = Vec::with_capacity(chars.len() + 1);
    let mut b = 0usize;
    for ch in &chars {
        byte_of.push(b);
        b += ch.len_utf8();
    }
    byte_of.push(b);
    let mut last_brace: Option<usize> = None;
    let mut last_paren: Option<usize> = None;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '#' => break,
            '"' => {
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '`' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            '\'' => {
                i += 1;
                while i < chars.len() {
                    if chars[i] == '\'' {
                        if i + 1 < chars.len() && chars[i + 1] == '\'' {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i += 1;
            }
            '{' => {
                last_brace = Some(byte_of[i]);
                i += 1;
            }
            '(' => {
                last_paren = Some(byte_of[i]);
                i += 1;
            }
            _ => i += 1,
        }
    }
    match (last_brace, last_paren) {
        (Some(pos), _) => Some((pos, '{')),
        (None, Some(pos)) => Some((pos, '(')),
        (None, None) => None,
    }
}

/// First non-blank line of a section (1-based), or `None` when the
/// section holds only blanks.
fn first_code_or_comment_line(s: &Section, lines: &[String]) -> Option<usize> {
    for n in s.start_line..=s.end_line {
        if let Some(text) = lines.get(n - 1) {
            if !text.trim().is_empty() {
                return Some(n);
            }
        }
    }
    None
}

/// A bare `code` leaf (no leading comment): one line — the first
/// statement's summary over the leaf's full span. (R7)
fn build_bare_leaf(s: &Section, lines: &[String], show_comments: bool) -> TNode {
    // With comments dropped, the title is the section's own
    // description — the tiers already computed it from a code line,
    // so it never names a folded-in comment (not even a block
    // comment's interior lines, which a line-based check cannot see).
    if !show_comments {
        return TNode::leaf(&truncate(&s.description, 100), s.start_line, s.end_line);
    }
    let stmts = split_statements(lines, s.start_line, s.end_line);
    if stmts.is_empty() {
        return TNode::leaf(&truncate(&s.description, 100), s.start_line, s.end_line);
    }
    let mut vars: HashMap<String, String> = HashMap::new();
    let first = summarize_statement(lines, stmts[0].0, stmts[0].1, &mut vars);
    TNode::leaf(&first, s.start_line, s.end_line)
}

/// Expand a line range into statement detail lines (statement
/// splitting, same-variable merging, summaries). Comment lines
/// become detail lines with the cleaned comment text — unless
/// comments are dropped, in which case they are skipped entirely.
fn expand_lines_as_details(lines: &[String], start: usize, end: usize, show_comments: bool) -> Vec<TNode> {
    let stmts = split_statements(lines, start, end);
    let mut vars: HashMap<String, String> = HashMap::new();
    let mut details: Vec<TNode> = Vec::new();
    // (lhs var, start, end, rhs summary) of the previous assignment,
    // for same-variable merging (R7).
    let mut prev: Option<(String, usize, usize, String)> = None;
    // Block-comment state, for the comments-dropped case: a line
    // inside `<# … #>`, `/* … */` or `<!-- … -->` is a comment even
    // though it does not start with a comment marker.
    let mut in_block: Option<&str> = None;
    for (a, b) in stmts {
        let text = join_lines(lines, a, b);
        let t = text.trim();
        if t.is_empty() {
            prev = None;
            continue;
        }
        if !show_comments {
            if let Some(closer) = in_block {
                if t.contains(closer) {
                    in_block = None;
                }
                prev = None;
                continue;
            }
            // A block-comment opener on this statement: the whole
            // statement is a comment, and later statements are too
            // until the closer appears.
            let mut opens_block = false;
            for (opener, closer) in [("<#", "#>"), ("/*", "*/"), ("<!--", "-->")] {
                if let Some(pos) = t.find(opener) {
                    if !t[pos + opener.len()..].contains(closer) {
                        in_block = Some(closer);
                    }
                    opens_block = true;
                    break;
                }
            }
            if opens_block {
                prev = None;
                continue;
            }
        }
        if is_comment_line(t) {
            // Group-marker lines belong to their group and are never
            // detail lines (e.g. the `#T1|0.1 …` line straddling the
            // header end is already the group title).
            if is_group_marker(t) {
                prev = None;
                continue;
            }
            if !show_comments {
                prev = None;
                continue;
            }
            details.push(TNode::leaf(&clean_title(t), a, b));
            prev = None;
            continue;
        }
        if let Some((lhs, rhs)) = parse_assignment(&text) {
            let rhs_sum = summarize_rhs(&rhs, &vars);
            if let Some((plhs, pstart, _pend, prhs_sum)) = &prev {
                if rhs_mentions(&rhs, plhs) {
                    // Merge into the previous detail: the combined
                    // range, the later LHS, and the earlier summary
                    // substituted into the later RHS.
                    let merged_rhs = substitute_var(&rhs_sum, plhs, prhs_sum);
                    if let Some(last) = details.last_mut() {
                        last.end = b;
                        last.label = format!("{lhs} → {merged_rhs}");
                    }
                    vars.insert(lhs.clone(), merged_rhs.clone());
                    prev = Some((lhs, *pstart, b, merged_rhs));
                    continue;
                }
            }
            vars.insert(lhs.clone(), rhs_sum.clone());
            details.push(TNode::leaf(&format!("{lhs} → {rhs_sum}"), a, b));
            prev = Some((lhs, a, b, rhs_sum));
            continue;
        }
        details.push(TNode::leaf(&summarize_other(&text, &vars), a, b));
        prev = None;
    }
    details
}

fn join_lines(lines: &[String], start: usize, end: usize) -> String {
    lines[start - 1..end.min(lines.len())]
        .iter()
        .map(|l| l.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Try the if-chain merge (R4): a comment-headed gap leaf whose
/// lines hold an assignment-if (`$x = if (…) { … }`), followed by
/// elseif/else sibling sections. The merged node is titled by the
/// comment and spans the leaf plus the absorbed chain; its children
/// are one line per branch, labelled by the branch header line.
/// Returns the nodes and the number of sections consumed, or `None`
/// when the shape does not apply.
fn try_merge_conditional(
    sections: &[Section],
    idx: usize,
    lines: &[String],
) -> Option<(Vec<TNode>, usize)> {
    let s = &sections[idx];
    let first = first_code_or_comment_line(s, lines)?;
    if !is_comment_line(&lines[first - 1]) {
        return None;
    }
    // The assignment-if header line inside the leaf.
    let mut if_header: Option<usize> = None;
    for n in first + 1..=s.end_line {
        let t = lines.get(n - 1).map(|l| l.trim()).unwrap_or("");
        if t.contains("= if (") || t.contains("= if(") {
            if_header = Some(n);
            break;
        }
    }
    let if_header = if_header?;
    // Absorb following elseif/else siblings.
    let mut used = 1;
    let mut branches: Vec<(usize, usize, String)> = Vec::new(); // (header line, body start, kind)
    branches.push((if_header, if_header + 1, "if".to_string()));
    while idx + used < sections.len() {
        let next = &sections[idx + used];
        if next.kind == "elseif" || next.kind == "else" {
            branches.push((decl_line(next, lines), decl_line(next, lines) + 1, next.kind.clone()));
            used += 1;
        } else {
            break;
        }
    }
    if branches.len() < 2 {
        return None;
    }
    let title = clean_title(&lines[first - 1]);
    let end = extend_end(lines, sections[idx + used - 1].end_line);
    let mut children: Vec<TNode> = Vec::new();
    for (i, (header, body_start, kind)) in branches.iter().enumerate() {
        let body_end = if i + 1 < branches.len() {
            branches[i + 1].0 - 1
        } else {
            end
        };
        // Body summary: first statement of the branch body.
        let body_sum = first_statement_summary(lines, *body_start, body_end);
        let cond = if kind == "if" {
            condition_of_line(lines, *header)
        } else if kind == "elseif" {
            condition_of_line(lines, *header)
        } else {
            String::new()
        };
        let label = match kind.as_str() {
            "if" => format!("{} → {}", simplify_condition(&cond), body_sum),
            "elseif" => format!("elseif {} → {}", simplify_condition(&cond), body_sum),
            _ => format!("else → {body_sum}"),
        };
        children.push(TNode::leaf(&label, *header, *header));
    }
    let node = TNode::container(&title, s.start_line, end, children);
    Some((vec![node], used))
}

/// Condition text of an if/elseif header line (the text inside the
/// outer parens).
fn condition_of_line(lines: &[String], header: usize) -> String {
    let text = lines.get(header - 1).map(|l| l.trim()).unwrap_or("");
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] != b'(' {
        i += 1;
    }
    if i >= bytes.len() {
        return text.to_string();
    }
    let mut depth = 0usize;
    let mut j = i;
    while j < bytes.len() {
        match bytes[j] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return text[i + 1..j].to_string();
                }
            }
            _ => {}
        }
        j += 1;
    }
    text[i + 1..].to_string()
}

/// Summary of the first statement in a line range, or an empty
/// string when the range holds no statement.
fn first_statement_summary(lines: &[String], start: usize, end: usize) -> String {
    if start > end {
        return String::new();
    }
    let stmts = split_statements(lines, start, end);
    match stmts.first() {
        Some((a, b)) => {
            let mut vars: HashMap<String, String> = HashMap::new();
            summarize_statement(lines, *a, *b, &mut vars)
        }
        None => String::new(),
    }
}

/// Summarize one statement (a, b are 1-based inclusive line numbers).
/// Assignments return `$x → <rhs>`; anything else goes through the
/// command/other summarizer. Updates `vars` for assignments.
fn summarize_statement(
    lines: &[String],
    a: usize,
    b: usize,
    vars: &mut HashMap<String, String>,
) -> String {
    let text = join_lines(lines, a, b);
    let t = text.trim();
    if t.is_empty() {
        return String::new();
    }
    if is_comment_line(t) {
        return clean_title(t);
    }
    if let Some((lhs, rhs)) = parse_assignment(&text) {
        let rhs_sum = summarize_rhs(&rhs, vars);
        vars.insert(lhs.clone(), rhs_sum.clone());
        return format!("{lhs} → {rhs_sum}");
    }
    summarize_other(&text, vars)
}

/// Parse an assignment `<lhs> = <rhs>`. The LHS is a PowerShell
/// variable (`$var`, possibly dotted/scoped) or a bare identifier
/// (`name`, possibly dotted for attribute assignment, e.g.
/// `self.x = 5`). A leading declaration keyword (`let`, `const`,
/// `var`, `final`, `mut`) is skipped, so `let x = 5` parses as an
/// assignment to `x`. `==`, `=>`, `>=`, `<=`, `!=`, `:=`, `+=` are
/// not assignments. Returns (lhs, rhs).
fn parse_assignment(text: &str) -> Option<(String, String)> {
    let mut t = text.trim();
    loop {
        if let Some(found) = parse_assignment_inner(t) {
            return Some(found);
        }
        // Try again with one leading declaration keyword stripped
        // (`let mut x = 5` needs two passes). The as-is attempt runs
        // first, so a variable literally named `var` still parses.
        let mut stripped = false;
        for kw in ["let ", "const ", "var ", "final ", "mut "] {
            if let Some(rest) = t.strip_prefix(kw) {
                t = rest.trim_start();
                stripped = true;
                break;
            }
        }
        if !stripped {
            return None;
        }
    }
}

fn parse_assignment_inner(t: &str) -> Option<(String, String)> {
    let bytes = t.as_bytes();
    let start = if bytes.first() == Some(&b'$') { 1 } else { 0 };
    if start == 0 && !bytes.first().map(|c| c.is_ascii_alphabetic() || *c == b'_').unwrap_or(false) {
        return None;
    }
    let mut j = start;
    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'.' || bytes[j] == b':') {
        j += 1;
    }
    if j == start {
        return None;
    }
    let name = &t[..j];
    // A control/flow keyword cannot be an assignment target.
    if start == 0 {
        match name {
            "if" | "elif" | "elseif" | "else" | "for" | "foreach" | "while" | "return" | "import" | "from" | "def" | "class" | "fn" | "switch" | "try" | "catch" | "throw" | "new" | "in" | "of" | "do" => return None,
            _ => {}
        }
    }
    let rest = t[j..].trim_start();
    let rest = rest.strip_prefix('=')?;
    // `==` and `=>` are not assignments.
    if rest.starts_with('=') || rest.starts_with('>') {
        return None;
    }
    Some((name.to_string(), rest.trim().to_string()))
}

/// True when `rhs` references variable `var`. A `$`-name is
/// self-delimiting (only the char after it needs a boundary, so
/// `$foo` does not match `$foobar`); a bare name needs a word
/// boundary on both sides (so `x` does not match inside `max`).
fn rhs_mentions(rhs: &str, var: &str) -> bool {
    let needle = var; // includes the leading `$` for PowerShell names
    let mut start = 0;
    while let Some(pos) = rhs[start..].find(needle) {
        let abs = start + pos;
        let after = abs + needle.len();
        let after_ok = rhs.as_bytes().get(after).map(|c| !(c.is_ascii_alphanumeric() || *c == b'_' || *c == b'.')).unwrap_or(true);
        let before_ok = if needle.starts_with('$') {
            true
        } else {
            abs == 0 || !matches!(rhs.as_bytes()[abs - 1], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.')
        };
        if before_ok && after_ok {
            return true;
        }
        start = after;
    }
    false
}

/// Substitute `var` occurrences in a summary with `replacement`
/// (used when merging chained assignments). Same boundary rules as
/// `rhs_mentions`.
fn substitute_var(summary: &str, var: &str, replacement: &str) -> String {
    let mut out = String::new();
    let mut rest = summary;
    while let Some(pos) = rest.find(var) {
        let after = pos + var.len();
        let after_ok = rest.as_bytes().get(after).map(|c| !(c.is_ascii_alphanumeric() || *c == b'_' || *c == b'.')).unwrap_or(true);
        let before_ok = if var.starts_with('$') {
            true
        } else {
            pos == 0 || !matches!(rest.as_bytes()[pos - 1], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.')
        };
        if before_ok && after_ok {
            out.push_str(&rest[..pos]);
            out.push_str(replacement);
            rest = &rest[after..];
        } else {
            out.push_str(&rest[..after]);
            rest = &rest[after..];
        }
    }
    out.push_str(rest);
    out
}

/// Content of the last quoted (`'…'` or `"…"`) string in `text`,
/// or `None` when there is none.
fn last_quoted_string(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut last: Option<String> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' {
            let mut j = i + 1;
            let mut content = String::new();
            while j < chars.len() && chars[j] != c {
                content.push(chars[j]);
                j += 1;
            }
            if j < chars.len() {
                last = Some(content);
                i = j + 1;
            } else {
                break;
            }
        } else {
            i += 1;
        }
    }
    last
}

/// Extend an end line through following blank lines: a member
/// container's range runs through the trailing blank to the line
/// before the next member (R4). Stops at the first non-blank line
/// or the end of the file.
fn extend_end(lines: &[String], end: usize) -> usize {
    let mut e = end;
    while e < lines.len() && lines[e].trim().is_empty() {
        e += 1;
    }
    e
}
/// A control-flow header line (`if …:`, `while … {`, `for …:`),
/// returned with its trailing `:`/`{` stripped, or `None` when the
/// line does not start with a control keyword.
fn control_header(seg: &str) -> Option<String> {
    let first_tok = seg.split_whitespace().next().unwrap_or("");
    if matches!(first_tok, "if" | "elif" | "elseif" | "else" | "while" | "for" | "foreach" | "switch" | "try" | "catch" | "finally" | "unless" | "until" | "with") {
        let header = seg.trim_end_matches([':', '{', ' ', '\t']).trim();
        Some(truncate(header, 80))
    } else {
        None
    }
}

fn summarize_rhs(rhs: &str, vars: &HashMap<String, String>) -> String {
    let t = rhs.trim();
    // Here-string: show just the opener (`@"`), not the content.
    if t.starts_with("@\"") || t.starts_with("@'") {
        return if t.starts_with("@\"") { "@\"".to_string() } else { "@'".to_string() };
    }
    // Join-Path: `<path>\<child>`.
    if t.starts_with("Join-Path") {
        return join_path_summary(t, vars);
    }
    // Quoted literal.
    if (t.starts_with('"') && t.ends_with('"') && t.len() >= 2)
        || (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2)
    {
        return t[1..t.len() - 1].to_string();
    }
    // A bare variable: resolve through the map when known.
    if t.starts_with('$') && !t.contains(char::is_whitespace) {
        if let Some(v) = vars.get(t) {
            return v.clone();
        }
        return t.to_string();
    }
    // `[Type]@{ … }`: type plus the hashtable marker.
    if let Some(pos) = t.find("@{") {
        let head = t[..pos + 2].trim();
        return format!("{head} … }}");
    }
    truncate(t, 60)
}

/// Summarize `Join-Path -Path <A> -ChildPath <B>` as `<A>\<B>`,
/// where `$PSScriptRoot` renders as `<script dir>`, `$PWD` as
/// `<$PWD>`, other `$var` resolve through `vars` when known, and
/// literals lose their quotes.
fn join_path_summary(text: &str, vars: &HashMap<String, String>) -> String {
    let tokens = split_tokens(text);
    let mut path: Option<String> = None;
    let mut child: Option<String> = None;
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i].as_str() {
            "-Path" => {
                path = tokens.get(i + 1).cloned();
                i += 2;
            }
            "-ChildPath" => {
                child = tokens.get(i + 1).cloned();
                i += 2;
            }
            _ => i += 1,
        }
    }
    // Positional fallback: last two non-flag tokens.
    if path.is_none() || child.is_none() {
        let args: Vec<&String> = tokens.iter().skip(1).filter(|t| !t.starts_with('-')).collect();
        if path.is_none() {
            path = args.first().map(|s| (*s).clone());
        }
        if child.is_none() {
            child = args.last().map(|s| (*s).clone());
        }
    }
    let render = |v: Option<String>| -> String {
        match v.as_deref() {
            None => String::new(),
            Some("$PSScriptRoot") => "<script dir>".to_string(),
            Some("$PWD") => "<$PWD>".to_string(),
            Some(other) => {
                let bare = other.trim_matches(|c| c == '"' || c == '\'');
                if let Some(resolved) = vars.get(bare) {
                    resolved.clone()
                } else if let Some(resolved) = vars.get(other) {
                    resolved.clone()
                } else {
                    bare.to_string()
                }
            }
        }
    };
    let p = render(path);
    let c = render(child);
    if p.is_empty() {
        c
    } else if c.is_empty() {
        p
    } else {
        format!("{p}\\{c}")
    }
}

/// Split a line into whitespace-separated tokens, respecting single
/// and double quotes (quotes kept on the token).
fn split_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in text.chars() {
        match quote {
            Some(q) => {
                cur.push(ch);
                if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    cur.push(ch);
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                }
                c => cur.push(c),
            },
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Summarize a non-assignment statement: dot-source, command with
/// first argument + flags, bare expression, or the raw line. (R8)
fn summarize_other(text: &str, vars: &HashMap<String, String>) -> String {
    let t = text.trim();
    // Dot-source: `. <expr>` -> `dot-source <last quoted string>`.
    if let Some(rest) = t.strip_prefix(". ") {
        if let Some(f) = last_quoted_string(rest) {
            return format!("dot-source {f}");
        }
        return format!("dot-source {}", truncate(rest, 60));
    }
    // Pipeline: summarize the first segment.
    let first_seg = t.split(" | ").next().unwrap_or(t);
    // A control-flow header (`if …:`, `while … {`, `for …:`) is not
    // a command: show the header with its trailing `:`/`{` stripped.
    if let Some(header) = control_header(first_seg) {
        return header;
    }
    let tokens = split_tokens(first_seg);
    if tokens.is_empty() {
        return truncate(t, 80);
    }
    let cmd = &tokens[0];
    if cmd.starts_with('$') || cmd.starts_with('"') || cmd.starts_with('\'') || cmd.starts_with('[') {
        // Bare expression / literal statement.
        return truncate(t, 80);
    }
    // Command: first operand (`-Name`/`-Path` values count as the
    // operand) plus `-Flag` / `-Flag value` pairs.
    let mut operand: Option<String> = None;
    let mut flags: Vec<String> = Vec::new();
    let mut i = 1;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok == "-Name" || tok == "-Path" {
            if operand.is_none() {
                operand = tokens.get(i + 1).map(|v| resolve_var(v, vars));
            }
            i += 2;
        } else if tok.starts_with('-') {
            match tokens.get(i + 1) {
                Some(next) if !next.starts_with('-') => {
                    flags.push(format!("{tok} {next}"));
                    i += 2;
                }
                _ => {
                    flags.push(tok.clone());
                    i += 1;
                }
            }
        } else if operand.is_none() {
            operand = Some(resolve_var(tok, vars));
            i += 1;
        } else {
            i += 1;
        }
    }
    let mut out = cmd.clone();
    if let Some(op) = operand {
        // A quoted operand shows without its quotes.
        let op = op.trim_matches(|c| c == '"' || c == '\'');
        out.push(' ');
        out.push_str(&truncate(op, 60));
    }
    if !flags.is_empty() {
        out.push_str(&format!(" ({})", flags.join(", ")));
    }
    if t.contains(" | ") {
        out.push_str(" | …");
    }
    out
}

fn resolve_var(tok: &str, vars: &HashMap<String, String>) -> String {
    let bare = tok.trim_matches(|c| c == '"' || c == '\'');
    vars.get(bare).cloned().unwrap_or_else(|| vars.get(tok).cloned().unwrap_or_else(|| tok.to_string()))
}

/// Simplify a PowerShell condition into a readable paraphrase.
/// (R8) `$a.b` -> last segment, `Test-Path $x` -> `$x exists`,
/// `.ContainsKey('X')` -> `X bound`, `-eq` -> `=`, `-not (A -eq B)`
/// -> `A ≠ B`, `-and`/`-or`/`-not` -> `and`/`or`/`not`.
pub fn simplify_condition(cond: &str) -> String {
    let mut s = cond.trim().to_string();
    s = strip_outer_parens(&s);
    // `-not (A -eq B)` -> `A ≠ B` (before the generic `-eq` pass).
    s = simplify_not_eq(&s);
    // `Test-Path <x>` -> `<x> exists`.
    s = replace_test_path(&s);
    // `$x.ContainsKey('K')` -> `K bound`.
    s = replace_contains_key(&s);
    // `$env:X` / `$scope:X` -> `X`; `$a.b.c` -> `c`; `$_` stays.
    s = simplify_vars(&s);
    // Operators.
    for (from, to) in [
        ("-eq", "="),
        ("-ne", "≠"),
        ("-gt", ">"),
        ("-lt", "<"),
        ("-ge", "≥"),
        ("-le", "≤"),
        ("-in", "in"),
        ("-notin", "not in"),
        ("-and", "and"),
        ("-or", "or"),
        ("-not", "not"),
    ] {
        s = replace_word(&s, from, to);
    }
    s = strip_outer_parens(&s);
    s = simplify_in_lists(&s);
    collapse_ws(&s)
}

/// `$X in 'a', 'b', 'c'` -> `X in a / b / c`: a `-in` test against
/// a list of quoted literals renders as a slash-joined list with
/// the quotes dropped. Only runs of two or more literals are
/// rewritten; a single literal keeps its quotes.
fn simplify_in_lists(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(pos) = find_word(rest, "in") {
        // Parse a run of quoted literals after the `in`.
        let after = &rest[pos + 2..];
        let mut lits: Vec<String> = Vec::new();
        let mut cur = after;
        loop {
            let cur_t = cur.trim_start();
            let Some(q) = cur_t.chars().next() else { break };
            if q != '\'' && q != '"' {
                break;
            }
            let Some(end) = cur_t[1..].find(q) else { break };
            lits.push(cur_t[1..1 + end].to_string());
            cur = &cur_t[1 + end + 1..];
            let cur_t2 = cur.trim_start();
            if let Some(after_comma) = cur_t2.strip_prefix(',') {
                cur = after_comma;
            } else {
                break;
            }
        }
        if lits.len() >= 2 {
            out.push_str(&rest[..pos]);
            out.push_str("in ");
            out.push_str(&lits.join(" / "));
            rest = cur;
        } else {
            out.push_str(&rest[..pos + 2]);
            rest = &rest[pos + 2..];
        }
    }
    out.push_str(rest);
    out
}

/// Byte offset of `word` as a whole word in `s`, or `None`.
fn find_word(s: &str, word: &str) -> Option<usize> {
    let mut start = 0;
    while let Some(pos) = s[start..].find(word) {
        let abs = start + pos;
        let before_ok = abs == 0 || !s.as_bytes()[abs - 1].is_ascii_alphanumeric();
        let after_idx = abs + word.len();
        let after_ok = s.as_bytes().get(after_idx).map(|c| !c.is_ascii_alphanumeric()).unwrap_or(true);
        if before_ok && after_ok {
            return Some(abs);
        }
        start = after_idx;
    }
    None
}

/// Remove one layer of outer parens when the whole string is wrapped.
fn strip_outer_parens(s: &str) -> String {
    let t = s.trim();
    if !t.starts_with('(') || !t.ends_with(')') {
        return t.to_string();
    }
    let bytes = t.as_bytes();
    let mut depth = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 && i < bytes.len() - 1 {
                    return t.to_string(); // closes before the end
                }
            }
            _ => {}
        }
    }
    if depth == 0 {
        t[1..t.len() - 1].trim().to_string()
    } else {
        t.to_string()
    }
}

/// `-not (A -eq B)` -> `A ≠ B`; `-not (A -ne B)` -> `A = B`.
/// Only the innermost such pattern (no nested parens inside).
fn simplify_not_eq(s: &str) -> String {
    let mut out = s.to_string();
    loop {
        let Some(start) = out.find("-not") else { break };
        let after = out[start + 4..].trim_start();
        if !after.starts_with('(') {
            break;
        }
        let open = start + 4 + (out[start + 4..].len() - after.len());
        let Some(close) = out[open..].find(')') else { break };
        let inner = &out[open + 1..open + close];
        if inner.contains('(') || inner.contains(')') {
            break;
        }
        let replaced = if let Some((a, b)) = inner.split_once("-eq") {
            Some(format!("{} ≠ {}", a.trim(), b.trim()))
        } else if let Some((a, b)) = inner.split_once("-ne") {
            Some(format!("{} = {}", a.trim(), b.trim()))
        } else {
            None
        };
        match replaced {
            Some(r) => {
                out = format!("{}{}{}", &out[..start], r, &out[open + close + 1..]);
            }
            None => break,
        }
    }
    out
}

/// `Test-Path <x>` -> `<x> exists` (dropping a `variable:global:`
/// scope prefix from `<x>`).
fn replace_test_path(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(pos) = rest.find("Test-Path") {
        out.push_str(&rest[..pos]);
        let after = rest[pos + "Test-Path".len()..].trim_start();
        let end = after.find(|c: char| c.is_whitespace() || c == ')').unwrap_or(after.len());
        let mut target = &after[..end];
        if let Some(stripped) = target.strip_prefix("variable:global:") {
            target = stripped;
        } else if let Some(stripped) = target.strip_prefix("variable:") {
            target = stripped;
        }
        out.push_str(&format!("{target} exists"));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// `$x.ContainsKey('K')` (or `"K"`) -> `K bound`.
fn replace_contains_key(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(pos) = rest.find(".ContainsKey(") {
        // Find the `$…` before the `.ContainsKey(`.
        let before = &rest[..pos];
        let dollar = before.rfind('$').unwrap_or(before.len());
        let key_start = pos + ".ContainsKey(".len();
        let key_rest = &rest[key_start..];
        let (key, consumed) = if let Some(stripped) = key_rest.strip_prefix('\'') {
            let end = stripped.find('\'').unwrap_or(stripped.len());
            (stripped[..end].to_string(), 1 + end + 1)
        } else if let Some(stripped) = key_rest.strip_prefix('"') {
            let end = stripped.find('"').unwrap_or(stripped.len());
            (stripped[..end].to_string(), 1 + end + 1)
        } else {
            let end = key_rest.find(')').unwrap_or(key_rest.len());
            (key_rest[..end].trim().to_string(), end)
        };
        // Skip the closing `)`.
        let after_key = &key_rest[consumed..];
        let after_key = after_key.strip_prefix(')').unwrap_or(after_key);
        out.push_str(&before[..dollar]);
        out.push_str(&format!("{key} bound"));
        rest = after_key;
    }
    out.push_str(rest);
    out
}

/// `$env:X` / `$scope:X` -> `X`; `$a.b.c` -> `c`; `$_` stays.
fn simplify_vars(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() && (chars[i + 1].is_ascii_alphanumeric() || chars[i + 1] == '_') {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_' || chars[j] == '.' || chars[j] == ':') {
                j += 1;
            }
            let var = &s[i..];
            let var: String = var.chars().take(j - i).collect();
            if var == "$_" {
                out.push_str("$_");
            } else {
                // Last segment after `.` or `:`, with the leading
                // `$` dropped (`$configFilePath` -> `configFilePath`,
                // `$PSCmdlet.ParameterSetName` -> `ParameterSetName`,
                // `$env:PP_IS_NESTED_RUN` -> `PP_IS_NESTED_RUN`).
                let bare = var.trim_start_matches('$');
                let last = bare.rsplit(['.', ':']).next().unwrap_or(bare);
                out.push_str(last);
            }
            i = j;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Replace whole-word occurrences of `from` with `to` (so `-eq`
/// inside a word is untouched).
fn replace_word(s: &str, from: &str, to: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(pos) = rest.find(from) {
        let before_ok = pos == 0 || !rest.as_bytes()[pos - 1].is_ascii_alphanumeric();
        let after_idx = pos + from.len();
        let after_ok = rest.as_bytes().get(after_idx).map(|c| !c.is_ascii_alphanumeric()).unwrap_or(true);
        if before_ok && after_ok {
            out.push_str(&rest[..pos]);
            out.push_str(to);
            rest = &rest[after_idx..];
        } else {
            out.push_str(&rest[..after_idx]);
            rest = &rest[after_idx..];
        }
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------
// Statement splitting.
// ---------------------------------------------------------------------

/// One statement in a leaf: (start, end) 1-based inclusive lines.
type Stmt = (usize, usize);

/// Split a line range into statements by bracket balance, skipping
/// blanks and treating standalone comment lines as their own
/// statements. Strings, line/block comments, and here-strings are
/// skipped while counting brackets, so a `{` inside a string never
/// opens a block. A statement ends at a line where the bracket depth
/// returns to zero and the line does not end with a continuation
/// (`,`, `|`, or a trailing backtick).
fn split_statements(lines: &[String], start: usize, end: usize) -> Vec<Stmt> {
    let mut out: Vec<Stmt> = Vec::new();
    let mut stmt_start: Option<usize> = None;
    let mut depth: i32 = 0;
    let mut here: Option<&str> = None; // here-string closer: `"@` or `'@`
    let mut block: Option<&str> = None; // block-comment closer: `#>` or `*/`
    let mut n = start;
    while n <= end.min(lines.len()) {
        let raw = &lines[n - 1];
        let t = raw.trim();
        if let Some(close) = here {
            // Inside a here-string: the statement continues until a
            // line starting with the closer (`"@` / `'@` at line
            // start, per PowerShell). The closer line falls through
            // to the normal close check below, so the statement ends
            // on it (when the bracket depth is back to zero).
            if stmt_start.is_none() {
                stmt_start = Some(n);
            }
            if t.starts_with(close) {
                here = None;
            } else {
                n += 1;
                continue;
            }
        }
        if let Some(close) = block {
            if t.contains(close) {
                block = None;
            }
            if stmt_start.is_none() {
                stmt_start = Some(n);
            }
            n += 1;
            continue;
        }
        if t.is_empty() {
            // Blank lines end nothing, but a statement that already
            // closed stays closed; a blank inside an open bracket
            // just continues.
            n += 1;
            continue;
        }
        if is_comment_line(t) {
            // A standalone comment is its own statement — but only
            // when not mid-statement (a comment inside a bracket
            // group belongs to the enclosing statement).
            if stmt_start.is_none() || depth == 0 {
                if let Some(s) = stmt_start.take() {
                    out.push((s, n - 1));
                    depth = 0;
                }
                out.push((n, n));
                n += 1;
                continue;
            }
        }
        if stmt_start.is_none() {
            stmt_start = Some(n);
        }
        // A here-string opener (`@"` / `@'`) anywhere on the line
        // (e.g. `$text = @"`) starts a here-string; the statement
        // continues until the closer line. `scan_line_depth` detects
        // the opener and sets `here`.
        depth += scan_line_depth(t, &mut block, &mut here);
        if here.is_some() {
            n += 1;
            continue;
        }
        if depth <= 0 {
            depth = 0;
            let continues = t.ends_with(',') || t.ends_with('|') || t.ends_with('`');
            if !continues {
                if let Some(s) = stmt_start.take() {
                    out.push((s, n));
                }
            }
        }
        n += 1;
    }
    if let Some(s) = stmt_start.take() {
        out.push((s, end.min(lines.len())));
    }
    // Drop empty spans (can only arise from trailing blanks).
    out.retain(|(a, b)| a <= b);
    out
}

/// Net bracket depth change of one line, skipping strings and
/// comments. `block` is set when a `<#` / `/*` block comment opens
/// (the caller then skips lines until it closes). `here` is set when
/// a PowerShell here-string opens (`@"` / `@'` outside a string);
/// the caller then skips lines until the closer.
fn scan_line_depth(line: &str, block: &mut Option<&str>, here: &mut Option<&str>) -> i32 {
    let chars: Vec<char> = line.chars().collect();
    let mut depth: i32 = 0;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '#' {
            break; // rest of the line is a comment
        }
        if c == '<' && i + 1 < chars.len() && chars[i + 1] == '#' {
            *block = Some("#>");
            return depth;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            *block = Some("*/");
            return depth;
        }
        if c == '@' && i + 1 < chars.len() && (chars[i + 1] == '"' || chars[i + 1] == '\'') {
            // Here-string opener (`@"` / `@'`) outside a string:
            // the rest of the line is the here-string start.
            *here = Some(if chars[i + 1] == '"' { "\"@" } else { "'@" });
            return depth;
        }
        if c == '"' {
            // Double-quoted string, backtick escape.
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '`' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            continue;
        }
        if c == '\'' {
            // Single-quoted string, `''` escape.
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if i + 1 < chars.len() && chars[i + 1] == '\'' {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            i += 1;
            continue;
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    depth
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn clean_title_strips_doc_comment_slashes() {
        assert_eq!(clean_title("/// Tier selection for section extraction."), "Tier selection for section extraction.");
        assert_eq!(clean_title("// -----"), "-----");
        assert_eq!(clean_title("// A plain remark."), "A plain remark.");
    }

    #[test]
    fn clean_title_strips_tags_and_regions() {
        assert_eq!(clean_title("#T1|0.1 Parameter Definition"), "0.1 Parameter Definition");
        assert_eq!(clean_title("#region T1|0.2 Initial Setup"), "0.2 Initial Setup");
        assert_eq!(clean_title("#0.1| Set Configuration Variables"), "0.1 Set Configuration Variables");
        assert_eq!(
            clean_title("#Prepare Default Configuration Object |(Setup)#Config"),
            "Prepare Default Configuration Object (Setup)"
        );
        assert_eq!(
            clean_title("#0.2 Check for Configuration File |(Validation)"),
            "0.2 Check for Configuration File (Validation)"
        );
    }

    #[test]
    fn group_markers_are_regions_and_t_tags_only() {
        assert!(is_group_marker("#region T1|0.2 Initial Setup"));
        assert!(is_group_marker("#T1|0.1 Parameter Definition"));
        assert!(is_group_marker("region T1|1 Parameter Handling"));
        // Numbered comments are member titles, not groups.
        assert!(!is_group_marker("#1. Import required modules"));
        assert!(!is_group_marker("#0.3| Set Configuration"));
        assert!(!is_group_marker("#endregion"));
    }

    #[test]
    fn condition_paraphrases() {
        assert_eq!(simplify_condition("Test-Path $scriptConfPath"), "scriptConfPath exists");
        assert_eq!(
            simplify_condition("$PSBoundParameters.ContainsKey('Command')"),
            "Command bound"
        );
        assert_eq!(
            simplify_condition("$configFilePath -and (Test-Path $configFilePath)"),
            "configFilePath and (configFilePath exists)"
        );
        assert_eq!(
            simplify_condition("-not ($env:PP_IS_NESTED_RUN -eq 'true')"),
            "PP_IS_NESTED_RUN ≠ 'true'"
        );
        assert_eq!(
            simplify_condition("($Command -in 'add', 'remove', 'rename')"),
            "Command in add / remove / rename"
        );
        assert_eq!(
            simplify_condition("$PSCmdlet.ParameterSetName -eq 'HelpSwitch'"),
            "ParameterSetName = 'HelpSwitch'"
        );
        assert_eq!(
            simplify_condition("-not (Test-Path variable:global:PowerPathSizeCache)"),
            "not (PowerPathSizeCache exists)"
        );
    }

    #[test]
    fn assignment_parsing_covers_powershell_and_bare_names() {
        assert_eq!(
            parse_assignment("$configFilePath = if (Test-Path $x) {"),
            Some(("$configFilePath".to_string(), "if (Test-Path $x) {".to_string()))
        );
        assert_eq!(
            parse_assignment("VERSION = \"1.0.0\""),
            Some(("VERSION".to_string(), "\"1.0.0\"".to_string()))
        );
        assert_eq!(
            parse_assignment("$global:powerpathMappings = Get-X"),
            Some(("$global:powerpathMappings".to_string(), "Get-X".to_string()))
        );
        assert_eq!(
            parse_assignment("self.x = 5"),
            Some(("self.x".to_string(), "5".to_string()))
        );
        assert_eq!(parse_assignment("let x = 5"), Some(("x".to_string(), "5".to_string())));
        assert_eq!(parse_assignment("let mut x = 5"), Some(("x".to_string(), "5".to_string())));
        assert_eq!(parse_assignment("var = 5"), Some(("var".to_string(), "5".to_string())));
        assert_eq!(parse_assignment("x == 5"), None);
        assert_eq!(parse_assignment("x => y"), None);
        assert_eq!(parse_assignment("if x = 5"), None);
        assert_eq!(parse_assignment("import os"), None);
    }

    #[test]
    fn fold_is_string_aware_and_drops_leading_close_brace() {
        assert_eq!(
            fold_description("switch ($Command.ToLower()) {"),
            "switch ($Command.ToLower()) { … }"
        );
        assert_eq!(fold_description("param("), "param( … )");
        assert_eq!(fold_description("function Get-Greeting {"), "function Get-Greeting { … }");
        assert_eq!(fold_description("} catch {"), "catch { … }");
        assert_eq!(fold_description("} else {"), "else { … }");
        // The `(` lives inside a string: no fold.
        assert_eq!(
            fold_description("Write-Debug \"DEBUG [$($x)]\""),
            "Write-Debug \"DEBUG [$($x)]\""
        );
    }

    #[test]
    fn dot_source_takes_the_last_quoted_string() {
        assert_eq!(
            last_quoted_string("(Join-Path -Path $PSScriptRoot -ChildPath 'pp_globals.ps1')"),
            Some("pp_globals.ps1".to_string())
        );
        assert_eq!(last_quoted_string("$scriptPath"), None);
    }

    #[test]
    fn join_path_resolves_script_root_and_vars() {
        let vars: HashMap<String, String> = HashMap::new();
        assert_eq!(
            join_path_summary("Join-Path -Path $PSScriptRoot -ChildPath 'Lib\\help'", &vars),
            "<script dir>\\Lib\\help"
        );
        assert_eq!(
            join_path_summary("Join-Path -Path $PWD -ChildPath '.config'", &vars),
            "<$PWD>\\.config"
        );
        let mut vars: HashMap<String, String> = HashMap::new();
        vars.insert("$scriptConfPath".to_string(), "<script dir>\\.config".to_string());
        vars.insert("$configFileName".to_string(), "pp_settings.json".to_string());
        assert_eq!(
            join_path_summary(
                "Join-Path -Path $scriptConfPath -ChildPath $configFileName",
                &vars
            ),
            "<script dir>\\.config\\pp_settings.json"
        );
    }

    #[test]
    fn here_string_is_one_statement() {
        let lines: Vec<String> = [
            "$text = @\"",
            "A here-string holding braces { } and more } text.",
            "\"@",
            "$x = 1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(split_statements(&lines, 1, 4), vec![(1, 3), (4, 4)]);
    }

    #[test]
    fn statement_split_keeps_comments_and_brackets() {
        let lines: Vec<String> = ["# heading", "$a = 1", "$b = Join-Path -Path $a -ChildPath 'x'"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(split_statements(&lines, 1, 3), vec![(1, 1), (2, 2), (3, 3)]);
    }

    #[test]
    fn rhs_mention_needs_word_boundaries() {
        assert!(rhs_mentions(
            "Join-Path -Path $scriptConfPath -ChildPath $configFileName",
            "$scriptConfPath"
        ));
        assert!(rhs_mentions("foo($x)", "$x"));
        assert!(!rhs_mentions("$foobar", "$foo"));
        // A bare `x` does not match inside `max` (but the standalone
        // argument `x` in `max(x)` is found).
        assert!(!rhs_mentions("max(y, z)", "x"));
        assert!(rhs_mentions("max(x)", "x"));
        assert!(rhs_mentions("x + 1", "x"));
    }

    #[test]
    fn comments_tree_renders_simple_branch_tree() {
        // The comment section in `--tree` mode: the delimiter,
        // then branch lines label-first with the range
        // right-aligned — no statement expansion, no grouping.
        let mut parent = Section::new("comment", "1. Alpha", 1, 4);
        parent.children = vec![Section::new("comment", "1.1 Beta", 3, 4)];
        let sections = vec![parent, Section::new("comment", "2. Gamma", 5, 6)];
        let text = render_comments_tree(&sections, 2, 100);
        assert!(text.starts_with("comments:\n"), "{text}");
        assert!(text.contains("├── 1. Alpha"), "{text}");
        assert!(text.contains("│   └── 1.1 Beta"), "{text}");
        assert!(text.contains("└── 2. Gamma"), "{text}");
        assert!(text.contains("L1-4"), "{text}");
        assert!(text.contains("L3-4"), "{text}");
        // Depth 1 hides the child.
        let text = render_comments_tree(&sections, 1, 100);
        assert!(!text.contains("1.1 Beta"), "{text}");
        // Empty / depth 0 is the delimiter only.
        assert_eq!(render_comments_tree(&[], 2, 100), "comments:\n");
        assert_eq!(render_comments_tree(&sections, 0, 100), "comments:\n");
    }
}
