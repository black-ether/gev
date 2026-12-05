//! Tier 3: generic fallback — must never print nothing for a non-empty
//! text file.
//!
//! Indentation tree + blank-line paragraphs + headings. Applies to every
//! language with no grammar and no profile, and to plain text.
//! Enforces the partition guarantee directly: every non-blank line lands
//! in exactly one leaf section or as a header/trailer line of an
//! ancestor section (see `rules::verify_tree`).
//!
//! Heading detection is language-gated (see [`heading_styles_for`]):
//! `#` ATX headings are only headings in Markdown / plain text /
//! unknown files — in Python, `#` starts a comment, not a heading.
//! Likewise `[section]` brackets are only headings for config-ish
//! languages, where they cannot be mistaken for a list literal.
//!
//! Limitations (P1, generic tier only — tree-sitter tiers in P2 do
//! this properly):
//! * Multi-line signatures (`def foo(a,\n b):`) put the continuation
//!   line in the body instead of the header.
//! * `else:`/`} else {` blocks become sibling sections of their `if`,
//!   not children.
//! * A comment block separated by a blank line from the previous
//!   content does not move across a heading boundary to attach to the
//!   heading below it.
//! * Block comments (`/* ... */`, `<!-- ... -->`) attach only when
//!   they fit on one line; multi-line block comments are treated as
//!   ordinary text lines.

use crate::model::{Member, Section};
use crate::rules::{
    comment_block_sentence, indent_of, is_blank, is_closer_line, is_comment_line,
    line_comment_markers, looks_like_code_line, looks_like_license, normalize_lines,
    normalize_ws, postprocess, strip_comment, PostCounts,
};

/// Options for the generic tier.
#[derive(Debug, Clone)]
pub struct Tier3Options {
    /// Language id (drives comment markers + heading styles).
    pub lang: String,
    /// Split leaf sections longer than this many lines.
    pub max_section_lines: usize,
    /// Merge runs of at least this many one-line same-kind sections.
    pub merge_run_min: usize,
    /// Show comments in the outline (`--show-comments`). Off by
    /// default: the leading-comment annotation is dropped. (A leaf
    /// made only of comments still shows — its description *is* the
    /// comment text, so there is no annotation to drop.)
    pub show_comments: bool,
}

impl Default for Tier3Options {
    fn default() -> Self {
        Self {
            lang: "unknown".to_string(),
            max_section_lines: crate::model::defaults::MAX_LEAF_LINES,
            merge_run_min: crate::model::defaults::MERGE_RUN_MIN,
            show_comments: false,
        }
    }
}

/// Outcome of a generic outline: the finalized tree plus the
/// post-processing counts (for `--stats`).
#[derive(Debug)]
pub struct Tier3Outcome {
    pub sections: Vec<Section>,
    pub splits: usize,
    pub merges: usize,
}

/// Outline any text generically. Never returns an empty tree for a
/// non-empty (non-blank-only) file. Ids are assigned pre-order.
pub fn outline_generic(source: &str, opts: &Tier3Options) -> Tier3Outcome {
    let lines = crate::timing::span("t3-normalize", || normalize_lines(source));
    if lines.iter().all(|l| is_blank(l)) {
        return Tier3Outcome { sections: Vec::new(), splits: 0, merges: 0 };
    }
    let headings = crate::timing::span("t3-headings", || detect_headings(&lines, &opts.lang));
    let (indents, blocks) = crate::timing::span("t3-indents", || effective_indents(&lines, &opts.lang));
    let mut sections = crate::timing::span("t3-build", || {
        build_top_level(&lines, &indents, &blocks, &headings, &opts.lang)
    });
    crate::timing::span("t3-finalize", || finalize_tree(&mut sections, &lines, &opts.lang, opts.show_comments));
    let PostCounts { splits, merges } = crate::timing::span("t3-postprocess", || {
        // `false`: the generic tier does not implement standalone
        // comments (its leading-comment annotation is intra-section;
        // splitting it out would need re-splitting sections in
        // finalize), so its comment leaves keep merging as before.
        let counts = postprocess(&mut sections, &lines, opts.max_section_lines, opts.merge_run_min, false);
        counts
    });
    Tier3Outcome { sections, splits, merges }
}

/// Effective indent per line (absolute indexing, one entry per line):
/// lines inside a multi-line block comment (`/* … */`, `<!-- … -->`)
/// inherit the opener line's indent, so the comment block stays one
/// unit in the indentation tree instead of shattering on its
/// ` * ` continuation lines. Only block comments whose opener starts
/// a line (after whitespace) are tracked; a blank line inside a
/// block comment still splits paragraphs (P1 limitation).
///
/// Which languages carry indent context across blank lines within
/// one indent tree (Round D): indent-structured data formats, where
/// a blank line is a visual separator, not a paragraph boundary.
/// NOT Markdown/text prose — blank-line paragraphing is
/// load-bearing there, and a merge would join separate paragraphs.
fn carries_indent_across_blanks(lang: &str) -> bool {
    matches!(lang, "yaml")
}

/// Effective indent per line, plus the spans of multi-line block
/// comments (0-based inclusive). Block-comment continuation lines
/// take the opener's indent, so a ` * ` line does not split its
/// block. The spans let `indent_step`'s header walk treat
/// in-block lines as comment lines (a KDoc block folds into the
/// declaration below it). A blank line outside a block comment
/// takes the indent of the following non-blank line (0 at EOF)
/// when the language carries indent across blanks; otherwise it
/// is 0, as before. A blank line inside a block comment keeps the
/// block's base indent.
fn effective_indents(lines: &[String], lang: &str) -> (Vec<usize>, Vec<(usize, usize)>) {
    let mut out = Vec::with_capacity(lines.len());
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    let mut in_block: Option<(usize, usize)> = None; // (start line, base indent)
    let mut in_block_flag = vec![false; lines.len()];
    for (i, line) in lines.iter().enumerate() {
        let raw = indent_of(line);
        if let Some((start, base)) = in_block {
            out.push(base);
            in_block_flag[i] = true;
            if line.contains("*/") || line.contains("-->") {
                blocks.push((start, i));
                in_block = None;
            }
        } else {
            out.push(raw);
            let t = line.trim_start();
            if (t.starts_with("/*") && !t.contains("*/"))
                || (t.starts_with("<!--") && !t.contains("-->"))
            {
                in_block = Some((i, raw));
            }
        }
    }
    if let Some((start, _)) = in_block {
        if !lines.is_empty() {
            blocks.push((start, lines.len() - 1));
        }
    }
    // Gated: blank lines outside a block comment inherit the
    // following non-blank line's indent, so the indent tree does
    // not break at a visual blank line.
    if carries_indent_across_blanks(lang) {
        let mut next = 0usize;
        for i in (0..lines.len()).rev() {
            if is_blank(&lines[i]) {
                if !in_block_flag[i] {
                    out[i] = next;
                }
            } else {
                next = out[i];
            }
        }
    }
    (out, blocks)
}

/// True when 0-based line `i` lies inside a multi-line block
/// comment span.
fn is_in_block(i: usize, blocks: &[(usize, usize)]) -> bool {
    blocks.iter().any(|&(s, e)| i >= s && i <= e)
}

// ---------------------------------------------------------------------
// Headings.
// ---------------------------------------------------------------------

/// A heading event: 0-based inclusive line span, nesting level
/// (lower = higher in the document), and display text.
#[derive(Debug, Clone)]
struct Heading {
    start: usize,
    end: usize,
    level: usize,
    text: String,
}

/// Which heading styles apply for a language.
/// (atx `#`, setext underline, `[section]` brackets, standalone `===`)
fn heading_styles_for(lang: &str) -> (bool, bool, bool, bool) {
    match lang {
        // Prose: all styles.
        "markdown" | "text" | "unknown" => (true, true, true, true),
        // Config formats: brackets only (plus `===` separators are
        // meaningless here, and `#` is a comment in TOML/YAML).
        "toml" | "ini" | "make" | "dockerfile" | "cmake" => (false, false, true, false),
        // Everything else (code, data): no heading styles — a `#`
        // line is a comment, `[x]` is an expression, `---` is an
        // operator or document marker.
        _ => (false, false, false, false),
    }
}

/// Parse an ATX heading line (`# Title`, `## Title ##`).
/// Requires `#` followed by whitespace or end-of-line, so `#tag` in
/// code is not a heading.
fn parse_atx(trimmed: &str) -> Option<(usize, String)> {
    if !trimmed.starts_with('#') {
        return None;
    }
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with(|c: char| c == ' ' || c == '\t') {
        return None;
    }
    let mut text = rest.trim();
    // Strip closing `#` sequence (`## Title ##`).
    while text.ends_with('#') {
        text = text.trim_end_matches('#').trim_end();
    }
    if text.is_empty() {
        return Some((hashes, trimmed.to_string()));
    }
    Some((hashes, text.to_string()))
}

/// Parse a `[section]` bracket heading line. The inside must look
/// like a section name (no `,`, `=`, `(`, `)`, `;`, `:`), so a list
/// literal `[1, 2]` or a call `[x](y)` never qualifies.
fn parse_bracket(trimmed: &str) -> Option<String> {
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return None;
    }
    let inner = trimmed[1..trimmed.len() - 1].trim();
    if inner.is_empty() {
        return None;
    }
    if inner.contains([',', '=', '(', ')', ';', ':', '"', '\'']) {
        return None;
    }
    Some(inner.to_string())
}

fn detect_headings(lines: &[String], lang: &str) -> Vec<Heading> {
    let (atx, setext, bracket, standalone_eq) = heading_styles_for(lang);
    let mut out: Vec<Heading> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if atx {
            if let Some((level, text)) = parse_atx(t) {
                out.push(Heading { start: i, end: i, level, text });
                i += 1;
                continue;
            }
        }
        if bracket {
            if let Some(text) = parse_bracket(t) {
                out.push(Heading { start: i, end: i, level: 3, text });
                i += 1;
                continue;
            }
        }
        if standalone_eq && !t.is_empty() && t.len() >= 3 && t.chars().all(|c| c == '=') {
            out.push(Heading { start: i, end: i, level: 2, text: t.to_string() });
            i += 1;
            continue;
        }
        // Setext: a non-blank text line followed by `===` (level 1)
        // or `---` (level 2). The underline must not itself be a
        // heading line (checked above by order: ATX/bracket first).
        if setext && !t.is_empty() && i + 1 < lines.len() {
            let u = lines[i + 1].trim();
            if !u.is_empty() && u.chars().all(|c| c == '=') {
                out.push(Heading { start: i, end: i + 1, level: 1, text: t.to_string() });
                i += 2;
                continue;
            }
            if !u.is_empty() && u.chars().all(|c| c == '-') {
                out.push(Heading { start: i, end: i + 1, level: 2, text: t.to_string() });
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Last non-blank line at or before `end` (0-based), or `None`.
fn last_non_blank(lines: &[String], start: usize, end: usize) -> Option<usize> {
    if end < start {
        return None;
    }
    (start..=end.min(lines.len().saturating_sub(1)))
        .rev()
        .find(|&i| !is_blank(&lines[i]))
}

/// First non-blank line at or after `start`, or `None`.
fn first_non_blank(lines: &[String], start: usize, end: usize) -> Option<usize> {
    (start..=end.min(lines.len().saturating_sub(1))).find(|&i| !is_blank(&lines[i]))
}

/// End (0-based inclusive) of heading `idx`'s scope: the line before
/// the next heading of equal-or-higher level, or the last line.
fn span_end(headings: &[Heading], idx: usize, last_line: usize) -> usize {
    let level = headings[idx].level;
    for j in idx + 1..headings.len() {
        if headings[j].level <= level {
            return headings[j].start.saturating_sub(1);
        }
    }
    last_line
}

/// Parent heading index of heading `idx` (nearest earlier heading
/// with a strictly lower level), or `None` for a root heading.
fn parent_of(headings: &[Heading], idx: usize) -> Option<usize> {
    let level = headings[idx].level;
    (0..idx).rev().find(|&j| headings[j].level < level)
}

/// Build the section for heading `idx` (including nested headings).
fn build_heading(
    headings: &[Heading],
    idx: usize,
    lines: &[String],
    indents: &[usize],
    blocks: &[(usize, usize)],
    lang: &str,
) -> Section {
    let h = &headings[idx];
    let last_line = lines.len() - 1;
    let content_end = span_end(headings, idx, last_line);
    let mut children: Vec<Section> = Vec::new();
    let mut cursor = h.end + 1;
    // Direct children, in document order.
    let child_idxs: Vec<usize> = (idx + 1..headings.len())
        .filter(|&j| parent_of(headings, j) == Some(idx))
        .collect();
    for c in child_idxs {
        let ch = &headings[c];
        if ch.start > cursor {
            children.extend(build_content(lines, indents, blocks, cursor, ch.start - 1, lang));
        }
        children.push(build_heading(headings, c, lines, indents, blocks, lang));
        cursor = span_end(headings, c, last_line) + 1;
    }
    if cursor <= content_end {
        children.extend(build_content(lines, indents, blocks, cursor, content_end, lang));
    }
    let start = h.start + 1;
    let end = last_non_blank(lines, h.start, content_end).map(|i| i + 1).unwrap_or(h.end + 1);
    let mut node = Section::new("heading", &h.text, start, end);
    node.children = children;
    node
}

/// Build top-level sections: pre-heading content, then root headings.
fn build_top_level(
    lines: &[String],
    indents: &[usize],
    blocks: &[(usize, usize)],
    headings: &[Heading],
    lang: &str,
) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    if headings.is_empty() {
        sections.extend(build_content(lines, indents, blocks, 0, lines.len() - 1, lang));
        return sections;
    }
    let first = &headings[0];
    if first.start > 0 {
        sections.extend(build_content(lines, indents, blocks, 0, first.start - 1, lang));
    }
    for (idx, _) in headings.iter().enumerate() {
        if parent_of(headings, idx).is_none() {
            sections.push(build_heading(headings, idx, lines, indents, blocks, lang));
        }
    }
    sections
}

// ---------------------------------------------------------------------
// Content: paragraphs + indentation tree.
// ---------------------------------------------------------------------

/// Build sections for a content range (0-based inclusive): trim blank
/// edges, split into blank-separated paragraphs. For languages that
/// carry indent across blanks, a paragraph merges with the following
/// one when the following paragraph's first line is more indented
/// than this paragraph's first line, so the indent tree does not
/// break at a visual blank line (YAML `steps:` severed from its
/// parent by one blank line).
fn build_content(
    lines: &[String],
    indents: &[usize],
    blocks: &[(usize, usize)],
    start: usize,
    end: usize,
    lang: &str,
) -> Vec<Section> {
    let Some(first) = first_non_blank(lines, start, end) else {
        return Vec::new();
    };
    let Some(last) = last_non_blank(lines, start, end) else {
        return Vec::new();
    };
    let mut paras: Vec<(usize, usize)> = Vec::new();
    let mut p = first;
    while p <= last {
        // Paragraph = maximal run of non-blank lines.
        let mut q = p;
        while q <= last && !is_blank(&lines[q]) {
            q += 1;
        }
        paras.push((p, q - 1));
        p = q + 1;
        // Skip blank lines between paragraphs.
        while p <= last && is_blank(&lines[p]) {
            p += 1;
        }
    }
    if carries_indent_across_blanks(lang) {
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (ps, pe) in paras {
            if let Some(last_m) = merged.last_mut() {
                let (ms, _) = *last_m;
                if indents[ps] > indents[ms] {
                    last_m.1 = pe;
                    continue;
                }
            }
            merged.push((ps, pe));
        }
        paras = merged;
    }
    let mut sections = Vec::new();
    for (ps, pe) in paras {
        sections.extend(build_paragraph(lines, indents, blocks, ps, pe, lang));
    }
    sections
}

/// Build sections for one paragraph (0-based inclusive range).
/// A paragraph containing a very long line is one opaque `minified`
/// section; otherwise it becomes an indentation tree.
fn build_paragraph(
    lines: &[String],
    indents: &[usize],
    blocks: &[(usize, usize)],
    start: usize,
    end: usize,
    lang: &str,
) -> Vec<Section> {
    if lines[start..=end]
        .iter()
        .any(|l| l.chars().count() > crate::model::defaults::MAX_LINE_CHARS)
    {
        let desc = normalize_ws(&lines[start]);
        return vec![Section::new("minified", &desc, start + 1, end + 1)];
    }
    build_indent(lines, indents, blocks, start, end, lang)
}

/// One leaf of the indentation tree: a statement run with no
/// indented body. Leaves are gap content (no declaration of their
/// own), so they are synthetic gaps — the tier3 analogue of a
/// `gap_leaf` in tiers 1/2. Header nodes (with a body) and headings
/// are real structure and are built elsewhere, not here.
fn leaf(start0: usize, end0: usize) -> Section {
    let mut s = Section::new("", "", start0 + 1, end0 + 1);
    s.synthetic = true;
    s.gap = true;
    s
}

/// One step of the indentation-tree scan at line `i` of level
/// `[s, e]`: either a leaf run ending at `Leaf(end)`, or a header
/// with an indented body (`Body`).
enum IndentStep {
    Leaf(usize),
    Body {
        /// Lines before the header that form their own leaf, if any.
        prefix: Option<(usize, usize)>,
        /// Header node (children filled in by the caller).
        node: Section,
        /// Body range (0-based inclusive).
        body_s: usize,
        body_e: usize,
        /// Line index to resume at after the node (0-based).
        resume: usize,
    },
}

/// Single iteration of the old recursive `build_indent` loop body,
/// factored out so the iterative driver below can run it without
/// recursion. Semantics are unchanged: a header is the last
/// base-indent line plus immediately preceding decorators,
/// continuations and comment lines; earlier base lines are their
/// own statement leaf.
fn indent_step(
    lines: &[String],
    indents: &[usize],
    blocks: &[(usize, usize)],
    e: usize,
    i: usize,
    lang: &str,
) -> IndentStep {
    let base = indents[i];
    // Run of lines at exactly `base` indent starting at i.
    let mut j = i;
    while j <= e && indents[j] == base {
        j += 1;
    }
    if j <= e && indents[j] > base {
        // A body follows. The header is the last base line plus
        // any immediately preceding decorators, continuations,
        // and comment lines (a comment block directly above a
        // declaration belongs to it); earlier base lines are
        // their own statement leaf. Lines inside a block comment
        // count as comment lines here, so a KDoc block folds into
        // the declaration below it; a blank line stops the walk.
        let mut hs = j - 1;
        while hs > i {
            let pt = lines[hs - 1].trim();
            if pt.starts_with('@')
                || pt.ends_with('(')
                || pt.ends_with(',')
                || pt.ends_with('\\')
                || pt.ends_with('[')
                || is_comment_line(&lines[hs - 1], lang)
                || is_in_block(hs - 1, blocks)
            {
                hs -= 1;
            } else {
                break;
            }
        }
        // Prefix / leaf / body ends are trimmed to the last
        // non-blank line: a blank line inside a merged paragraph
        // belongs to no section (verify_tree allows a blank to be
        // covered 0 times).
        let prefix = if hs > i {
            let pe = last_non_blank(lines, i, hs - 1).unwrap_or(hs - 1);
            Some((i, pe))
        } else {
            None
        };
        // Body run: lines more indented than base.
        let mut b = j;
        while b <= e && indents[b] > base {
            b += 1;
        }
        let body_e = last_non_blank(lines, j, b - 1).unwrap_or(b - 1);
        // Trailer: closer lines at indent <= base — but only when
        // the line after the closer is not more indented than the
        // closer itself (so `else:` with a body stays a sibling
        // header instead of being swallowed as a trailer).
        let mut t = b;
        while t <= e && indents[t] <= base && is_closer_line(&lines[t]) {
            let next_more_indented = t + 1 <= e && indents[t + 1] > indents[t];
            if next_more_indented {
                break;
            }
            t += 1;
        }
        let end = if t > b { t - 1 } else { b - 1 };
        let end = last_non_blank(lines, hs, end).unwrap_or(end);
        IndentStep::Body {
            prefix,
            node: Section::new("", "", hs + 1, end + 1),
            body_s: j,
            body_e,
            resume: end + 1,
        }
    } else {
        // No body: the whole base run is one leaf, trimmed to its
        // last non-blank line.
        let le = (j - 1).min(e);
        let le = last_non_blank(lines, i, le).unwrap_or(le);
        IndentStep::Leaf(le)
    }
}

/// One level of the iterative indentation-tree builder.
struct IndentFrame {
    /// Range this level covers (0-based inclusive).
    e: usize,
    /// Next line index to process within the level.
    i: usize,
    /// Nodes completed at this level so far.
    nodes: Vec<Section>,
    /// Node whose body the child frame on top of the stack is
    /// building (`None` while no body is in progress).
    pending: Option<Section>,
}

/// Indentation tree for a blank-free range (0-based inclusive).
/// A node is a header line (plus decorators/continuations) with an
/// indented body and optional trailing closer lines; consecutive
/// same-indent lines with no body are one leaf. Ranges are contiguous
/// and gapless by construction. Indents come from
/// [`effective_indents`], so block-comment continuation lines do not
/// split their block.
///
/// Iterative (explicit stack of levels): the old version recursed
/// once per nesting level, so a very deeply indented file falling
/// back to tier 3 could overflow the stack. A frame is completed
/// before its parent resumes, which is exactly the old call/return
/// order, so the produced tree is identical.
fn build_indent(lines: &[String], indents: &[usize], blocks: &[(usize, usize)], s: usize, e: usize, lang: &str) -> Vec<Section> {
    let mut stack = vec![IndentFrame { e, i: s, nodes: Vec::new(), pending: None }];
    loop {
        let top = stack.len() - 1;
        // Skip blank lines: they belong to no section (verify_tree
        // allows a blank line to be covered 0 times), so a step
        // never starts on one.
        while stack[top].i <= stack[top].e && is_blank(&lines[stack[top].i]) {
            stack[top].i += 1;
        }
        if stack[top].i > stack[top].e {
            // Level finished: attach its nodes as the children of
            // the parent's pending node (or return them at the top).
            let done = match stack.pop() {
                Some(f) => f,
                None => return Vec::new(), // unreachable: stack never empties below
            };
            match stack.last_mut() {
                Some(parent) => match parent.pending.take() {
                    Some(mut node) => {
                        node.children = done.nodes;
                        parent.nodes.push(node);
                    }
                    // Defensive: a child frame with no pending node
                    // cannot happen (a frame is pushed only for a
                    // body); splice its nodes in rather than panic.
                    None => parent.nodes.extend(done.nodes),
                },
                None => return done.nodes,
            }
            continue;
        }
        // One scan step at the top frame's current line. The step
        // is computed in its own scope so the borrow of the frame
        // ends before a new frame is pushed below.
        let step = {
            let frame = &stack[top];
            indent_step(lines, indents, blocks, frame.e, frame.i, lang)
        };
        match step {
            IndentStep::Leaf(end) => {
                let frame = &mut stack[top];
                let i = frame.i;
                frame.nodes.push(leaf(i, end));
                frame.i = end + 1;
            }
            IndentStep::Body { prefix, node, body_s, body_e, resume } => {
                let frame = &mut stack[top];
                if let Some((ps, pe)) = prefix {
                    frame.nodes.push(leaf(ps, pe));
                }
                frame.pending = Some(node);
                frame.i = resume;
                stack.push(IndentFrame { e: body_e, i: body_s, nodes: Vec::new(), pending: None });
            }
        }
    }
}

// ---------------------------------------------------------------------
// Finalize: kind, description, attached comment.
// ---------------------------------------------------------------------

/// Fill in kind/description/comment for every section from its own
/// (non-child) lines. Heading and minified nodes keep what the
/// builder set; other nodes get kind `code`/`text`/`comment` and a
/// description from their first non-comment line.
fn finalize_tree(sections: &mut [Section], lines: &[String], lang: &str, show_comments: bool) {
    finalize_list(sections, lines, lang, true, show_comments);
}

fn finalize_list(sections: &mut [Section], lines: &[String], lang: &str, top_level: bool, show_comments: bool) {
    // Iterative (explicit stack of levels): the old version recursed
    // once per nesting level, so a very deeply indented file falling
    // back to tier 3 could overflow the stack. A level is fully
    // finalized before its child levels are visited; the order is
    // immaterial because `finalize_one` only reads a section's own
    // range and its children's ranges (already fixed by the
    // builder), and the `first` flag applies only to the first
    // section of the top level.
    let mut stack: Vec<(&mut [Section], bool)> = vec![(sections, top_level)];
    while let Some((level, is_top)) = stack.pop() {
        let mut first = is_top;
        for s in level.iter_mut() {
            finalize_one(s, lines, lang, first, show_comments);
            first = false;
        }
        for s in level.iter_mut() {
            stack.push((&mut s.children, false));
        }
    }
}

fn finalize_one(s: &mut Section, lines: &[String], lang: &str, is_first_top: bool, show_comments: bool) {
    if s.kind == "heading" || s.kind == "minified" {
        return;
    }
    let markers = line_comment_markers(lang);
    // Own lines: lines in range that belong to no child.
    let own: Vec<usize> = (s.start_line..=s.end_line)
        .filter(|&l| !s.children.iter().any(|c| l >= c.start_line && l <= c.end_line))
        .collect();
    if own.is_empty() {
        if s.description.is_empty() {
            s.description = s.kind.clone();
        }
        return;
    }
    // Leading comment block at the section's start. A shebang line
    // (`#!…`) is skipped for the description search but never
    // attached as a comment — it is not documentation.
    //
    // Multi-line block comments (`/* … */`, `<!-- … -->`) starting
    // at the section's first line are recognized too: the block's
    // inner text (decoration stripped) becomes the comment.
    let mut block_end: Option<usize> = None; // 1-based last line of the block
    let mut comment_texts: Vec<String> = Vec::new();
    let mut idx = 0;
    {
        let first = lines[own[0] - 1].trim();
        for (open, close) in [("/*", "*/"), ("<!--", "-->")] {
            if first.starts_with(open) && !first.contains(close) {
                for k in 1..own.len() {
                    let l = lines[own[k] - 1].trim();
                    if l.contains(close) {
                        let mut texts = Vec::new();
                        for m in 0..=k {
                            let mut t = lines[own[m] - 1].trim().to_string();
                            if m == 0 {
                                t = t[open.len()..].trim().to_string();
                            }
                            if m == k {
                                if let Some(pos) = t.find(close) {
                                    t = t[..pos].trim().to_string();
                                }
                            }
                            t = t.trim_start_matches(['*', ' ']).to_string();
                            if !t.is_empty() {
                                texts.push(t);
                            }
                        }
                        block_end = Some(own[k]);
                        comment_texts = texts;
                        idx = k + 1;
                        break;
                    }
                }
                break;
            }
        }
    }
    while idx < own.len() {
        let line_no = own[idx];
        if line_no != s.start_line + idx {
            break; // own lines must be contiguous from the start here
        }
        let line = &lines[line_no - 1];
        if line.trim_start().starts_with("#!") {
            idx += 1;
            continue;
        }
        match strip_comment(line, markers) {
            Some(text) => {
                comment_texts.push(text);
                idx += 1;
            }
            None => break,
        }
    }
    // Description: first own non-comment, non-blank line.
    let mut desc: Option<String> = None;
    let mut all_comment = true;
    for &line_no in &own {
        let line = &lines[line_no - 1];
        if is_blank(line) {
            continue;
        }
        if block_end.map(|e| line_no <= e).unwrap_or(false)
            || strip_comment(line, markers).is_some()
        {
            continue;
        }
        all_comment = false;
        desc = Some(normalize_ws(line));
        break;
    }
    if desc.is_none() {
        // Every own line is a comment (or blank): describe with the
        // first comment text when there is one, else the first line.
        desc = Some(
            comment_texts
                .first()
                .cloned()
                .unwrap_or_else(|| normalize_ws(&lines[own[0] - 1])),
        );
    }
    s.description = desc.unwrap_or_default();
    s.comment = if show_comments { comment_block_sentence(&comment_texts) } else { None };
    if all_comment {
        // A leaf made only of comments. The description already shows
        // the comment text, so no separate `// comment` is rendered
        // (it would duplicate the description).
        s.comment = None;
        let block_text = comment_texts.join(" ");
        if is_first_top && s.is_leaf() && looks_like_license(&block_text) {
            // License header: its own synthetic gap leaf, never a
            // description source for the section below.
            s.kind = "header".to_string();
            s.synthetic = true;
            s.gap = true;
        } else {
            s.kind = "comment".to_string();
        }
        // Members for gap leaves (Round C): one entry per
        // declaration-like own line (see `gap_members`).
        if s.synthetic && s.gap {
            let kind = s.kind.clone();
            s.members = gap_members(&kind, &own, lines, markers, block_end, show_comments);
        }
        return;
    }
    // Kind by content sniff over own non-comment lines.
    let code_like = own.iter().any(|&line_no| {
        let line = &lines[line_no - 1];
        !is_blank(line) && strip_comment(line, markers).is_none() && looks_like_code_line(line)
    });
    s.kind = if code_like { "code".to_string() } else { "text".to_string() };
    // Members for gap leaves (Round C): one entry per
    // declaration-like own line (see `gap_members`).
    if s.synthetic && s.gap {
        let kind = s.kind.clone();
        s.members = gap_members(&kind, &own, lines, markers, block_end, show_comments);
    }
    // A license block attached above a real declaration is not a
    // description: drop the comment, keep the range.
    if !comment_texts.is_empty() && looks_like_license(&comment_texts.join(" ")) {
        s.comment = None;
    }
}

/// Members for a tier-3 gap leaf (Round C): one entry per
/// declaration-like own line, so the grouped lines are
/// recoverable. A line counts when it is non-blank and (in
/// comments-dropped mode) not a comment line; in show-comments
/// mode comment lines are members too, with kind "comment".
/// Shebang lines never count. The comment predicate mirrors the
/// description search above (leading block-comment span plus line
/// markers); block-comment interior lines away from the leading
/// block read as code, as they do there.
fn gap_members(
    kind: &str,
    own: &[usize],
    lines: &[String],
    markers: &[&str],
    block_end: Option<usize>,
    show_comments: bool,
) -> Vec<Member> {
    own.iter()
        .filter(|&&n| {
            let line = &lines[n - 1];
            if is_blank(line) || line.trim_start().starts_with("#!") {
                return false;
            }
            show_comments || !is_comment_like(n, line, markers, block_end)
        })
        .map(|&n| {
            let line = &lines[n - 1];
            Member {
                line: n,
                text: normalize_ws(line),
                kind: if is_comment_like(n, line, markers, block_end) {
                    "comment".to_string()
                } else {
                    kind.to_string()
                },
            }
        })
        .collect()
}

/// True when line `n` (1-based) is a comment line for the member
/// predicate: inside the leading block-comment span, or a line
/// comment for the language.
fn is_comment_like(n: usize, line: &str, markers: &[&str], block_end: Option<usize>) -> bool {
    block_end.map(|e| n <= e).unwrap_or(false) || strip_comment(line, markers).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{count_all, flatten};
    use crate::rules::verify_tree;

    fn opts(lang: &str) -> Tier3Options {
        // Tests here exercise comment attachment, so they opt into
        // comments; the drop-by-default is covered by the CLI tests.
        Tier3Options { lang: lang.to_string(), show_comments: true, ..Tier3Options::default() }
    }

    fn check_ok(outcome: &Tier3Outcome, source: &str) {
        let lines = normalize_lines(source);
        assert!(
            verify_tree(&outcome.sections, lines.len(), &lines).is_ok(),
            "partition/range violation: {:?}",
            verify_tree(&outcome.sections, lines.len(), &lines)
        );
    }

    #[test]
    fn empty_and_blank_files_have_no_sections() {
        assert!(outline_generic("", &opts("rust")).sections.is_empty());
        assert!(outline_generic("\n\n   \n", &opts("rust")).sections.is_empty());
    }

    #[test]
    fn non_empty_text_always_has_a_section() {
        for src in ["hello", "x", "# only a comment\n", "{\n}\n"] {
            let o = outline_generic(src, &opts("unknown"));
            assert!(!o.sections.is_empty(), "{src:?} produced no sections");
            check_ok(&o, src);
        }
    }

    #[test]
    fn python_indent_tree() {
        let src = "import os\n\ndef foo():\n    x = 1\n    return x\n\ndef bar():\n    pass\n";
        let o = outline_generic(src, &opts("python"));
        check_ok(&o, src);
        // Top level: import leaf, foo node, bar node.
        assert_eq!(o.sections.len(), 3);
        assert_eq!(o.sections[1].description, "def foo():");
        assert_eq!(o.sections[1].children.len(), 1);
        assert_eq!(o.sections[2].description, "def bar():");
        assert_eq!(count_all(&o.sections), 5);
    }

    #[test]
    fn rust_brace_tree_with_trailer() {
        let src = "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n";
        let o = outline_generic(src, &opts("rust"));
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 1);
        assert_eq!(o.sections[0].description, "fn main() {");
        assert_eq!((o.sections[0].start_line, o.sections[0].end_line), (1, 4));
        assert_eq!(o.sections[0].children.len(), 1);
    }

    #[test]
    fn comment_attaches_and_describes() {
        let src = "// Line comment attached to the impl below.\nimpl Parser {\n    fn new() {}\n}\n";
        let o = outline_generic(src, &opts("rust"));
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 1);
        assert_eq!(o.sections[0].description, "impl Parser {");
        assert_eq!(
            o.sections[0].comment.as_deref(),
            Some("Line comment attached to the impl below.")
        );
    }

    #[test]
    fn license_header_is_own_section_not_description() {
        let src = "// Copyright 2026 Someone.\n// Licensed under the MIT license.\n\nfn main() {}\n";
        let o = outline_generic(src, &opts("rust"));
        check_ok(&o, src);
        assert_eq!(o.sections[0].kind, "header");
        assert!(o.sections[0].synthetic);
        assert_eq!(o.sections[1].description, "fn main() {}");
        assert_eq!(o.sections[1].comment, None);
    }

    #[test]
    fn gap_leaves_are_marked_gap_and_synthetic() {
        // Every leaf produced by the generic tier's indent tree is
        // gap content: `gap=true` and `synthetic=true`, not just
        // license headers. Header nodes (with an indented body)
        // and headings are real structure and stay `gap=false`
        // (Round A model fix).
        let src = "import os\n\ndef foo():\n    x = 1\n    return x\n";
        let o = outline_generic(src, &opts("python"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let leaf = flat.iter().find(|s| s.description == "import os").expect("import leaf");
        assert!(leaf.is_leaf());
        assert!(leaf.gap, "generic leaf must have gap=true");
        assert!(leaf.synthetic, "generic leaf must have synthetic=true");
        let body = flat.iter().find(|s| s.description == "def foo():").expect("def node");
        assert!(!body.is_leaf());
        assert!(!body.gap, "header node with a body must have gap=false");
        let inner = flat.iter().find(|s| s.description == "x = 1").expect("body leaf");
        assert!(inner.gap, "body leaf must have gap=true");
        assert!(inner.synthetic, "body leaf must have synthetic=true");
        // Headings are real structure, not gaps.
        let md = "# Title\n\nsome body\n";
        let o = outline_generic(md, &opts("markdown"));
        check_ok(&o, md);
        let heading = o.sections.iter().find(|s| s.kind == "heading").expect("heading");
        assert!(!heading.gap, "heading must have gap=false");
    }

    #[test]
    fn gap_leaf_lists_one_member_per_line() {
        // Round C: a gap leaf records one member per
        // declaration-like line in its run, so the grouped lines
        // are recoverable.
        let src = "import os\n\ndef foo():\n    x = 1\n    return x\n";
        let o = outline_generic(src, &opts("python"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let inner = flat.iter().find(|s| s.description == "x = 1").expect("body leaf");
        assert!(inner.gap);
        assert_eq!((inner.start_line, inner.end_line), (4, 5));
        assert_eq!(inner.members.len(), 2);
        assert_eq!(inner.members[0].line, 4);
        assert_eq!(inner.members[0].text, "x = 1");
        assert_eq!(inner.members[0].kind, "code");
        assert_eq!(inner.members[1].line, 5);
        assert_eq!(inner.members[1].text, "return x");
    }

    #[test]
    fn markdown_headings_nest() {
        let src = "# Title\n\nintro text\n\n## Sub one\n\nbody one\n\n## Sub two\n\nbody two\n";
        let o = outline_generic(src, &opts("markdown"));
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 1);
        assert_eq!(o.sections[0].kind, "heading");
        assert_eq!(o.sections[0].description, "Title");
        assert_eq!(o.sections[0].children.len(), 3); // intro leaf + 2 sub-headings
        let subs: Vec<&Section> =
            o.sections[0].children.iter().filter(|s| s.kind == "heading").collect();
        assert_eq!(subs.len(), 2);
        assert_eq!(subs[0].description, "Sub one");
        assert_eq!(subs[1].description, "Sub two");
    }

    #[test]
    fn setext_and_bracket_headings() {
        let src = "Title\n=====\n\nbody\n\n[section]\n\nkey = 1\n";
        let o = outline_generic(src, &opts("markdown"));
        check_ok(&o, src);
        assert_eq!(o.sections[0].description, "Title");
        let subs: Vec<&Section> =
            o.sections[0].children.iter().filter(|s| s.kind == "heading").collect();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].description, "section");
    }

    #[test]
    fn hash_comment_is_not_a_heading_in_python() {
        let src = "# TODO: fix this\nx = 1\n";
        let o = outline_generic(src, &opts("python"));
        check_ok(&o, src);
        assert!(o.sections.iter().all(|s| s.kind != "heading"));
        assert_eq!(o.sections[0].description, "x = 1");
        assert_eq!(o.sections[0].comment.as_deref(), Some("TODO: fix this"));
    }

    #[test]
    fn bracket_line_is_not_a_heading_in_python() {
        let src = "xs = [1, 2, 3]\nys = [x for x in xs]\n";
        let o = outline_generic(src, &opts("python"));
        check_ok(&o, src);
        assert!(o.sections.iter().all(|s| s.kind != "heading"));
    }

    #[test]
    fn toml_bracket_sections() {
        let src = "[package]\nname = \"rrg\"\n\n[dependencies]\nserde = \"1\"\n";
        let o = outline_generic(src, &opts("toml"));
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 2);
        assert_eq!(o.sections[0].description, "package");
        assert_eq!(o.sections[1].description, "dependencies");
    }

    #[test]
    fn minified_long_line_is_opaque() {
        let long = "x".repeat(20_000);
        let src = format!("{long}\n");
        let o = outline_generic(&src, &opts("javascript"));
        assert_eq!(o.sections.len(), 1);
        assert_eq!(o.sections[0].kind, "minified");
        assert_eq!((o.sections[0].start_line, o.sections[0].end_line), (1, 1));
        check_ok(&o, &src);
    }

    #[test]
    fn oversized_leaf_splits_into_parts() {
        let src: String = (0..320).map(|i| format!("line {i}\n")).collect();
        let o = outline_generic(&src, &opts("text"));
        check_ok(&o, &src);
        assert!(o.splits > 0);
        assert_eq!(o.sections[0].children.len(), 3);
    }

    #[test]
    fn tiny_one_line_runs_merge() {
        // One-line paragraphs (blank-separated) of the same kind merge.
        let src = "a = 1\n\nb = 2\n\nc = 3\n\nd = 4\n\ne = 5\n";
        let o = outline_generic(src, &opts("python"));
        check_ok(&o, &src);
        // Five one-line `code` leaves merge into one group.
        assert_eq!(o.sections.len(), 1);
        assert_eq!(o.sections[0].kind, "code (5 items)");
        assert!(o.merges >= 1);
    }

    #[test]
    fn multiline_block_license_header() {
        let src = "/*\n * Copyright 2026 Someone.\n * Licensed under the MIT license.\n */\n\nint main() { return 0; }\n";
        let o = outline_generic(src, &opts("c"));
        check_ok(&o, src);
        assert_eq!(o.sections[0].kind, "header");
        assert!(o.sections[0].synthetic);
        assert_eq!(o.sections[1].description, "int main() { return 0; }");
        assert_eq!(o.sections[1].comment, None);
    }

    #[test]
    fn multiline_block_comment_attaches() {
        let src = "/*\n * Does the thing.\n * Second sentence here.\n */\nfn work() {}\n";
        let o = outline_generic(src, &opts("rust"));
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 1);
        assert_eq!(o.sections[0].description, "fn work() {}");
        assert_eq!(o.sections[0].comment.as_deref(), Some("Does the thing."));
    }

    #[test]
    fn crlf_and_bom_outline_cleanly() {
        let src = "\u{feff}line one\r\nline two\r\nline three\r\n";
        let o = outline_generic(src, &opts("text"));
        check_ok(&o, src);
        assert_eq!(o.sections[0].description, "line one");
    }

    #[test]
    fn if_else_blocks_become_siblings() {
        let src = "if x:\n    a()\nelse:\n    b()\n";
        let o = outline_generic(src, &opts("python"));
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 2);
        assert_eq!(o.sections[0].description, "if x:");
        assert_eq!(o.sections[1].description, "else:");
    }

    #[test]
    fn ten_thousand_level_indentation_does_not_overflow() {
        // P4 regression test for the P2 known limitation: the old
        // recursive `build_indent`/`finalize_list` overflowed the
        // stack on a very deeply indented file falling back to
        // tier 3. The builder and finalizer are exercised directly
        // at 10,000 levels: the end-to-end path cannot reach that
        // depth through one paragraph, because a 10,000-deep indent
        // chain necessarily has a line over 2,000 chars and becomes
        // one `minified` section (see the test below) — so the
        // indent widths are supplied directly while the lines stay
        // short. No `verify_tree` here: it is O(depth x lines) and
        // takes minutes in debug at this depth; the partition is
        // verified end-to-end at 1,900 levels below.
        let n = 10_000;
        let lines: Vec<String> = (0..n).map(|i| format!("level{i}")).collect();
        let indents: Vec<usize> = (0..n).collect();
        let mut sections = build_indent(&lines, &indents, &[], 0, n - 1, "text");
        finalize_tree(&mut sections, &lines, "text", true);
        assert_eq!(count_all(&sections), n);
        assert_eq!(sections.len(), 1);
        // The deepest section is the last in pre-order.
        let mut flat = Vec::new();
        flatten(&sections, &mut flat);
        assert_eq!(flat.last().unwrap().description, "level9999");
    }

    #[test]
    fn ten_thousand_level_indentation_drops_on_a_small_stack() {
        // Regression test for the Windows stack overflow (tier-3
        // 10,000-level test): construction, finalization, counting
        // and flattening are all iterative and complete on a 1 MiB
        // stack, but dropping the 10,000-deep tree used to recurse
        // once per level through the derived `Drop` and overflow.
        // The drop must stay iterative (see `Section`'s `Drop`
        // impl in model.rs), so the whole body — including the
        // drop — runs on a 1 MiB thread.
        let child = std::thread::Builder::new()
            .stack_size(1 << 20)
            .spawn(|| {
                let n = 10_000;
                let lines: Vec<String> = (0..n).map(|i| format!("level{i}")).collect();
                let indents: Vec<usize> = (0..n).collect();
                let mut sections = build_indent(&lines, &indents, &[], 0, n - 1, "text");
                finalize_tree(&mut sections, &lines, "text", true);
                assert_eq!(count_all(&sections), n);
                assert_eq!(sections.len(), 1);
                let mut flat = Vec::new();
                flatten(&sections, &mut flat);
                assert_eq!(flat.last().unwrap().description, "level9999");
                drop(flat);
                drop(sections);
            })
            .unwrap();
        assert!(
            child.join().is_ok(),
            "10,000-deep tier-3 tree must drop on a 1 MiB stack"
        );
    }

    #[test]
    fn nineteen_hundred_level_indentation_outlines_end_to_end() {
        // End-to-end through `outline_generic` (including the
        // partition check): 1,900 levels is the deepest indent
        // chain that fits the 2,000-char line rule — the longest
        // line is 1,899 spaces + "level1899" = 1,908 chars.
        let mut src = String::new();
        for i in 0..1900 {
            src.push_str(&" ".repeat(i));
            src.push_str(&format!("level{i}\n"));
        }
        let o = outline_generic(&src, &opts("text"));
        assert_eq!(count_all(&o.sections), 1900);
        assert_eq!(o.sections.len(), 1);
        // The deepest section is the last in pre-order.
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert_eq!(flat.last().unwrap().description, "level1899");
        check_ok(&o, &src);
    }

    #[test]
    fn mixed_tabs_spaces_and_lone_cr() {
        // Tabs (width 4), spaces, CRLF, lone CR and blank lines.
        let src = "def a():\n\t\tb()\n\tc()\r\n  d()\re()\n";
        let o = outline_generic(src, &opts("python"));
        check_ok(&o, src);
        assert!(!o.sections.is_empty());
        assert_eq!(o.sections[0].description, "def a():");
    }

    #[test]
    fn comments_only_file_has_sections() {
        let src = "# one\n# two\n# three\n";
        let o = outline_generic(src, &opts("python"));
        check_ok(&o, src);
        assert!(!o.sections.is_empty());
        assert_eq!(o.sections[0].kind, "comment");
    }

    #[test]
    fn fifty_mb_single_line_is_one_minified_section() {
        // A 50 MB single line: one opaque `minified` section, no
        // per-character blow-up beyond the line itself.
        let long = "x".repeat(50_000_000);
        let src = format!("{long}\n");
        let o = outline_generic(&src, &opts("text"));
        assert_eq!(o.sections.len(), 1);
        assert_eq!(o.sections[0].kind, "minified");
        assert_eq!((o.sections[0].start_line, o.sections[0].end_line), (1, 1));
        check_ok(&o, &src);
    }

    #[test]
    fn deep_headings_do_not_overflow() {
        // Heading nesting is bounded by levels 1-6, but a long
        // alternating-level document still exercises build_heading.
        // Kept at 200 headings: heading lookup is O(n^2) in the
        // heading count (each heading scans for its parent), so
        // 2,000 headings takes minutes in debug — realistic
        // documents have tens of headings, and the scaling is
        // documented, not fixed, in P4.
        let mut src = String::new();
        for i in 0..200 {
            src.push_str(&format!("# H{i}\n\nbody {i}\n\n## S{i}\n\nmore {i}\n\n"));
        }
        let o = outline_generic(&src, &opts("markdown"));
        check_ok(&o, &src);
        assert_eq!(o.sections.len(), 200);
    }

    // ---- Round D: indent context across blank lines (gated) ----

    #[test]
    fn yaml_steps_nest_across_blank_line() {
        // docs.yml shape: the named steps are severed from
        // jobs/docs/steps by the blank line before `steps:`.
        // The gated blank-line merge must carry the indent
        // context across it, so the steps nest under `steps:`.
        let src = "on:\n  pull_request:\n    types: [closed]\n\njobs:\n  docs:\n    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n\n    steps:\n      - uses: actions/checkout@v4\n      - uses: actions/setup-node@v4\n      - name: Generate docs\n        run: npm run docs\n      - name: Commit docs\n        run: git commit -m \"docs\"\n";
        let o = outline_generic(src, &opts("yaml"));
        check_ok(&o, src);
        // Two top-level keys: `on:` and `jobs:` (no merging
        // across same-indent paragraphs).
        assert_eq!(o.sections.len(), 2, "on: and jobs: stay separate top-level keys");
        let jobs = o.sections.iter().find(|s| s.description == "jobs:").expect("jobs:");
        let docs = jobs.children.iter().find(|s| s.description == "docs:").expect("docs:");
        let steps = docs.children.iter().find(|s| s.description == "steps:").expect("steps:");
        // The two `- uses:` lines are one leaf (a same-indent run
        // with no body), then the two named steps are headers.
        assert_eq!(steps.children.len(), 3, "uses leaf + 2 named steps under steps:");
        let uses = &steps.children[0];
        assert!(uses.is_leaf(), "uses run is one leaf");
        assert!(uses.description.contains("actions/checkout"), "uses leaf: {:?}", uses.description);
        assert_eq!(uses.members.len(), 2, "both uses lines are members of the leaf");
        assert!(uses.members[1].text.contains("actions/setup-node"), "second uses line");
        let descs: Vec<&str> = steps.children.iter().map(|s| s.description.as_str()).collect();
        assert!(descs.iter().any(|d| d.contains("Generate docs")), "Generate docs step: {descs:?}");
        assert!(descs.iter().any(|d| d.contains("Commit docs")), "Commit docs step: {descs:?}");
    }

    #[test]
    fn yaml_top_level_keys_stay_separate() {
        // Same-indent paragraphs never merge, even for a gated
        // language: top-level keys stay siblings.
        let src = "name: CI\non:\n  push:\n    branches: [main]\n\njobs:\n  build:\n    runs-on: ubuntu-latest\n";
        let o = outline_generic(src, &opts("yaml"));
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 3, "name:, on:, jobs: stay separate");
        assert_eq!(o.sections[0].description, "name: CI");
        assert_eq!(o.sections[1].description, "on:");
        assert_eq!(o.sections[2].description, "jobs:");
    }

    #[test]
    fn markdown_paragraphs_stay_separate_across_blank_lines() {
        // The blank-line merge is gated to indent-structured
        // languages: in prose, blank-line paragraphing is
        // load-bearing and paragraphs stay separate.
        let src = "First paragraph of prose.\n\nSecond paragraph of prose.\n\nThird paragraph.\n";
        let o = outline_generic(src, &opts("markdown"));
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 3, "markdown paragraphs stay separate");
    }

    #[test]
    fn kdoc_block_folds_into_declaration() {
        // A KDoc block directly above a declaration belongs to it:
        // the header walk treats in-block-comment lines as comment
        // lines, so the fun section starts at the `/**` line.
        let src = "/**\n * Sorts the array.\n *\n * @param arr the array\n */\nfun sort(arr: IntArray) {\n    val n = arr.size\n}\n";
        let o = outline_generic(src, &opts("kotlin"));
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 1, "KDoc + fun is one section");
        assert_eq!((o.sections[0].start_line, o.sections[0].end_line), (1, 8));
        assert_eq!(o.sections[0].description, "fun sort(arr: IntArray) {");
    }
}
