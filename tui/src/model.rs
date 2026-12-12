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
//!   line-number column} {marker} | {indent}{description}`,
//!   where the marker is a single character in the gutter,
//!   between the line number and the `|`: `▶` when the section
//!   can be expanded and is collapsed, `▼` when it is expanded,
//!   and a space when expanding it would reveal nothing
//!   (it has no children and no unclaimed body lines). The
//!   marker lives in the gutter so the content area after the
//!   `|` — the indent (two spaces per display depth), then
//!   the description — is exactly what it was before the
//!   marker existed. A collapsed header shows a leading
//!   attached comment as `   // {comment}`. Wrapper-link chains
//!   join their descriptions with ` › ` at the chain head's
//!   depth. When expanded, fragments shown in body rows are
//!   omitted from the chain summary;
//! * a body line (a source line shown under its expanded section)
//!   uses the same format: the line number right-aligned in the
//!   same line-number column, then a blank marker slot, then
//!   ` | `, then the indent (two spaces per the owning section's
//!   display depth), then the source text verbatim — so a
//!   section's own lines and its child rows share one indent
//!   level, exactly one past its header's description;
//! * the root level behaves as a section that is always open:
//!   in the default (truthful) mode, every source line that
//!   belongs to no top-level section — the gaps before,
//!   between, and after the root sections, blank or not — is
//!   a root line row in body-line format (numbered, no
//!   indent). Compact mode (`--compact`, or the `c` key in
//!   the viewer) omits root line rows entirely; sub-level
//!   body lines are the same in both modes.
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

use std::collections::{HashMap, HashSet};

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
/// width, then the fold marker (a single character in the
/// gutter: `▶`, `▼`, or a space — see the module docs), then
/// ` | `, the indent and the description.
pub fn header_text(roots: &[Section], node: &Node, width: usize, marker: &str) -> String {
    header_text_at(
        node,
        width,
        marker,
        section_at(roots, &node.head).start_line,
        &header_fragments(roots, node),
        section_at(roots, &node.target).header_comment(),
    )
}

/// `header_text` with an explicit displayed start line
/// (Step 1.5 live renumbering: a header below the edit
/// buffer displays its start shifted by the live delta;
/// the section's stored `start_line` is untouched).
fn header_text_at(
    node: &Node,
    width: usize,
    marker: &str,
    display_start: usize,
    fragments: &[(&Section, String)],
    comment: Option<&str>,
) -> String {
    let indent = "  ".repeat(node.depth - 1);
    let desc = fragments
        .iter()
        .map(|(_, f)| f.as_str())
        .collect::<Vec<_>>()
        .join(" › ");
    let mut line = format!(
        "{:>width$} {marker} | {indent}{desc}",
        display_start,
        width = width
    );
    if let Some(c) = comment {
        line.push_str(&format!("   // {}", truncate(c, COMMENT_LEN)));
    }
    line
}

/// The styled spans of one displayed description fragment,
/// expressed as character offsets relative to the fragment's
/// own start in the row text. Empty when the fragment cannot be
/// tied to its section's declaration line:
///
/// * the section's declaration line is located with the
///   library's `own_start_line_opt` (the first line in its range
///   whose whitespace-normalized text equals the description);
///   no match (synthetic sections) → plain. One exception: an
///   ATX heading, whose description is the heading text with
///   the `#` marker stripped, so no line ever equals it —
///   `atx_decl_line` locates it by the same equality on the
///   text after the marker, and the alignment starts there;
/// * the description is then aligned with the line (leading
///   whitespace removed): the description is the line's
///   whitespace-normalized form, so the two can differ in
///   whitespace only — a whitespace char in the description
///   matches a whole whitespace run in the source (an aligned
///   trailing comment, a double space in a signature), and
///   every other char must match exactly. Any other mismatch
///   → plain. The walk records, for each covered source char,
///   the description char it corresponds to (a whole run maps
///   to the single description whitespace char), which carries
///   spans from source coordinates into the fragment's;
/// * the fragment's spans are the declaration line's highlight
///   spans intersected with the covered part of the line,
///   mapped through that alignment and clipped to the
///   fragment's covered range. The clip caps at `SIG_LEN`:
///   when the description was truncated, the fragment's extra
///   char is the `'…'` ellipsis, which is not source text and
///   stays unspanned.
/// The alignment of a section's description with its
/// declaration line — the walk `fragment_spans`
/// documents, factored out so the find overlay
/// (`header_search_spans`) maps its ranges through
/// exactly the same correspondence. Returns the
/// declaration line (1-based), the char offset the
/// description aligns from, the source-char →
/// description-char map (indexed from that offset), and
/// how many source chars the description covers.
/// `None` when the description cannot be tied to a line.
fn decl_alignment(
    section: &Section,
    source_lines: &[String],
) -> Option<(usize, usize, Vec<usize>, usize)> {
    if section.description.is_empty() {
        return None;
    }
    // Resolve the declaration line and the char offset the
    // description aligns from: normally the line's first
    // non-whitespace char; for an ATX heading, just past the
    // `#` marker.
    let (decl, start) = match rrg::output::own_start_line_opt(section, source_lines) {
        Some(d) => {
            let lc: Vec<char> = source_lines[d - 1].chars().collect();
            let lead = lc.iter().take_while(|c| c.is_whitespace()).count();
            (d, lead)
        }
        None => {
            let d = atx_decl_line(section, source_lines)?;
            let lc: Vec<char> = source_lines[d - 1].chars().collect();
            (d, atx_text_offset(&lc)?)
        }
    };
    let line = source_lines.get(decl - 1)?;
    let line_chars: Vec<char> = line.chars().collect();
    // Align the description with the line from `start`,
    // building the source-char → description-char map
    // described above.
    let desc_chars: Vec<char> = section.description.chars().collect();
    let mut src_to_desc: Vec<usize> = Vec::new();
    let (mut si, mut di) = (start, 0);
    while di < desc_chars.len() {
        if desc_chars[di].is_whitespace() {
            let run_start = si;
            while si < line_chars.len() && line_chars[si].is_whitespace() {
                src_to_desc.push(di);
                si += 1;
            }
            if si == run_start {
                return None;
            }
            di += 1;
        } else {
            if si >= line_chars.len() || line_chars[si] != desc_chars[di] {
                return None;
            }
            src_to_desc.push(di);
            si += 1;
            di += 1;
        }
    }
    Some((decl, start, src_to_desc, si - start))
}

fn fragment_spans(
    section: &Section,
    fragment: &str,
    source_lines: &[String],
    hl: &FileHighlights,
) -> Vec<LineSpan> {
    let Some((decl, start, src_to_desc, covered_src)) = decl_alignment(section, source_lines)
    else {
        return Vec::new();
    };
    let covered = fragment.chars().count().min(SIG_LEN);
    hl.line(decl)
        .iter()
        .filter_map(|&(s, e, g)| {
            let (s, e) = (s.max(start), e.min(start + covered_src));
            if s >= e {
                return None;
            }
            let (ds, de) = (src_to_desc[s - start], src_to_desc[e - start - 1] + 1);
            let (ds, de) = (ds.min(covered), de.min(covered));
            (ds < de).then_some((ds, de, g))
        })
        .collect()
}

/// The find overlay of a section header row: the matches
/// on each fragment's declaration line, mapped through
/// the same alignment `fragment_spans` uses and laid out
/// at the same cursor positions as `header_spans`. A
/// fragment that cannot be aligned contributes nothing —
/// its matches still count toward the section's hidden
/// tally (the folded marker) and its expansion.
fn header_search_spans(
    fragments: &[(&Section, String)],
    node: &Node,
    width: usize,
    source_lines: &[String],
    by_line: &HashMap<usize, Vec<(usize, usize, bool)>>,
) -> Vec<SearchSpan> {
    let mut out: Vec<SearchSpan> = Vec::new();
    let mut cursor = width + 1 + 1 + 3 + 2 * (node.depth - 1);
    for (section, fragment) in fragments {
        if let Some((decl, start, src_to_desc, covered_src)) =
            decl_alignment(section, source_lines)
        {
            let covered = fragment.chars().count().min(SIG_LEN);
            if let Some(ranges) = by_line.get(&decl) {
                for &(s, e, current) in ranges {
                    let (s, e) = (s.max(start), e.min(start + covered_src));
                    if s >= e {
                        continue;
                    }
                    let (ds, de) = (src_to_desc[s - start], src_to_desc[e - start - 1] + 1);
                    let (ds, de) = (ds.min(covered), de.min(covered));
                    if ds < de {
                        out.push((ds + cursor, de + cursor, current));
                    }
                }
            }
        }
        cursor += fragment.chars().count() + 3; // fragment + " › "
    }
    out
}

/// The char offset where an ATX heading's text starts:
/// after the leading whitespace, a run of `#`, and the
/// whitespace following it. `None` when the line has no
/// such marker (a `#` run not followed by whitespace is
/// not a heading marker).
fn atx_text_offset(line_chars: &[char]) -> Option<usize> {
    let mut i = 0;
    while i < line_chars.len() && line_chars[i].is_whitespace() {
        i += 1;
    }
    let hashes = i;
    while i < line_chars.len() && line_chars[i] == '#' {
        i += 1;
    }
    if i == hashes {
        return None;
    }
    let after = i;
    while i < line_chars.len() && line_chars[i].is_whitespace() {
        i += 1;
    }
    if i == after {
        return None;
    }
    Some(i)
}

/// The ATX-heading case of declaration-line lookup: a
/// Markdown heading's description is its text with the `#`
/// marker stripped, so `own_start_line_opt`'s full-line
/// equality can never match it. The first line in the
/// section's range that is an ATX heading whose text after
/// the marker, whitespace-normalized, equals the
/// description — the same equality, one marker removed.
fn atx_decl_line(section: &Section, source_lines: &[String]) -> Option<usize> {
    (section.start_line..=section.end_line).find(|&n| {
        source_lines.get(n - 1).is_some_and(|line| {
            let lc: Vec<char> = line.chars().collect();
            atx_text_offset(&lc).is_some_and(|off| {
                let rest: String = lc[off..].iter().collect();
                rrg::rules::normalize_ws(&rest) == section.description
            })
        })
    })
}

/// The styled spans of a section header row, over the row's
/// full text (character offsets, the `Row::spans` convention).
/// Only the description area can carry spans: the description
/// starts at char `width + 1 + 1 + 3 + 2 * (depth - 1)` (the
/// line number right-aligned in `width`, then a space, the
/// one-character fold marker, then `" | "`, then the indent),
/// the fragments are laid out left to right joined by `" › "`
/// (3 chars), and neither the gutter, the marker, nor the
/// `   // comment` suffix is ever spanned.
fn header_spans(
    fragments: &[(&Section, String)],
    node: &Node,
    width: usize,
    source_lines: &[String],
    hl: &FileHighlights,
) -> Vec<LineSpan> {
    let mut out: Vec<LineSpan> = Vec::new();
    let mut cursor = width + 1 + 1 + 3 + 2 * (node.depth - 1);
    for (section, fragment) in fragments {
        for (s, e, g) in fragment_spans(section, fragment, source_lines, hl) {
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
pub(crate) fn expand_tabs(text: &str, start_col: usize) -> String {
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

/// One find match's overlay range over a row's text, in
/// character offsets (the `Row::search` convention): the
/// range, and whether it is the current match (rendered
/// in the stronger of the two `[ui]` search styles).
pub type SearchSpan = (usize, usize, bool);

/// The find overlay `build_rows` renders from (see
/// `crate::find`): the file's matches grouped by 1-based
/// line number — raw char ranges over each line's text,
/// flagged when the match is the current one — plus the
/// compact-mode reveal line. A search with no query never
/// builds one of these, so a searchless render is
/// byte-identical to before find existed.
pub struct SearchOverlay<'a> {
    pub by_line: &'a HashMap<usize, Vec<(usize, usize, bool)>>,
    /// Compact mode omits root line rows — except this
    /// one: the current match's line, when it is a root
    /// gap line, renders anyway (the reveal exception),
    /// so a jump to it can land visibly.
    pub reveal_line: Option<usize>,
}

/// One visible row of the viewer.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub text: String,
    pub kind: RowKind,
    /// Styled spans over `text`, in character offsets
    /// (Step 0.5): on body rows, the source text's spans;
    /// on section rows, spans over the description area
    /// only (the fragments that could be aligned with
    /// their declaration lines — see `header_spans`). Only
    /// present for a file whose language has a grammar. The
    /// gutter prefix is never inside a span. `text` itself
    /// is unchanged by styling — `--dump` and the golden
    /// tests read only it.
    pub spans: Vec<LineSpan>,
    /// The edit-mode text selection overlay: a character
    /// range over `text` that `app::row_line` renders with
    /// REVERSED added over whatever style each cell already
    /// carries (the viewer's selection idiom, applied to a
    /// range instead of a whole row). Only edit-buffer
    /// segment rows carry it, and only while a selection is
    /// active; it is an overlay — the buffer text and the
    /// highlight spans are untouched by it. `None` on every
    /// view-mode row.
    pub reversed: Option<(usize, usize)>,
    /// The find overlay: match ranges over `text` (see
    /// `SearchSpan`), in the same character-offset
    /// convention as `spans`. Empty on every row when no
    /// search is active; `app::row_line` paints these
    /// cells with the `[ui]` search styles. Like `spans`,
    /// it never alters `text` — `--dump` and the goldens
    /// are untouched by it.
    pub search: Vec<SearchSpan>,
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
    /// A source line at the root level that belongs to no
    /// top-level section (a gap line — blank or not — before,
    /// between, or after the root sections). The root behaves
    /// as a section that is always open, so in the default
    /// (truthful) mode every such line is a row, numbered and
    /// formatted like a body line; compact mode omits these
    /// rows. It has no owner section: it is selectable like
    /// any other non-header row, and the fold keys
    /// (Enter / ← / →) are no-ops on it.
    RootLine { line_no: usize },
    /// A line of the Step 1 edit buffer; `index` is the
    /// buffer line's index. Edit rows replace the edited
    /// section's own rows in place (see `EditRows`).
    Edit { index: usize },
}

/// The edit buffer's rendered rows, spliced into the row
/// list in place of one section's rows (Step 1): when
/// `build_rows` processes the node whose head is `path`, it
/// emits `rows` verbatim instead of that node's
/// header/body/children, and top-level root lines whose line
/// number lies inside `range` (the buffer's 1-based inclusive
/// range, trailing gap included) are suppressed — they are
/// already in the buffer.
#[derive(Debug, Clone)]
pub struct EditRows {
    pub path: Path,
    pub range: (usize, usize),
    pub rows: Vec<Row>,
    /// Step 1.5 live renumbering: the buffer's live delta
    /// (current buffer line count − its original line
    /// count, trailing gap included). Display-only: rows
    /// below the buffer (original line number > `range.1`)
    /// show numbers shifted by `delta`, and the gutter
    /// width derives from the live would-be total
    /// (`source_lines.len() + delta`). Stored ranges and
    /// `RowKind` line numbers stay pre-edit until save.
    pub delta: isize,
}

impl EditRows {
    /// The displayed line number for an original
    /// (pre-edit) line number `n`: shifted by the live
    /// delta when `n` lies below the buffer, unchanged
    /// at or above its end.
    fn displayed(&self, n: usize) -> usize {
        if n > self.range.1 && self.delta != 0 {
            (n as isize + self.delta).max(1) as usize
        } else {
            n
        }
    }
}

/// The gutter (line-number column) width for a file of
/// `total_lines` lines under a live renumbering `delta`
/// (0 in view mode): the digit count of the would-be
/// total, so the column stays stable if an edit crosses
/// a digit boundary (99 ↔ 100, say).
pub fn gutter_width(total_lines: usize, delta: isize) -> usize {
    let live_total = (total_lines as isize + delta).max(1) as usize;
    live_total.to_string().len()
}

/// Render one numbered source-line row (a body line under an
/// expanded section, or a root line): the displayed line
/// number right-aligned in a column of the given width, then
/// a blank fold-marker slot (a space, keeping the `|` in the
/// same column as on section rows), then ` | `, the indent,
/// and the source text with tabs expanded — plus, when
/// `highlights` is present, the line's styled spans rebased
/// over the full row text (the gutter prefix is never
/// styled). The text and highlight spans come from the
/// original `line_no` (stored coordinates stay pre-edit
/// during an edit session); only the gutter number is
/// `display_no` — the two differ exactly for rows below the
/// edit buffer (Step 1.5 live renumbering).
fn render_line_row(
    line_no: usize,
    display_no: usize,
    width: usize,
    indent: &str,
    source_lines: &[String],
    highlights: Option<&FileHighlights>,
    search: &[(usize, usize, bool)],
) -> (String, Vec<LineSpan>, Vec<SearchSpan>) {
    let raw = source_lines
        .get(line_no - 1)
        .map(String::as_str)
        .unwrap_or("");
    let spans: &[LineSpan] = match highlights {
        Some(hl) => hl.line(line_no),
        None => &[],
    };
    let (text, spans, _, search) =
        render_text_row(display_no, width, indent, raw, spans, None, search);
    (text, spans, search)
}

/// The tab-expanded character positions of a raw character
/// range over `text`, tabs counted from display column
/// `start_col` (the row's prefix width) exactly as the row
/// renderer counts them. Expanding a prefix of the text on
/// its own gives the same count as expanding it in place —
/// a boundary's expanded position depends only on the
/// columns before it. A selected tab therefore covers its
/// whole expansion.
fn expanded_range(text: &str, range: (usize, usize), start_col: usize) -> (usize, usize) {
    let (a, b) = range;
    let ea = expand_tabs(&text.chars().take(a).collect::<String>(), start_col)
        .chars()
        .count();
    let eb = expand_tabs(&text.chars().take(b).collect::<String>(), start_col)
        .chars()
        .count();
    (ea, eb)
}

/// Render one numbered row from explicit text and spans:
/// the same prefix as `render_line_row` (`{n}   | {indent}` —
/// the line number right-aligned in `width`, a blank
/// fold-marker slot, ` | `, the indent), tabs expanded from
/// the prefix, and `spans` (character offsets over `text`)
/// rebased past the prefix. The Step 1 edit buffer renders
/// through this: its text comes from the buffer, not the
/// file's normalized lines, and its spans come from the
/// span provider (see `edit::SpanProvider`). `reversed` is
/// the edit-mode text selection: a character range over
/// `text` (raw, before expansion) whose cells the row
/// carries as its `Row::reversed` overlay, re-expressed
/// over the expanded, prefix-rebased row text.
pub fn render_text_row(
    line_no: usize,
    width: usize,
    indent: &str,
    text: &str,
    spans: &[LineSpan],
    reversed: Option<(usize, usize)>,
    search: &[(usize, usize, bool)],
) -> (String, Vec<LineSpan>, Option<(usize, usize)>, Vec<SearchSpan>) {
    let prefix = format!("{:>width$}   | {indent}", line_no, width = width);
    let prefix_chars = prefix.chars().count();
    let (body, spans) = expand_tabs_styled(text, spans, prefix_chars);
    // Re-base the body spans over the full row text
    // (the prefix is never styled).
    let spans = spans
        .into_iter()
        .map(|(s, e, g)| (s + prefix_chars, e + prefix_chars, g))
        .collect();
    let reversed = reversed.and_then(|range| {
        let (ea, eb) = expanded_range(text, range, prefix_chars);
        (ea < eb).then_some((ea + prefix_chars, eb + prefix_chars))
    });
    // The find overlay follows `reversed`'s path: raw
    // ranges over `text`, re-expressed over the expanded,
    // prefix-rebased row text.
    let search: Vec<SearchSpan> = search
        .iter()
        .filter_map(|&(s, e, current)| {
            let (ea, eb) = expanded_range(text, (s, e), prefix_chars);
            (ea < eb).then_some((ea + prefix_chars, eb + prefix_chars, current))
        })
        .collect();
    (format!("{prefix}{body}"), spans, reversed, search)
}

/// The soft-wrap segmentation of a tab-expanded line of
/// `len` display characters into chunks of at most `avail`
/// columns: a list of `[start, end)` character ranges over
/// the expanded text. A line that fits — including one
/// exactly `avail` wide, and the empty line — is a single
/// segment; a longer line breaks mid-word when it must
/// (there is no word wrapping: pasted blobs with no spaces
/// still fit). Shared by the edit buffer's renderer
/// (`render_text_row_segments`) and its cursor / vertical
/// movement mapping (`edit`), so the two can never disagree
/// about where a segment boundary falls.
pub(crate) fn wrap_ranges(len: usize, avail: usize) -> Vec<(usize, usize)> {
    if avail == 0 || len <= avail {
        return vec![(0, len)];
    }
    let mut out = Vec::with_capacity(len.div_ceil(avail));
    let mut start = 0;
    while start < len {
        let end = (start + avail).min(len);
        out.push((start, end));
        start = end;
    }
    out
}

/// `render_text_row` with soft wrapping (edit mode only):
/// when the tab-expanded text is wider than the space the
/// terminal leaves for it — `term_width` columns minus the
/// row's own prefix (gutter + indent) — it is cut into
/// display segments of that width, one returned row each.
/// The first row is exactly `render_text_row`'s output cut
/// to the first segment; continuation rows carry a blank
/// gutter (spaces in place of the number, marker slot and
/// `|`) and continue the text at the same left column, with
/// the line's spans sliced at the segment boundaries (a
/// span crossing a boundary continues on the next row,
/// rebased over that row's text). Display-only: the source
/// text itself is never altered. `term_width == 0` means
/// the terminal width is unknown and disables wrapping —
/// the result is the single unwrapped row, exactly as
/// `render_text_row` returns it. `reversed` (a raw
/// character range over `text`) is the edit-mode text
/// selection: like a span, it is sliced at the segment
/// boundaries and carried on each row it touches, in that
/// row's coordinates — the overlay survives the wrap.
/// The find overlay (`search`, raw ranges over `text`)
/// is sliced exactly like the selection.
pub fn render_text_row_segments(
    line_no: usize,
    width: usize,
    indent: &str,
    text: &str,
    spans: &[LineSpan],
    reversed: Option<(usize, usize)>,
    search: &[(usize, usize, bool)],
    term_width: usize,
) -> Vec<(String, Vec<LineSpan>, Option<(usize, usize)>, Vec<SearchSpan>)> {
    let prefix = format!("{:>width$}   | {indent}", line_no, width = width);
    let prefix_chars = prefix.chars().count();
    let avail = term_width.saturating_sub(prefix_chars);
    if term_width == 0 || avail == 0 {
        return vec![render_text_row(
            line_no, width, indent, text, spans, reversed, search,
        )];
    }
    let (body, body_spans) = expand_tabs_styled(text, spans, prefix_chars);
    let body_chars: Vec<char> = body.chars().collect();
    // The selection in expanded body coordinates, sliced
    // per segment below.
    let expanded_sel = reversed.map(|range| expanded_range(text, range, prefix_chars));
    // The find overlay in the same coordinates.
    let expanded_search: Vec<(usize, usize, bool)> = search
        .iter()
        .filter_map(|&(s, e, current)| {
            let (ea, eb) = expanded_range(text, (s, e), prefix_chars);
            (ea < eb).then_some((ea, eb, current))
        })
        .collect();
    let ranges = wrap_ranges(body_chars.len(), avail);
    if ranges.len() == 1 {
        let spans = body_spans
            .into_iter()
            .map(|(s, e, g)| (s + prefix_chars, e + prefix_chars, g))
            .collect();
        let reversed = expanded_sel.and_then(|(ea, eb)| {
            (ea < eb).then_some((ea + prefix_chars, eb + prefix_chars))
        });
        let search = expanded_search
            .into_iter()
            .map(|(ea, eb, current)| (ea + prefix_chars, eb + prefix_chars, current))
            .collect();
        return vec![(format!("{prefix}{body}"), spans, reversed, search)];
    }
    let blank = " ".repeat(prefix_chars);
    ranges
        .iter()
        .enumerate()
        .map(|(i, &(start, end))| {
            let segment: String = body_chars[start..end].iter().collect();
            let row_prefix = if i == 0 { &prefix } else { &blank };
            let spans = body_spans
                .iter()
                .filter_map(|&(s, e, g)| {
                    let (s, e) = (s.max(start), e.min(end));
                    // NB: the rebased offsets are computed
                    // only inside the non-empty branch — a
                    // span lying entirely before this segment
                    // has e < start, and forming the tuple
                    // eagerly (as `then_some` would) subtracts
                    // past zero.
                    (s < e).then(|| (s - start + prefix_chars, e - start + prefix_chars, g))
                })
                .collect();
            let reversed = expanded_sel.and_then(|(ea, eb)| {
                let (s, e) = (ea.max(start), eb.min(end));
                (s < e).then(|| (s - start + prefix_chars, e - start + prefix_chars))
            });
            let search = expanded_search
                .iter()
                .filter_map(|&(ea, eb, current)| {
                    let (s, e) = (ea.max(start), eb.min(end));
                    (s < e).then_some((s - start + prefix_chars, e - start + prefix_chars, current))
                })
                .collect();
            (format!("{row_prefix}{segment}"), spans, reversed, search)
        })
        .collect()
}

/// Build the full visible-row list for the current fold state:
/// the file header row, then the root level — in the default
/// (truthful) mode, every source line that belongs to no
/// top-level section is a root line row, interleaved with the
/// top-level sections' header rows in source order — then,
/// under each expanded section, its body lines and child rows
/// interleaved in source order. In compact mode the root line
/// rows are omitted and the root level is sections only.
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
    build_rows(header, roots, nodes, source_lines, expanded, false, None, None, None)
}

/// `visible_rows` with Step 0.5 highlighting: when
/// `highlights` is present, body and root line rows carry
/// styled spans over their text and section rows carry spans
/// over their description area (see `Row::spans`); everything
/// else — the text itself included — is exactly as without.
pub fn visible_rows_hl(
    header: &str,
    roots: &[Section],
    nodes: &[Node],
    source_lines: &[String],
    expanded: &HashSet<Path>,
    highlights: Option<&FileHighlights>,
) -> Vec<Row> {
    build_rows(
        header,
        roots,
        nodes,
        source_lines,
        expanded,
        false,
        highlights,
        None,
        None,
    )
}

/// `visible_rows_hl` with the compact-mode switch: compact
/// omits the root line rows (the root level is sections
/// only); every other row is identical in both modes.
pub fn visible_rows_mode(
    header: &str,
    roots: &[Section],
    nodes: &[Node],
    source_lines: &[String],
    expanded: &HashSet<Path>,
    compact: bool,
    highlights: Option<&FileHighlights>,
) -> Vec<Row> {
    build_rows(
        header,
        roots,
        nodes,
        source_lines,
        expanded,
        compact,
        highlights,
        None,
        None,
    )
}

/// `visible_rows_mode` with the Step 1 edit buffer: when
/// `edit` is `Some`, its rows replace the edited section's
/// rows in place and the buffer range's top-level root
/// lines are suppressed (see `EditRows`).
#[allow(clippy::too_many_arguments)]
pub fn visible_rows_full(
    header: &str,
    roots: &[Section],
    nodes: &[Node],
    source_lines: &[String],
    expanded: &HashSet<Path>,
    compact: bool,
    highlights: Option<&FileHighlights>,
    edit: Option<&EditRows>,
) -> Vec<Row> {
    build_rows(
        header,
        roots,
        nodes,
        source_lines,
        expanded,
        compact,
        highlights,
        edit,
        None,
    )
}

/// `visible_rows_full` with the find overlay (see
/// `SearchOverlay`): rows carry their matches, collapsed
/// sections tally their hidden matches on their header
/// row, and compact mode reveals the current match's
/// root line. The app's rebuild is the only caller; a
/// searchless build passes through `visible_rows_full`
/// and is byte-identical to before.
#[allow(clippy::too_many_arguments)]
pub fn visible_rows_search(
    header: &str,
    roots: &[Section],
    nodes: &[Node],
    source_lines: &[String],
    expanded: &HashSet<Path>,
    compact: bool,
    highlights: Option<&FileHighlights>,
    edit: Option<&EditRows>,
    search: Option<&SearchOverlay>,
) -> Vec<Row> {
    build_rows(
        header,
        roots,
        nodes,
        source_lines,
        expanded,
        compact,
        highlights,
        edit,
        search,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_rows(
    header: &str,
    roots: &[Section],
    nodes: &[Node],
    source_lines: &[String],
    expanded: &HashSet<Path>,
    compact: bool,
    highlights: Option<&FileHighlights>,
    edit: Option<&EditRows>,
    search: Option<&SearchOverlay>,
) -> Vec<Row> {
    // Line-number column width: the digit count of the file's
    // total line count — one stable column for the whole file,
    // so headers and body lines always align and the width no
    // longer changes as sections expand or collapse. During
    // an edit session the total is the live would-be total
    // (original + the buffer's delta), so the column reflects
    // the renumbered display (Step 1.5).
    let width = gutter_width(source_lines.len(), edit.map_or(0, |e| e.delta));
    // The displayed number for an original line number:
    // shifted by the live delta below the edit buffer,
    // unchanged otherwise (and always unchanged with no
    // edit session, so view mode and `--dump` are untouched).
    let displayed = |n: usize| edit.map_or(n, |e| e.displayed(n));

    let mut rows = vec![Row {
        text: header.to_string(),
        kind: RowKind::FileHeader,
        spans: Vec::new(),
        reversed: None,
        search: Vec::new(),
    }];
    enum Task<'a> {
        Node(&'a Node),
        Body { line_no: usize, owner: &'a Node },
        RootLine(usize),
    }
    // Top-level tasks in source order. In compact mode they
    // are the root nodes alone; in the default (truthful)
    // mode, every source line covered by no top-level
    // section's (head) range is a root line task, interleaved
    // with the nodes by line number (a stable sort: a node's
    // start line is covered by its own range, so it never
    // ties with a root line, and overlapping sibling ranges
    // keep their tree order). Pushed in reverse so the stack
    // pops them in that order; a root node's whole (possibly
    // expanded) subtree therefore lands before the root lines
    // that follow its range.
    let mut top: Vec<Task> = Vec::new();
    // Compact mode's one exception: the find overlay's
    // reveal line (the current match's root gap line)
    // joins the root level even in compact mode, so the
    // events path below runs for it alone.
    let reveal = search.and_then(|s| s.reveal_line);
    if compact && reveal.is_none() {
        top.extend(nodes.iter().map(Task::Node));
    } else {
        let mut covered = vec![false; source_lines.len() + 1];
        for node in nodes {
            let s = section_at(roots, &node.head);
            let lo = s.start_line.max(1);
            let hi = s.end_line.min(source_lines.len());
            for slot in covered.iter_mut().take(hi + 1).skip(lo) {
                *slot = true;
            }
        }
        let mut events: Vec<(usize, Task)> = Vec::new();
        for (n, &cov) in covered.iter().enumerate().skip(1) {
            if !cov {
                // In compact mode only the reveal line is
                // a root line task; every other gap line
                // stays omitted, as compact means.
                if compact && reveal != Some(n) {
                    continue;
                }
                // Root lines inside the edit buffer's range
                // are the edited section's trailing gap,
                // already shown as buffer rows.
                if let Some(edit) = edit {
                    if edit.range.0 <= n && n <= edit.range.1 {
                        continue;
                    }
                }
                events.push((n, Task::RootLine(n)));
            }
        }
        for node in nodes {
            let s = section_at(roots, &node.head);
            events.push((s.start_line, Task::Node(node)));
        }
        events.sort_by_key(|(line, _)| *line);
        top = events.into_iter().map(|(_, t)| t).collect();
    }
    let mut stack: Vec<Task> = top.into_iter().rev().collect();
    while let Some(task) = stack.pop() {
        match task {
            Task::RootLine(n) => {
                let ranges: &[(usize, usize, bool)] = match search {
                    Some(overlay) => overlay
                        .by_line
                        .get(&n)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]),
                    None => &[],
                };
                let (text, spans, search_spans) = render_line_row(
                    n,
                    displayed(n),
                    width,
                    "",
                    source_lines,
                    highlights,
                    ranges,
                );
                rows.push(Row {
                    text,
                    kind: RowKind::RootLine { line_no: n },
                    spans,
                    reversed: None,
                    search: search_spans,
                });
            }
            Task::Node(node) => {
                // The edited section's rows are the edit
                // buffer's rows, verbatim: no header, body
                // or children of its own are emitted.
                if let Some(edit) = edit {
                    if node.head == edit.path {
                        rows.extend(edit.rows.iter().cloned());
                        continue;
                    }
                }
                // The fold marker (a single character in
                // the gutter, between the line number and
                // the `|`): `▼` for an expanded section, `▶`
                // for a collapsed one that expanding would
                // change anything for, and a plain space when
                // it would reveal nothing (no children and no
                // unclaimed body lines).
                let own_lines = body_lines(roots, node, source_lines);
                let foldable = !node.children.is_empty() || !own_lines.is_empty();
                let is_expanded = expanded.contains(&node.head);
                let marker = if !foldable {
                    " "
                } else if is_expanded {
                    "▼"
                } else {
                    "▶"
                };
                let head_section = section_at(roots, &node.head);
                let head_start = head_section.start_line;
                let mut fragments = header_fragments(roots, node);
                let comment = if is_expanded {
                    fragments.retain(|(section, _)| {
                        if std::ptr::eq(*section, head_section) {
                            return true;
                        }
                        let line = rrg::output::own_start_line_opt(section, source_lines)
                            .or_else(|| atx_decl_line(section, source_lines));
                        !line.is_some_and(|n| own_lines.binary_search(&n).is_ok())
                    });
                    None
                } else {
                    section_at(roots, &node.target).header_comment()
                };
                let mut text = header_text_at(
                    node, width, marker, displayed(head_start), &fragments, comment,
                );
                let search_spans = match search {
                    Some(overlay) => header_search_spans(
                        &fragments,
                        node,
                        width,
                        source_lines,
                        overlay.by_line,
                    ),
                    None => Vec::new(),
                };
                // The folded marker: a collapsed section
                // whose subtree hides matches tallies them
                // on its header row (` ·3`). Every line of
                // the section's range except its declaration
                // line is hidden while it is collapsed —
                // the declaration line's own matches are
                // the overlay above, already visible, and
                // never count toward the tally.
                if !is_expanded {
                    if let Some(overlay) = search {
                        let decl =
                            rrg::output::own_start_line_opt(head_section, source_lines);
                        let hidden: usize = (head_section.start_line..=head_section.end_line)
                            .filter(|&n| decl != Some(n))
                            .map(|n| overlay.by_line.get(&n).map_or(0, Vec::len))
                            .sum();
                        if hidden > 0 {
                            text.push_str(&format!(" ·{hidden}"));
                        }
                    }
                }
                rows.push(Row {
                    text,
                    kind: RowKind::Section {
                        head: node.head.clone(),
                        depth: node.depth,
                    },
                    spans: match highlights {
                        Some(hl) => header_spans(&fragments, node, width, source_lines, hl),
                        None => Vec::new(),
                    },
                    reversed: None,
                    search: search_spans,
                });
                if !is_expanded {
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
                for n in own_lines {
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
                // The indent is two spaces per the owning
                // section's display depth (the prefix — number
                // column, blank marker slot, ` | `, indent —
                // is where tab expansion starts counting).
                let indent = "  ".repeat(owner.depth);
                let ranges: &[(usize, usize, bool)] = match search {
                    Some(overlay) => overlay
                        .by_line
                        .get(&n)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]),
                    None => &[],
                };
                let (text, spans, search_spans) = render_line_row(
                    n,
                    displayed(n),
                    width,
                    &indent,
                    source_lines,
                    highlights,
                    ranges,
                );
                rows.push(Row {
                    text,
                    kind: RowKind::Body {
                        line_no: n,
                        owner: owner.head.clone(),
                    },
                    spans,
                    reversed: None,
                    search: search_spans,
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
        // 1 char wide: each header shows its start line only,
        // with a `▶` fold marker (both sections can expand).
        // Line 4 belongs to no section, so it renders as a
        // numbered root line row between the two headers.
        assert_eq!(
            texts,
            vec!["a.rs", "1 ▶ | fn a() {", "4   | ", "5 ▶ | struct S {"]
        );
        assert_eq!(rows[2].kind, RowKind::RootLine { line_no: 4 });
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

    fn root_line_count(rows: &[Row]) -> usize {
        rows.iter()
            .filter(|r| matches!(r.kind, RowKind::RootLine { .. }))
            .count()
    }

    #[test]
    fn root_gap_of_one_blank_line_is_that_line_numbered() {
        // a spans 1-3, b spans 5-7: line 4 belongs to no
        // section, so it renders as a numbered root line row
        // between the two headers.
        let tree = two_roots(3, 5, 7);
        let src = lines("fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(
            texts(&rows),
            vec!["a.rs", "1 ▶ | fn a() {", "4   | ", "5 ▶ | fn b() {"]
        );
        assert_eq!(rows[2].kind, RowKind::RootLine { line_no: 4 });
        assert!(rows[2].spans.is_empty());
    }

    #[test]
    fn root_gap_of_many_blank_lines_is_every_line() {
        // a spans 1-3, b spans 8-10: lines 4-7 are all blank
        // (one of them whitespace-only) — the truthful root
        // shows every one of them, numbered.
        let tree = two_roots(3, 8, 10);
        let src = lines("fn a() {\n    x();\n}\n\n   \n\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(root_line_count(&rows), 4);
        // 10 source lines → the line-number column is 2 wide.
        // The whitespace-only line 5 keeps its source text.
        assert_eq!(
            texts(&rows),
            vec![
                "a.rs",
                " 1 ▶ | fn a() {",
                " 4   | ",
                " 5   |    ",
                " 6   | ",
                " 7   | ",
                " 8 ▶ | fn b() {"
            ]
        );
    }

    #[test]
    fn adjacent_root_sections_have_no_root_lines() {
        // a spans 1-3, b starts at 4: no gap at all.
        let tree = two_roots(3, 4, 6);
        let src = lines("fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(root_line_count(&rows), 0);
        assert_eq!(
            texts(&rows),
            vec!["a.rs", "1 ▶ | fn a() {", "4 ▶ | fn b() {"]
        );
    }

    #[test]
    fn root_gap_nonblank_lines_render_with_their_text() {
        // A non-blank unowned line renders as a root line row
        // with its text, exactly like a blank one — the
        // truthful root shows every gap line.
        let tree = two_roots(3, 6, 8);
        let src = lines("fn a() {\n    x();\n}\nunowned();\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(
            texts(&rows),
            vec![
                "a.rs",
                "1 ▶ | fn a() {",
                "4   | unowned();",
                "5   | ",
                "6 ▶ | fn b() {"
            ]
        );
    }

    #[test]
    fn root_lines_before_first_and_after_last_section() {
        // The root is the whole file: leading blank lines
        // before the only section and trailing ones after it
        // are root line rows too.
        let tree = vec![sec("fn", "fn a() {", 3, 5, vec![])];
        let src = lines("\n\nfn a() {\n    x();\n}\n\n\n");
        // `lines()` on a trailing newline yields 7 entries
        // here (the final empty segment is not a line).
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(
            texts(&rows),
            vec!["a.rs", "1   | ", "2   | ", "3 ▶ | fn a() {", "6   | ", "7   | "]
        );
        assert_eq!(root_line_count(&rows), 4);
    }

    #[test]
    fn root_line_present_collapsed_and_partially_expanded() {
        // Same two-root shape as the one-blank test; expanding
        // the first root inserts its body lines above the root
        // line row, which stays between the two root subtrees.
        let tree = two_roots(3, 5, 7);
        let src = lines("fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(root_line_count(&rows), 1);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        assert_eq!(
            texts(&rows),
            vec![
                "a.rs",
                "1 ▼ | fn a() {",
                "2   |       x();",
                "3   |   }",
                "4   | ",
                "5 ▶ | fn b() {"
            ]
        );
        assert_eq!(rows[4].kind, RowKind::RootLine { line_no: 4 });
    }

    #[test]
    fn compact_mode_omits_exactly_the_root_lines() {
        // Compact mode is the truthful row list minus the
        // root line rows — nothing else moves, at any fold
        // state.
        let tree = two_roots(3, 5, 7);
        let src = lines("fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        for expanded in [HashSet::new(), HashSet::from([vec![0]])] {
            let truthful = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
            let compact = visible_rows_mode(
                "a.rs",
                &tree,
                &nodes,
                &src,
                &expanded,
                true,
                None,
            );
            assert_eq!(root_line_count(&compact), 0);
            let filtered: Vec<&Row> = truthful
                .iter()
                .filter(|r| !matches!(r.kind, RowKind::RootLine { .. }))
                .collect();
            assert_eq!(compact.len(), filtered.len());
            for (c, t) in compact.iter().zip(&filtered) {
                assert_eq!(c.text, t.text);
                assert_eq!(c.kind, t.kind);
            }
        }
        // Collapsed and compact, the view is the pre-separator
        // root: sections only.
        let compact = visible_rows_mode(
            "a.rs",
            &tree,
            &nodes,
            &src,
            &HashSet::new(),
            true,
            None,
        );
        assert_eq!(
            texts(&compact),
            vec!["a.rs", "1 ▶ | fn a() {", "5 ▶ | fn b() {"]
        );
    }

    // ----- Step 1.5 Feature 2: live renumbering -----

    fn dummy_edit(path: Path, range: (usize, usize), delta: isize) -> EditRows {
        let count = (range.1 + 1 - range.0) as isize + delta;
        EditRows {
            path,
            range,
            rows: (0..count)
                .map(|i| Row {
                    text: format!("edit {i}"),
                    kind: RowKind::Edit { index: i as usize },
                    spans: Vec::new(),
                    reversed: None,
                    search: Vec::new(),
                })
                .collect(),
            delta,
        }
    }

    fn section_text(rows: &[Row], head: &[usize]) -> String {
        rows.iter()
            .find(|r| matches!(&r.kind, RowKind::Section { head: h, .. } if h == head))
            .expect("section row exists")
            .text
            .clone()
    }

    #[test]
    fn live_renumbering_shifts_rows_below_the_buffer_by_plus_and_minus_delta() {
        // a spans 1-3, b spans 5-7, line 4 is a root line.
        // Editing a (range 1-3): with delta +2 the root line,
        // b's header AND b's body lines all shift by +2;
        // with delta −1 they shift by −1. Stored kinds /
        // line numbers stay pre-edit in both cases.
        let tree = two_roots(3, 5, 7);
        let src = lines("fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let expanded = HashSet::from([vec![1]]);
        for (delta, root, header, body) in [
            (2, "6   | ", "7 ▼ | fn b() {", vec!["8   |       y();", "9   |   }"]),
            (-1, "3   | ", "4 ▼ | fn b() {", vec!["5   |       y();", "6   |   }"]),
        ] {
            let edit = dummy_edit(vec![0], (1, 3), delta);
            let rows = visible_rows_full(
                "a.rs", &tree, &nodes, &src, &expanded, false, None, Some(&edit),
            );
            let non_edit: Vec<&Row> = rows
                .iter()
                .filter(|r| !matches!(r.kind, RowKind::Edit { .. } | RowKind::FileHeader))
                .collect();
            assert_eq!(non_edit[0].text, root, "delta {delta}: root line below");
            assert_eq!(
                non_edit[0].kind,
                RowKind::RootLine { line_no: 4 },
                "stored line number stays pre-edit"
            );
            assert_eq!(non_edit[1].text, header, "delta {delta}: header below");
            let bodies: Vec<&str> = non_edit[2..].iter().map(|r| r.text.as_str()).collect();
            assert_eq!(bodies, body, "delta {delta}: body lines below");
            assert_eq!(non_edit[2].kind, RowKind::Body { line_no: 6, owner: vec![1] });
        }
    }

    #[test]
    fn live_renumbering_leaves_rows_above_the_buffer_and_discard_restores() {
        // Editing b (range 5-7, delta +3): a's header and
        // the root line above the buffer are unchanged.
        let tree = two_roots(3, 5, 7);
        let src = lines("fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n");
        let nodes = build_tree(&tree);
        let edit = dummy_edit(vec![1], (5, 7), 3);
        let rows = visible_rows_full(
            "a.rs",
            &tree,
            &nodes,
            &src,
            &HashSet::new(),
            false,
            None,
            Some(&edit),
        );
        // (The numbers above are unchanged, but the
        // gutter itself follows the live total: 7 + 3 = 10
        // lines, so the column is 2 wide throughout.)
        assert_eq!(section_text(&rows, &[0]), " 1 ▶ | fn a() {");
        assert!(rows.iter().any(|r| r.text == " 4   | "));
        // Discard = building with no edit session: every
        // number snaps back to the original.
        let restored = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(section_text(&restored, &[1]), "5 ▶ | fn b() {");
        assert!(restored.iter().any(|r| r.text == "4   | "));
    }

    #[test]
    fn live_renumbering_shifts_a_nested_header_and_ancestor_body_below() {
        // Parent 1-10 with children c1 2-4 and c2 6-8.
        // Editing c1 (range 2-4, delta +1): the parent's
        // header (above) is unchanged; the parent's body
        // lines below the buffer and c2's header + body
        // shift by +1.
        let tree = vec![sec(
            "struct",
            "struct S {",
            1,
            10,
            vec![
                sec("fn", "fn c1() {", 2, 4, vec![]),
                sec("fn", "fn c2() {", 6, 8, vec![]),
            ],
        )];
        let src = lines(
            "struct S {\nfn c1() {\nx();\n}\nmid;\nfn c2() {\ny();\n}\ntail;\n}\n",
        );
        let nodes = build_tree(&tree);
        let expanded = HashSet::from([vec![0], vec![0, 1]]);
        let edit = dummy_edit(vec![0, 0], (2, 4), 1);
        let rows = visible_rows_full(
            "a.rs", &tree, &nodes, &src, &expanded, false, None, Some(&edit),
        );
        assert_eq!(section_text(&rows, &[0]), " 1 ▼ | struct S {");
        // c2's header: original start 6, displayed 7 (the
        // source has 10 lines, so the width is 2).
        assert_eq!(section_text(&rows, &[0, 1]), " 7 ▼ |   fn c2() {");
        // Parent body line 5 (mid;) displays 6; parent body
        // line 9 (tail;) displays 10; c2's body line 7
        // displays 8 — all with stored line numbers intact.
        let body_text = |n: usize| {
            rows.iter()
                .find(|r| matches!(&r.kind, RowKind::Body { line_no, .. } if *line_no == n))
                .expect("body row exists")
                .text
                .clone()
        };
        assert!(body_text(5).starts_with(" 6   |"), "{}", body_text(5));
        assert!(body_text(9).starts_with("10   |"), "{}", body_text(9));
        assert!(body_text(7).starts_with(" 8   |"), "{}", body_text(7));
    }

    #[test]
    fn live_gutter_width_crosses_digit_boundaries_with_the_delta() {
        assert_eq!(gutter_width(99, 0), 2);
        assert_eq!(gutter_width(99, 1), 3);
        assert_eq!(gutter_width(100, 0), 3);
        assert_eq!(gutter_width(100, -1), 2);
        assert_eq!(gutter_width(7, 0), 1);
        // 99-line file, delta +1: the would-be total is
        // 100, so every number pads to width 3 — b's header
        // (start 98, displayed 99) included.
        let src: Vec<String> = (1..=99).map(|i| format!("line {i}")).collect();
        let tree = vec![
            sec("fn", "fn a() {", 1, 3, vec![]),
            sec("fn", "fn b() {", 98, 99, vec![]),
        ];
        let nodes = build_tree(&tree);
        let edit = dummy_edit(vec![0], (1, 3), 1);
        let rows = visible_rows_full(
            "a.rs",
            &tree,
            &nodes,
            &src,
            &HashSet::new(),
            false,
            None,
            Some(&edit),
        );
        assert_eq!(section_text(&rows, &[1]), " 99 ▶ | fn b() {");
        // 100-line file, delta −1: the would-be total is
        // 99, width 2 — b's header (start 99, displayed 98)
        // carries no extra padding.
        let src: Vec<String> = (1..=100).map(|i| format!("line {i}")).collect();
        let tree = vec![
            sec("fn", "fn a() {", 1, 3, vec![]),
            sec("fn", "fn b() {", 99, 100, vec![]),
        ];
        let nodes = build_tree(&tree);
        let edit = dummy_edit(vec![0], (1, 3), -1);
        let rows = visible_rows_full(
            "a.rs",
            &tree,
            &nodes,
            &src,
            &HashSet::new(),
            false,
            None,
            Some(&edit),
        );
        assert_eq!(section_text(&rows, &[1]), "98 ▶ | fn b() {");
    }

    #[test]
    fn root_line_carries_highlight_spans_like_a_body_line() {
        // A non-blank root line is styled from the file's
        // highlight parse, rebased past the gutter + blank
        // marker slot ("3   | " is 6 chars).
        let tree = two_roots(2, 4, 5);
        let src = lines("fn a() {\n}\nlet s = \"hi\";\nfn b() {\n}\n");
        let nodes = build_tree(&tree);
        let hl = crate::highlight::highlight("rust", &src).expect("rust highlights");
        let rows = visible_rows_hl("a.rs", &tree, &nodes, &src, &HashSet::new(), Some(&hl));
        let row = rows
            .iter()
            .find(|r| r.kind == (RowKind::RootLine { line_no: 3 }))
            .expect("line 3 is a root line row");
        assert_eq!(row.text, "3   | let s = \"hi\";");
        assert!(row.spans.iter().all(|&(s, _, _)| s >= 6));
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
    fn fold_markers_follow_foldability_and_state() {
        // A multi-line comment section is a section like any
        // other: it has unclaimed body lines, so it is
        // foldable and carries the arrow.
        let tree = vec![
            sec("comment", "// note", 1, 3, vec![]),
            sec("fn", "fn a() {}", 5, 5, vec![]),
        ];
        let src = lines("// note\n// more\n// end\n\nfn a() {}\n");
        let nodes = build_tree(&tree);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        // The comment section is collapsed and foldable: ▶.
        // The one-line fn reveals nothing when expanded (its
        // only line is its declaration): no marker, a plain
        // space in the marker slot.
        assert_eq!(rows[1].text, "1 ▶ | // note");
        assert_eq!(rows[3].text, "5   | fn a() {}");
        // Expanded, the comment section's marker flips to ▼
        // and its body lines carry no marker (blank slot).
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        assert_eq!(rows[1].text, "1 ▼ | // note");
        let body: Vec<&str> = rows
            .iter()
            .filter(|r| matches!(r.kind, RowKind::Body { .. }))
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(body, vec!["2   |   // more", "3   |   // end"]);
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
        // Header (decl line 1 not repeated, `▼` for the
        // expanded section), child header at its decl line
        // (a one-line leaf: no marker), then the section's own
        // remaining lines 3,4,5 as body lines (number
        // right-aligned in the line-number column — width 1
        // for this 5-line source — the blank marker slot,
        // ` | `, the body indent of two spaces per the owning
        // section's depth, then the source line verbatim —
        // including its own leading whitespace).
        assert_eq!(
            texts,
            vec![
                "a.rs",
                "1 ▼ | struct S {",
                "2   |   f: i32,",
                "3   |       g: i32,",
                "4   |       h: i32,",
                "5   |   }",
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
        assert_eq!(texts, vec!["a.rs", "1 ▶ | if x { › fn inner() {"]);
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
    fn expanded_chain_shows_its_comment_and_continuation_in_body_rows() {
        let mut child = sec("fn", "fn inner() {", 2, 4, vec![]);
        child.comment = Some("Inner work.".to_string());
        let mut wrapper = sec("if", "if x {", 1, 5, vec![child]);
        wrapper.synthetic = true;
        let tree = vec![wrapper];
        let src = lines("if x {\n    // Inner work.\n    fn inner() {\n    }\n}\n");
        let nodes = build_tree(&tree);
        let folded = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(folded[1].text, "1 ▶ | if x { › fn inner() {   // Inner work.");

        let expanded = HashSet::from([vec![0]]);
        let matches = HashMap::from([(3, vec![(7, 12, true)])]);
        let search = SearchOverlay {
            by_line: &matches,
            reveal_line: None,
        };
        let hl = crate::highlight::highlight("rust", &src).expect("rust highlights");
        let rows = visible_rows_search(
            "a.rs",
            &tree,
            &nodes,
            &src,
            &expanded,
            false,
            Some(&hl),
            None,
            Some(&search),
        );
        assert_eq!(
            texts(&rows),
            [
                "a.rs",
                "1 ▼ | if x {",
                "2   |       // Inner work.",
                "3   |       fn inner() {",
                "4   |       }",
                "5   |   }",
            ],
        );
        assert!(matches!(&rows[2].kind, RowKind::Body { line_no: 2, owner } if owner == &[0]));
        assert!(matches!(&rows[3].kind, RowKind::Body { line_no: 3, owner } if owner == &[0]));
        assert!(rows[1].spans.iter().all(|&(_, end, _)| end <= rows[1].text.chars().count()));
        assert!(rows[1].search.is_empty());
        assert_eq!(rows[3].search, vec![(15, 20, true)]);
    }

    #[test]
    fn width_is_line_count_digits_and_stable_across_folds() {
        // The width is the digit count of the file's total line
        // count (100 lines → width 3), not a function of the
        // visible sections' ranges: expanding the section does
        // not re-pad its header row (only the fold marker
        // flips from ▶ to ▼).
        let tree = vec![sec(
            "fn",
            "fn big() {",
            9,
            100,
            vec![sec("fn", "fn inner() {", 99, 100, vec![])],
        )];
        let src: Vec<String> = (0..100).map(|i| format!("line {}", i + 1)).collect();
        let nodes = build_tree(&tree);
        // Lines 1-8 precede the section, so they are root line
        // rows; find the header row by kind, not by index.
        let header_row = |rows: &[Row]| {
            rows.iter()
                .find(|r| matches!(r.kind, RowKind::Section { .. }))
                .expect("section row exists")
                .text
                .clone()
        };
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &HashSet::new());
        assert_eq!(header_row(&rows), "  9 ▶ | fn big() {");
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        assert_eq!(header_row(&rows), "  9 ▼ | fn big() {");
        assert!(rows.iter().any(|r| r.text == " 99 ▶ |   fn inner() {"));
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
        // area only ("1 ▶ | " is 6 chars, so every span
        // starts at or after char 6).
        assert!(styled[0].spans.is_empty());
        assert!(
            !styled[1].spans.is_empty(),
            "the fn greet() header is coloured: {:?}",
            styled[1].text
        );
        assert!(styled[1].spans.iter().all(|&(s, _, _)| s >= 6));
        // The string literal's span slices exactly the
        // literal out of the row text, and no span reaches
        // into the gutter prefix ("2   |   ", 8 chars).
        let row = &styled[2];
        assert!(row.spans.iter().all(|&(s, _, _)| s >= 8));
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
        assert_eq!(row.text, "1 ▶ | pub fn greet() {");
        // Description area starts after "1 ▶ | " (6 chars):
        // the gutter and the fold marker are never spanned.
        assert!(!row.spans.is_empty());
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
        assert_eq!(row.text, "2 ▶ |   pub fn inner() {");
        // Description area: width 1 + space + 1-char marker
        // + " | " + 2-space indent = 8.
        assert!(row.spans.iter().all(|&(s, _, _)| s >= 8));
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
        // Description area starts at char 6 ("1 ▶ | "); the
        // displayed fragment is SIG_LEN source chars + '…'.
        let desc_start = 6;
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
        assert_eq!(row.text, "1 ▶ | if x { › fn inner() {");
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
    fn header_chain_fragment_with_collapsed_whitespace_colours_via_alignment() {
        // The wrapper's source line has a double space that its
        // description collapsed: the normalized match finds the
        // line, and the whitespace-tolerant alignment carries
        // the spans across, so fragA colours too. (This used to
        // stay plain under a verbatim prefix check — the defect
        // behind uncoloured Python class/def headers whose lines
        // carry aligned trailing comments.)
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
        assert_eq!(row.text, "1 ▶ | if x { › fn inner() {");
        let kw = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Keyword)
            .expect("if is styled Keyword");
        assert_eq!(sliced(row, kw), "if");
        // The " › " separator chars still carry no span.
        let sep = row.text.chars().position(|c| c == '›').expect("separator");
        assert!(
            row.spans.iter().all(|&(s, e, _)| sep < s || sep >= e),
            "separator unspanned: {:?}",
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
    fn header_python_aligned_trailing_comment_colours() {
        // Jojo's order_service.py shape: the source line aligns
        // its trailing comment with two spaces, the stored
        // description collapsed them to one. The whole header —
        // keyword, class name, and the comment itself — colours.
        let tree = vec![sec("class", "class Item: # [L1] class", 1, 2, vec![])];
        let src = lines("class Item:  # [L1] class\n    pass\n");
        let nodes = build_tree(&tree);
        let hl = crate::highlight::highlight("python", &src).expect("python highlights");
        let rows = visible_rows_hl("a.py", &tree, &nodes, &src, &HashSet::new(), Some(&hl));
        let row = section_row(&rows, 1);
        assert_eq!(row.text, "1 ▶ | class Item: # [L1] class");
        let kw = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Keyword)
            .expect("class is styled Keyword");
        assert_eq!(sliced(row, kw), "class");
        let ty = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Type)
            .expect("Item is styled Type");
        assert_eq!(sliced(row, ty), "Item");
        let cm = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Comment)
            .expect("the trailing comment is styled Comment");
        assert_eq!(sliced(row, cm), "# [L1] class");
    }

    #[test]
    fn header_python_double_space_signature_colours() {
        // A double space inside the signature: the description
        // collapsed it, the alignment still maps the spans.
        let tree = vec![sec("def", "def spaced(a, b):", 1, 2, vec![])];
        let src = lines("def spaced(a,  b):\n    pass\n");
        let nodes = build_tree(&tree);
        let hl = crate::highlight::highlight("python", &src).expect("python highlights");
        let rows = visible_rows_hl("a.py", &tree, &nodes, &src, &HashSet::new(), Some(&hl));
        let row = section_row(&rows, 1);
        assert_eq!(row.text, "1 ▶ | def spaced(a, b):");
        let kw = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Keyword)
            .expect("def is styled Keyword");
        assert_eq!(sliced(row, kw), "def");
        let f = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Function)
            .expect("spaced is styled Function");
        assert_eq!(sliced(row, f), "spaced");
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
        assert_eq!(row.text, "1 ▶ | no such line anywhere");
        assert!(
            row.spans.is_empty(),
            "synthetic header is plain: {:?}",
            row.spans
        );
    }

    #[test]
    fn header_markdown_atx_heading_colours() {
        // A Markdown heading's description is the heading
        // text with the `#` marker stripped, so the library's
        // full-line lookup cannot find its decl line; the ATX
        // fallback in fragment_spans locates it, and the
        // title takes the heading spans (Type, via the
        // syntect fallback's markup mapping).
        let tree = vec![sec("heading", "Title", 1, 3, vec![])];
        let src = lines("# Title\n\nbody\n");
        let nodes = build_tree(&tree);
        let hl = crate::highlight::highlight_with_fallback("markdown", &src)
            .expect("markdown highlights");
        let rows = visible_rows_hl("a.md", &tree, &nodes, &src, &HashSet::new(), Some(&hl));
        let row = section_row(&rows, 1);
        assert_eq!(row.text, "1 ▶ | Title");
        let ty = row
            .spans
            .iter()
            .find(|&&(_, _, g)| g == Group::Type)
            .expect("Title is styled Type");
        assert_eq!(sliced(row, ty), "Title");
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
        assert_eq!(row.text, "1 ▶ | fn greet() {   // Greets warmly.");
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
        assert_eq!(rows[1].text, "1 ▶ | class Item:", "no docstring suffix: {:?}", rows[1].text);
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
        assert_eq!(rows[1].text, "1 ▶ | class Item:   // A line item.");
    }

    #[test]
    fn tabs_expand_in_body_lines() {
        let tree = vec![sec("fn", "fn a() {", 1, 3, vec![])];
        let src = lines("fn a() {\n\treturn;\n}\n");
        let nodes = build_tree(&tree);
        let mut expanded = HashSet::new();
        expanded.insert(vec![0]);
        let rows = visible_rows("a.rs", &tree, &nodes, &src, &expanded);
        // The prefix is 8 columns (number + space + blank
        // marker slot + ` | ` = 6, the depth indent = 2); a
        // tab there goes to column 16, i.e. 8 spaces of
        // expansion after the prefix.
        let expected = format!("2   | {}{}return;", " ".repeat(2), " ".repeat(8));
        assert_eq!(rows[2].text, expected);
    }
}
