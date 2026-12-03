//! Independent extraction modules migrated from Jojo's Python
//! prototypes.
//!
//! These modules are intentionally separate from rrg's CLI, output
//! rendering, token budgeting, and current `Section` hierarchy. Each
//! extractor consumes in-memory source plus optional language/path
//! context and returns structured data using the shared coordinates
//! documented in [`common`].

pub mod cli;
pub mod comments;
pub mod common;
pub mod markdown;
pub mod stats;

pub use cli::{
    extract_cli, CliCommand, CliExtraction, CliFlag, CliGroup, CliParameter, CommandKind, Evidence,
    GroupKind, NameSource,
};
pub use comments::{
    extract_comments, CommentBlock, CommentExtraction, CommentFragment, CommentPlacement,
    CommentRole, LineClassification, LineKind, SectionCandidate,
};
pub use common::{LineRange, SourceInput, SourceLine};
pub use stats::{comment_statistics, extract_comment_statistics, CommentDistribution, CommentStatistics};
pub use markdown::{
    extract_markdown, MarkdownDocument, MarkdownHeading, MarkdownHeadingKind, MarkdownTreeNode,
};
