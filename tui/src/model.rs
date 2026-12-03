//! The view model: a display tree over the library's `Section`
//! tree, plus the visible-row list derived from it and the fold
//! state.
//!
//! Formatting mirrors `src/output.rs` in the `rrg` crate (the
//! numbered renderer) function by function, because that module's
//! helpers (`resolve_link`, `chain_prefix`, `own_start_line`,
//! `range_str`, `max_range_width`) are private:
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

use rrg::model::Section;
use rrg::rules::{normalize_ws, truncate};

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

/// Fetch the section at an index path.
pub fn section_at<'a>(roots: &'a [Section], path: &[usize]) -> &'a Section {
    let mut cur = &roots[path[0]];
    for &i in &path[1..] {
        cur = &cur.children[i];
    }
    cur
}

/// Follow wrapper links from the section at `head` (mirror of
/// `resolve_link` in output.rs): returns the rendered section and
/// its path.
fn resolve<'a>(roots: &'a [Section], head: &[usize]) -> (&'a Section, Path) {
    let mut cur = section_at(roots, head);
    let mut target = head.to_vec();
    while cur.is_wrapper_link() {
        target.push(0);
        cur = &cur.children[0];
    }
    (cur, target)
}

/// Build the display tree for a file's top-level sections.
pub fn build_tree(sections: &[Section]) -> Vec<Node> {
    sections
        .iter()
        .enumerate()
        .map(|(i, _)| build_node(sections, vec![i], 1))
        .collect()
}

fn build_node(roots: &[Section], head: Path, depth: usize) -> Node {
    let (target_section, target) = resolve(roots, &head);
    let children = target_section
        .children
        .iter()
        .enumerate()
        .map(|(j, _)| {
            let mut p = target.clone();
            p.push(j);
            build_node(roots, p, depth + 1)
        })
        .collect();
    Node {
        head,
        target,
        depth,
        children,
    }
}

/// Range string for a span: `L{start}` for a single line,
/// `L{start}-{end}` otherwise. Mirror of output.rs.
fn range_str(start: usize, end: usize) -> String {
    if start == end {
        format!("L{start}")
    } else {
        format!("L{start}-{end}")
    }
}

/// The compressed-path prefix for a link chain (mirror of
/// `chain_prefix` in output.rs): the links' descriptions joined
/// by ` › `, each truncated to `SIG_LEN`, skipping a link whose
/// description line is the same as its child's.
fn chain_prefix(roots: &[Section], head: &[usize]) -> String {
    let mut prefix = String::new();
    let mut cur = section_at(roots, head);
    while cur.is_wrapper_link() {
        let child = &cur.children[0];
        if cur.start_line != child.start_line {
            let part = truncate(&cur.description, SIG_LEN);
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

/// The rendered text of one section row at the given range-column
/// width (mirror of the section arm of `render_sections` in
/// output.rs, minus the trailing newline).
pub fn header_text(roots: &[Section], node: &Node, width: usize) -> String {
    let head_s = section_at(roots, &node.head);
    let target_s = section_at(roots, &node.target);
    let prefix = chain_prefix(roots, &node.head);
    let indent = "  ".repeat(node.depth - 1);
    let desc = if prefix.is_empty() {
        truncate(&target_s.description, SIG_LEN)
    } else {
        format!("{prefix} › {}", truncate(&target_s.description, SIG_LEN))
    };
    let range = range_str(head_s.start_line, head_s.end_line);
    let padded = format!("{}{}", range, " ".repeat(width - range.chars().count()));
    let mut line = format!("{padded} | {indent}{desc}");
    if let Some(c) = &target_s.comment {
        line.push_str(&format!("   // {}", truncate(c, COMMENT_LEN)));
    }
    line
}

/// The line a section's description comes from (mirror of
/// `own_start_line` in output.rs, but returning `None` when no
/// line matches, so callers can tell a real declaration line from
/// the fallback): the first line in the section's range whose
/// whitespace-normalized text equals its description.
fn decl_line(s: &Section, source_lines: &[String]) -> Option<usize> {
    if s.description.is_empty() {
        return None;
    }
    (s.start_line..=s.end_line).find(|&n| {
        source_lines
            .get(n - 1)
            .is_some_and(|l| normalize_ws(l) == s.description)
    })
}

/// Sort key for a child header row among its parent's body lines:
/// the child's own declaration line (mirror of the ordering in
/// `assign_inline_lines` / `render_sections`), falling back to
/// the range start.
fn child_key(roots: &[Section], child: &Node, source_lines: &[String]) -> usize {
    let head_s = section_at(roots, &child.head);
    decl_line(head_s, source_lines).unwrap_or(head_s.start_line)
}

/// The source lines an expanded node shows as its own body: every
/// line of the node's displayed (head) range except the lines
/// covered by a child node's displayed range and except the
/// node's own declaration line (the header row already shows it).
fn body_lines(roots: &[Section], node: &Node, source_lines: &[String]) -> Vec<usize> {
    let head_s = section_at(roots, &node.head);
    let decl = decl_line(head_s, source_lines);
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

/// One visible row of the viewer.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub text: String,
    pub kind: RowKind,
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
fn visible_nodes<'a>(
    nodes: &'a [Node],
    expanded: &HashSet<Path>,
    out: &mut Vec<&'a Node>,
) {
    for n in nodes {
        out.push(n);
        if expanded.contains(&n.head) {
            visible_nodes(&n.children, expanded, out);
        }
    }
}

/// Build the full visible-row list for the current fold state:
/// the file header row, then each visible section's header row,
/// with an expanded section's body lines and child rows
/// interleaved in source order directly under it.
pub fn visible_rows(
    display_path: &str,
    roots: &[Section],
    nodes: &[Node],
    source_lines: &[String],
    expanded: &HashSet<Path>,
) -> Vec<Row> {
    // Range column width over the visible sections, as the
    // renderer computes it over the sections it displays.
    let mut visible: Vec<&Node> = Vec::new();
    visible_nodes(nodes, expanded, &mut visible);
    let width = visible
        .iter()
        .map(|n| {
            let hs = section_at(roots, &n.head);
            range_str(hs.start_line, hs.end_line).chars().count()
        })
        .max()
        .unwrap_or(0);

    let mut rows = vec![Row {
        text: display_path.to_string(),
        kind: RowKind::FileHeader,
    }];
    for n in nodes {
        emit_node(roots, n, source_lines, expanded, width, &mut rows);
    }
    rows
}

fn emit_node(
    roots: &[Section],
    node: &Node,
    source_lines: &[String],
    expanded: &HashSet<Path>,
    width: usize,
    rows: &mut Vec<Row>,
) {
    rows.push(Row {
        text: header_text(roots, node, width),
        kind: RowKind::Section {
            head: node.head.clone(),
            depth: node.depth,
        },
    });
    if !expanded.contains(&node.head) {
        return;
    }
    // The section's own body lines and its child rows, interleaved
    // in source order (children keyed by their declaration line),
    // as the renderer's inline mode interleaves them.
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
    let indent = "  ".repeat(node.depth);
    for (_, item) in items {
        match item {
            Item::Body(n) => {
                let raw = source_lines.get(n - 1).map(String::as_str).unwrap_or("");
                // Gutter prefix: right-aligned number in the range
                // column, ` | `, then the depth indent — the
                // prefix width is where tab expansion starts
                // counting.
                let prefix = format!("{:>width$} | {indent}", n, width = width);
                let text = format!("{prefix}{}", expand_tabs(raw, prefix.chars().count()));
                rows.push(Row {
                    text,
                    kind: RowKind::Body {
                        line_no: n,
                        owner: node.head.clone(),
                    },
                });
            }
            Item::Child(c) => emit_node(roots, c, source_lines, expanded, width, rows),
        }
    }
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
