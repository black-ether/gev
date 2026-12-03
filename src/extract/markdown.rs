//! Module A: Markdown heading extraction.
//!
//! This module extracts the complete heading hierarchy from Markdown
//! content. It deliberately does **not** render an outline and does
//! not discard headings when a caller chooses a shallower initial
//! level: [`MarkdownDocument::suggested_initial_level`] is only a
//! selection helper, and [`MarkdownDocument::headings_at_level`]
//! returns a flat view over the preserved hierarchy.

use std::collections::BTreeMap;

use serde::Serialize;

use super::common::{LineRange, SourceInput};

/// How a heading was written in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkdownHeadingKind {
    /// `#` through `######`.
    Atx,
    /// A paragraph line underlined by `===` or `---`.
    Setext,
}

/// One extracted Markdown heading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MarkdownHeading {
    /// Heading level, 1 through 6.
    pub level: u8,
    /// Heading title without ATX markers or a Setext underline.
    pub title: String,
    /// ATX or Setext syntax used by the heading.
    pub kind: MarkdownHeadingKind,
    /// Lines occupied by the heading itself. A Setext heading spans
    /// its title and underline lines; an ATX heading spans one line.
    pub heading_range: LineRange,
    /// Lines from the heading through the line before the next
    /// heading of the same or a higher level, with trailing blank
    /// lines removed (the prototype's section convention).
    pub section_range: LineRange,
    /// Index of the parent heading in
    /// [`MarkdownDocument::headings`], or `None` for a root.
    pub parent: Option<usize>,
    /// Indices of direct children in
    /// [`MarkdownDocument::headings`], in source order.
    pub children: Vec<usize>,
    /// 1-based hierarchy depth (roots are depth 1). This is not the
    /// same as heading level when a document skips levels.
    pub depth: usize,
}

/// A node in the complete heading tree. It stores a heading index
/// rather than duplicating heading data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MarkdownTreeNode {
    /// Index into [`MarkdownDocument::headings`].
    pub heading: usize,
    /// Child nodes in source order.
    pub children: Vec<MarkdownTreeNode>,
}

/// Complete Markdown extraction result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MarkdownDocument {
    /// Total normalized lines in the input.
    pub total_lines: usize,
    /// All headings in source order, with the complete hierarchy
    /// represented by parent/child indices.
    pub headings: Vec<MarkdownHeading>,
    /// Root nodes of the complete hierarchy.
    pub tree: Vec<MarkdownTreeNode>,
    /// Range from the first heading to the end of the last heading's
    /// section, if the document has any headings.
    pub document_range: Option<LineRange>,
    /// The prototype's automatic initial-level choice: the shallowest
    /// level containing more than one heading, falling back to the
    /// shallowest level present. This is a selection hint only; no
    /// headings are removed from `headings` or `tree`.
    pub suggested_initial_level: Option<u8>,
}

impl MarkdownDocument {
    /// Flat view of headings at exactly `level`, in source order.
    /// This is a view over the complete extraction, not a reparse.
    pub fn headings_at_level(&self, level: u8) -> Vec<&MarkdownHeading> {
        self.headings.iter().filter(|h| h.level == level).collect()
    }

    /// Flat view at the suggested level, or at an explicitly supplied
    /// level when `forced` is present.
    pub fn selected_headings(&self, forced: Option<u8>) -> Vec<&MarkdownHeading> {
        match forced.or(self.suggested_initial_level) {
            Some(level) => self.headings_at_level(level),
            None => Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct RawHeading {
    level: u8,
    title: String,
    kind: MarkdownHeadingKind,
    heading_range: LineRange,
}

/// Extract the complete Markdown heading hierarchy from `input`.
pub fn extract_markdown(input: SourceInput<'_>) -> MarkdownDocument {
    let lines = input.lines();
    let raw = scan_headings(&lines);
    let mut headings: Vec<MarkdownHeading> = Vec::with_capacity(raw.len());

    for (idx, heading) in raw.iter().enumerate() {
        let mut end = lines.len();
        for following in &raw[idx + 1..] {
            if following.level <= heading.level {
                end = following.heading_range.start - 1;
                break;
            }
        }
        while end > heading.heading_range.start && lines[end - 1].trim().is_empty() {
            end -= 1;
        }
        headings.push(MarkdownHeading {
            level: heading.level,
            title: heading.title.clone(),
            kind: heading.kind,
            heading_range: heading.heading_range,
            section_range: LineRange::new(heading.heading_range.start, end),
            parent: None,
            children: Vec::new(),
            depth: 1,
        });
    }

    // Build parent/child links with a stack of currently open
    // headings. A heading's parent is the nearest preceding heading
    // with a strictly smaller level number.
    let mut stack: Vec<usize> = Vec::new();
    for idx in 0..headings.len() {
        while let Some(&top) = stack.last() {
            if headings[top].level >= headings[idx].level {
                stack.pop();
            } else {
                break;
            }
        }
        if let Some(&parent) = stack.last() {
            headings[idx].parent = Some(parent);
            headings[idx].depth = headings[parent].depth + 1;
            headings[parent].children.push(idx);
        }
        stack.push(idx);
    }

    let tree = build_tree(&headings, None);
    let document_range = match (headings.first(), headings.last()) {
        (Some(first), Some(last)) => Some(LineRange::new(
            first.heading_range.start,
            last.section_range.end,
        )),
        _ => None,
    };

    MarkdownDocument {
        total_lines: lines.len(),
        suggested_initial_level: suggested_level(&raw),
        headings,
        tree,
        document_range,
    }
}

fn build_tree(headings: &[MarkdownHeading], parent: Option<usize>) -> Vec<MarkdownTreeNode> {
    let roots: Vec<usize> = match parent {
        None => headings
            .iter()
            .enumerate()
            .filter(|(_, heading)| heading.parent.is_none())
            .map(|(idx, _)| idx)
            .collect(),
        Some(idx) => headings[idx].children.clone(),
    };
    roots
        .into_iter()
        .map(|idx| MarkdownTreeNode {
            heading: idx,
            children: build_tree(headings, Some(idx)),
        })
        .collect()
}

fn suggested_level(raw: &[RawHeading]) -> Option<u8> {
    let mut counts: BTreeMap<u8, usize> = BTreeMap::new();
    for heading in raw {
        *counts.entry(heading.level).or_default() += 1;
    }
    for (level, count) in &counts {
        if *count > 1 {
            return Some(*level);
        }
    }
    counts.keys().next().copied()
}

fn scan_headings(lines: &[String]) -> Vec<RawHeading> {
    let mut headings = Vec::new();
    let mut i = 0usize;

    // YAML front matter at the very top is skipped, matching the
    // prototype. An unterminated block consumes the document.
    if lines.first().map(|line| line.trim()) == Some("---") {
        let mut j = 1usize;
        while j < lines.len() && !matches!(lines[j].trim(), "---" | "...") {
            j += 1;
        }
        if j >= lines.len() {
            return headings;
        }
        i = j + 1;
    }

    let mut fence: Option<(char, usize)> = None;
    let mut previous_was_setext_underline = false;
    while i < lines.len() {
        let line = &lines[i];

        if let Some((fence_char, fence_len)) = fence {
            if is_fence_close(line, fence_char, fence_len) {
                fence = None;
            }
            i += 1;
            continue;
        }
        if let Some(open) = fence_open(line) {
            fence = Some(open);
            i += 1;
            continue;
        }

        if let Some((level, title)) = parse_atx(line) {
            headings.push(RawHeading {
                level,
                title,
                kind: MarkdownHeadingKind::Atx,
                heading_range: LineRange::new(i + 1, i + 1),
            });
            previous_was_setext_underline = false;
            i += 1;
            continue;
        }

        let setext_level = if is_setext_underline(line, '=') {
            Some(1)
        } else if is_setext_underline(line, '-') {
            Some(2)
        } else {
            None
        };
        if let Some(level) = setext_level {
            if i > 0 && !previous_was_setext_underline {
                let previous = &lines[i - 1];
                let title = previous.trim();
                if !title.is_empty()
                    && !title.starts_with('#')
                    && !title.starts_with('>')
                    && fence_open(previous).is_none()
                    && !is_list_marker(previous)
                {
                    headings.push(RawHeading {
                        level,
                        title: title.to_string(),
                        kind: MarkdownHeadingKind::Setext,
                        heading_range: LineRange::new(i, i + 1),
                    });
                    previous_was_setext_underline = true;
                    i += 1;
                    continue;
                }
            }
        }
        previous_was_setext_underline = false;
        i += 1;
    }
    headings
}

fn leading_spaces(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ').count()
}

fn fence_run(line: &str) -> Option<(char, usize, &str)> {
    if leading_spaces(line) > 3 {
        return None;
    }
    let rest = line.trim_start_matches(' ');
    let first = rest.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = rest.chars().take_while(|c| *c == first).count();
    if len < 3 {
        return None;
    }
    Some((first, len, &rest[len..]))
}

fn fence_open(line: &str) -> Option<(char, usize)> {
    fence_run(line).map(|(ch, len, _)| (ch, len))
}

fn is_fence_close(line: &str, fence_char: char, fence_len: usize) -> bool {
    match fence_run(line) {
        Some((ch, len, rest)) => {
            ch == fence_char && len >= fence_len && rest.trim_matches([' ', '\t']).is_empty()
        }
        None => false,
    }
}

fn parse_atx(line: &str) -> Option<(u8, String)> {
    if leading_spaces(line) > 3 {
        return None;
    }
    let rest = line.trim_start_matches(' ');
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let after = &rest[hashes..];
    if !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let mut title = after.trim_matches([' ', '\t']).to_string();
    // The prototype's ATX expression removes a trailing hash run as a
    // closing sequence. Keep that behaviour, including for a title
    // such as `Release notes ##`.
    while title.ends_with('#') {
        title.pop();
        while title.ends_with(' ') || title.ends_with('\t') {
            title.pop();
        }
    }
    if title.is_empty() {
        return None;
    }
    Some((hashes as u8, title))
}

fn is_setext_underline(line: &str, marker: char) -> bool {
    if leading_spaces(line) > 3 {
        return false;
    }
    let rest = line.trim_start_matches(' ');
    !rest.is_empty()
        && rest.chars().all(|c| c == marker || c == ' ' || c == '\t')
        && rest.chars().any(|c| c == marker)
        && rest.trim_matches([' ', '\t']).chars().all(|c| c == marker)
}

fn is_list_marker(line: &str) -> bool {
    if leading_spaces(line) > 3 {
        return false;
    }
    let rest = line.trim_start_matches(' ');
    let mut chars = rest.chars().peekable();
    match chars.next() {
        Some('-' | '*' | '+') => matches!(chars.next(), Some(' ' | '\t')),
        Some(c) if c.is_ascii_digit() => {
            let mut digits = 1;
            while matches!(chars.peek(), Some(c) if c.is_ascii_digit()) {
                chars.next();
                digits += 1;
            }
            digits > 0
                && matches!(chars.next(), Some('.' | ')'))
                && matches!(chars.next(), Some(' ' | '\t'))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract(text: &str) -> MarkdownDocument {
        extract_markdown(SourceInput::new(text))
    }

    #[test]
    fn atx_requires_a_space_and_strips_closing_hashes() {
        let doc = extract("# Title ##\n\n#NoSpace\n\n## Next\n");
        assert_eq!(doc.headings.len(), 2);
        assert_eq!(doc.headings[0].title, "Title");
        assert_eq!(doc.headings[1].title, "Next");
    }

    #[test]
    fn unclosed_fence_hides_later_headings() {
        let doc = extract("# Real\n\n```\n# Hidden\n");
        assert_eq!(doc.headings.len(), 1);
        assert_eq!(doc.headings[0].title, "Real");
    }

    #[test]
    fn setext_heading_spans_title_and_underline() {
        let doc = extract("A title\n=======\n\nBody\n");
        assert_eq!(doc.headings.len(), 1);
        assert_eq!(doc.headings[0].kind, MarkdownHeadingKind::Setext);
        assert_eq!(doc.headings[0].heading_range, LineRange::new(1, 2));
        assert_eq!(doc.headings[0].section_range, LineRange::new(1, 4));
    }
}
