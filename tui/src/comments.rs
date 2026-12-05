//! The comments view's alternate model: a display tree
//! built from the library's comment extraction (Module B,
//! `rrg::extract::comments`) instead of the physical
//! structure outline.
//!
//! Each section candidate becomes one synthetic `Section`
//! (kind `comment`, description = the candidate's title),
//! nested by the *combined rule* in the library
//! (`rrg::extract::nest` — physical depth dominates, indent
//! breaks ties within one container, numbered labels override
//! indent). Module B's candidates stay a faithful flat record;
//! nesting is a display decision, never in Module B.
//!
//! Display spans follow indent-outline discipline: a comment
//! section's range runs from its header to just before the next
//! candidate that is not its descendant, so folding a parent
//! hides its whole subtree through the ordinary row machinery.
//! The synthetic sections feed `model::build_tree` +
//! `visible_rows_full`: lines a span does not cover render as gap
//! lines exactly as in the truthful structure view, the compact
//! toggle hides root gaps the same way, and body lines carry the
//! existing per-line highlighting. Header rows show the candidate
//! title; the title is comment text, not a source line, so header
//! span alignment normally finds nothing and the row renders
//! plain — the body lines are where the colour lives.

use rrg::extract::{CommentExtraction, CommentStatistics};
use rrg::model::Section;

use crate::model::{self, Node};

/// Everything the comments view needs for one loaded file:
/// the statistics (Module C over the same extraction — the
/// gate and the status line read them), the synthetic
/// section tree, and its display tree. Computed once per
/// file load and cached on the model; a reload invalidates
/// it (see `app::Model::reload_from_disk`).
pub struct CommentsData {
    pub stats: CommentStatistics,
    pub sections: Vec<Section>,
    pub nodes: Vec<Node>,
}

/// Build the comments view's data from one extraction,
/// using the physical outline's sections as the container
/// reference for the combined nesting rule (see
/// `rrg::extract::nest`). An empty (or missing) physical
/// outline gives every candidate the empty container path
/// and the rule reduces toward pure indent.
pub fn build(extraction: &CommentExtraction, physical: &[Section]) -> CommentsData {
    let stats = rrg::extract::comment_statistics(extraction);
    let sections = rrg::extract::nest(extraction, physical);
    let nodes = model::build_tree(&sections);
    CommentsData {
        stats,
        sections,
        nodes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rrg::extract::{extract_comments, SourceInput};

    fn build_for(source: &str, lang: &str) -> CommentsData {
        let extraction = extract_comments(SourceInput::new(source).with_language(lang));
        build(&extraction, &[])
    }

    #[test]
    fn unsupported_language_carries_the_flag_through() {
        let data = build_for("{\"a\": 1}\n", "json");
        assert!(!data.stats.supported);
        assert!(data.sections.is_empty());
        assert!(data.nodes.is_empty());
    }
}
