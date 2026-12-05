//! The comments view's alternate model: a display tree
//! built from the library's comment extraction (Module B,
//! `rrg::extract::comments`) instead of the physical
//! structure outline.
//!
//! Each section candidate becomes one synthetic `Section`
//! (kind `comment`, description = the candidate's title,
//! range = the candidate's full associated range), nested
//! by range containment: a candidate whose range lies
//! strictly inside another's becomes its child. Candidates
//! whose ranges cross (start inside a would-be parent, end
//! outside it) cannot nest and stay at the root — the
//! builder never forces a hierarchy the ranges do not
//! support.
//!
//! In practice Module B's candidates are sequential by
//! construction (each candidate's associated range ends
//! before the next candidate's header begins), so the
//! containment nesting yields a flat root list today; the
//! general builder keeps the view correct if the extractor
//! ever emits genuinely nested candidates.
//!
//! The synthetic sections feed the ordinary display
//! machinery (`model::build_tree` + `visible_rows_full`):
//! lines a candidate's range does not cover render as root
//! gap lines exactly as in the truthful structure view,
//! the compact toggle hides them the same way, and body
//! lines carry the existing per-line highlighting. Header
//! rows show the candidate title; the title is comment
//! text, not a source line, so header span alignment
//! normally finds nothing and the row renders plain — the
//! body lines are where the colour lives.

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

/// Build the comments view's data from one extraction.
pub fn build(extraction: &CommentExtraction) -> CommentsData {
    let stats = rrg::extract::comment_statistics(extraction);
    let sections = nest(extraction);
    let nodes = model::build_tree(&sections);
    CommentsData {
        stats,
        sections,
        nodes,
    }
}

/// One candidate as a synthetic section (children filled
/// in by `nest`).
fn candidate_section(candidate: &rrg::extract::SectionCandidate) -> Section {
    Section::new(
        "comment",
        &candidate.title,
        candidate.range.start,
        candidate.range.end,
    )
}

/// True when `outer` strictly contains `inner`'s range
/// (an equal range is not containment — the earlier
/// candidate in source order keeps the parent slot).
fn strictly_contains(
    outer: &rrg::extract::SectionCandidate,
    inner: &rrg::extract::SectionCandidate,
) -> bool {
    outer.range.start <= inner.range.start
        && inner.range.end <= outer.range.end
        && (outer.range.start, outer.range.end) != (inner.range.start, inner.range.end)
}

/// Nest the extraction's candidates by range containment.
///
/// Candidates are processed in source order with a stack
/// of open ancestors: a candidate joins the deepest stack
/// top that strictly contains it; stack entries it is not
/// inside are closed. A candidate contained by nothing —
/// including one whose range crosses the stack top's end —
/// becomes a root. Assembly is index-based and iterative
/// (the same discipline as `model::build_tree`): the
/// resulting `Section` tree is built bottom-up from a flat
/// slot list so no recursion depth is ever at risk.
fn nest(extraction: &CommentExtraction) -> Vec<Section> {
    let candidates = &extraction.section_candidates;
    // parents[i] = index of i's parent candidate, or None
    // for a root. Children are gathered afterwards, in
    // source order, from this map.
    let mut parents: Vec<Option<usize>> = vec![None; candidates.len()];
    let mut stack: Vec<usize> = Vec::new();
    for (i, candidate) in candidates.iter().enumerate() {
        while let Some(&top) = stack.last() {
            if strictly_contains(&candidates[top], candidate) {
                break;
            }
            stack.pop();
        }
        parents[i] = stack.last().copied();
        stack.push(i);
    }
    // Children per candidate, in source order (the parent
    // map is already in source order). A parent always
    // precedes its children in source order — its header
    // starts no later than theirs — so assembling in
    // reverse index order completes every child before
    // its parent takes it. Option slots move each section
    // exactly once; nothing is cloned and nothing recurses.
    let mut children_of: Vec<Vec<usize>> = vec![Vec::new(); candidates.len()];
    for (i, parent) in parents.iter().enumerate() {
        if let Some(parent) = parent {
            children_of[*parent].push(i);
        }
    }
    let mut slots: Vec<Option<Section>> = Vec::new();
    slots.resize_with(candidates.len(), || None);
    for i in (0..candidates.len()).rev() {
        let mut section = candidate_section(&candidates[i]);
        for &child in &children_of[i] {
            section
                .children
                .push(slots[child].take().expect("children assemble first"));
        }
        slots[i] = Some(section);
    }
    let mut roots: Vec<Section> = Vec::new();
    for (i, slot) in slots.into_iter().enumerate() {
        if parents[i].is_none() {
            roots.push(slot.expect("roots were never taken"));
        }
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;
    use rrg::extract::{extract_comments, SourceInput};

    fn build_for(source: &str, lang: &str) -> CommentsData {
        let extraction = extract_comments(SourceInput::new(source).with_language(lang));
        build(&extraction)
    }

    #[test]
    fn sequential_candidates_stay_flat_roots() {
        // Module B's real shape: candidates are sequential,
        // so nothing nests and every candidate is a root in
        // source order.
        let src = "# Alpha section\nx = 1\n# Beta section\ny = 2\n";
        let data = build_for(src, "python");
        assert_eq!(data.sections.len(), 2);
        assert_eq!(data.sections[0].description, "Alpha section");
        assert_eq!(data.sections[0].kind, "comment");
        assert_eq!((data.sections[0].start_line, data.sections[0].end_line), (1, 2));
        assert_eq!(data.sections[1].description, "Beta section");
        assert!(data.sections.iter().all(|s| s.children.is_empty()));
        assert_eq!(data.nodes.len(), 2);
        assert_eq!(data.stats.section_candidate_count, 2);
    }

    #[test]
    fn containment_nests_and_crossing_ranges_do_not() {
        // Hand-built candidates (Module B never emits these
        // shapes; the builder must still behave): a strict
        // containment nests, a range crossing its would-be
        // parent's end stays a root.
        use rrg::extract::{CommentExtraction, LineRange, SectionCandidate};
        let cand = |title: &str, start: usize, end: usize| SectionCandidate {
            title: title.to_string(),
            title_block: 0,
            header_blocks: vec![0],
            header_range: LineRange::new(start, start),
            range: LineRange::new(start, end),
            following_code_range: None,
            indent: 0,
            structured: false,
        };
        let extraction = CommentExtraction {
            language: Some("python".to_string()),
            supported: true,
            total_lines: 20,
            lines: Vec::new(),
            fragments: Vec::new(),
            blocks: Vec::new(),
            section_candidates: vec![
                cand("outer", 1, 10),
                cand("inner", 3, 5),
                cand("crossing", 8, 15),
                cand("after", 16, 18),
            ],
            leading_code_range: None,
            unassociated_code_ranges: Vec::new(),
        };
        let sections = nest(&extraction);
        assert_eq!(sections.len(), 3, "outer, crossing and after are roots");
        assert_eq!(sections[0].description, "outer");
        assert_eq!(sections[0].children.len(), 1);
        assert_eq!(sections[0].children[0].description, "inner");
        assert_eq!(sections[1].description, "crossing");
        assert_eq!(sections[2].description, "after");
    }

    #[test]
    fn unsupported_language_carries_the_flag_through() {
        let data = build_for("{\"a\": 1}\n", "json");
        assert!(!data.stats.supported);
        assert!(data.sections.is_empty());
        assert!(data.nodes.is_empty());
    }
}
