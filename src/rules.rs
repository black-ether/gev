//! Shared rules used by every tier (P2 reuses these; they live here,
//! not buried inside tier3).
//!
//! * Deterministic content hash (FNV-1a — std's DefaultHasher is
//!   randomly seeded per process and must never be used for `@hash`).
//! * Line normalization (BOM, CRLF, lone CR), Unicode-safe truncation.
//! * Comment handling: line markers per language, first-sentence
//!   extraction, license-header recognition.
//! * Tree post-processing: oversized-leaf splitting, tiny-run merging.
//! * Tree verification: range invariants + the partition guarantee
//!   (see docs/archive/early-development/ASSUMPTIONS.md for the header/trailer refinement).
//! * Folding: hidden-descendant counts for a depth limit.

use crate::model::Section;

/// FNV-1a 64-bit hash, first 6 hex chars. Deterministic across runs
/// and processes (unlike `std::collections::hash_map::DefaultHasher`,
/// which is randomly seeded per process).
pub fn fnv1a_hex(data: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")[..6].to_string()
}

/// Normalize file text into lines: strip a leading BOM, unify CRLF
/// and lone CR to LF, split. A trailing newline does not create a
/// phantom empty line (`"a\n"` -> `["a"]`). Empty text -> no lines.
pub fn normalize_lines(text: &str) -> Vec<String> {
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    let owned;
    let unified: &str = if stripped.contains('\r') {
        owned = stripped.replace("\r\n", "\n").replace('\r', "\n");
        &owned
    } else {
        stripped
    };
    unified.lines().map(|l| l.to_string()).collect()
}

/// True when the line is empty or whitespace-only.
pub fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// Collapse every run of whitespace to a single space and trim.
pub fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Truncate to at most `max` Unicode scalar values, appending `…`
/// when truncated. Never cuts mid-character (works on `chars()`, so
/// CJK, emoji and combining marks are safe).
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// First sentence of a comment text: up to and including the first
/// `.`, `!` or `?` that is followed by whitespace or end-of-text.
/// When there is no sentence terminator, the whole (trimmed) text.
pub fn first_sentence(text: &str) -> String {
    let text = normalize_ws(text);
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if (c == '.' || c == '!' || c == '?')
            && (i + 1 == chars.len() || chars[i + 1].is_whitespace())
        {
            return chars[..=i].iter().collect();
        }
    }
    text
}

/// Visual indent width of a line's leading whitespace: spaces count 1,
/// tabs advance to the next multiple of 4.
pub fn indent_of(line: &str) -> usize {
    let mut col = 0;
    for c in line.chars() {
        match c {
            ' ' => col += 1,
            '\t' => col = (col / 4 + 1) * 4,
            _ => break,
        }
    }
    col
}

/// Line-comment markers for a language id. Languages with only block
/// comments (HTML, Markdown) return an empty list. Unknown languages
/// accept both `#` and `//`.
pub fn line_comment_markers(lang: &str) -> &'static [&'static str] {
    match lang {
        "python" | "ruby" | "perl" | "r" | "shell" | "yaml" | "toml" | "make" | "dockerfile"
        | "cmake" | "ini" | "elixir" => &["#"],
        "rust" | "javascript" | "typescript" | "tsx" | "go" | "c" | "cpp" | "java" | "csharp"
        | "swift" | "kotlin" | "scala" | "zig" | "dart" | "css" | "scss" | "less" | "php" => &["//"],
        "haskell" | "lua" | "sql" => &["--"],
        "clojure" => &[";"],
        "erlang" => &["%"],
        "html" | "xml" | "markdown" | "json" | "text" => &[],
        _ => &["#", "//"],
    }
}

/// If `line` is a comment line, return its comment text (markers and
/// surrounding decoration stripped). Handles `//`, `///`, `//!`, `#`,
/// `--`, `;`, `%`, and one-line `/* ... */` / `<!-- ... -->` blocks.
/// Returns `None` for non-comment lines.
pub fn strip_comment(line: &str, markers: &[&str]) -> Option<String> {
    let t = line.trim();
    // One-line block comments.
    if t.starts_with("/*") && t.ends_with("*/") && t.len() >= 4 {
        let inner = &t[2..t.len() - 2];
        return Some(normalize_ws(inner.trim_matches(|c| c == '*' || c == ' ')));
    }
    if t.starts_with("<!--") && t.ends_with("-->") && t.len() >= 7 {
        let inner = &t[4..t.len() - 3];
        return Some(normalize_ws(inner));
    }
    for m in markers {
        if let Some(rest) = t.strip_prefix(m) {
            // `/// foo`, `//! foo`, `## foo`: strip repeated marker chars.
            let rest = rest.trim_start_matches(|c| c == '/' || c == '#' || c == '-' || c == '!' || c == '*' || c == ';' || c == '%');
            return Some(normalize_ws(rest));
        }
    }
    None
}

/// True when the line is a comment line for the language.
pub fn is_comment_line(line: &str, lang: &str) -> bool {
    strip_comment(line, line_comment_markers(lang)).is_some()
}

/// First sentence of a comment block (already-stripped texts joined).
/// `None` when the block is empty.
pub fn comment_block_sentence(texts: &[String]) -> Option<String> {
    let joined = normalize_ws(&texts.join(" "));
    if joined.is_empty() {
        None
    } else {
        Some(first_sentence(&joined))
    }
}

/// True when a comment block looks like a license/copyright header.
/// Such headers are never used as a section description (spec) and
/// are kept as their own `header` leaf instead of attaching.
pub fn looks_like_license(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("license") || lower.contains("copyright") || lower.contains("spdx")
}

/// Heuristic: does this line look like code rather than prose?
/// Used only by the generic tier for the `code` vs `text` kind label.
pub fn looks_like_code_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return false;
    }
    for kw in [
        "fn ", "def ", "class ", "import ", "use ", "let ", "const ", "var ", "return ",
        "if ", "for ", "while ", "pub ", "struct ", "enum ", "impl ", "type ", "package ",
        "func ", "func\t", "export ", "from ", "require(", "include ", "#include",
    ] {
        if t.starts_with(kw) {
            return true;
        }
    }
    if t.ends_with(';') || t.ends_with('{') || t.ends_with('}') || t.ends_with(':') {
        return true;
    }
    t.contains(" = ") || t.contains("->") || t.contains("=>") || t.contains("::")
}

/// True when a line closes (or continues) a block at its own indent:
/// `}`, `)`, `]`, `end`, `else`, `elif`, `except`, `finally`, `case`,
/// `default`, `done`, `fi`, `esac`. Used by the generic tier's indent
/// tree to attach trailing closers to their block.
pub fn is_closer_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return false;
    }
    let Some(first) = t.chars().next() else {
        return false;
    };
    if first == '}' || first == ')' || first == ']' {
        return true;
    }
    let word = t.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
    matches!(
        word,
        "end" | "else" | "elif" | "except" | "finally" | "case" | "default" | "done" | "fi" | "esac"
    )
}

/// True when a line holds no code beyond block closers and branch
/// continuations: `}`, `});`, `},`, `)`, `]`, and `} else {` /
/// `} catch {` / `} finally {` (with an optional `if (...)` /
/// `(...)` condition and an optional `{` / `;`). Line-shape-based,
/// not word-based: a real statement such as Python's `else:` does
/// not match (no leading closer, no `{`), and a closer line
/// carrying a trailing comment does not match either. Used by
/// `gap_leaves` (tiers 1 and 2) to fold bare closers into
/// neighbouring sections instead of making them sections.
pub fn is_delimiter_only_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return false;
    }
    // Shape 1: closers only, with an optional trailing `,` or `;`.
    let core = t
        .strip_suffix(',')
        .or_else(|| t.strip_suffix(';'))
        .unwrap_or(t);
    if !core.is_empty() && core.chars().all(|c| matches!(c, '}' | ')' | ']')) {
        return true;
    }
    // Shape 2: `}` + else/catch/finally/while [+ optional `if (...)`
    // / `(...)`] [+ optional `{` / `;`], nothing else.
    let Some(rest) = t.strip_prefix('}') else {
        return false;
    };
    let rest = rest.trim_start();
    let after_kw = ["else", "catch", "finally", "while"].iter().find_map(|k| {
        rest.strip_prefix(k).filter(|r| {
            r.is_empty() || r.starts_with(|c: char| !c.is_alphanumeric() && c != '_')
        })
    });
    let Some(after_kw) = after_kw else {
        return false;
    };
    let mut r = after_kw.trim_start();
    if let Some(after_if) = r.strip_prefix("if").filter(|s| {
        s.is_empty() || s.starts_with(|c: char| !c.is_alphanumeric() && c != '_')
    }) {
        r = after_if.trim_start();
    }
    if r.starts_with('(') {
        // Skip a balanced parenthesised condition.
        let mut depth = 0i32;
        let mut closed = false;
        for (idx, c) in r.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        r = r[idx + 1..].trim_start();
                        closed = true;
                        break;
                    }
                }
                _ => {}
            }
        }
        if !closed {
            return false;
        }
    }
    let r = r.strip_prefix('{').or_else(|| r.strip_prefix(';')).unwrap_or(r);
    r.trim().is_empty()
}

/// First span (start, end — 1-based inclusive) containing `line`,
/// if any. Used to test whether a gap run sits inside one string
/// span (tiers 1 and 2).
pub fn span_containing(spans: &[(usize, usize)], line: usize) -> Option<(usize, usize)> {
    spans.iter().copied().find(|&(s, e)| line >= s && line <= e)
}

/// Estimate tokens as characters / 4 (spec estimate).
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count() / 4
}

// ---------------------------------------------------------------------
// Tree post-processing (split oversized leaves, merge tiny runs).
// ---------------------------------------------------------------------

/// Counts returned by [`postprocess`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PostCounts {
    /// Number of `part k/n` sections created by splitting.
    pub splits: usize,
    /// Number of groups formed by merging tiny one-line runs.
    pub merges: usize,
}

/// Apply the shared post-processing rules to a freshly built tree:
/// split oversized leaves, then merge tiny same-kind one-line runs.
/// `lines` is the file's normalized lines (for part descriptions).
/// `max_section_lines` is clamped to >= 1, `merge_run_min` to >= 2.
pub fn postprocess(
    sections: &mut Vec<Section>,
    lines: &[String],
    max_section_lines: usize,
    merge_run_min: usize,
    standalone_comments: bool,
) -> PostCounts {
    let max_lines = max_section_lines.max(1);
    let merge_min = merge_run_min.max(2);
    let mut counts = PostCounts::default();
    split_sections(sections, lines, max_lines, &mut counts);
    merge_sections(sections, merge_min, standalone_comments, &mut counts);
    counts
}

fn split_sections(
    sections: &mut Vec<Section>,
    lines: &[String],
    max_lines: usize,
    counts: &mut PostCounts,
) {
    // Iterative (explicit stack of levels): a 10,000-deep tree
    // must not overflow. A level is split before its child levels
    // are visited; that is equivalent to the old children-first
    // order, because a node is split only when it is a leaf, and
    // splitting creates leaves that are never re-processed.
    let mut stack: Vec<&mut Vec<Section>> = vec![sections];
    while let Some(level) = stack.pop() {
        for s in level.iter_mut() {
            if s.is_leaf() && s.line_count() > max_lines {
            let len = s.line_count();
            let n = len.div_ceil(max_lines);
            // Comment-ness of every line in the leaf
            // (block-comment aware), and the end of its leading
            // comment block: no split may start inside it.
            let commentish = comment_lines(lines, s.start_line, s.end_line);
            let comment_end =
                leading_comment_block_end(lines, s.start_line, s.end_line, &commentish);
            let mut parts = Vec::with_capacity(n);
            let mut cur = s.start_line;
            let mut remaining_parts = n;
            for k in 1..=n {
                let end = if k == n {
                    // Last part takes the rest, so the parts tile
                    // the leaf exactly even when earlier boundaries
                    // moved off the arithmetic grid.
                    s.end_line
                } else {
                    // Near-equal target over what is left (not the
                    // original grid: earlier blank-line moves shift
                    // the remainder), then the boundary choice.
                    let remaining_len = s.end_line - cur + 1;
                    let size = remaining_len.div_ceil(remaining_parts);
                    let arith_end = cur + size - 1;
                    choose_split_end(
                        lines,
                        cur,
                        arith_end,
                        s.end_line,
                        max_lines,
                        remaining_parts - 1,
                        if k == 1 { comment_end } else { 0 },
                    )
                };
                let desc = part_description(
                    lines,
                    cur,
                    end,
                    &commentish,
                    s.start_line,
                    k == 1,
                    &s.description,
                );
                let mut part = Section::new(&format!("part {k}/{n}"), &desc, cur, end);
                part.synthetic = true;
                // Split parts sit at the leaf's structural position,
                // so they keep its skipped wrappers; when the split
                // leaf is itself a wrapper, the parts record it too
                // (their parent is the wrapper).
                part.skipped = s.skipped.clone();
                if s.synthetic && is_wrapper_label(&s.kind) {
                    part.skipped.push(s.kind.clone());
                }
                parts.push(part);
                cur = end + 1;
                remaining_parts -= 1;
            }
                counts.splits += n;
                s.children = parts;
            }
        }
        for s in level.iter_mut() {
            stack.push(&mut s.children);
        }
    }
}

/// Kind labels of synthetic wrapper parents (the labels
/// `tier1::wrapper_kind_label` produces). A synthetic section with
/// one of these kinds is a wrapper, not a declaration: a real
/// section with the same label (an Elixir `call` def, a `struct`
/// definition) is never synthetic, so the flag distinguishes them.
/// Used when split parts inherit their parent's `skipped` record.
fn is_wrapper_label(kind: &str) -> bool {
    matches!(
        kind,
        "if" | "else" | "elseif" | "for" | "while" | "do" | "switch" | "match" | "loop"
            | "try" | "catch" | "finally" | "with" | "unless" | "until" | "select"
            | "begin" | "case" | "rescue" | "ensure" | "object" | "table" | "struct"
            | "composite" | "array" | "call" | "closure" | "lambda"
    )
}

/// Comment-ness of each line in `[start, end]` (1-based inclusive),
/// language-agnostic: line comments (`//`, `#`, `--`, `;`, `%`),
/// one-line and multi-line block comments (`/* ... */`,
/// `<!-- ... -->`). A line is comment-ish only when it holds no code
/// outside the comment: `/* c */ int x;` is code, and code after a
/// block closer on the same line is code. `split_sections` has no
/// language, so this is deliberately a superset heuristic — a line
/// misread as a comment only shifts a part description or a split
/// point, never a range. (A `#[derive]`-style attribute line reads
/// as a comment: for descriptions that only skips the attribute in
/// favour of the declaration line, which is the wanted text.)
fn comment_lines(lines: &[String], start: usize, end: usize) -> Vec<bool> {
    let mut out = Vec::with_capacity(end - start + 1);
    // Closer of the block comment currently open, if any.
    let mut in_block: Option<&str> = None;
    for n in start..=end {
        let t = lines[n - 1].trim();
        let is_c: bool;
        if let Some(close) = in_block {
            // Inside a block comment: comment-ish up to the closer;
            // code after the closer makes the line code.
            match t.find(close) {
                Some(p) => {
                    is_c = t[p + close.len()..].trim().is_empty();
                    in_block = None;
                }
                None => {
                    is_c = true;
                }
            }
        } else if t.starts_with("/*") || t.starts_with("<!--") {
            let (open, close) = if t.starts_with("/*") {
                ("/*", "*/")
            } else {
                ("<!--", "-->")
            };
            match t[open.len()..].find(close) {
                Some(p) => {
                    // One-line block: comment-ish only when nothing
                    // follows the closer.
                    is_c = t[open.len() + p + close.len()..].trim().is_empty();
                }
                None => {
                    is_c = true;
                    in_block = Some(close);
                }
            }
        } else {
            is_c = ["//", "#", "--", ";", "%"].iter().any(|m| t.starts_with(m));
        }
        out.push(is_c);
    }
    out
}

/// Last line of the leaf's leading comment block: scan from `start`
/// while lines are comment-ish or blank; the block end is the last
/// comment-ish line seen (`start - 1` when the leaf starts with
/// code). Blank lines inside the block do not end it (a doc comment
/// split by blank lines is still one block).
fn leading_comment_block_end(lines: &[String], start: usize, end: usize, commentish: &[bool]) -> usize {
    let mut block_end = start - 1;
    for n in start..=end {
        if commentish[n - start] {
            block_end = n;
        } else if !is_blank(&lines[n - 1]) {
            break;
        }
    }
    block_end
}

/// Choose the end line of a chunk that is not the last: prefer a
/// blank line near the arithmetic end, never before the
/// leading-comment floor, and always feasible — the chunk stays
/// within `max_lines` and the remaining lines still fit the parts
/// after it (each at least one line, at most `max_lines`). Falls
/// back to the arithmetic end when no blank line qualifies, or
/// when the floor itself is infeasible (a leading comment block
/// longer than `max_lines` cannot be kept whole — the split inside
/// it is unavoidable).
fn choose_split_end(
    lines: &[String],
    cur: usize,
    arith_end: usize,
    leaf_end: usize,
    max_lines: usize,
    parts_after: usize,
    floor: usize,
) -> usize {
    // Feasible window for the boundary: at least one line in the
    // chunk, at most `max_lines`, at least one line per part after,
    // and the remainder within the parts-after capacity.
    let lo = cur
        .max(floor)
        .max(leaf_end.saturating_sub(parts_after * max_lines));
    let hi = (cur + max_lines - 1).min(leaf_end - parts_after);
    let target = arith_end.max(floor);
    let target = if target <= hi { target } else { arith_end };
    // Blank lines near the target (within half a max chunk either
    // way), nearest first, ties to the earlier line; a blank on the
    // chunk's first line is not a split point (it would make a
    // one-line blank chunk).
    let w = max_lines / 2;
    let blo = target.saturating_sub(w).max(lo);
    let bhi = (target + w).min(hi);
    let mut best: Option<usize> = None;
    for b in blo..=bhi {
        if b > cur && is_blank(&lines[b - 1]) {
            let d = b.abs_diff(target);
            match best {
                None => best = Some(b),
                Some(prev)
                    if d < prev.abs_diff(target)
                        || (d == prev.abs_diff(target) && b < prev) =>
                {
                    best = Some(b)
                }
                _ => {}
            }
        }
    }
    best.unwrap_or(target)
}

/// Description of a split part: the first non-blank, non-comment,
/// non-closer line of the chunk; for part 1, the parent's
/// declaration line when the chunk holds no such line (an
/// all-comment first chunk); otherwise the chunk's first non-blank
/// line, then the parent's description.
fn part_description(
    lines: &[String],
    start: usize,
    end: usize,
    commentish: &[bool],
    leaf_start: usize,
    first_part: bool,
    parent_desc: &str,
) -> String {
    for n in start..=end {
        let line = &lines[n - 1];
        if is_blank(line) || commentish[n - leaf_start] || is_closer_line(line) {
            continue;
        }
        return normalize_ws(line);
    }
    if first_part {
        return parent_desc.to_string();
    }
    (start..=end)
        .find(|&n| !is_blank(&lines[n - 1]))
        .map(|n| normalize_ws(&lines[n - 1]))
        .unwrap_or_else(|| parent_desc.to_string())
}

/// Kinds whose one-line leaves may merge into `kind (N items)` groups.
/// Headings, minified sections and license headers never merge.
/// With standalone comments on, `comment` leaves never merge: the
/// flag exists to show each comment as its own section, and merging
/// runs of them back into one group would hide exactly that.
fn mergeable_kind(kind: &str, standalone_comments: bool) -> bool {
    if standalone_comments && kind == "comment" {
        return false;
    }
    matches!(kind, "text" | "code" | "comment")
}

fn merge_sections(
    sections: &mut Vec<Section>,
    merge_min: usize,
    standalone_comments: bool,
    counts: &mut PostCounts,
) {
    // Iterative (explicit stack of levels): a 10,000-deep tree must
    // not overflow. Merging a level before its child levels is
    // equivalent: merged groups span several lines, so they can
    // never join a merge run at the parent level, and merging does
    // not change whether a node is a leaf.
    let mut stack: Vec<&mut Vec<Section>> = vec![sections];
    while let Some(level) = stack.pop() {
        merge_level(level, merge_min, standalone_comments, counts);
        for s in level.iter_mut() {
            stack.push(&mut s.children);
        }
    }
}

fn merge_level(
    sections: &mut Vec<Section>,
    merge_min: usize,
    standalone_comments: bool,
    counts: &mut PostCounts,
) {
    let mut i = 0;
    while i < sections.len() {
        let s = &sections[i];
        if !s.is_leaf() || s.start_line != s.end_line || !mergeable_kind(&s.kind, standalone_comments) {
            i += 1;
            continue;
        }
        let kind = s.kind.clone();
        let mut j = i + 1;
        while j < sections.len() {
            let t = &sections[j];
            if t.is_leaf() && t.start_line == t.end_line && t.kind == kind {
                j += 1;
            } else {
                break;
            }
        }
        let run = j - i;
        if run >= merge_min {
            let first = &sections[i];
            let last = &sections[j - 1];
            let mut merged = Section::new(
                &format!("{kind} ({run} items)"),
                &first.description.clone(),
                first.start_line,
                last.end_line,
            );
            merged.comment.clone_from(&first.comment);
            merged.comment_origin = first.comment_origin;
            merged.comment_lines = first.comment_lines;
            merged.synthetic = true;
            merged.gap = sections[i..j].iter().all(|s| s.gap);
            // The grouped items are recoverable as `members`
            // (line, text, kind each); the count lives in
            // `members.len()`, not just in the kind string.
            merged.members = sections[i..j]
                .iter()
                .map(|s| crate::model::Member {
                    line: s.start_line,
                    text: s.description.clone(),
                    kind: s.kind.clone(),
                })
                .collect();
            counts.merges += 1;
            sections.splice(i..j, [merged]);
        }
        i += 1;
    }
}

// ---------------------------------------------------------------------
// Tree verification.
// ---------------------------------------------------------------------

/// Verify range + partition invariants for a finalized tree:
/// * every section range is 1-based inclusive inside `[1, total_lines]`
///   with `start <= end`;
/// * children are sorted, non-overlapping, nested inside the parent;
/// * every non-blank line is covered exactly once — by a leaf section,
///   or as a header/trailer line of the nearest ancestor section
///   (lines inside a section's range but in no child's range);
/// * blank lines are covered at most once.
/// Returns `Err(message)` on the first violation.
pub fn verify_tree(sections: &[Section], total_lines: usize, lines: &[String]) -> Result<(), String> {
    if total_lines == 0 {
        if sections.is_empty() {
            return Ok(());
        }
        return Err("non-empty tree for an empty file".to_string());
    }
    let mut cover = vec![0u32; total_lines + 1];
    // Iterative (explicit frame stack): a 10,000-deep tree must not
    // overflow. One frame per level, holding that level's
    // sibling state (position + previous sibling's end).
    struct Frame<'a> {
        sections: &'a [Section],
        idx: usize,
        parent: Option<(usize, usize)>,
        prev_end: Option<usize>,
    }
    let mut stack = vec![Frame { sections, idx: 0, parent: None, prev_end: None }];
    while let Some(frame) = stack.last_mut() {
        let Some(s) = frame.sections.get(frame.idx) else {
            stack.pop();
            continue;
        };
        let (start, end) = (s.start_line, s.end_line);
        let children: &[Section] = &s.children;
        let parent = frame.parent;
        let prev_end = frame.prev_end;
        if start == 0 || end == 0 {
            return Err(format!("section `{}` has a 0 line number", s.description));
        }
        if start > end {
            return Err(format!("section `{}` has inverted range L{start}-{end}", s.description));
        }
        if end > total_lines {
            return Err(format!(
                "section `{}` ends at L{end} beyond file end L{total_lines}",
                s.description
            ));
        }
        if let Some((ps, pe)) = parent {
            if start < ps || end > pe {
                return Err(format!(
                    "section `{}` L{start}-{end} escapes parent L{ps}-{pe}",
                    s.description
                ));
            }
        }
        if let Some(pe) = prev_end {
            if start <= pe {
                return Err(format!("sibling sections overlap near L{start}"));
            }
        }
        frame.prev_end = Some(end);
        frame.idx += 1;
        // Lines in this section's range but in no child's range are
        // this section's own (header/trailer) lines.
        for line in start..=end {
            let in_child = children.iter().any(|c| line >= c.start_line && line <= c.end_line);
            if !in_child {
                cover[line] += 1;
            }
        }
        if !children.is_empty() {
            stack.push(Frame {
                sections: children,
                idx: 0,
                parent: Some((start, end)),
                prev_end: None,
            });
        }
    }
    for (idx, line) in lines.iter().enumerate() {
        let n = idx + 1;
        if !is_blank(line) {
            if cover[n] != 1 {
                return Err(format!(
                    "non-blank line L{n} is covered {} times (expected exactly once)",
                    cover[n]
                ));
            }
        } else if cover[n] > 1 {
            return Err(format!("blank line L{n} is covered {} times", cover[n]));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Folding.
// ---------------------------------------------------------------------

/// Set `hidden_descendants` on every section for a depth limit:
/// a shown section's hidden count is the number of descendants
/// deeper than `depth_limit` (top-level sections are depth 1).
/// `depth_limit == 0` hides everything below the header.
/// Iterative: totals and hidden counts are computed bottom-up over
/// a post-order traversal, keyed by section address (sections do
/// not move during the computation), then applied in a second
/// pass — a 10,000-deep tree must not overflow.
pub fn compute_hidden_counts(sections: &mut [Section], depth_limit: usize) {
    use std::collections::HashMap;
    // Post-order: children before parents. `results` maps a
    // section's address to (total descendants, hidden descendants).
    let mut results: HashMap<*const Section, (usize, usize)> = HashMap::new();
    let mut stack: Vec<(&Section, usize, bool)> = sections.iter().map(|s| (s, 1, false)).collect();
    while let Some((s, depth, visited)) = stack.pop() {
        if !visited {
            stack.push((s, depth, true));
            for c in s.children.iter().rev() {
                stack.push((c, depth + 1, false));
            }
        } else {
            let mut total = 0;
            let mut hidden = 0;
            for c in &s.children {
                let (ct, ch) = results[&(c as *const Section)];
                total += 1 + ct;
                if depth + 1 > depth_limit {
                    hidden += 1 + ct;
                } else {
                    hidden += ch;
                }
            }
            results.insert(s as *const Section, (total, hidden));
        }
    }
    // Apply.
    let mut apply: Vec<&mut Section> = sections.iter_mut().collect();
    while let Some(s) = apply.pop() {
        let (_, hidden) = results[&(s as *const Section)];
        s.hidden_descendants = hidden;
        apply.extend(s.children.iter_mut());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(kind: &str, start: usize, end: usize) -> Section {
        Section::new(kind, "x", start, end)
    }

    #[test]
    fn fnv_hash_is_deterministic() {
        let a = fnv1a_hex(b"hello world");
        let b = fnv1a_hex(b"hello world");
        assert_eq!(a, b);
        assert_eq!(a.len(), 6);
        assert_ne!(a, fnv1a_hex(b"hello worle"));
    }

    #[test]
    fn normalize_lines_handles_bom_crlf_and_lone_cr() {
        let lines = normalize_lines("\u{feff}a\r\nb\rc\n");
        assert_eq!(lines, vec!["a", "b", "c"]);
        assert!(normalize_lines("").is_empty());
        assert_eq!(normalize_lines("a\n"), vec!["a"]);
    }

    #[test]
    fn truncate_is_unicode_safe() {
        // CJK (3 bytes each), emoji, combining mark.
        let s = "你好世界🎉éx";
        assert_eq!(truncate(s, 3), "你好世…");
        assert_eq!(truncate(s, 100), s);
        // Never splits a multi-byte char: every char boundary is kept.
        let t = truncate("🎉🎉🎉", 2);
        assert_eq!(t, "🎉🎉…");
        assert_eq!(t.chars().count(), 3);
    }

    #[test]
    fn first_sentence_rules() {
        assert_eq!(first_sentence("Hello world. More text."), "Hello world.");
        assert_eq!(first_sentence("No terminator here"), "No terminator here");
        assert_eq!(first_sentence("Wow! Really? Yes."), "Wow!");
        assert_eq!(first_sentence("Version 2.0 released today."), "Version 2.0 released today.");
    }

    #[test]
    fn strip_comment_variants() {
        assert_eq!(strip_comment("// hello", &["//"]), Some("hello".to_string()));
        assert_eq!(strip_comment("/// doc text", &["//"]), Some("doc text".to_string()));
        assert_eq!(strip_comment("//! module docs", &["//"]), Some("module docs".to_string()));
        assert_eq!(strip_comment("# comment", &["#"]), Some("comment".to_string()));
        assert_eq!(strip_comment("/* block */", &["//"]), Some("block".to_string()));
        assert_eq!(strip_comment("let x = 1;", &["//"]), None);
    }

    #[test]
    fn delimiter_only_line_shapes() {
        // Bare closers and branch continuations (P4-3).
        for line in [
            "}",
            "});",
            "},",
            ")",
            "];",
            "})",
            "} else {",
            "} else if (x) {",
            "} catch (e) {",
            "} catch {",
            "} finally {",
            "} while (x);",
            "} else",
            "    });   ",
        ] {
            assert!(is_delimiter_only_line(line), "{line:?} must be delimiter-only");
        }
        // Real statements and decorated closers must NOT match:
        // the predicate is line-shape-based, not word-based.
        for line in [
            "",
            "else:",
            "end",
            "} else foo",
            "let x = 1;",
            "} // comment",
            "} else { // c",
            "foo();",
            "} else if x {",
            "x = }",
            "} else (x) y",
        ] {
            assert!(!is_delimiter_only_line(line), "{line:?} must NOT be delimiter-only");
        }
    }

    #[test]
    fn split_never_starts_inside_leading_doc_comment() {
        // P1-4/5: a leaf whose first 120 lines are a `/** ... */`
        // doc comment must not split inside the comment: part 1
        // covers the whole comment, no part is titled `/**`, and
        // part 2 starts after the comment on the declaration line.
        let mut lines: Vec<String> = Vec::new();
        lines.push("/**".to_string());
        for i in 0..118 {
            lines.push(format!(" * doc line {i}"));
        }
        lines.push(" */".to_string());
        lines.push("fn f() {".to_string());
        for i in 0..198 {
            lines.push(format!("    let x{i} = {i};"));
        }
        lines.push("}".to_string());
        assert_eq!(lines.len(), 320);
        let mut s = leaf("fn", 1, 320);
        s.description = "fn f() {".to_string();
        let mut sections = vec![s];
        let counts = postprocess(&mut sections, &lines, 150, 4, false);
        assert_eq!(counts.splits, 3);
        let parts = &sections[0].children;
        assert_eq!(parts.len(), 3);
        // Part 1 covers the whole leading comment block.
        assert_eq!((parts[0].start_line, parts[0].end_line), (1, 120));
        // No part is titled with a comment opener/closer line.
        for p in parts {
            assert!(
                !p.description.starts_with("/**")
                    && !p.description.starts_with('*')
                    && p.description != "*/",
                "part titled with a comment line: {:?}",
                p.description
            );
        }
        // Part 1 falls back to the parent's declaration line.
        assert_eq!(parts[0].description, "fn f() {");
        // Part 2 starts after the comment, on the declaration line.
        assert_eq!(parts[1].start_line, 121);
        assert_eq!(parts[1].description, "fn f() {");
        // Every part is within the size cap.
        assert!(parts.iter().all(|p| p.line_count() <= 150));
    }

    #[test]
    fn split_prefers_blank_lines() {
        // Split points prefer blank lines near the arithmetic
        // boundary: with blanks at L100 and L110 and an arithmetic
        // end of L107, part 1 ends at L110 (the nearer blank), not
        // L107 — and the parts still tile the leaf exactly.
        let mut lines: Vec<String> = Vec::new();
        for i in 0..320 {
            if i == 99 || i == 109 {
                lines.push(String::new());
            } else {
                lines.push(format!("line {i}"));
            }
        }
        let mut sections = vec![leaf("code", 1, 320)];
        let counts = postprocess(&mut sections, &lines, 150, 4, false);
        assert_eq!(counts.splits, 3);
        let parts = &sections[0].children;
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].end_line, 110, "part 1 must end at the nearer blank line");
        assert_eq!(parts[0].start_line, 1);
        assert_eq!(parts[1].start_line, 111);
        assert_eq!(parts[2].end_line, 320);
        assert!(parts.iter().all(|p| p.line_count() <= 150));
    }

    #[test]
    fn split_oversized_leaf_creates_parts() {
        let lines: Vec<String> = (0..320).map(|i| format!("line {i}")).collect();
        let mut sections = vec![leaf("code", 1, 320)];
        let counts = postprocess(&mut sections, &lines, 150, 4, false);
        assert_eq!(counts.splits, 3);
        assert_eq!(sections[0].children.len(), 3);
        assert_eq!(sections[0].children[0].kind, "part 1/3");
        assert_eq!(sections[0].children[2].kind, "part 3/3");
        assert!(sections[0].children.iter().all(|p| p.line_count() <= 150));
        assert!(sections[0].children.iter().all(|p| p.synthetic));
    }

    #[test]
    fn merge_tiny_runs() {
        let lines: Vec<String> = (0..6).map(|i| format!("line {i}")).collect();
        let mut sections: Vec<Section> = (0..6).map(|i| leaf("code", i + 1, i + 1)).collect();
        let counts = postprocess(&mut sections, &lines, 150, 4, false);
        assert_eq!(counts.merges, 1);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].kind, "code (6 items)");
        assert_eq!((sections[0].start_line, sections[0].end_line), (1, 6));
    }

    #[test]
    fn merge_tiny_runs_populates_members() {
        // A merged group records its grouped items as `members`
        // (line, text, kind each), so the items are recoverable
        // beyond the count embedded in the kind string.
        let lines: Vec<String> = (0..6).map(|i| format!("line {i}")).collect();
        let mut sections: Vec<Section> = (0..6)
            .map(|i| {
                let mut s = leaf("code", i + 1, i + 1);
                s.description = format!("line {i}");
                s
            })
            .collect();
        let counts = postprocess(&mut sections, &lines, 150, 4, false);
        assert_eq!(counts.merges, 1);
        assert_eq!(sections.len(), 1);
        let members = &sections[0].members;
        assert_eq!(members.len(), 6);
        assert_eq!(members[0].line, 1);
        assert_eq!(members[0].text, "line 0");
        assert_eq!(members[0].kind, "code");
        assert_eq!(members[5].line, 6);
        assert_eq!(members[5].text, "line 5");
    }

    #[test]
    fn merge_requires_min_run_and_same_kind() {
        let lines: Vec<String> = (0..3).map(|i| format!("line {i}")).collect();
        let mut sections: Vec<Section> = (0..3).map(|i| leaf("code", i + 1, i + 1)).collect();
        let counts = postprocess(&mut sections, &lines, 150, 4, false);
        assert_eq!(counts.merges, 0);
        assert_eq!(sections.len(), 3);
    }

    #[test]
    fn standalone_comments_keep_comment_runs_unmerged() {
        // Four consecutive one-line `comment` leaves merge into one
        // `comment (4 items)` group by default — but with standalone
        // comments on, each comment stays its own section.
        let lines: Vec<String> = (0..4).map(|i| format!("line {i}")).collect();
        let mut sections: Vec<Section> = (0..4).map(|i| leaf("comment", i + 1, i + 1)).collect();
        let counts = postprocess(&mut sections, &lines, 150, 4, true);
        assert_eq!(counts.merges, 0);
        assert_eq!(sections.len(), 4);
        assert!(sections.iter().all(|s| s.kind == "comment"));
        let mut sections: Vec<Section> = (0..4).map(|i| leaf("comment", i + 1, i + 1)).collect();
        let counts = postprocess(&mut sections, &lines, 150, 4, false);
        assert_eq!(counts.merges, 1);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].kind, "comment (4 items)");
    }

    #[test]
    fn verify_tree_accepts_nested_with_header_lines() {
        // Parent L1-5, child L2-3: L1/L4-5 are the parent's own lines.
        let mut parent = leaf("fn", 1, 5);
        parent.children = vec![leaf("code", 2, 3)];
        let sections = vec![parent];
        let lines: Vec<String> = (0..5).map(|i| format!("line {i}")).collect();
        assert!(verify_tree(&sections, 5, &lines).is_ok());
    }

    #[test]
    fn verify_tree_rejects_uncovered_line() {
        let sections = vec![leaf("code", 1, 2)];
        let lines: Vec<String> = (0..4).map(|i| format!("line {i}")).collect();
        assert!(verify_tree(&sections, 4, &lines).is_err());
    }

    #[test]
    fn verify_tree_rejects_overlapping_siblings() {
        let sections = vec![leaf("code", 1, 3), leaf("code", 3, 5)];
        let lines: Vec<String> = (0..5).map(|i| format!("line {i}")).collect();
        assert!(verify_tree(&sections, 5, &lines).is_err());
    }

    #[test]
    fn hidden_counts_fold_at_limit() {
        let mut root = leaf("fn", 1, 10);
        let mut child = leaf("code", 2, 9);
        child.children = vec![leaf("code", 3, 4), leaf("code", 5, 6)];
        root.children = vec![child];
        let mut sections = vec![root];
        compute_hidden_counts(&mut sections, 1);
        assert_eq!(sections[0].hidden_descendants, 3);
        compute_hidden_counts(&mut sections, 2);
        assert_eq!(sections[0].hidden_descendants, 2);
        assert_eq!(sections[0].children[0].hidden_descendants, 2);
        compute_hidden_counts(&mut sections, 3);
        assert_eq!(sections[0].hidden_descendants, 0);
    }
}
