//! Module C: comment statistics.
//!
//! Statistics are computed from Module B's [`CommentExtraction`] —
//! the file is lexed once and the per-line classifications are
//! reused, never re-scanned. The convenience entry point
//! [`extract_comment_statistics`] runs Module B and then this
//! module's pure counting function.
//!
//! ## Counting conventions
//!
//! * Every line is exactly one of blank, code, comment, or mixed, so
//!   the four counts sum to `total_lines`.
//! * A **mixed** line contains both code and comment (a trailing
//!   comment, or code after a block comment's closer). Following the
//!   tokei convention the Python prototype used, a mixed line counts
//!   as a **code** line for the percentage: it is not in the
//!   `comment_lines` numerator. `mixed_lines` is reported separately
//!   so a caller can apply the other convention without re-lexing.
//! * `comment_percentage` = `comment_lines / total_lines` (0.0 for an
//!   empty file). This matches `comment_pct.py`'s
//!   `comments / (code + comments + blanks)` whenever the lexers
//!   agree, because tokei also classifies a mixed line as code.
//! * Lines inside block comments count as comment lines; lines inside
//!   strings or heredocs count as code lines (Module B's lexing).
//! * No percentage threshold is defined here: choosing between code,
//!   comment, and hybrid outlines from these numbers is a rendering
//!   decision that has deliberately not been made yet.
//!
//! ## Why not tokei?
//!
//! `comment_pct.py` shells out to the tokei binary. As a Rust
//! library, tokei (15.0.0, the version in the local registry) can
//! parse in-memory text (`LanguageType::parse_from_str`), but it
//! returns only aggregate `CodeStats { code, comments, blanks }`:
//! its per-line state machine is private, so it cannot supply the
//! line classifications, comment ranges, or block counts this
//! assignment requires. It would also add a large dependency tree
//! (its own `ignore`/`rayon`/`regex` versions, a `tera`-based build
//! script) to a crate that pins every dependency exactly and defends
//! a small cold-start budget. Verdict: do not adopt tokei as a
//! dependency; it remains useful as an external cross-check oracle
//! for aggregate percentages.

use serde::Serialize;

use super::comments::{CommentExtraction, CommentPlacement, LineKind};
use super::common::SourceInput;

/// Comment-line distribution across the file and across comment
/// placements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommentDistribution {
    /// Comment-line count in each successive quarter of the file
    /// (lines are split into four contiguous groups as evenly as
    /// possible; earlier groups take the remainder lines).
    pub comment_lines_by_quarter: [usize; 4],
    /// Fragments with no code on their lines.
    pub standalone_fragments: usize,
    /// Fragments before code on their closing line.
    pub leading_fragments: usize,
    /// Fragments after code on their opening line.
    pub trailing_fragments: usize,
    /// Fragments with code on both sides.
    pub embedded_fragments: usize,
}

/// Comment statistics for one source.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CommentStatistics {
    /// False when Module B has no comment syntax for the language.
    pub supported: bool,
    /// All lines.
    pub total_lines: usize,
    /// Lines with code and no comment.
    pub code_lines: usize,
    /// Lines with comment and no code.
    pub comment_lines: usize,
    /// Lines with neither code nor comment.
    pub blank_lines: usize,
    /// Lines with both code and comment (counted as code for the
    /// percentage; see the module docs).
    pub mixed_lines: usize,
    /// `comment_lines / total_lines`, in [0, 1].
    pub comment_percentage: f64,
    /// Standalone comment blocks (Module B's `blocks`).
    pub standalone_block_count: usize,
    /// All comment fragments (Module B's `fragments`).
    pub comment_fragment_count: usize,
    /// Section candidates (Module B's `section_candidates`).
    pub section_candidate_count: usize,
    /// Candidates whose title block carries an explicit structured
    /// marker signal (`#region`, numbered label, framed title, ...).
    pub structured_section_marker_count: usize,
    /// Where the comments are, per the conventions above.
    pub distribution: CommentDistribution,
}

/// Compute statistics from an existing Module B extraction. This is
/// the reuse path: no lexing happens here.
pub fn comment_statistics(extraction: &CommentExtraction) -> CommentStatistics {
    let mut code = 0;
    let mut comment = 0;
    let mut blank = 0;
    let mut mixed = 0;
    let total = extraction.lines.len();
    let mut by_quarter = [0usize; 4];
    for (i, line) in extraction.lines.iter().enumerate() {
        match line.kind {
            LineKind::Code => code += 1,
            LineKind::Comment => {
                comment += 1;
                if total > 0 {
                    by_quarter[(i * 4 / total).min(3)] += 1;
                }
            }
            LineKind::Blank => blank += 1,
            LineKind::Mixed => mixed += 1,
        }
    }
    let mut distribution = CommentDistribution {
        comment_lines_by_quarter: by_quarter,
        standalone_fragments: 0,
        leading_fragments: 0,
        trailing_fragments: 0,
        embedded_fragments: 0,
    };
    for fragment in &extraction.fragments {
        match fragment.placement {
            CommentPlacement::Standalone => distribution.standalone_fragments += 1,
            CommentPlacement::Leading => distribution.leading_fragments += 1,
            CommentPlacement::Trailing => distribution.trailing_fragments += 1,
            CommentPlacement::Embedded => distribution.embedded_fragments += 1,
        }
    }
    CommentStatistics {
        supported: extraction.supported,
        total_lines: total,
        code_lines: code,
        comment_lines: comment,
        blank_lines: blank,
        mixed_lines: mixed,
        comment_percentage: if total == 0 { 0.0 } else { comment as f64 / total as f64 },
        standalone_block_count: extraction.blocks.len(),
        comment_fragment_count: extraction.fragments.len(),
        section_candidate_count: extraction.section_candidates.len(),
        structured_section_marker_count: extraction
            .section_candidates
            .iter()
            .filter(|c| c.structured)
            .count(),
        distribution,
    }
}

/// Convenience entry point: lex with Module B, then count. Callers
/// that also need Module B's result should call
/// [`super::comments::extract_comments`] and [`comment_statistics`]
/// themselves so the file is lexed exactly once.
pub fn extract_comment_statistics(input: SourceInput<'_>) -> CommentStatistics {
    let extraction = super::comments::extract_comments(input);
    comment_statistics(&extraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_sum_to_total_and_mixed_counts_as_code() {
        let stats = extract_comment_statistics(
            SourceInput::new("x = 1  # note\n# Section\ny = 2\n\n").with_language("python"),
        );
        assert_eq!(stats.total_lines, 4);
        assert_eq!(stats.mixed_lines, 1);
        assert_eq!(stats.comment_lines, 1);
        assert_eq!(stats.code_lines, 1);
        assert_eq!(stats.blank_lines, 1);
        assert_eq!(
            stats.code_lines + stats.comment_lines + stats.blank_lines + stats.mixed_lines,
            stats.total_lines
        );
        assert_eq!(stats.comment_percentage, 0.25);
    }

    #[test]
    fn empty_input_is_zero_not_nan() {
        let stats = extract_comment_statistics(SourceInput::new("").with_language("python"));
        assert_eq!(stats.total_lines, 0);
        assert_eq!(stats.comment_percentage, 0.0);
    }
}
