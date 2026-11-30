//! Common section model. Every tier (tree-sitter, TOML profile, generic
//! fallback) produces this one tree; P1 implements the producers.
//!
//! Rules the producers must satisfy (spec):
//! * Partition guarantee: every non-blank line belongs to exactly one leaf
//!   section; gaps become synthetic sections.
//! * Oversized leaves split (default 150 lines).
//! * Tiny same-kind one-line runs merge (default 4+).
//! * Comments attach by adjacency (Python docstring / Rust `//!` / JSDoc
//!   exceptions).
//! * Ranges include decorators/annotations/closing delimiter.
//! * Ids are per-file pre-order traversal of the COMPLETE section tree
//!   starting at 1, independent of depth.

use serde::Serialize;

/// Which tier produced a file's outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Treesitter,
    Profile,
    Generic,
}

/// One section of a file outline.
#[derive(Debug, Clone, Serialize)]
pub struct Section {
    /// Per-file pre-order id of the COMPLETE tree, starting at 1.
    pub id: usize,
    /// Kind label, e.g. `struct`, `fn`, `imports`, `top-level code`,
    /// `consts (12 items)`, `part 2/3`.
    pub kind: String,
    /// First line of the declaration, whitespace-normalized.
    /// Truncated to `--sig-len` (default 100) at render time.
    pub description: String,
    /// 1-based inclusive line range.
    pub start_line: usize,
    pub end_line: usize,
    /// Attached comment: first sentence, rendered with a `//` marker
    /// regardless of language. `None` when no comment attaches.
    pub comment: Option<String>,
    /// Child sections.
    pub children: Vec<Section>,
    /// Number of descendants hidden when this section is folded at the
    /// requested depth. Computed at render time, not stored by producers.
    #[serde(skip)]
    pub hidden_descendants: usize,
}

impl Section {
    pub fn new(id: usize, kind: &str, description: &str, start_line: usize, end_line: usize) -> Self {
        Self {
            id,
            kind: kind.to_string(),
            description: description.to_string(),
            start_line,
            end_line,
            comment: None,
            children: Vec::new(),
            hidden_descendants: 0,
        }
    }

    /// Number of lines this section spans (inclusive).
    pub fn line_count(&self) -> usize {
        self.end_line.saturating_sub(self.start_line) + 1
    }
}

/// A whole file's outline: header data + the section tree.
#[derive(Debug, Clone, Serialize)]
pub struct FileOutline {
    /// Path as given on the command line.
    pub path: String,
    /// Detected/forced language name, e.g. `rust`.
    pub lang: String,
    /// Total lines in the file.
    pub total_lines: usize,
    /// Tier that produced this outline.
    pub tier: Tier,
    /// Short content hash (first 6 hex chars) for the header line
    /// (`@9f3a1c`) and for `rrg get --hash` staleness warnings.
    pub hash: String,
    /// Top-level sections (children of the implicit file root).
    pub sections: Vec<Section>,
}

/// Split/merge thresholds from the spec (P1 makes them configurable if
/// the spec adds flags; P0 just records the defaults).
pub mod defaults {
    /// Oversized leaves split above this many lines.
    pub const MAX_LEAF_LINES: usize = 150;
    /// Tiny same-kind one-line runs merge at this count and above.
    pub const MERGE_RUN_MIN: usize = 4;
}
