//! The view model: a display tree over the library's `Section`
//! tree, plus the visible-row list derived from it and the fold
//! state.
//!
//! Formatting mirrors `src/output.rs` in the `rrg` crate (the
//! numbered renderer) function by function. Since B1 the
//! renderer's helpers (`resolve_link`, `chain_prefix`,
//! `own_start_line`, `range_str`) are published and called
//! directly; what remains local is the visible-rows adaptation
//! of the same rules:
//!
//! * a section row is `{range padded to the widest visible range}
//!   | {indent}{description}`, with the indent two spaces per
//!   display depth after the `|`, an attached comment rendered as
//!   `   // {comment}`, and wrapper-link chains compressed into a
//!   ` › `-joined prefix at the chain head's depth and range;
//! * a body line (a source line shown under its expanded section)
//!   uses the `rrg line` inline format: the line number
//!   right-aligned in the same range column, then ` | `, then the
//!   indent (two spaces per the owning section's display depth),
//!   then the source text verbatim.
//!
//! The range column width is computed over the *visible* section
//! rows, exactly as the renderer computes it over the sections it
//! displays at a depth limit — so the fully collapsed view (top
//! level only) is byte-identical to `rrg <file>` at its default
//! depth of 1. The parity tests prove this against the library's
//! own `render_outline_text`.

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

/// The rendered text of one section row at the given range-column
/// width (mirror of the section arm of `render_sections` in
/// output.rs, minus the trailing newline).
pub fn header_text(roots: &[Section], node: &Node, width: usize) -> String {
    let head_s = section_at(roots, &node.head);
    let target_s = section_at(roots, &node.target);
    let prefix = rrg::output::chain_prefix(head_s, SIG_LEN);
    let indent = "  ".repeat(node.depth - 1);
    let desc = if prefix.is_empty() {
        truncate(&target_s.description, SIG_LEN)
    } else {
        format!("{prefix} › {}", truncate(&target_s.description, SIG_LEN))
    };
    let range = rrg::output::range_str(head_s.start_line, head_s.end_line);
    let padded = format!("{}{}", range, " ".repeat(width - range.chars().count()));
    let mut line = format!("{padded} | {indent}{desc}");
    if let Some(c) = &target_s.comment {
        line.push_str(&format!("   // {}", truncate(c, COMMENT_LEN)));
    }
    line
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
    /// (Step 0.5): non-empty only on body rows of a file
    /// whose language has a grammar. The gutter prefix is
    /// never inside a span. `text` itself is unchanged by
    /// styling — `--dump` and the parity tests read only it.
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
}

/// Collect the visible display nodes in display order (a node's
/// children are visible only when the node is expanded).
/// Iterative (explicit stack): display depth is tree depth.
fn visible_nodes<'a>(nodes: &'a [Node], expanded: &HashSet<Path>, out: &mut Vec<&'a Node>) {
    let mut stack: Vec<&'a Node> = nodes.iter().rev().collect();
    while let Some(n) = stack.pop() {
        out.push(n);
        if expanded.contains(&n.head) {
            for c in n.children.iter().rev() {
                stack.push(c);
            }
        }
    }
}

/// Build the full visible-row list for the current fold state:
/// the file header row, then each visible section's header row,
/// with an expanded section's body lines and child rows
/// interleaved in source order directly under it.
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
/// over their text (see `Row::spans`); everything else —
/// the text itself included — is exactly as without.
pub fn visible_rows_hl(
    header: &str,
    roots: &[Section],
    nodes: &[Node],
    source_lines: &[String],
    expanded: &HashSet<Path>,
    highlights: Option<&FileHighlights>,
) -> Vec<Row> {
    // Range column width over the visible sections, as the
    // renderer computes it over the sections it displays.
    let mut visible: Vec<&Node> = Vec::new();
    visible_nodes(nodes, expanded, &mut visible);
    let width = visible
        .iter()
        .map(|n| {
            let hs = section_at(roots, &n.head);
            rrg::output::range_str(hs.start_line, hs.end_line).chars().count()
        })
        .max()
        .unwrap_or(0);

    let mut rows = vec![Row {
        text: header.to_string(),
        kind: RowKind::FileHeader,
        spans: Vec::new(),
    }];
    enum Task<'a> {
        Node(&'a Node),
        Body { line_no: usize, owner: &'a Node },
    }
    let mut stack: Vec<Task> = nodes.iter().rev().map(Task::Node).collect();
    while let Some(task) = stack.pop() {
        match task {
            Task::Node(node) => {
                rows.push(Row {
                    text: header_text(roots, node, width),
                    kind: RowKind::Section {
                        head: node.head.clone(),
                        depth: node.depth,
                    },
                    spans: Vec::new(),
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
/// text output shows none of them, and the parity requirement
/// covers the section rows, not this line — the header is the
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
        // Widest range among visible (top-level) sections: "L1-3" /
        // "L5-7" — both 4 chars, no padding.
        assert_eq!(
            texts,
            vec!["a.rs", "L1-3 | fn a() {", "L5-7 | struct S {"]
        );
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
        // as body lines in the `rrg line` format (number
        // right-aligned in the range column width 4, ` | `, one
        // extra indent level, then the source line verbatim —
        // including its own leading whitespace).
        assert_eq!(
            texts,
            vec![
                "a.rs",
                "L1-5 | struct S {",
                "L2   |   f: i32,",
                "   3 |       g: i32,",
                "   4 |       h: i32,",
                "   5 |   }",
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
        assert_eq!(texts, vec!["a.rs", "L1-4 | if x { › fn inner() {"]);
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
    fn width_grows_with_deeper_visible_ranges() {
        // Top-level range L9-100 (6 chars) with a child at L99-100
        // (7 chars): collapsed width is 6; expanding grows it to 7
        // and re-pads the parent row.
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
        assert_eq!(rows[1].text, "L9-100 | fn big() {");
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        assert_eq!(rows[1].text, "L9-100  | fn big() {");
        assert!(rows.iter().any(|r| r.text == "L99-100 |   fn inner() {"));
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
        // Plain outline: the header is exactly the path (the
        // CLI-parity shape).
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
        // side channel; --dump and parity read only text).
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
        // Header and section rows never carry spans.
        assert!(styled[0].spans.is_empty() && styled[1].spans.is_empty());
        // The string literal's span slices exactly the
        // literal out of the row text, and no span reaches
        // into the gutter prefix ("   2 |   ", 9 chars).
        let row = &styled[2];
        assert!(row.spans.iter().all(|&(s, _, _)| s >= 9));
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

    #[test]
    fn tabs_expand_in_body_lines() {
        let tree = vec![sec("fn", "fn a() {", 1, 3, vec![])];
        let src = lines("fn a() {\n\treturn;\n}\n");
        let nodes = build_tree(&tree);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        // Prefix "   2 |   " is 9 columns; a tab there goes to
        // column 16, i.e. 7 spaces of expansion after the prefix.
        let expected = format!("   2 |   {}return;", " ".repeat(7));
        assert_eq!(rows[2].text, expected);
    }
}
