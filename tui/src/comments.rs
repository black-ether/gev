//! The comments view's alternate model: a display tree
//! built from the library's comment extraction (Module B,
//! `rrg::extract::comments`) instead of the physical
//! structure outline.
//!
//! Each section candidate becomes one synthetic `Section`
//! (kind `comment`, description = the candidate's title),
//! nested by the *combined rule* — a display decision made
//! here in the viewer, never in Module B, whose candidates
//! stay a faithful flat record:
//!
//! * **Physical depth dominates.** Each candidate gets a
//!   container path: the chain of code sections in the
//!   physical outline (the structure view's model, already
//!   built at load) that contain the candidate's header
//!   line, identified by index path. Physical `comment`
//!   sections and gap leaves are transparent — neither is
//!   code structure — so a candidate's container is its
//!   nearest containing *code* section chain, and root
//!   level code is the empty path. (A section that starts
//!   *at* the header line is the candidate's subject, not
//!   its container — the tiers fold leading comments into
//!   the following declaration's range; see
//!   `container_path`.) A stack frame whose
//!   path is a strict prefix of the incoming candidate's
//!   path always stays: a comment inside a nested function
//!   nests under a comment in the enclosing function
//!   whatever their indents say.
//! * **Indent breaks ties within one container.** Frames
//!   in the same container pop unless the frame is at
//!   least 2 visual columns shallower: a 1-column
//!   difference is alignment noise (PowerShell aligns
//!   comments to code, producing indents like 5/13/17),
//!   not a level. Frames in a different branch — or in a
//!   container the candidate has exited — always pop.
//! * **Numbered labels override indent.** A title that
//!   begins with a dotted-number label (`1.`, `1.2`,
//!   `1.2.3`, …) carries its level explicitly: the level
//!   is the number of numeric components, mapped to an
//!   *effective indent* of `(level − 1) × 2` — exactly one
//!   minimum step per level, so `1.1` nests under `1.`,
//!   sits as sibling to `1.2`, and `2.` closes both,
//!   regardless of raw indents. The mapping applies to
//!   the labeled candidate and to every comparison
//!   against it within the same container; unlabeled
//!   candidates keep their raw visual indent.
//!
//! `#region` pairing is deliberately *not* attempted:
//! region starts are identifiable (a title block whose
//! raw text carries `#region`), but Module B's lexer
//! classifies `#endregion` lines as directives and their
//! positions are not exported in `CommentExtraction`, so
//! a region frame would have no principled closing point
//! from the data the viewer receives. Pairing them would
//! mean re-lexing the source here or changing Module B —
//! both out of bounds for a display decision.
//!
//! Display spans follow indent-outline discipline: a
//! comment section's range runs from its header to just
//! before the next candidate that is not its descendant,
//! so folding a parent hides its whole subtree through
//! the ordinary row machinery. The synthetic sections
//! feed `model::build_tree` + `visible_rows_full`: lines
//! a span does not cover render as gap lines exactly as
//! in the truthful structure view, the compact toggle
//! hides root gaps the same way, and body lines carry
//! the existing per-line highlighting. Header rows show
//! the candidate title; the title is comment text, not a
//! source line, so header span alignment normally finds
//! nothing and the row renders plain — the body lines
//! are where the colour lives.

use rrg::extract::{CommentExtraction, CommentStatistics, SectionCandidate};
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
/// reference for the combined nesting rule. An empty (or
/// missing) physical outline gives every candidate the
/// empty container path and the rule reduces toward pure
/// indent.
pub fn build(extraction: &CommentExtraction, physical: &[Section]) -> CommentsData {
    let stats = rrg::extract::comment_statistics(extraction);
    let sections = nest(extraction, physical);
    let nodes = model::build_tree(&sections);
    CommentsData {
        stats,
        sections,
        nodes,
    }
}

/// True when a physical section is transparent for
/// container purposes: a `comment` section (an unattached
/// comment block the outline kept as its own section) or
/// a gap leaf (synthetic filler for unclaimed code).
/// Neither is code structure; a transparent section adds
/// no container level and its children splice into its
/// parent's level.
fn transparent(section: &Section) -> bool {
    section.gap || section.kind == "comment"
}

/// The container path of a candidate's header line: the
/// chain of code sections containing it, as index paths
/// into the transparent-filtered physical tree (an index
/// counts only non-transparent siblings, with a
/// transparent section's children spliced in at its
/// position). Root level code — and any line no code
/// section contains — is the empty path.
///
/// One refinement over literal containment: a section
/// that *starts* at the header line is the candidate's
/// subject, not its container, and the descent stops
/// above it. The tiers fold a leading comment into the
/// following declaration's range, so the section a
/// section comment titles begins on the comment's own
/// first line; counting it as a container would give
/// every titled declaration a private container, fragment
/// siblings into unrelated branches, and leave nothing
/// for the comment to nest *under* but its own subject.
/// With the refinement, a title comment sits in its
/// subject's parent chain — and the subject's interior
/// comments, whose paths extend that chain, nest under
/// the title comment as intended.
fn container_path(roots: &[Section], line: usize) -> Vec<usize> {
    let mut path: Vec<usize> = Vec::new();
    let mut level: &[Section] = roots;
    loop {
        // Effective siblings of this level, in source
        // order: raw siblings with transparent sections
        // expanded in place (explicit stack, so a deep
        // tree cannot overflow the call stack).
        let mut effective: Vec<&Section> = Vec::new();
        let mut pending: Vec<&Section> = level.iter().rev().collect();
        while let Some(section) = pending.pop() {
            if transparent(section) {
                pending.extend(section.children.iter().rev());
            } else {
                effective.push(section);
            }
        }
        let Some(index) = effective
            .iter()
            .position(|s| s.start_line < line && line <= s.end_line)
        else {
            return path;
        };
        path.push(index);
        level = &effective[index].children;
    }
}

/// The level a dotted-number title prefix encodes, when
/// the title begins with one: `1.` / `1` → 1, `1.2` → 2,
/// `1.2.3` → 3. The label is a run of digit groups
/// separated by single dots, with an optional trailing
/// dot, followed by whitespace or the end of the title —
/// anything else (`v1.2`, `1.5x`, a number mid-title) is
/// not a label.
fn numbered_level(title: &str) -> Option<usize> {
    let bytes = title.as_bytes();
    let mut i = 0;
    let mut components = 0usize;
    loop {
        let digits_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == digits_start {
            return None;
        }
        components += 1;
        if i < bytes.len() && bytes[i] == b'.' {
            i += 1; // separator (digits follow) or trailing dot
            if i < bytes.len() && bytes[i].is_ascii_digit() {
                continue;
            }
        }
        break;
    }
    if i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        return None;
    }
    Some(components)
}

/// The indent a candidate compares by within its
/// container: a numbered label's level mapped to
/// `(level − 1) × 2` (one minimum step per level), or
/// the candidate's raw visual indent when its title
/// carries no label.
fn effective_indent(candidate: &SectionCandidate) -> usize {
    match numbered_level(&candidate.title) {
        Some(level) => (level - 1) * 2,
        None => candidate.indent,
    }
}

/// True when the stack frame (container path `f_path`,
/// effective indent `f_eff`) closes before a candidate
/// with path `c_path` and effective indent `c_eff`:
/// the frame's container is a different branch or one
/// the candidate has exited (its path is not a prefix
/// of the candidate's), or — same container — the frame
/// is not at least 2 columns shallower. A frame whose
/// path is a strict prefix of the candidate's never
/// closes on indent: physical depth dominates.
fn frame_closes(f_path: &[usize], f_eff: usize, c_path: &[usize], c_eff: usize) -> bool {
    if !c_path.starts_with(f_path) {
        return true;
    }
    if f_path.len() == c_path.len() {
        return f_eff + 2 > c_eff;
    }
    false
}

/// One candidate as a synthetic section spanning
/// `start..=end` (children filled in by `nest`).
fn candidate_section(candidate: &SectionCandidate, end: usize) -> Section {
    Section::new(
        "comment",
        &candidate.title,
        candidate.header_range.start,
        end,
    )
}

/// Nest the extraction's candidates by the combined rule
/// (see the module docs), and give each the display span
/// that makes folding hide its whole subtree.
///
/// Candidates are processed in source order with a stack
/// of open ancestors (the combined rule's pop condition
/// is `frame_closes`). A stack-built tree's subtrees are
/// contiguous in source order, so a candidate's display
/// span ends just before the first candidate after its
/// subtree — or at the file's last line for the final
/// subtree. Assembly is index-based and iterative (the
/// same discipline as `model::build_tree`): the `Section`
/// tree is built bottom-up from a flat slot list so no
/// recursion depth is ever at risk.
fn nest(extraction: &CommentExtraction, physical: &[Section]) -> Vec<Section> {
    let candidates = &extraction.section_candidates;
    let paths: Vec<Vec<usize>> = candidates
        .iter()
        .map(|c| container_path(physical, c.header_range.start))
        .collect();
    let effs: Vec<usize> = candidates.iter().map(effective_indent).collect();
    // parents[i] = index of i's parent candidate, or None
    // for a root. Children are gathered afterwards, in
    // source order, from this map.
    let mut parents: Vec<Option<usize>> = vec![None; candidates.len()];
    let mut stack: Vec<usize> = Vec::new();
    for i in 0..candidates.len() {
        while let Some(&top) = stack.last() {
            if frame_closes(&paths[top], effs[top], &paths[i], effs[i]) {
                stack.pop();
            } else {
                break;
            }
        }
        parents[i] = stack.last().copied();
        stack.push(i);
    }
    // Children per candidate, in source order, and each
    // subtree's size (descendants are contiguous after
    // their ancestor, so size also locates the first
    // candidate past the subtree). A parent always
    // precedes its children in source order, so reverse
    // index order completes every subtree size — and
    // later every child section — before its parent.
    let mut children_of: Vec<Vec<usize>> = vec![Vec::new(); candidates.len()];
    for (i, parent) in parents.iter().enumerate() {
        if let Some(parent) = parent {
            children_of[*parent].push(i);
        }
    }
    let mut subtree_size: Vec<usize> = vec![1; candidates.len()];
    for i in (0..candidates.len()).rev() {
        for &child in &children_of[i] {
            subtree_size[i] += subtree_size[child];
        }
    }
    let span_end = |i: usize| -> usize {
        let past = i + subtree_size[i];
        if past < candidates.len() {
            // Just before the next non-descendant's
            // header; never before this candidate's own
            // header (pathological hand-built data).
            (candidates[past].header_range.start - 1).max(candidates[i].header_range.start)
        } else {
            extraction.total_lines.max(candidates[i].header_range.start)
        }
    };
    let mut slots: Vec<Option<Section>> = Vec::new();
    slots.resize_with(candidates.len(), || None);
    for i in (0..candidates.len()).rev() {
        let mut section = candidate_section(&candidates[i], span_end(i));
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
    use rrg::extract::{CommentExtraction, LineRange, SectionCandidate};
    use rrg::extract::{extract_comments, SourceInput};

    fn build_for(source: &str, lang: &str) -> CommentsData {
        let extraction = extract_comments(SourceInput::new(source).with_language(lang));
        build(&extraction, &[])
    }

    /// A hand-built candidate: header on `header`, Module
    /// B-style associated range ending at `range_end`
    /// (before the next candidate's header), the given
    /// visual indent.
    fn cand(title: &str, header: usize, range_end: usize, indent: usize) -> SectionCandidate {
        SectionCandidate {
            title: title.to_string(),
            title_block: 0,
            header_blocks: vec![0],
            header_range: LineRange::new(header, header),
            range: LineRange::new(header, range_end),
            following_code_range: None,
            indent,
            structured: false,
        }
    }

    fn extraction(candidates: Vec<SectionCandidate>, total_lines: usize) -> CommentExtraction {
        CommentExtraction {
            language: Some("python".to_string()),
            supported: true,
            total_lines,
            lines: Vec::new(),
            fragments: Vec::new(),
            blocks: Vec::new(),
            section_candidates: candidates,
            leading_code_range: None,
            unassociated_code_ranges: Vec::new(),
        }
    }

    /// A hand-built physical section.
    fn phys(kind: &str, start: usize, end: usize, children: Vec<Section>) -> Section {
        let mut section = Section::new(kind, "", start, end);
        section.children = children;
        section
    }

    fn titles(sections: &[Section]) -> Vec<&str> {
        sections.iter().map(|s| s.description.as_str()).collect()
    }

    #[test]
    fn sequential_candidates_stay_flat_roots() {
        // Module B's common shape at one level: sequential
        // candidates at equal indent in one container are
        // siblings, in source order.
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
    fn range_containment_alone_no_longer_nests() {
        // The pre-combined builder nested by range
        // containment; that rule is gone. Hand-built
        // candidates with nested ranges but equal indents
        // and no physical reference are all roots now —
        // hierarchy comes from containers, indent steps
        // and labels, not from Module B's ranges.
        let ext = extraction(
            vec![
                cand("outer", 1, 10, 0),
                cand("inner", 3, 5, 0),
                cand("crossing", 8, 15, 0),
                cand("after", 16, 18, 0),
            ],
            20,
        );
        let sections = nest(&ext, &[]);
        assert_eq!(titles(&sections), ["outer", "inner", "crossing", "after"]);
        assert!(sections.iter().all(|s| s.children.is_empty()));
    }

    #[test]
    fn physical_depth_dominates_indent() {
        // A comment inside a nested function nests under
        // a comment in the enclosing function even when
        // its indent is *smaller* — pure indent would pop
        // the parent (8 → 0) and leave both at the root.
        let physical = vec![phys("fn", 1, 40, vec![phys("fn", 10, 30, vec![])])];
        let ext = extraction(
            vec![
                cand("in outer", 2, 9, 8),   // container [0]
                cand("in inner", 12, 20, 0), // container [0, 0]
            ],
            40,
        );
        let sections = nest(&ext, &physical);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].description, "in outer");
        assert_eq!(titles(&sections[0].children), ["in inner"]);
    }

    #[test]
    fn a_section_starting_at_the_header_is_the_subject_not_the_container() {
        // Tier ranges include the leading comment: the
        // inner function's section below starts on its
        // title comment's own line (10). The title comment
        // therefore sits in the *outer* container, and the
        // interior comment — whose path extends the
        // title's by the inner section — nests under it,
        // despite both being at indent 0. Literal
        // containment would put both in [0, 0] and leave
        // them flat siblings.
        let physical = vec![phys("fn", 1, 40, vec![phys("fn", 10, 30, vec![])])];
        let ext = extraction(
            vec![
                cand("inner title", 10, 11, 0), // container [0]
                cand("inside inner", 15, 20, 0), // container [0, 0]
            ],
            40,
        );
        let sections = nest(&ext, &physical);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].description, "inner title");
        assert_eq!(titles(&sections[0].children), ["inside inner"]);
    }

    #[test]
    fn same_container_one_column_noise_stays_siblings() {
        // Inside one function: indents 4 and 5 are the
        // same level (alignment noise), a step to 7 is a
        // real level, and 8 is that level's sibling.
        let physical = vec![phys("fn", 1, 40, vec![])];
        let ext = extraction(
            vec![
                cand("base", 5, 9, 4),
                cand("noise", 10, 14, 5),
                cand("deep", 15, 19, 7),
                cand("deep two", 20, 24, 8),
            ],
            40,
        );
        let sections = nest(&ext, &physical);
        assert_eq!(titles(&sections), ["base", "noise"]);
        assert!(sections[0].children.is_empty());
        assert_eq!(titles(&sections[1].children), ["deep", "deep two"]);
    }

    #[test]
    fn cross_function_candidates_never_nest() {
        // A candidate in fn b must not nest under one in
        // fn a — not at equal indent, and not under a
        // shallower one either: the container paths are
        // different branches, so the frame closes.
        let physical = vec![phys("fn", 1, 20, vec![]), phys("fn", 21, 40, vec![])];
        let ext = extraction(
            vec![
                cand("in a", 5, 9, 0),    // container [0]
                cand("in b", 25, 27, 0),  // container [1]
                cand("deep in b", 28, 32, 8),
            ],
            40,
        );
        let sections = nest(&ext, &physical);
        assert_eq!(titles(&sections), ["in a", "in b"]);
        assert!(sections[0].children.is_empty());
        assert_eq!(titles(&sections[1].children), ["deep in b"]);
    }

    #[test]
    fn numbered_labels_override_indent() {
        // Raw indents are deliberately scrambled: the
        // labels alone must produce 1 → {1.1, 1.2 → 1.2.1}
        // and a closing 2 at the root.
        let ext = extraction(
            vec![
                cand("1. Alpha", 1, 2, 8),
                cand("1.1 Beta", 3, 4, 0),
                cand("1.2 Gamma", 5, 6, 4),
                cand("1.2.1 Delta", 7, 8, 0),
                cand("2. Epsilon", 9, 10, 0),
            ],
            10,
        );
        let sections = nest(&ext, &[]);
        assert_eq!(titles(&sections), ["1. Alpha", "2. Epsilon"]);
        let alpha = &sections[0];
        assert_eq!(titles(&alpha.children), ["1.1 Beta", "1.2 Gamma"]);
        assert_eq!(titles(&alpha.children[1].children), ["1.2.1 Delta"]);
        assert!(sections[1].children.is_empty());
    }

    #[test]
    fn numbered_level_parsing() {
        assert_eq!(numbered_level("1. Alpha"), Some(1));
        assert_eq!(numbered_level("1 Alpha"), Some(1));
        assert_eq!(numbered_level("1.2 Gamma"), Some(2));
        assert_eq!(numbered_level("1.2.3 Delta"), Some(3));
        assert_eq!(numbered_level("10.20 Big"), Some(2));
        assert_eq!(numbered_level("Alpha 1.2"), None);
        assert_eq!(numbered_level("v1.2 Notes"), None);
        assert_eq!(numbered_level("1.5x Speedup"), None);
        assert_eq!(numbered_level("No label"), None);
    }

    #[test]
    fn display_spans_cover_whole_subtrees() {
        // A parent's span ends just before the next root;
        // siblings partition the parent's span; the last
        // root runs to the file's end. Folding the parent
        // therefore hides exactly its subtree.
        let physical = vec![phys("fn", 1, 30, vec![])];
        let ext = extraction(
            vec![
                cand("parent", 2, 4, 0),
                cand("child", 6, 8, 4),
                cand("child two", 10, 12, 4),
                cand("next root", 14, 16, 0),
            ],
            30,
        );
        let sections = nest(&ext, &physical);
        assert_eq!(sections.len(), 2);
        let parent = &sections[0];
        assert_eq!((parent.start_line, parent.end_line), (2, 13));
        assert_eq!(
            (parent.children[0].start_line, parent.children[0].end_line),
            (6, 9)
        );
        assert_eq!(
            (parent.children[1].start_line, parent.children[1].end_line),
            (10, 13)
        );
        assert_eq!(
            (sections[1].start_line, sections[1].end_line),
            (14, 30)
        );
    }

    #[test]
    fn comment_and_gap_sections_are_transparent_containers() {
        // The physical outline keeps unattached comments
        // as `comment` sections and unclaimed code as gap
        // leaves; neither may split a container. Both
        // candidates below live directly in the function,
        // so the deeper-indented one nests by indent.
        let mut gap = phys("code", 20, 25, vec![]);
        gap.gap = true;
        let physical = vec![phys(
            "fn",
            1,
            40,
            vec![phys("comment", 3, 6, vec![]), gap],
        )];
        let ext = extraction(
            vec![
                cand("in comment block", 4, 8, 0), // inside the comment section's range
                cand("in gap", 22, 26, 4),         // inside the gap leaf's range
            ],
            40,
        );
        let sections = nest(&ext, &physical);
        assert_eq!(sections.len(), 1);
        assert_eq!(titles(&sections[0].children), ["in gap"]);
    }

    #[test]
    fn unsupported_language_carries_the_flag_through() {
        let data = build_for("{\"a\": 1}\n", "json");
        assert!(!data.stats.supported);
        assert!(data.sections.is_empty());
        assert!(data.nodes.is_empty());
    }
}
