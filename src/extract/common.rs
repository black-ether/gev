//! Shared input and source-coordinate types for the independent
//! extraction modules.
//!
//! Coordinates follow rrg's existing model: line numbers are
//! **1-based**, ranges are **inclusive at both ends**, and text is
//! normalized with [`crate::rules::normalize_lines`] before line
//! numbering (a leading BOM is removed and CRLF / lone-CR line endings
//! become LF). Byte offsets are deliberately not part of the public
//! coordinate system: normalization can change byte positions, while
//! line coordinates remain stable and are the coordinates used by the
//! existing rrg `Section` model.

use std::path::Path;

use serde::Serialize;

/// Source content plus the optional language/path context supplied by
/// a caller. Extractors never load files themselves; this keeps file
/// loading in one place when the modules are integrated and avoids
/// duplicate reads when several extractors run over the same source.
#[derive(Debug, Clone, Copy)]
pub struct SourceInput<'a> {
    /// Complete source text.
    pub content: &'a str,
    /// Canonical language id where relevant (for example `python`,
    /// `rust`, `shell`). Markdown extraction ignores this field.
    pub language: Option<&'a str>,
    /// Optional caller-supplied path, retained only as context. The
    /// extractors do not read from it.
    pub path: Option<&'a Path>,
}

impl<'a> SourceInput<'a> {
    /// Create an input from in-memory content only.
    pub fn new(content: &'a str) -> Self {
        Self {
            content,
            language: None,
            path: None,
        }
    }

    /// Attach a canonical language id.
    pub fn with_language(mut self, language: &'a str) -> Self {
        self.language = Some(language);
        self
    }

    /// Attach a path as context (not as a file to load).
    pub fn with_path(mut self, path: &'a Path) -> Self {
        self.path = Some(path);
        self
    }

    /// Normalize and split the content using rrg's one canonical line
    /// splitter.
    pub fn lines(&self) -> Vec<String> {
        crate::rules::normalize_lines(self.content)
    }

    /// Normalized lines paired with their 1-based line numbers.
    pub fn numbered_lines(&self) -> Vec<SourceLine> {
        self.lines()
            .into_iter()
            .enumerate()
            .map(|(idx, text)| SourceLine {
                number: idx + 1,
                text,
            })
            .collect()
    }
}

/// One normalized source line and its 1-based number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceLine {
    /// 1-based line number.
    pub number: usize,
    /// Line text without its line terminator.
    pub text: String,
}

/// An inclusive, 1-based line range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LineRange {
    /// First line in the range (1-based).
    pub start: usize,
    /// Last line in the range (1-based, inclusive).
    pub end: usize,
}

impl LineRange {
    /// Create a range, clamping invalid values into the closest valid
    /// non-empty range rather than panicking on extractor input.
    pub fn new(start: usize, end: usize) -> Self {
        let start = start.max(1);
        Self {
            start,
            end: end.max(start),
        }
    }

    /// Number of lines in the range.
    pub fn len(&self) -> usize {
        self.end - self.start + 1
    }

    /// Whether a 1-based line number lies in the range.
    pub fn contains(&self, line: usize) -> bool {
        line >= self.start && line <= self.end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_are_one_based_and_inclusive() {
        let range = LineRange::new(3, 5);
        assert_eq!(range.len(), 3);
        assert!(range.contains(3));
        assert!(range.contains(5));
        assert!(!range.contains(6));
    }

    #[test]
    fn input_uses_rrg_line_normalization() {
        let input = SourceInput::new("\u{feff}one\r\ntwo\rthree\n");
        let lines = input.numbered_lines();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[0],
            SourceLine {
                number: 1,
                text: "one".to_string()
            }
        );
        assert_eq!(lines[2].text, "three");
    }
}
