//! Independent extraction modules migrated from Jojo's Python
//! prototypes (originally landed on `feature/extraction-modules`;
//! Modules B and C were ported into the main library line for
//! gev's comments view — Modules A (Markdown) and D (CLI) were
//! deliberately not ported).
//!
//! These modules are intentionally separate from rrg's CLI, output
//! rendering, token budgeting, and current `Section` hierarchy. Each
//! extractor consumes in-memory source plus optional language/path
//! context and returns structured data using the shared coordinates
//! documented in [`common`].

pub mod comments;
pub mod common;
pub mod nest;
pub mod stats;

pub use comments::{
    extract_comments, CommentBlock, CommentExtraction, CommentFragment, CommentPlacement,
    CommentRole, LineClassification, LineKind, SectionCandidate,
};
pub use common::{LineRange, SourceInput, SourceLine};
pub use nest::nest;
pub use stats::{comment_statistics, extract_comment_statistics, CommentDistribution, CommentStatistics};
