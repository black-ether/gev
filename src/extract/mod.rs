//! Independent extraction modules migrated from Jojo's Python
//! prototypes.
//!
//! These modules are intentionally separate from rrg's CLI, output
//! rendering, token budgeting, and current `Section` hierarchy. Each
//! extractor consumes in-memory source plus optional language/path
//! context and returns structured data using the shared coordinates
//! documented in [`common`].

pub mod common;
pub mod markdown;

pub use common::{LineRange, SourceInput, SourceLine};
pub use markdown::{
    extract_markdown, MarkdownDocument, MarkdownHeading, MarkdownHeadingKind, MarkdownTreeNode,
};
