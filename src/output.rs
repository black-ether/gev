//! Text and JSON rendering of outlines.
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
//! descendants when folded by the depth limit. `line` prints the outline
//! with the requested lines inlined as code directly under their
//! section, `>` on requested lines, so a
//! line is highlighted without leaving the outline view.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::model::{FileOutline, Section, Stats};
use crate::rules::{compute_hidden_counts, estimate_tokens, normalize_ws, truncate};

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
    /// Show comments in the outline (`--show-comments`). Off by
    /// default: the tree's file title drops its comment-derived
    /// description and the `Header:` node is omitted.
    pub show_comments: bool,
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

/// Header line for one file: just the path. Language, line count,
/// tier, and hash are labels, not source, so they are not shown
/// here (they are still in JSON output and `--stats`).
pub fn render_header(outline: &FileOutline) -> String {
    outline.path.clone()
}

/// Render one file's outline as text at a fixed depth (no
/// max-tokens reduction). Always ends with a trailing newline.
/// `source_lines`, when given, lets the renderer show a
/// section's docstring / inner-doc lines as its first body
/// lines (see `render_sections`); without them those lines
/// cannot be shown verbatim and are simply omitted.
fn render_at_depth(
    outline: &FileOutline,
    depth: usize,
    opts: &RenderOpts,
    source_lines: Option<&[String]>,
) -> String {
    let mut out = String::new();
    out.push_str(&render_header(outline));
    out.push('\n');
    if depth == 0 {
        return out;
    }
    render_sections(&outline.sections, 1, depth, opts, None, source_lines, &mut out);
    out
}

/// One source line to inject inline after a section in `rrg line`.
/// Shared with the tree renderer, which injects the same lines as
/// detail leaves when `--tree` is set.
#[derive(Debug, Clone)]
pub(crate) struct InlineLine {
    /// 1-based line number.
    pub(crate) line_no: usize,
    /// True for a requested (target) line, false for a context line.
    pub(crate) is_target: bool,
    /// The source line text, verbatim.
    pub(crate) text: String,
}

/// Code lines to inject after a section's outline line in `rrg line`,
/// keyed by section address. The line number is right-aligned in the
/// range column (see render_sections), so no width is stored here.
/// Inline context for the numbered renderer: which source lines
/// to show under each section, and each displayed section's own
/// declaration line (used to order a section's own code lines
/// against its children — see `assign_inline_lines`).
struct InlineCtx<'a> {
    by_section: &'a HashMap<*const Section, Vec<InlineLine>>,
    own_start: &'a HashMap<*const Section, usize>,
}

/// Render one file's outline as text, injecting the given source
/// lines inline after the outline line of the deepest displayed
/// section containing each line. Used by `rrg line`: the outline
/// is the base view, and the requested lines appear as code
/// directly under their section, marked `>`, so a line is
/// highlighted without leaving the outline. The source text is
/// shown verbatim — comments included — whatever `--show-comments`
/// does to the outline. Always ends with a trailing newline.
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
    let (by_section, own_start) =
        assign_inline_lines(&outline.sections, opts.depth, source_lines, show);
    let inline = InlineCtx { by_section: &by_section, own_start: &own_start };
    // Inline mode is unchanged by the docstring-body rendering:
    // a requested docstring line already shows as an inline line,
    // so `render_sections` gets no source lines here and emits
    // no docstring body rows of its own.
    render_sections(&outline.sections, 1, opts.depth, opts, Some(&inline), None, &mut out);
    out
}

/// Assign each (line_no, is_target) to the deepest displayed
/// section containing it, and collect the source text. A section
/// contains a line from its own declaration line (the line its
/// Follow a wrapper-link chain from `s`, returning the rendered
/// section and the chain head's section (the outermost wrapper),
/// or `None` when `s` is not a link. The rendered section displays
/// at the chain head's display depth, with the head's range — a
/// link never consumes a depth level, so a deep wrapper chain
/// still shows at `-d1`. This is the ONE shared promotion rule
/// (Round D); the tree renderer resolves chains the same way.
pub fn resolve_link<'a>(s: &'a Section) -> (&'a Section, Option<&'a Section>) {
    let (cur, head, _) = resolve_link_counted(s);
    (cur, head)
}

/// Like [`resolve_link`], but also returns the number of links
/// followed (the chain length). Consumers keyed by index path
/// (which cannot use the returned references as identities) can
/// reconstruct the rendered section's path as the head's path
/// extended by that many first-child steps.
pub fn resolve_link_counted<'a>(s: &'a Section) -> (&'a Section, Option<&'a Section>, usize) {
    let mut head = None;
    let mut cur = s;
    let mut links = 0;
    while cur.is_wrapper_link() {
        if head.is_none() {
            head = Some(cur);
        }
        links += 1;
        cur = &cur.children[0];
    }
    (cur, head, links)
}

/// The compressed-path prefix for a link chain: the links'
/// descriptions joined by ` › ` (each truncated to `sig_len`).
/// A link whose description line is the same as its child's
/// (same `start_line`, the proxy for the description line — both
/// descriptions come from that line, e.g. the `call` and the
/// `object` of `ObjectDefineProperties(fs, {`) is skipped: the
/// child's description already carries that line. Text equality
/// alone would wrongly drop two different lines that happen to
/// read the same.
pub fn chain_prefix(s: &Section, sig_len: usize) -> String {
    let mut prefix = String::new();
    let mut cur = s;
    while cur.is_wrapper_link() {
        let child = &cur.children[0];
        if cur.start_line != child.start_line {
            let part = truncate(&cur.description, sig_len);
            if prefix.is_empty() {
                prefix = part;
            } else {
                prefix = format!("{prefix} › {part}");
            }
        }
        cur = child;
    }
    prefix
}

/// The line a section's description comes from: the first line in
/// its range whose whitespace-normalized text equals its
/// description. A section's range can start above that line (a
/// folded-in header comment), and a parent and its first child can
/// share that start; using the range start for containment would
/// let a parent's own declaration line attach to the child.
/// Sections whose description matches no line (synthetic groups)
/// fall back to the range start.
fn own_start_line(s: &Section, source_lines: &[String]) -> usize {
    if s.description.is_empty() {
        return s.start_line;
    }
    (s.start_line..=s.end_line)
        .find(|&n| {
            source_lines
                .get(n - 1)
                .is_some_and(|l| normalize_ws(l) == s.description)
        })
        .unwrap_or(s.start_line)
}

/// [`own_start_line`] without the fallback: `None` when the
/// description is empty or matches no line in the range, for
/// consumers that need to tell a real declaration line from the
/// range start.
pub fn own_start_line_opt(s: &Section, source_lines: &[String]) -> Option<usize> {
    if s.description.is_empty() {
        return None;
    }
    (s.start_line..=s.end_line).find(|&n| {
        source_lines
            .get(n - 1)
            .is_some_and(|l| normalize_ws(l) == s.description)
    })
}

/// description comes from) to its end — not from its range start,
/// which can sit above it on a folded-in header comment. Lines that
/// fall in a gap (no displayed section contains them — a blank
/// line between sections, or a comment dropped by
/// `--show-comments`) attach to the nearest preceding displayed
/// section, or the first section when there is none, so the code
/// block stays together and in order. Returns the map keyed by
/// section address, plus each displayed section's own declaration
/// line (the numbered renderer orders a section's own code lines
/// against its children by it, so a parent's declaration line
/// prints before a child that folds the same header comment).
pub(crate) fn assign_inline_lines(
    sections: &[Section],
    depth_limit: usize,
    source_lines: &[String],
    show: &[(usize, bool)],
) -> (
    HashMap<*const Section, Vec<InlineLine>>,
    HashMap<*const Section, usize>,
) {
    // Displayed sections in pre-order: (address, own_start, end,
    // depth). Wrapper links are followed, so a displayed row is
    // the rendered section at the chain head's display depth, with
    // the head's range and the head's own declaration line (the
    // row's position in source order is the head's line). Keyed by
    // the rendered section's address, matching what
    // `render_sections` looks up.
    let mut displayed: Vec<(*const Section, usize, usize, usize)> = Vec::new();
    let mut stack: Vec<(&Section, usize)> = sections.iter().rev().map(|s| (s, 1)).collect();
    while let Some((s, d)) = stack.pop() {
        if d > depth_limit {
            continue;
        }
        let (cur, head) = resolve_link(s);
        let (own_start, end) = match head {
            Some(h) => (own_start_line(h, source_lines), h.end_line),
            None => (own_start_line(cur, source_lines), cur.end_line),
        };
        displayed.push((cur as *const Section, own_start, end, d));
        stack.extend(cur.children.iter().rev().map(|c| (c, d + 1)));
    }
    let mut by_section: HashMap<*const Section, Vec<InlineLine>> = HashMap::new();
    let own_start_map: HashMap<*const Section, usize> =
        displayed.iter().map(|&(ptr, start, _, _)| (ptr, start)).collect();
    if displayed.is_empty() {
        return (by_section, own_start_map);
    }
    for &(line_no, is_target) in show {
        // Deepest displayed section containing this line.
        let mut best: Option<(usize, *const Section)> = None; // (depth, address)
        for &(ptr, start, end, d) in &displayed {
            if start <= line_no && line_no <= end && best.map_or(true, |(bd, _)| d > bd) {
                best = Some((d, ptr));
            }
        }
        let ptr = match best {
            Some((_, ptr)) => ptr,
            None => {
                // Gap line: nearest preceding displayed section
                // (largest end < line_no), else the first section.
                let mut prev: Option<(usize, *const Section)> = None; // (end, address)
                for &(ptr, _, end, _) in &displayed {
                    if end < line_no && prev.map_or(true, |(pe, _)| end > pe) {
                        prev = Some((end, ptr));
                    }
                }
                match prev {
                    Some((_, ptr)) => ptr,
                    None => displayed[0].0,
                }
            }
        };
        let text = source_lines
            .get(line_no - 1)
            .cloned()
            .unwrap_or_default();
        by_section
            .entry(ptr)
            .or_default()
            .push(InlineLine { line_no, is_target, text });
    }
    (by_section, own_start_map)
}

/// Range string for a span: `L{start}` for a single line,
/// `L{start}-{end}` otherwise.
pub fn range_str(start: usize, end: usize) -> String {
    if start == end {
        format!("L{start}")
    } else {
        format!("L{start}-{end}")
    }
}

/// Widest range string among the sections that will be displayed
/// at a depth limit (pre-order, same walk as `render_sections`,
/// following wrapper links). The range column is padded to this
/// width so the `|` separator aligns; the depth indent goes after
/// the `|`, so it does not affect the range column. A compressed
/// row's range is its chain head's range, which can be wider than
/// the rendered section's own range.
fn max_range_width(sections: &[Section], depth_limit: usize) -> usize {
    let mut max = 0;
    let mut stack: Vec<(&Section, usize)> =
        sections.iter().rev().map(|s| (s, 1)).collect();
    while let Some((s, d)) = stack.pop() {
        if d > depth_limit {
            continue;
        }
        let (cur, head) = resolve_link(s);
        let (rs, re) = match head {
            Some(h) => (h.start_line, h.end_line),
            None => (cur.start_line, cur.end_line),
        };
        max = max.max(range_str(rs, re).chars().count());
        stack.extend(cur.children.iter().rev().map(|c| (c, d + 1)));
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
    CodeLine(InlineLine, usize),
}

fn render_sections(
    sections: &[Section],
    depth: usize,
    depth_limit: usize,
    opts: &RenderOpts,
    inline: Option<&InlineCtx<'_>>,
    source_lines: Option<&[String]>,
    out: &mut String,
) {
    let width = max_range_width(sections, depth_limit);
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
                // Follow wrapper links: the rendered section shows
                // at the chain head's depth, its description
                // prefixed by the compressed path, and the row's
                // range is the head's range.
                let (cur, head) = resolve_link(s);
                let prefix = chain_prefix(s, opts.sig_len);
                let (rstart, rend) = match head {
                    Some(h) => (h.start_line, h.end_line),
                    None => (cur.start_line, cur.end_line),
                };
                let indent = "  ".repeat(d - 1);
                let desc = if prefix.is_empty() {
                    truncate(&cur.description, opts.sig_len)
                } else {
                    format!("{prefix} › {}", truncate(&cur.description, opts.sig_len))
                };
                let range = range_str(rstart, rend);
                let range_padded = format!("{}{}", range, " ".repeat(width - range.chars().count()));
                let mut line = format!("{range_padded} | {indent}{desc}");
                // Only a leading comment (from above the
                // declaration) becomes a header suffix; a
                // docstring / inner-doc comment is the section's
                // own body content and is shown as body lines
                // below, never duplicated here.
                if let Some(c) = cur.header_comment() {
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
                    if let Some(lines) = ctx.by_section.get(&(cur as *const Section)) {
                        for l in lines {
                            items.push((l.line_no, RenderItem::CodeLine(l.clone(), d)));
                        }
                    }
                }
                // Docstring / inner-doc body lines: with the
                // header suffix suppressed for body-origin
                // comments, the docstring lines themselves render
                // as the section's first body content — verbatim,
                // in the same `N | code` style as inline lines —
                // at depths where the section's body renders at
                // all (a deeper level is within the depth limit).
                // Plain mode only: in inline (`line`/`find`) mode
                // a docstring line shows when it is requested or
                // matched, exactly as before. The lines are the
                // section's own (no child covers the first body
                // statement), so they sort ahead of every child.
                if inline.is_none() && d < depth_limit {
                    if let (Some(lines), Some((a, b))) = (source_lines, cur.comment_lines) {
                        if cur.comment.is_some()
                            && cur.comment_origin == crate::model::CommentOrigin::Body
                        {
                            for n in a..=b {
                                if let Some(text) = lines.get(n - 1) {
                                    items.push((
                                        n,
                                        RenderItem::CodeLine(
                                            InlineLine { line_no: n, is_target: false, text: text.clone() },
                                            d,
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                }
                for c in &cur.children {
                    // Order a child by its own declaration line,
                    // not its range start: a child that folds the
                    // same header comment as its parent starts
                    // above its declaration, and a parent's own code
                    // line before that declaration must print first.
                    let key = inline
                        .and_then(|ctx| ctx.own_start.get(&(c as *const Section)).copied())
                        .unwrap_or(c.start_line);
                    items.push((key, RenderItem::Section(c, d + 1)));
                }
                items.sort_by_key(|(k, _)| *k);
                for (_, it) in items.into_iter().rev() {
                    stack.push(it);
                }
            }
            RenderItem::CodeLine(l, indent_depth) => {
                // Same `N > code` / `N | code` style as
                // `find`: the number is right-aligned in the
                // range column so the marker lines up under
                // the outline's `|`, and the depth indent goes
                // after the marker so the code sits one level
                // under its section.
                let mark = if l.is_target { '>' } else { '|' };
                let indent = "  ".repeat(indent_depth);
                out.push_str(&format!(
                    "{:>width$} {} {}{}\n",
                    l.line_no, mark, indent, l.text,
                    width = width
                ));
            }
        }
    }
}

/// The delimiter line for the appended comment section
/// (`--comments`): the comment outline is a separate section
/// after the structural outline, never interleaved into it.
pub const COMMENTS_DELIMITER: &str = "comments:";

/// Render the appended comment section as text: the `comments:`
/// delimiter followed by the comment sections in the numbered
/// idiom (range column padded to the widest comment range, depth
/// indent after the `|`), at the given depth. Always ends with a
/// trailing newline; an empty section is just the delimiter line.
/// Reuses `render_sections` (no inline lines, no source lines):
/// comment sections carry no attached comment and no docstring
/// body, so no suffix or body rows are emitted.
pub fn render_comments_text(
    sections: &[Section],
    depth: usize,
    sig_len: usize,
    comment_len: usize,
) -> String {
    let mut out = String::new();
    out.push_str(COMMENTS_DELIMITER);
    out.push('\n');
    if depth == 0 || sections.is_empty() {
        return out;
    }
    let opts = RenderOpts {
        depth,
        sig_len,
        comment_len,
        max_tokens: None,
        show_comments: false,
    };
    render_sections(sections, 1, depth, &opts, None, None, &mut out);
    out
}

/// Render one file's outline as text, reducing depth automatically
/// when `--max-tokens` would otherwise be exceeded. The reduction
/// note (`# depth reduced 3 -> 1 to fit 800 tokens`) is the first
/// line of the output when it happens.
pub fn render_outline_text(outline: &FileOutline, opts: &RenderOpts) -> RenderedText {
    render_outline_text_with_source(outline, opts, None)
}

/// [`render_outline_text`] with the file's source lines, so a
/// section's docstring / inner-doc lines can render as its first
/// body lines (their header suffix is suppressed — see
/// `Section::header_comment`). Without source lines those lines
/// cannot be shown verbatim, so the docstring text then appears
/// only in JSON.
pub fn render_outline_text_with_source(
    outline: &FileOutline,
    opts: &RenderOpts,
    source_lines: Option<&[String]>,
) -> RenderedText {
    let _span = crate::timing::Span::new("render-text");
    let mut depth_used = opts.depth;
    let mut text = render_at_depth(outline, depth_used, opts, source_lines);
    if let Some(max) = opts.max_tokens {
        while estimate_tokens(&text) > max && depth_used > 0 {
            depth_used -= 1;
            text = render_at_depth(outline, depth_used, opts, source_lines);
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

/// Plain kind for JSON output: a merged group's `kind (N items)`
/// string is normalized to its base kind (`code (6 items)` ->
/// `code`); the count lives in `members.len()`, not in the kind.
/// Any other kind passes through unchanged.
fn normalize_kind(kind: &str) -> &str {
    if let Some(rest) = kind.strip_suffix(" items)") {
        if let Some((base, count)) = rest.rsplit_once(" (") {
            if !base.is_empty() && !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()) {
                return base;
            }
        }
    }
    kind
}

fn section_json_value(s: &Section, children: Vec<Value>) -> Value {
    let mut obj = json!({
        "kind": normalize_kind(&s.kind),
        "description": s.description,
        "start_line": s.start_line,
        "end_line": s.end_line,
        "comment": s.comment,
        "synthetic": s.synthetic,
        "hidden_descendants": s.hidden_descendants,
        "children": children,
    });
    // Precise byte span (Check 2), when the producing tier knows
    // it — the authoritative source span, unlike the display line
    // range. Omitted when unknown.
    if let Some(b) = s.start_byte {
        obj["start_byte"] = json!(b);
    }
    if let Some(b) = s.end_byte {
        obj["end_byte"] = json!(b);
    }
    if !s.members.is_empty() {
        obj["members"] = json!(s.members);
    }
    obj
}

/// Build the JSON value for a section tree, bottom-up and
/// iterative: children are converted before their parents, keyed
/// by section address — a 10,000-deep tree must not overflow.
fn section_json(s: &Section) -> Value {
    // Post-order listing.
    let mut order: Vec<&Section> = Vec::new();
    let mut stack: Vec<&Section> = vec![s];
    while let Some(n) = stack.pop() {
        order.push(n);
        stack.extend(n.children.iter());
    }
    let mut built: HashMap<*const Section, Value> = HashMap::new();
    for n in order.iter().rev() {
        let children: Vec<Value> = n
            .children
            .iter()
            .filter_map(|c| built.remove(&(c as *const Section)))
            .collect();
        built.insert(*n as *const Section, section_json_value(n, children));
    }
    built.remove(&(s as *const Section)).unwrap_or(Value::Null)
}

/// Render one file's outline as a single-line JSON object: header
/// fields, the section tree pruned to `depth_used` (full tree when
/// the requested depth covers it), and stats. Descriptions and
/// comments are full (untruncated) here — machines truncate.
/// `depth_note` is `Some("reduced 3 -> 1 to fit 800 tokens")` when
/// max-tokens reduction applied. `comments` is `Some` when the
/// `--comments` flag is on: the comment sections (same Section
/// shape, kind `comment`, pruned to `depth_used`) are carried in a
/// `comments` field; `None` leaves the field out entirely, so
/// output without the flag is byte-identical.
pub fn render_outline_json(
    outline: &FileOutline,
    depth_used: usize,
    depth_requested: usize,
    depth_note: Option<String>,
    comments: Option<&[Section]>,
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
    if let Some(comment_sections) = comments {
        obj["comments"] = Value::Array(
            prune_for_json(comment_sections, depth_used)
                .iter()
                .map(section_json)
                .collect(),
        );
    }
    // Degraded-parsing visibility (Check 3): the producing tier
    // is in `tier`; a fallback reason, an unknown language, and
    // the `degraded` flag say whether the structure may be
    // incomplete. `degraded` is true when a fallback occurred or
    // the parse left error regions. Omitted when the outline is
    // not degraded, so ordinary output is unchanged.
    if let Some(reason) = &outline.fallback_reason {
        obj["fallback_reason"] = Value::String(reason.clone());
    }
    if outline.lang_unknown {
        obj["lang_unknown"] = Value::Bool(true);
    }
    if outline.fallback_reason.is_some() || outline.stats.error_region_lines > 0 {
        obj["degraded"] = Value::Bool(true);
    }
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
    use crate::model::{FileOutline, Member, Section, Stats, Tier};

    fn sample_outline() -> FileOutline {
        let mut root = Section::new("fn", "fn main() {", 1, 10);
        let mut child = Section::new("code", "let x = 1;", 2, 3);
        child.children = vec![Section::new("code", "nested", 3, 3)];
        root.children = vec![child];
        let sections = vec![root, Section::new("fn", "fn other() {}", 11, 11)];
        FileOutline {
            path: "src/main.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: 11,
            tier: Tier::Generic,
            hash: "9f3a1c".to_string(),
            sections,
            stats: Stats::default(),
        fallback_reason: None,
        lang_unknown: false,
        }
    }

    fn opts(depth: usize) -> RenderOpts {
        RenderOpts { depth, sig_len: 100, comment_len: 80, max_tokens: None, show_comments: true }
    }

    #[test]
    fn text_header_and_depth_folding() {
        let o = sample_outline();
        let r = render_outline_text(&o, &opts(1));
        assert!(r.text.starts_with("src/main.rs\n"));
        // Depth 1: both top-level sections, first folded (its children
        // hidden, no (+N) label). Ranges are range-first, padded to the
        // widest displayed range (`L1-10` here, so `L11` is padded).
        assert!(r.text.contains("L1-10 | fn main() {"));
        assert!(!r.text.contains("(+"));
        assert!(r.text.contains("| fn other() {}"));
        assert!(!r.text.contains("let x = 1;"));
        let r2 = render_outline_text(&o, &opts(2));
        // Depth 2: the nested section's range is flat (no indent
        // before it); the depth indent goes after the `|`, so the
        // description is indented two spaces. The single-child
        // `code` chain collapses (Round D): `let x = 1;` is a
        // wrapper link, so its child `nested` shows at depth 2
        // as a compressed path, not hidden until depth 3.
        assert!(r2.text.contains("L2-3  |   let x = 1; › nested"));
        assert!(!r2.text.contains("(+")); 
        let r3 = render_outline_text(&o, &opts(3));
        assert!(r3.text.contains("nested"));
        assert!(!r3.text.contains("(+"));
    }

    #[test]
    fn depth_zero_is_header_only() {
        let o = sample_outline();
        let r = render_outline_text(&o, &opts(0));
        assert_eq!(r.text, "src/main.rs\n");
    }

    #[test]
    fn max_tokens_reduces_depth_and_notes_it() {
        let o = sample_outline();
        let full = render_outline_text(&o, &opts(3));
        let full_tokens = full.text.chars().count() / 4;
        let r = render_outline_text(
            &o,
            &RenderOpts { depth: 3, sig_len: 100, comment_len: 80, max_tokens: Some(full_tokens - 1), show_comments: true },
        );
        assert!(r.reduced.is_some());
        assert!(r.depth_used < 3);
        assert!(r.text.starts_with("# depth reduced 3 ->"));
        assert!(r.text.contains("to fit"));
    }

    #[test]
    fn json_round_trips_and_carries_tier() {
        let o = sample_outline();
        let s = render_outline_json(&o, 3, 3, None, None);
        let v: Value = serde_json::from_str(&s).expect("valid JSON");
        assert_eq!(v["path"], "src/main.rs");
        assert_eq!(v["tier"], "generic");
        assert_eq!(v["hash"], "9f3a1c");
        // No ids: sections are addressed by position and described
        // by their source text, not a label. Kind IS in JSON (Round
        // A: restored, so consumers can tell a real `fn` from a
        // `code` gap leaf); members are omitted when empty.
        assert!(v["sections"][0].get("id").is_none());
        assert_eq!(v["sections"][0]["kind"], "fn");
        assert_eq!(v["sections"][0]["children"][0]["kind"], "code");
        assert!(v["sections"][0].get("members").is_none());
        assert_eq!(v["sections"][0]["description"], "fn main() {");
        assert_eq!(v["sections"][0]["children"][0]["description"], "let x = 1;");
    }

    #[test]
    fn json_members_and_normalized_kind() {
        // A merged `code (N items)` group: JSON carries the plain
        // kind `code` (no count embedded) and the grouped items as
        // `members`, so the count lives in `members.len()`.
        let mut group = Section::new("code (2 items)", "let x = 1;", 1, 2);
        group.members = vec![
            Member { line: 1, text: "let x = 1;".to_string(), kind: "code".to_string() },
            Member { line: 2, text: "let y = 2;".to_string(), kind: "code".to_string() },
        ];
        group.synthetic = true;
        let o = FileOutline {
            path: "x".to_string(),
            lang: "text".to_string(),
            total_lines: 2,
            tier: Tier::Generic,
            hash: "aaaaaa".to_string(),
            sections: vec![group],
            stats: Stats::default(),
        fallback_reason: None,
        lang_unknown: false,
        };
        let s = render_outline_json(&o, 1, 1, None, None);
        let v: Value = serde_json::from_str(&s).expect("valid JSON");
        assert_eq!(v["sections"][0]["kind"], "code");
        let members = v["sections"][0]["members"].as_array().expect("members array");
        assert_eq!(members.len(), 2);
        assert_eq!(members[0]["line"], 1);
        assert_eq!(members[0]["text"], "let x = 1;");
        assert_eq!(members[0]["kind"], "code");
        assert_eq!(members[1]["line"], 2);
    }

    #[test]
    fn unicode_truncation_in_render() {
        let mut s = Section::new("fn", "你好世界🎉🎉🎉🎉", 1, 1);
        s.comment = Some("😀😀😀😀😀".to_string());
        let o = FileOutline {
            path: "x".to_string(),
            lang: "text".to_string(),
            total_lines: 1,
            tier: Tier::Generic,
            hash: "aaaaaa".to_string(),
            sections: vec![s],
            stats: Stats::default(),
        fallback_reason: None,
        lang_unknown: false,
        };
        let r = render_outline_text(&o, &RenderOpts { depth: 1, sig_len: 3, comment_len: 2, max_tokens: None, show_comments: true });
        assert!(r.text.contains("你好世…"));
        assert!(r.text.contains("// 😀😀…"));
    }

    #[test]
    fn docstring_suffix_suppressed_and_shown_as_body_line() {
        // Python: the class comment comes from its docstring, so
        // the header row carries no `   // …` suffix; with source
        // lines available the docstring line itself renders as
        // the class's first body line at a depth where its body
        // renders. A leading comment (Rust `///`) keeps its
        // suffix verbatim.
        let src = "class Item:\n    \"\"\"A line item.\"\"\"\n\n    id: int\n\n\ndef main():\n    \"\"\"Entry point.\"\"\"\n    pass\n";
        let o = crate::tier1::outline_treesitter(
            src,
            &crate::tier1::Tier1Options { lang: "python".to_string(), show_comments: true, ..Default::default() },
        );
        assert!(!o.fallback, "python must not fall back");
        let lines = crate::rules::normalize_lines(src);
        let outline = FileOutline {
            path: "x.py".to_string(),
            lang: "python".to_string(),
            total_lines: lines.len(),
            tier: Tier::Treesitter,
            hash: "test".to_string(),
            sections: o.sections,
            stats: Stats::default(),
            fallback_reason: None,
            lang_unknown: false,
        };
        let r = render_outline_text_with_source(&outline, &opts(3), Some(&lines));
        let class_row = r.text.lines().find(|l| l.contains("class Item:")).expect("class row");
        assert!(!class_row.contains("//"), "no docstring suffix on the class row: {class_row}");
        assert!(
            r.text.contains("\"\"\"A line item.\"\"\""),
            "docstring renders as a body line:\n{}",
            r.text
        );
        // The docstring body line sits directly under its class,
        // ahead of the field child.
        let pos_doc = r.text.find("\"\"\"A line item.\"\"\"").unwrap();
        let pos_field = r.text.find("id: int").unwrap();
        assert!(pos_doc < pos_field, "docstring is the first body content:\n{}", r.text);
        // At depth 1 the body does not render, so neither does
        // the docstring line — and still no suffix.
        let r1 = render_outline_text_with_source(&outline, &opts(1), Some(&lines));
        assert!(!r1.text.contains("A line item"), "depth 1 shows no body:\n{}", r1.text);
        // Without source lines the docstring cannot be shown
        // verbatim; the suffix stays suppressed (JSON still
        // carries the comment — see the JSON test below).
        let r_none = render_outline_text(&outline, &opts(3));
        assert!(!r_none.text.contains("A line item"), "no source, no body line:\n{}", r_none.text);
        // Leading comment keeps its suffix.
        let src = "/// Does the thing.\nfn work() {\n    x();\n}\n";
        let o = crate::tier1::outline_treesitter(
            src,
            &crate::tier1::Tier1Options { lang: "rust".to_string(), show_comments: true, ..Default::default() },
        );
        let lines = crate::rules::normalize_lines(src);
        let outline = FileOutline {
            path: "x.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: lines.len(),
            tier: Tier::Treesitter,
            hash: "test".to_string(),
            sections: o.sections,
            stats: Stats::default(),
            fallback_reason: None,
            lang_unknown: false,
        };
        let r = render_outline_text_with_source(&outline, &opts(2), Some(&lines));
        assert!(
            r.text.contains("fn work() {   // Does the thing."),
            "leading suffix kept verbatim:\n{}",
            r.text
        );
    }

    #[test]
    fn json_still_carries_docstring_comment() {
        // Origin is render bookkeeping only (`#[serde(skip)]`):
        // a docstring'd class keeps its `comment` in JSON, with
        // no origin/span keys leaking into the output shape.
        let src = "class Item:\n    \"\"\"A line item.\"\"\"\n\n    id: int\n";
        let o = crate::tier1::outline_treesitter(
            src,
            &crate::tier1::Tier1Options { lang: "python".to_string(), show_comments: true, ..Default::default() },
        );
        let lines = crate::rules::normalize_lines(src);
        let outline = FileOutline {
            path: "x.py".to_string(),
            lang: "python".to_string(),
            total_lines: lines.len(),
            tier: Tier::Treesitter,
            hash: "test".to_string(),
            sections: o.sections,
            stats: Stats::default(),
            fallback_reason: None,
            lang_unknown: false,
        };
        let s = render_outline_json(&outline, 3, 3, None, None);
        let v: Value = serde_json::from_str(&s).expect("valid JSON");
        let class = &v["sections"][0];
        assert_eq!(class["description"], "class Item:");
        assert_eq!(class["comment"], "A line item.");
        assert!(class.get("comment_origin").is_none());
        assert!(class.get("comment_lines").is_none());
    }

    #[test]
    fn comments_text_renders_delimiter_and_rows() {
        // The appended comment section: `comments:` delimiter,
        // then the comment sections in the numbered idiom, range
        // column padded to the widest comment range.
        let sections = vec![
            Section::new("comment", "1. Alpha", 1, 4),
            Section::new("comment", "2. Gamma", 5, 6),
        ];
        let text = render_comments_text(&sections, 1, 100, 80);
        assert!(text.starts_with("comments:\n"), "{text}");
        assert!(text.contains("L1-4 | 1. Alpha"), "{text}");
        assert!(text.contains("L5-6 | 2. Gamma"), "{text}");
        // Nested children render indented at depth 2, hidden at 1.
        let mut parent = Section::new("comment", "1. Alpha", 1, 4);
        parent.children = vec![Section::new("comment", "1.1 Beta", 3, 4)];
        let text = render_comments_text(&[parent], 1, 100, 80);
        assert!(!text.contains("1.1 Beta"), "{text}");
        let mut parent = Section::new("comment", "1. Alpha", 1, 4);
        parent.children = vec![Section::new("comment", "1.1 Beta", 3, 4)];
        let text = render_comments_text(&[parent], 2, 100, 80);
        assert!(text.contains("L3-4 |   1.1 Beta"), "{text}");
    }

    #[test]
    fn comments_text_empty_or_depth_zero_is_delimiter_only() {
        assert_eq!(render_comments_text(&[], 1, 100, 80), "comments:\n");
        let sections = vec![Section::new("comment", "Alpha", 1, 2)];
        assert_eq!(render_comments_text(&sections, 0, 100, 80), "comments:\n");
    }

    #[test]
    fn json_comments_field_present_only_when_asked() {
        let o = sample_outline();
        let sections = vec![Section::new("comment", "Alpha", 1, 2)];
        // With comments: the field carries Section-shaped objects.
        let s = render_outline_json(&o, 1, 1, None, Some(&sections));
        let v: Value = serde_json::from_str(&s).expect("valid JSON");
        let comments = v["comments"].as_array().expect("comments array");
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0]["kind"], "comment");
        assert_eq!(comments[0]["description"], "Alpha");
        assert_eq!(comments[0]["start_line"], 1);
        assert_eq!(comments[0]["end_line"], 2);
        assert_eq!(comments[0]["children"], Value::Array(vec![]));
        // Without comments: no field at all (byte-identical output).
        let s = render_outline_json(&o, 1, 1, None, None);
        let v: Value = serde_json::from_str(&s).expect("valid JSON");
        assert!(v.get("comments").is_none());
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

    // ---- Round D: compressed-path display for wrapper chains ----

    /// Build a FileOutline from inline JS via tier 1 (wrappers on).
    fn outline_from_js(src: &str) -> (FileOutline, Vec<String>) {
        let o = crate::tier1::outline_treesitter(
            src,
            &crate::tier1::Tier1Options { lang: "javascript".to_string(), show_comments: true, ..Default::default() },
        );
        assert!(!o.fallback, "js must not fall back to generic");
        let lines = crate::rules::normalize_lines(src);
        let outline = FileOutline {
            path: "sample.js".to_string(),
            lang: "javascript".to_string(),
            total_lines: lines.len(),
            tier: Tier::Treesitter,
            hash: "test".to_string(),
            sections: o.sections,
            stats: Stats::default(),
        fallback_reason: None,
        lang_unknown: false,
        };
        (outline, lines)
    }

    /// Build a FileOutline from inline YAML via tier 3.
    fn outline_from_yaml(src: &str) -> (FileOutline, Vec<String>) {
        let o = crate::tier3::outline_generic(
            src,
            &crate::tier3::Tier3Options { lang: "yaml".to_string(), show_comments: true, ..Default::default() },
        );
        let lines = crate::rules::normalize_lines(src);
        let outline = FileOutline {
            path: "sample.yml".to_string(),
            lang: "yaml".to_string(),
            total_lines: lines.len(),
            tier: Tier::Generic,
            hash: "test".to_string(),
            sections: o.sections,
            stats: Stats::default(),
        fallback_reason: None,
        lang_unknown: false,
        };
        (outline, lines)
    }

    #[test]
    fn text_compressed_path_collapses_wrapper_chains() {
        // fs.js P3-1 shape: one splitRoot per branch. The `if`
        // has two children (Windows fn + else wrapper), so it
        // renders as its own row; the single-child `else` wrapper
        // collapses into the POSIX fn's row at the same depth.
        let src = "let splitRoot;\nif (isWindows) {\n  splitRoot = function splitRoot(str) {\n    return str;\n  };\n} else {\n  splitRoot = function splitRoot(str) {\n    return str;\n  };\n}\n";
        let (o, _) = outline_from_js(src);
        let r = render_outline_text(&o, &opts(2));
        assert!(r.text.contains("if (isWindows) {"), "if row:\n{}", r.text);
        assert!(
            r.text.contains("} else { › splitRoot = function splitRoot(str) {"),
            "compressed else row:\n{}",
            r.text
        );
        assert_eq!(
            r.text.matches("splitRoot = function splitRoot(str) {").count(),
            2,
            "both fns shown exactly once:\n{}",
            r.text
        );
    }

    #[test]
    fn renderers_agree_on_parent_chains_for_if_chains() {
        // Both renderers must show the same nesting: the POSIX
        // splitRoot under the else, the Windows splitRoot directly
        // under the if — each exactly once, no duplication or loss.
        // (Exact title text may differ per renderer convention:
        // the tree paraphrases `if` conditions, the text renderer
        // uses the raw description.)
        let src = "let splitRoot;\nif (isWindows) {\n  splitRoot = function splitRoot(str) {\n    return str;\n  };\n} else {\n  splitRoot = function splitRoot(str) {\n    return str;\n  };\n}\n";
        let (o, lines) = outline_from_js(src);
        let text = render_outline_text(&o, &opts(2)).text;
        let tree = crate::tree::render_outline_tree(&o, &lines, &opts(2), None).text;
        // Text: the POSIX fn is the compressed else row; the
        // Windows fn is a plain row one level under the if.
        assert!(text.contains("} else { › splitRoot = function splitRoot(str) {"), "text:\n{text}");
        assert_eq!(text.matches("splitRoot = function splitRoot(str) {").count(), 2, "text:\n{text}");
        // Tree: the POSIX fn is the compressed else leaf; the
        // Windows fn is its sibling under the `isWindows` node.
        assert!(tree.contains("else › splitRoot = function splitRoot(str) {"), "tree:\n{tree}");
        assert_eq!(tree.matches("splitRoot = function splitRoot(str)").count(), 2, "tree:\n{tree}");
        // Both agree the if is the parent: exactly one if-parent
        // in each rendering.
        assert_eq!(text.matches("if (isWindows) {").count(), 1, "text:\n{text}");
        assert!(tree.contains("isWindows"), "tree:\n{tree}");
    }

    #[test]
    fn text_compressed_path_for_minimal_yaml_chain() {
        // Every link is single-child, so the whole chain collapses
        // into one row at -d1 (the real docs.yml does not collapse
        // this way: `docs` and `steps` have several children).
        let src = "jobs:\n  docs:\n    steps:\n      - name: Generate docs\n        run: npm run docs\n";
        let (o, _) = outline_from_yaml(src);
        let r = render_outline_text(&o, &opts(1));
        assert!(
            r.text.contains("jobs: › docs: › steps: › - name: Generate docs › run: npm run docs"),
            "compressed yaml chain:\n{}",
            r.text
        );
        assert_eq!(r.text.lines().filter(|l| l.contains("jobs:")).count(), 1, "one row:\n{}", r.text);
    }

    #[test]
    fn tree_compressed_path_for_minimal_yaml_chain() {
        let src = "jobs:\n  docs:\n    steps:\n      - name: Generate docs\n        run: npm run docs\n";
        let (o, lines) = outline_from_yaml(src);
        let r = crate::tree::render_outline_tree(&o, &lines, &opts(1), None);
        assert!(
            r.text.contains("jobs: › docs: › steps: › - name: Generate docs › run: npm run docs"),
            "compressed yaml chain:\n{}",
            r.text
        );
    }
}
