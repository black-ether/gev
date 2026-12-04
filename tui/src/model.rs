//! The view model: a display tree over the library's `Section`
//! tree, plus the visible-row list derived from it and the fold
//! state.
//!
//! Formatting was originally mirrored on `src/output.rs` in
//! the `rrg` crate (the numbered renderer) function by function.
//! Since B1 some of the renderer's helpers (`resolve_link`,
//! `chain_prefix`, `own_start_line`) are published and called
//! directly; what remains local is the visible-rows adaptation:
//!
//! * a section row is `{start line right-aligned in the
//!   line-number column} | {indent}{description}`, with the
//!   indent two spaces per display depth after the `|`, a
//!   leading attached comment rendered as `   // {comment}`
//!   (docstring / inner-doc comments are body content, never a
//!   header suffix), and
//!   wrapper-link chains compressed into a ` › `-joined prefix
//!   at the chain head's depth;
//! * a body line (a source line shown under its expanded section)
//!   uses the same format: the line number right-aligned in the
//!   same line-number column, then ` | `, then the indent (two
//!   spaces per the owning section's display depth), then the
//!   source text verbatim.
//! * at the root level only, the gap between two consecutive
//!   top-level sections belongs to no section; when that gap
//!   contains at least one blank (empty or whitespace-only)
//!   source line it renders as exactly one blank separator row
//!   (see `RowKind::Separator`), however many lines the gap
//!   holds. Adjacent top-level sections, and gaps with no blank
//!   line, get no separator, and there is never one before the
//!   first or after the last top-level section.
//!
//! The line-number column width is the digit count of the
//! file's total line count — one stable column for the whole
//! file, so headers and body lines always align and the width
//! does not change as sections expand or collapse.
//!
//! The TUI's display now deliberately diverges from the CLI's
//! text rendering (start-line gutter instead of ranges;
//! comments on — see `outline::tui_options`), and the golden
//! tests (`tui/tests/golden.rs`), not CLI parity, pin the
//! format.

use std::collections::HashSet;

use rrg::model::{FileOutline, Section};
use rrg::rules::truncate;

use crate::highlight::{FileHighlights, Group, LineSpan};

/// CLI default `--sig-len`.
pub const SIG_LEN: usize = 100;
/// CLI default `--comment-len`.
pub const COMMENT_LEN: usize = 80;

/// Index path into the original section tree (child indices from
/// the roots). A display node is identified by its chain head's
/// path; fold state is keyed by it.
pub type Path = Vec<usize>;

/// One node of the display tree: one outline row's section, with
/// wrapper-link chains already collapsed (the node displays at the
/// chain head's depth, with the head's range, and the chain
/// target's description).
#[derive(Debug, Clone)]
pub struct Node {
    /// Path of the chain head (or of the section itself when it is
    /// not a link).
    pub head: Path,
    /// Path of the rendered section (the chain target).
    pub target: Path,
    /// 1-based display depth (links do not consume a level).
    pub depth: usize,
    /// Display nodes for the rendered section's children.
    pub children: Vec<Node>,
}

impl Drop for Node {
    fn drop(&mut self) {
        // Iterative teardown (explicit stack): a display tree
        // can be as deep as the section tree itself — the
        // library's tests reach 10,000 levels, which is exactly
        // what forced the manual iterative `Drop` on the
        // library's own `Section` (src/model.rs in the `rrg`
        // crate). Draining children into a worklist first means
        // every node is dropped with an empty child list, so
        // the drop never recurses.
        let mut stack: Vec<Node> = Vec::new();
        stack.append(&mut self.children);
        while let Some(mut n) = stack.pop() {
            stack.append(&mut n.children);
            // `n` drops here with no children: no recursion.
        }
    }
}

/// Fetch the section at an index path.
pub fn section_at<'a>(roots: &'a [Section], path: &[usize]) -> &'a Section {
    let mut cur = &roots[path[0]];
    for &i in &path[1..] {
        cur = &cur.children[i];
    }
    cur
}

/// Follow wrapper links from the section at `head`: returns the
/// rendered section and its path, via the library's published
/// `resolve_link_counted` — the rendered section's path is the
/// head's path extended by one first-child step per link.
fn resolve<'a>(roots: &'a [Section], head: &[usize]) -> (&'a Section, Path) {
    let (target, _, links) = rrg::output::resolve_link_counted(section_at(roots, head));
    let mut target_path = head.to_vec();
    target_path.extend(std::iter::repeat_n(0, links));
    (target, target_path)
}

/// Build the display tree for a file's top-level sections.
///
/// Iterative post-order assembly (explicit frame stack): a
/// section tree can be 10,000 levels deep, and a recursive build
/// overflows the stack (the library hit the same wall with its
/// renderer and its `Section` drop).
pub fn build_tree(sections: &[Section]) -> Vec<Node> {
    struct Frame {
        head: Path,
        target: Path,
        depth: usize,
        child_total: usize,
        next_child: usize,
        children: Vec<Node>,
    }
    fn make_frame(roots: &[Section], head: Path, depth: usize) -> Frame {
        let (target_section, target) = resolve(roots, &head);
        Frame {
            head,
            target,
            depth,
            child_total: target_section.children.len(),
            next_child: 0,
            children: Vec::new(),
        }
    }
    let mut roots: Vec<Node> = Vec::new();
    for i in 0..sections.len() {
        let mut stack = vec![make_frame(sections, vec![i], 1)];
        while !stack.is_empty() {
            let top = stack.len() - 1;
            if stack[top].next_child < stack[top].child_total {
                let j = stack[top].next_child;
                stack[top].next_child += 1;
                let mut p = stack[top].target.clone();
                p.push(j);
                let depth = stack[top].depth + 1;
                let frame = make_frame(sections, p, depth);
                stack.push(frame);
            } else {
                let frame = stack.pop().expect("stack non-empty");
                let node = Node {
                    head: frame.head,
                    target: frame.target,
                    depth: frame.depth,
                    children: frame.children,
                };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => roots.push(node),
                }
            }
        }
    }
    roots
}

/// The displayed description fragments of a section row: each
/// wrapper-link chain fragment (in chain order), then the chain
/// target's own fragment. Each fragment is paired with the
/// section it belongs to and holds exactly the text
/// `header_text` displays for it (`truncate`d to `SIG_LEN`).
///
/// The walk mirrors `rrg::output::chain_prefix` exactly: follow
/// wrapper links from the head section, skipping a link whose
/// `start_line` equals its child's (that link contributes no
/// fragment), and finish with the section the walk lands on —
/// the chain target.
fn header_fragments<'a>(roots: &'a [Section], node: &Node) -> Vec<(&'a Section, String)> {
    let mut frags: Vec<(&Section, String)> = Vec::new();
    let mut cur = section_at(roots, &node.head);
    while cur.is_wrapper_link() {
        let child = &cur.children[0];
        if cur.start_line != child.start_line {
            frags.push((cur, truncate(&cur.description, SIG_LEN)));
        }
        cur = child;
    }
    frags.push((cur, truncate(&cur.description, SIG_LEN)));
    frags
}

/// The rendered text of one section row: the section's start
/// line right-aligned in a line-number column of the given
/// width, then ` | `, the indent and the description.
pub fn header_text(roots: &[Section], node: &Node, width: usize) -> String {
    let head_s = section_at(roots, &node.head);
    let target_s = section_at(roots, &node.target);
    let indent = "  ".repeat(node.depth - 1);
    let desc = header_fragments(roots, node)
        .into_iter()
        .map(|(_, f)| f)
        .collect::<Vec<_>>()
        .join(" › ");
    let mut line = format!("{:>width$} | {indent}{desc}", head_s.start_line, width = width);
    // Only a leading comment (from above the declaration) becomes
    // a header suffix; a docstring / inner-doc comment is the
    // section's own body content — it already renders as a body
    // line when the section is expanded, so a suffix would
    // duplicate it.
    if let Some(c) = target_s.header_comment() {
        line.push_str(&format!("   // {}", truncate(c, COMMENT_LEN)));
    }
    line
}

/// The styled spans of one displayed description fragment,
/// expressed as character offsets relative to the fragment's
/// own start in the row text. Empty when the fragment cannot be
/// tied verbatim to its section's declaration line:
///
/// * the section's declaration line is located with the
///   library's `own_start_line_opt` (the first line in its range
///   whose whitespace-normalized text equals the description);
///   no match (synthetic sections) → plain;
/// * the line, with its leading whitespace removed, must start
///   with the section's description *verbatim* — a line whose
///   internal whitespace was collapsed into the description
///   fails this stricter check and stays plain;
/// * the fragment's spans are the declaration line's highlight
///   spans intersected with the source-covered part of the
///   fragment, `[lead, lead + covered)`, clipped to that range
///   and shifted by `-lead`. `covered` caps at `SIG_LEN`: when
///   the description was truncated, the fragment's extra char
///   is the `'…'` ellipsis, which is not source text and stays
///   unspanned.
fn fragment_spans(
    section: &Section,
    fragment: &str,
    source_lines: &[String],
    hl: &FileHighlights,
) -> Vec<LineSpan> {
    if section.description.is_empty() {
        return Vec::new();
    }
    let Some(decl) = rrg::output::own_start_line_opt(section, source_lines) else {
        return Vec::new();
    };
    let Some(line) = source_lines.get(decl - 1) else {
        return Vec::new();
    };
    let line_chars: Vec<char> = line.chars().collect();
    let lead = line_chars.iter().take_while(|c| c.is_whitespace()).count();
    let trimmed: String = line_chars[lead..].iter().collect();
    if !trimmed.starts_with(&section.description) {
        return Vec::new();
    }
    let covered = fragment.chars().count().min(SIG_LEN);
    let hi = lead + covered;
    hl.line(decl)
        .iter()
        .filter_map(|&(s, e, g)| {
            let (s, e) = (s.max(lead), e.min(hi));
            (s < e).then_some((s - lead, e - lead, g))
        })
        .collect()
}

/// The styled spans of a section header row, over the row's
/// full text (character offsets, the `Row::spans` convention).
/// Only the description area can carry spans: the description
/// starts at char `width + 3 + 2 * (depth - 1)` (the line
/// number right-aligned in `width`, then `" | "`, then the
/// indent), the
/// fragments are laid out left to right joined by `" › "`
/// (3 chars), and neither the gutter nor the `   // comment`
/// suffix is ever spanned.
fn header_spans(
    roots: &[Section],
    node: &Node,
    width: usize,
    source_lines: &[String],
    hl: &FileHighlights,
) -> Vec<LineSpan> {
    let mut out: Vec<LineSpan> = Vec::new();
    let mut cursor = width + 3 + 2 * (node.depth - 1);
    for (section, fragment) in header_fragments(roots, node) {
        for (s, e, g) in fragment_spans(section, &fragment, source_lines, hl) {
            out.push((s + cursor, e + cursor, g));
        }
        cursor += fragment.chars().count() + 3; // fragment + " › "
    }
    out
}

/// Sort key for a child header row among its parent's body lines:
/// the child's own declaration line (the library's published
/// `own_start_line_opt`: the line its description comes from, or
/// `None` when no line matches), falling back to the range start.
fn child_key(roots: &[Section], child: &Node, source_lines: &[String]) -> usize {
    let head_s = section_at(roots, &child.head);
    rrg::output::own_start_line_opt(head_s, source_lines).unwrap_or(head_s.start_line)
}

/// The source lines an expanded node shows as its own body: every
/// line of the node's displayed (head) range except the lines
/// covered by a child node's displayed range and except the
/// node's own declaration line (the header row already shows it).
fn body_lines(roots: &[Section], node: &Node, source_lines: &[String]) -> Vec<usize> {
    let head_s = section_at(roots, &node.head);
    let decl = rrg::output::own_start_line_opt(head_s, source_lines);
    let child_spans: Vec<(usize, usize)> = node
        .children
        .iter()
        .map(|c| {
            let cs = section_at(roots, &c.head);
            (cs.start_line, cs.end_line)
        })
        .collect();
    (head_s.start_line..=head_s.end_line)
        .filter(|&n| decl != Some(n) && !child_spans.iter().any(|&(a, b)| a <= n && n <= b))
        .collect()
}

/// Expand tabs in a body line to spaces, 8-column tab stops,
/// counted from the row's on-screen start column (the gutter
/// prefix included) — what a terminal does with the CLI's own
/// `line` output, which prints source text verbatim. Header text
/// never needs this (descriptions are whitespace-normalized by
/// the tiers).
fn expand_tabs(text: &str, start_col: usize) -> String {
    if !text.contains('\t') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut col = start_col;
    for ch in text.chars() {
        if ch == '\t' {
            let n = 8 - (col % 8);
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
}

/// `expand_tabs` with per-character style groups carried
/// through the expansion: returns the expanded text and the
/// spans re-expressed as character ranges over it. A tab
/// expands to spaces that keep the tab character's group.
/// The text produced is exactly `expand_tabs`'s (same column
/// counting); with no spans at all it delegates to it.
fn expand_tabs_styled(
    raw: &str,
    spans: &[LineSpan],
    start_col: usize,
) -> (String, Vec<LineSpan>) {
    if spans.is_empty() {
        return (expand_tabs(raw, start_col), Vec::new());
    }
    // The group of each character of `raw`.
    let n_chars = raw.chars().count();
    let mut groups: Vec<Option<Group>> = vec![None; n_chars];
    for &(s, e, g) in spans {
        for cell in groups.iter_mut().take(e.min(n_chars)).skip(s) {
            *cell = Some(g);
        }
    }
    let mut out = String::with_capacity(raw.len() + 8);
    let mut out_spans: Vec<LineSpan> = Vec::new();
    let mut col = start_col;
    let mut out_chars = 0usize;
    let mut run: Option<(usize, Group)> = None;
    for (i, ch) in raw.chars().enumerate() {
        let g = groups[i];
        match (run, g) {
            (Some((_, rg)), Some(ng)) if rg == ng => {}
            (Some((st, rg)), next) => {
                out_spans.push((st, out_chars, rg));
                run = next.map(|ng| (out_chars, ng));
            }
            (None, next) => run = next.map(|ng| (out_chars, ng)),
        }
        if ch == '\t' {
            let n = 8 - (col % 8);
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
            out_chars += n;
        } else {
            out.push(ch);
            col += 1;
            out_chars += 1;
        }
    }
    if let Some((st, rg)) = run {
        out_spans.push((st, out_chars, rg));
    }
    (out, out_spans)
}

/// One visible row of the viewer.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub text: String,
    pub kind: RowKind,
    /// Styled spans over `text`, in character offsets
    /// (Step 0.5): on body rows, the source text's spans;
    /// on section rows, spans over the description area
    /// only (the fragments that could be tied verbatim to
    /// their declaration lines — see `header_spans`). Only
    /// present for a file whose language has a grammar. The
    /// gutter prefix is never inside a span. `text` itself
    /// is unchanged by styling — `--dump` and the golden
    /// tests read only it.
    pub spans: Vec<LineSpan>,
}

/// What a row is, for interaction.
#[derive(Debug, Clone, PartialEq)]
pub enum RowKind {
    /// The file path line (the CLI's header line). Not selectable.
    FileHeader,
    /// A section header row; `head` is the fold-state key.
    Section { head: Path, depth: usize },
    /// A source line shown under its expanded owning section.
    Body { line_no: usize, owner: Path },
    /// A compressed root-level gap between two consecutive
    /// top-level sections (see `root_gap_separator`). It has no
    /// owner section and no line number: its text is empty, it
    /// is selectable like any other non-header row, and the
    /// fold keys (Enter / ← / →) are no-ops on it.
    Separator,
}

/// Whether the root-level gap between two consecutive top-level
/// nodes renders as one separator row: the gap is the lines
/// strictly between the previous node's stored (head) range end
/// and the next node's stored (head) range start, and a
/// separator is inserted iff at least one of those lines is
/// blank (empty or whitespace-only). Non-blank gap lines are
/// never shown at root level — with or without a separator —
/// so a gap of only non-blank lines gets no separator, and a
/// mixed gap gets exactly one (for its blank lines).
fn root_gap_separator(
    roots: &[Section],
    prev: &Node,
    next: &Node,
    source_lines: &[String],
) -> bool {
    let prev_s = section_at(roots, &prev.head);
    let next_s = section_at(roots, &next.head);
    if next_s.start_line <= prev_s.end_line.saturating_add(1) {
        return false;
    }
    (prev_s.end_line + 1..next_s.start_line)
        .any(|n| source_lines.get(n - 1).is_some_and(|l| l.trim().is_empty()))
}

/// Build the full visible-row list for the current fold state:
/// the file header row, then each visible section's header row,
/// with an expanded section's body lines and child rows
/// interleaved in source order directly under it, and one blank
/// separator row between consecutive top-level sections whose
/// gap contains a blank line (see `root_gap_separator`).
///
/// The walk is iterative (explicit task stack): the display tree
/// can be as deep as the section tree itself, and a recursive
/// emit overflows on pathological nesting.
pub fn visible_rows(
    header: &str,
    roots: &[Section],
    nodes: &[Node],
    source_lines: &[String],
    expanded: &HashSet<Path>,
) -> Vec<Row> {
    visible_rows_hl(header, roots, nodes, source_lines, expanded, None)
}

/// `visible_rows` with Step 0.5 highlighting: when
/// `highlights` is present, body rows carry styled spans
/// over their text and section rows carry spans over
/// their description area (see `Row::spans`); everything
/// else — the text itself included — is exactly as without.
pub fn visible_rows_hl(
    header: &str,
    roots: &[Section],
    nodes: &[Node],
    source_lines: &[String],
    expanded: &HashSet<Path>,
    highlights: Option<&FileHighlights>,
) -> Vec<Row> {
    // Line-number column width: the digit count of the file's
    // total line count — one stable column for the whole file,
    // so headers and body lines always align and the width no
    // longer changes as sections expand or collapse.
    let width = source_lines.len().to_string().len();

    let mut rows = vec![Row {
        text: header.to_string(),
        kind: RowKind::FileHeader,
        spans: Vec::new(),
    }];
    enum Task<'a> {
        Node(&'a Node),
        Body { line_no: usize, owner: &'a Node },
        Separator,
    }
    // Top-level tasks in source order, with a separator task
    // between two consecutive root nodes whose gap qualifies
    // (root level only — separators are never inserted inside
    // a section, where every line already renders as a body
    // line when expanded). Pushed in reverse so the stack pops
    // them in that order; a separator therefore lands after the
    // previous root node's whole (possibly expanded) subtree
    // and before the next root node's header row.
    let mut top: Vec<Task> = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        if i > 0 && root_gap_separator(roots, &nodes[i - 1], node, source_lines) {
            top.push(Task::Separator);
        }
        top.push(Task::Node(node));
    }
    let mut stack: Vec<Task> = top.into_iter().rev().collect();
    while let Some(task) = stack.pop() {
        match task {
            Task::Separator => {
                rows.push(Row {
                    text: String::new(),
                    kind: RowKind::Separator,
                    spans: Vec::new(),
                });
            }
            Task::Node(node) => {
                rows.push(Row {
                    text: header_text(roots, node, width),
                    kind: RowKind::Section {
                        head: node.head.clone(),
                        depth: node.depth,
                    },
                    spans: match highlights {
                        Some(hl) => header_spans(roots, node, width, source_lines, hl),
                        None => Vec::new(),
                    },
                });
                if !expanded.contains(&node.head) {
                    continue;
                }
                // The section's own body lines and its child
                // rows, interleaved in source order (children
                // keyed by their declaration line), as the
                // renderer's inline mode interleaves them.
                // Pushed in reverse so the stack pops them in
                // that order.
                enum Item<'a> {
                    Body(usize),
                    Child(&'a Node),
                }
                let mut items: Vec<(usize, Item)> = Vec::new();
                for n in body_lines(roots, node, source_lines) {
                    items.push((n, Item::Body(n)));
                }
                for c in &node.children {
                    items.push((child_key(roots, c, source_lines), Item::Child(c)));
                }
                items.sort_by_key(|(k, _)| *k);
                for (_, item) in items.into_iter().rev() {
                    stack.push(match item {
                        Item::Body(n) => Task::Body {
                            line_no: n,
                            owner: node,
                        },
                        Item::Child(c) => Task::Node(c),
                    });
                }
            }
            Task::Body { line_no: n, owner } => {
                let raw = source_lines.get(n - 1).map(String::as_str).unwrap_or("");
                // Gutter prefix: right-aligned number in the
                // range column, ` | `, then the depth indent —
                // the prefix width is where tab expansion starts
                // counting.
                let indent = "  ".repeat(owner.depth);
                let prefix = format!("{:>width$} | {indent}", n, width = width);
                let prefix_chars = prefix.chars().count();
                let (body, spans) = match highlights {
                    Some(hl) => {
                        let (body, spans) =
                            expand_tabs_styled(raw, hl.line(n), prefix_chars);
                        // Re-base the body spans over the full
                        // row text (the prefix is never styled).
                        let spans = spans
                            .into_iter()
                            .map(|(s, e, g)| (s + prefix_chars, e + prefix_chars, g))
                            .collect();
                        (body, spans)
                    }
                    None => (expand_tabs(raw, prefix_chars), Vec::new()),
                };
                let text = format!("{prefix}{body}");
                rows.push(Row {
                    text,
                    kind: RowKind::Body {
                        line_no: n,
                        owner: owner.head.clone(),
                    },
                    spans,
                });
            }
        }
    }
    rows
}

/// The viewer's header row text: the file path, plus a compact
/// badge for each way the outline is less than a plain,
/// full-fidelity tree — a tier fallback (with the reason string
/// the CLI itself uses), degraded error regions, an unknown
/// language, or a failed tree verification (the first violation
/// `verify_tree` reported; advisory only — the tree still
/// renders, see `outline::finish`). The state badges are exactly
/// the states the CLI's JSON exposes (`fallback_reason`,
/// `lang_unknown`, `degraded` in `src/output.rs`); the CLI's
/// text output shows none of them — the header is the
/// viewer's own.
pub fn header_line(outline: &FileOutline, tree_warning: Option<&str>) -> String {
    let mut s = outline.path.clone();
    if let Some(reason) = &outline.fallback_reason {
        s.push_str(&format!("  [fallback: {reason}]"));
    } else if outline.stats.error_region_lines > 0 {
        s.push_str("  [degraded]");
    }
    if outline.lang_unknown {
        s.push_str("  [unknown language: generic outline]");
    }
    if let Some(warning) = tree_warning {
        s.push_str(&format!("  [outline: {}]", truncate(warning, SIG_LEN)));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sec(kind: &str, desc: &str, start: usize, end: usize, children: Vec<Section>) -> Section {
        let mut s = Section::new(kind, desc, start, end);
        s.children = children;
        s
    }

    fn lines(src: &str) -> Vec<String> {
        src.lines().map(|l| l.to_string()).collect()
    }

    #[test]
    fn collapsed_rows_match_hand_computed_format() {
        // fn a spans 1-3, struct S spans 5-7 (its child field 6-6).
        let tree = vec![
            sec("fn", "fn a() {", 1, 3, vec![]),
            sec(
                "struct",
                "struct S {",
                5,
                7,
                vec![sec("field", "f: i32,", 6, 6, vec![])],
            ),
        ];
        let src = lines("fn a() {\n    x();\n}\n\nstruct S {\n    f: i32,\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
        // The source has 7 lines, so the line-number column is
        // 1 char wide: each header shows its start line only.
        // Line 4 is a blank root-level gap line, so exactly one
        // blank separator row sits between the two headers.
        assert_eq!(texts, vec!["a.rs", "1 | fn a() {", "", "5 | struct S {"]);
    }

    fn two_roots(a_end: usize, b_start: usize, b_end: usize) -> Vec<Section> {
        vec![
            sec("fn", "fn a() {", 1, a_end, vec![]),
            sec("fn", "fn b() {", b_start, b_end, vec![]),
        ]
    }

    fn texts(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.text.as_str()).collect()
    }

    fn separator_count(rows: &[Row]) -> usize {
        rows.iter().filter(|r| r.kind == RowKind::Separator).count()
    }

    #[test]
    fn root_gap_of_one_blank_line_is_one_separator() {
        // a spans 1-3, b spans 5-7: line 4 is blank.
        let tree = two_roots(3, 5, 7);
        let src = lines("fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        // Exactly one separator, between the two headers — and
        // none before the first or after the last root section.
        assert_eq!(
            texts(&rows),
            vec!["a.rs", "1 | fn a() {", "", "5 | fn b() {"]
        );
        assert_eq!(rows[2].kind, RowKind::Separator);
        assert!(rows[2].spans.is_empty());
    }

    #[test]
    fn root_gap_of_many_blank_lines_is_still_one_separator() {
        // a spans 1-3, b spans 8-10: lines 4-7 are all blank
        // (one of them whitespace-only) — compressed to one row.
        let tree = two_roots(3, 8, 10);
        let src = lines("fn a() {\n    x();\n}\n\n   \n\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(separator_count(&rows), 1);
        // 10 source lines → the line-number column is 2 wide.
        assert_eq!(
            texts(&rows),
            vec!["a.rs", " 1 | fn a() {", "", " 8 | fn b() {"]
        );
    }

    #[test]
    fn adjacent_root_sections_have_no_separator() {
        // a spans 1-3, b starts at 4: no gap at all.
        let tree = two_roots(3, 4, 6);
        let src = lines("fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(separator_count(&rows), 0);
        assert_eq!(texts(&rows), vec!["a.rs", "1 | fn a() {", "4 | fn b() {"]);
    }

    #[test]
    fn root_gap_rule_depends_only_on_blank_presence() {
        // Mixed gap: line 4 is a non-blank unowned line, line 5
        // is blank. The rule keys on blank presence alone, so
        // there is exactly one separator — and the non-blank
        // line itself is still never shown at root level.
        let tree = two_roots(3, 6, 8);
        let src = lines("fn a() {\n    x();\n}\nunowned();\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(separator_count(&rows), 1);
        assert!(texts(&rows).iter().all(|t| !t.contains("unowned")));
        // A gap with only non-blank lines gets no separator.
        let tree = two_roots(3, 5, 7);
        let src = lines("fn a() {\n    x();\n}\nunowned();\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(separator_count(&rows), 0);
    }

    #[test]
    fn root_separator_present_collapsed_and_partially_expanded() {
        // Same two-root shape as the one-blank test; expanding
        // the first root inserts its body lines above the
        // separator, which stays between the two root subtrees.
        let tree = two_roots(3, 5, 7);
        let src = lines("fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(separator_count(&rows), 1);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        assert_eq!(
            texts(&rows),
            vec![
                "a.rs",
                "1 | fn a() {",
                "2 |       x();",
                "3 |   }",
                "",
                "5 | fn b() {"
            ]
        );
        assert_eq!(rows[4].kind, RowKind::Separator);
    }

    #[test]
    fn expanded_section_interleaves_body_and_children() {
        let tree = vec![sec(
            "struct",
            "struct S {",
            1,
            5,
            vec![sec("field", "f: i32,", 2, 2, vec![])],
        )];
        let src = lines("struct S {\n    f: i32,\n    g: i32,\n    h: i32,\n}\n");
        let nodes = build_tree(&tree);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
        // Header (decl line 1 not repeated), child header at its
        // decl line, then the section's own remaining lines 3,4,5
        // as body lines (number right-aligned in the line-number
        // column — width 1 for this 5-line source — ` | `, the
        // body indent of two spaces per the owning section's
        // depth, then the source line verbatim — including its
        // own leading whitespace).
        assert_eq!(
            texts,
            vec![
                "a.rs",
                "1 | struct S {",
                "2 |   f: i32,",
                "3 |       g: i32,",
                "4 |       h: i32,",
                "5 |   }",
            ]
        );
    }

    #[test]
    fn wrapper_link_chain_compresses_to_one_row() {
        // A synthetic single-child wrapper folds into its child:
        // one row, head's range, `wrapper › child` description.
        let mut wrapper = sec("if", "if x {", 1, 4, vec![sec("fn", "fn inner() {", 2, 3, vec![])]);
        wrapper.synthetic = true;
        let tree = vec![wrapper];
        let src = lines("if x {\n    fn inner() {\n    }\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, vec!["a.rs", "1 | if x { › fn inner() {"]);
        // The fold key is the chain head's path.
        match &rows[1].kind {
            RowKind::Section { head, depth } => {
                assert_eq!(head, &vec![0]);
                assert_eq!(*depth, 1);
            }
            other => panic!("expected section row, got {other:?}"),
        }
    }

    #[test]
    fn width_is_line_count_digits_and_stable_across_folds() {
        // The width is the digit count of the file's total line
        // count (100 lines → width 3), not a function of the
        // visible sections' ranges: expanding the section does
        // not re-pad its header row.
        let tree = vec![sec(
            "fn",
            "fn big() {",
            9,
            100,
            vec![sec("fn", "fn inner() {", 99, 100, vec![])],
        )];
        let src: Vec<String> = (0..100).map(|i| format!("line {}", i + 1)).collect();
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(rows[1].text, "  9 | fn big() {");
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        assert_eq!(rows[1].text, "  9 | fn big() {");
        assert!(rows.iter().any(|r| r.text == " 99 |   fn inner() {"));
    }

    #[test]
    fn deep_tree_builds_rows_and_drops() {
        // 10,000 nested sections — the depth the library's own
        // tests use, and the depth that forced the library's
        // iterative `Section` drop. The old recursive build /
        // emit / drop overflowed the stack here; the iterative
        // versions must survive build, row emission (collapsed
        // and one level expanded), and teardown.
        let depth = 10_000;
        let mut cur = sec("fn", "fn leaf() {", depth, depth, vec![]);
        for d in (1..depth).rev() {
            cur = sec("fn", "fn x() {", d, depth, vec![cur]);
        }
        let tree = vec![cur];
        let src: Vec<String> = (1..=depth).map(|i| format!("line {i}")).collect();
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(rows.len(), 2);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        // Header, root header, root's one unclaimed body line
        // (line 1), and the child header at depth 2.
        assert_eq!(rows.len(), 4);
        assert!(matches!(
            rows[3].kind,
            RowKind::Section { depth: 2, .. }
        ));
        drop(nodes);
        drop(tree);
    }

    fn hand_outline(
        fallback_reason: Option<String>,
        lang_unknown: bool,
        error_region_lines: usize,
    ) -> FileOutline {
        use rrg::model::{Stats, Tier};
        let lines = vec!["fn a() {".to_string(), "}".to_string()];
        let sections = vec![sec("fn", "fn a() {", 1, 2, vec![])];
        let stats = Stats::compute(&sections, &lines, 0, 0, Tier::Treesitter, error_region_lines, 0.0);
        FileOutline {
            path: "a.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: lines.len(),
            tier: Tier::Treesitter,
            hash: String::new(),
            sections,
            stats,
            fallback_reason,
            lang_unknown,
        }
    }

    #[test]
    fn header_line_badges() {
        // Plain outline: the header is exactly the path.
        assert_eq!(header_line(&hand_outline(None, false, 0), None), "a.rs");
        // A tier fallback shows the CLI's own reason string.
        assert_eq!(
            header_line(
                &hand_outline(Some("error-share".to_string()), false, 3),
                None
            ),
            "a.rs  [fallback: error-share]"
        );
        // Error regions without a fallback: degraded.
        assert_eq!(
            header_line(&hand_outline(None, false, 3), None),
            "a.rs  [degraded]"
        );
        // Unknown language, and the advisory badge on a failed
        // verification: the first violation, in brackets.
        assert_eq!(
            header_line(&hand_outline(None, true, 0), None),
            "a.rs  [unknown language: generic outline]"
        );
        assert_eq!(
            header_line(
                &hand_outline(None, false, 0),
                Some("sibling sections overlap near L2")
            ),
            "a.rs  [outline: sibling sections overlap near L2]"
        );
    }

    #[test]
    fn highlighted_body_rows_carry_spans_text_unchanged() {
        // Step 0.5: with highlights present, body rows carry
        // spans over their text — and the text itself is
        // byte-identical to the plain row's (styling is a
        // side channel; --dump and the golden tests read only text).
        let tree = vec![sec("fn", "fn greet() {", 1, 3, vec![])];
        let src = lines("fn greet() {\n    let s = \"hi\";\n}\n");
        let nodes = build_tree(&tree);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let hl = crate::highlight::highlight("rust", &src).expect("rust highlights");
        let plain = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        let styled = visible_rows_hl("a.rs", &tree, &nodes, &src, &expanded, Some(&hl));
        let plain_texts: Vec<&str> = plain.iter().map(|r| r.text.as_str()).collect();
        let styled_texts: Vec<&str> = styled.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(styled_texts, plain_texts);
        // The file header row never carries spans; the
        // section row now carries spans over its description
        // area only ("1 | " is 4 chars, so every span
        // starts at or after char 4).
        assert!(styled[0].spans.is_empty());
        assert!(
            !styled[1].spans.is_empty(),
            "the fn greet() header is coloured: {:?}",
            styled[1].text
        );
        assert!(styled[1].spans.iter().all(|&(s, _, _)| s >= 4));
        // The string literal's span slices exactly the
        // literal out of the row text, and no span reaches
        // into the gutter prefix ("2 |   ", 6 chars).
        let row = &styled[2];
        assert!(row.spans.iter().all(|&(s, _, _)| s >= 6));
        let string_span = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::String)
            .expect("string literal is styled");
        let (s, e, _) = *string_span;
        let sliced: String = row.text.chars().skip(s).take(e - s).collect();
        assert_eq!(sliced, "\"hi\"");
    }

    #[test]
    fn highlighted_spans_survive_tab_expansion() {
        // A tab-indented Go body line: the span of `println`
        // must land on the expanded text, past the spaces
        // the tab became.
        let tree = vec![sec("fn", "func main() {", 3, 5, vec![])];
        let src = lines("package main\n\nfunc main() {\n\tprintln(\"hi\")\n}\n");
        let nodes = build_tree(&tree);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let hl = crate::highlight::highlight("go", &src).expect("go highlights");
        let styled = visible_rows_hl("main.go", &tree, &nodes, &src, &expanded, Some(&hl));
        let row = styled
            .iter()
            .find(|r| matches!(r.kind, RowKind::Body { line_no: 4, .. }))
            .expect("line 4 is a body row");
        assert!(!row.text.contains('\t'), "tabs are expanded: {:?}", row.text);
        // The span over `println` starts past the expanded
        // tab and slices exactly the identifier. Its group is
        // Variable: that is what the reference highlighter
        // produces for the Go query here (the blanket
        // @variable pattern is emitted after the builtin
        // pattern and wins the tie) — the test pins the
        // span's PLACEMENT, and records the group the pinned
        // query actually yields.
        let f = row
            .spans
            .iter()
            .find(|&&(s, e, _)| {
                row.text.chars().skip(s).take(e - s).collect::<String>() == "println"
            })
            .expect("println carries a span");
        assert_eq!(f.2, Group::Variable);
        let str_span = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::String)
            .expect("the string literal is styled");
        let sliced: String = row
            .text
            .chars()
            .skip(str_span.0)
            .take(str_span.1 - str_span.0)
            .collect();
        assert_eq!(sliced, "\"hi\"");
    }

    /// Slice a row's text by a span's character offsets.
    fn sliced(row: &Row, span: &LineSpan) -> String {
        row.text
            .chars()
            .skip(span.0)
            .take(span.1 - span.0)
            .collect()
    }

    fn section_row(rows: &[Row], depth: usize) -> &Row {
        rows.iter()
            .find(|r| matches!(r.kind, RowKind::Section { depth: d, .. } if d == depth))
            .expect("section row exists")
    }

    #[test]
    fn header_verbatim_declaration_is_coloured() {
        let tree = vec![sec("fn", "pub fn greet() {", 1, 3, vec![])];
        let src = lines("pub fn greet() {\n    greet_body();\n}\n");
        let nodes = build_tree(&tree);
        let hl = crate::highlight::highlight("rust", &src).expect("rust highlights");
        let rows = visible_rows_hl("a.rs", &tree, &nodes, &src, &HashSet::new(), Some(&hl));
        let row = section_row(&rows, 1);
        assert_eq!(row.text, "1 | pub fn greet() {");
        // Description area starts after "1 | " (4 chars):
        // the gutter is never spanned.
        assert!(!row.spans.is_empty());
        assert!(row.spans.iter().all(|&(s, _, _)| s >= 4));
        let kw = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Keyword)
            .expect("pub is styled Keyword");
        assert_eq!(sliced(row, kw), "pub");
        let f = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Function)
            .expect("greet is styled Function");
        assert_eq!(sliced(row, f), "greet");
    }

    #[test]
    fn header_indented_declaration_spans_land_on_description() {
        // The child's declaration line is indented in the
        // source; its description is the trimmed line. The
        // spans must be shifted past both the row indent and
        // the source line's own leading whitespace.
        let tree = vec![sec(
            "fn",
            "fn outer() {",
            1,
            4,
            vec![sec("fn", "pub fn inner() {", 2, 3, vec![])],
        )];
        let src = lines("fn outer() {\n    pub fn inner() {\n    }\n}\n");
        let nodes = build_tree(&tree);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let hl = crate::highlight::highlight("rust", &src).expect("rust highlights");
        let rows = visible_rows_hl("a.rs", &tree, &nodes, &src, &expanded, Some(&hl));
        let row = section_row(&rows, 2);
        assert_eq!(row.text, "2 |   pub fn inner() {");
        // Description area: width 1 + " | " + 2-space indent = 6.
        assert!(row.spans.iter().all(|&(s, _, _)| s >= 6));
        let kw = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Keyword)
            .expect("pub is styled Keyword");
        assert_eq!(sliced(row, kw), "pub");
        let f = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Function)
            .expect("inner is styled Function");
        assert_eq!(sliced(row, f), "inner");
    }

    #[test]
    fn header_truncated_description_leaves_ellipsis_unspanned() {
        let name = "a".repeat(110);
        let desc = format!("pub fn {name}() {{");
        let src = lines(&format!("{desc}\n}}\n"));
        let tree = vec![sec("fn", &desc, 1, 2, vec![])];
        let nodes = build_tree(&tree);
        let hl = crate::highlight::highlight("rust", &src).expect("rust highlights");
        let rows = visible_rows_hl("a.rs", &tree, &nodes, &src, &HashSet::new(), Some(&hl));
        let row = section_row(&rows, 1);
        // Description area starts at char 4 ("1 | "); the
        // displayed fragment is SIG_LEN source chars + '…'.
        let desc_start = 4;
        let ellipsis = desc_start + SIG_LEN;
        let chars: Vec<char> = row.text.chars().collect();
        assert_eq!(chars[ellipsis], '…');
        assert!(!row.spans.is_empty());
        assert!(
            row.spans
                .iter()
                .all(|&(s, e, _)| s >= desc_start && e <= ellipsis),
            "spans stay within the first SIG_LEN description chars: {:?}",
            row.spans
        );
    }

    #[test]
    fn header_chain_fragments_colour_from_their_own_lines() {
        // Wrapper start_line (1) differs from the child's (2),
        // so both fragments display: `if x { › fn inner() {`.
        let mut wrapper = sec(
            "if",
            "if x {",
            1,
            4,
            vec![sec("fn", "fn inner() {", 2, 3, vec![])],
        );
        wrapper.synthetic = true;
        let tree = vec![wrapper];
        let src = lines("if x {\n    fn inner() {\n    }\n}\n");
        let nodes = build_tree(&tree);
        let hl = crate::highlight::highlight("rust", &src).expect("rust highlights");
        let rows = visible_rows_hl("a.rs", &tree, &nodes, &src, &HashSet::new(), Some(&hl));
        let row = section_row(&rows, 1);
        assert_eq!(row.text, "1 | if x { › fn inner() {");
        // fragA coloured from the wrapper's line: `if` Keyword.
        let kw = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Keyword)
            .expect("if is styled Keyword");
        assert_eq!(sliced(row, kw), "if");
        // fragB coloured from the child's line: `inner` Function.
        let f = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Function)
            .expect("inner is styled Function");
        assert_eq!(sliced(row, f), "inner");
        // The " › " separator chars carry no span.
        let sep = row.text.chars().position(|c| c == '›').expect("separator");
        assert!(
            row.spans.iter().all(|&(s, e, _)| sep < s || sep >= e),
            "separator unspanned: {:?}",
            row.spans
        );
    }

    #[test]
    fn header_chain_fragment_with_collapsed_whitespace_stays_plain() {
        // The wrapper's source line has a double space that its
        // description collapsed: the normalized match finds the
        // line, but the verbatim check fails, so fragA stays
        // plain while the child's fragment still colours.
        let mut wrapper = sec(
            "if",
            "if x {",
            1,
            4,
            vec![sec("fn", "fn inner() {", 2, 3, vec![])],
        );
        wrapper.synthetic = true;
        let tree = vec![wrapper];
        let src = lines("if  x {\n    fn inner() {\n    }\n}\n");
        let nodes = build_tree(&tree);
        let hl = crate::highlight::highlight("rust", &src).expect("rust highlights");
        let rows = visible_rows_hl("a.rs", &tree, &nodes, &src, &HashSet::new(), Some(&hl));
        let row = section_row(&rows, 1);
        assert_eq!(row.text, "1 | if x { › fn inner() {");
        // fragA occupies chars 4..10 ("1 | " + "if x {").
        assert!(
            row.spans.iter().all(|&(s, e, _)| e <= 4 || s >= 10),
            "fragA is plain: {:?}",
            row.spans
        );
        let f = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Function)
            .expect("inner is styled Function");
        assert_eq!(sliced(row, f), "inner");
    }

    #[test]
    fn header_synthetic_section_stays_plain() {
        // The description matches no source line, so
        // own_start_line_opt finds nothing and the row is plain.
        let tree = vec![sec("group", "no such line anywhere", 1, 2, vec![])];
        let src = lines("fn a() {\n}\n");
        let nodes = build_tree(&tree);
        let hl = crate::highlight::highlight("rust", &src).expect("rust highlights");
        let rows = visible_rows_hl("a.rs", &tree, &nodes, &src, &HashSet::new(), Some(&hl));
        let row = section_row(&rows, 1);
        assert_eq!(row.text, "1 | no such line anywhere");
        assert!(
            row.spans.is_empty(),
            "synthetic header is plain: {:?}",
            row.spans
        );
    }

    #[test]
    fn header_members_never_shown_and_comment_suffix_unspanned() {
        let mut s = sec("fn", "fn greet() {", 1, 3, vec![]);
        s.members = vec![rrg::model::Member {
            line: 2,
            text: "greet_body();".to_string(),
            kind: "code".to_string(),
        }];
        s.comment = Some("Greets warmly.".to_string());
        let tree = vec![s];
        let src = lines("fn greet() {\n    greet_body();\n}\n");
        let nodes = build_tree(&tree);
        let hl = crate::highlight::highlight("rust", &src).expect("rust highlights");
        let rows = visible_rows_hl("a.rs", &tree, &nodes, &src, &HashSet::new(), Some(&hl));
        let row = section_row(&rows, 1);
        // Header text exactly as without members/highlighting:
        // members never appear; the comment suffix is present.
        assert_eq!(row.text, "1 | fn greet() {   // Greets warmly.");
        // The description colours, and no span touches the
        // comment suffix.
        let suffix = row.text.find("   //").expect("comment suffix");
        assert!(!row.spans.is_empty());
        assert!(row.spans.iter().all(|&(_, e, _)| e <= suffix));
        let kw = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Keyword)
            .expect("fn is styled Keyword");
        assert_eq!(sliced(row, kw), "fn");
    }

    #[test]
    fn docstring_comment_has_no_suffix_but_body_line_renders() {
        // A docstring-sourced comment (Body origin) must not
        // appear as a `   // …` header suffix — the docstring
        // line itself is the section's body content, and it
        // still renders as a body line when expanded.
        let mut class = sec("class", "class Item:", 1, 3, vec![]);
        class.comment = Some("A line item.".to_string());
        class.comment_origin = rrg::model::CommentOrigin::Body;
        class.comment_lines = Some((2, 2));
        let tree = vec![class];
        let src = lines("class Item:\n    \"\"\"A line item.\"\"\"\n    id: int\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("x.py", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(rows[1].text, "1 | class Item:", "no docstring suffix: {:?}", rows[1].text);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("x.py", &tree, &nodes, &src, &expanded);
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
        assert!(
            texts.iter().any(|t| t.contains("\"\"\"A line item.\"\"\"")),
            "docstring line renders as a body line: {texts:?}"
        );
        // A leading comment on the same shape keeps its suffix.
        let mut class = sec("class", "class Item:", 1, 3, vec![]);
        class.comment = Some("A line item.".to_string());
        let tree = vec![class];
        let nodes = build_tree(&tree);
        let rows = visible_rows("x.py", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(rows[1].text, "1 | class Item:   // A line item.");
    }

    #[test]
    fn tabs_expand_in_body_lines() {
        let tree = vec![sec("fn", "fn a() {", 1, 3, vec![])];
        let src = lines("fn a() {\n\treturn;\n}\n");
        let nodes = build_tree(&tree);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        // Prefix "2 |   " is 6 columns; a tab there goes to
        // column 8, i.e. 2 spaces of expansion after the prefix.
        let expected = format!("2 |   {}return;", " ".repeat(2));
        assert_eq!(rows[2].text, expected);
    }
}
