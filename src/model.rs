//! Common section model. Every tier (tree-sitter, TOML profile, generic
//! fallback) produces this one tree.
//!
//! Rules the producers must satisfy (spec + P1 refinements in
//! docs/archive/early-development/ASSUMPTIONS.md):
//! * Partition guarantee: every non-blank line is covered exactly once —
//!   by a leaf section, or as a header/trailer line of the nearest
//!   ancestor section (a section's own declaration/closing lines).
//!   Gaps become synthetic sections.
//! * Oversized leaves split (default 150 lines).
//! * Tiny same-kind one-line runs merge (default 4+).
//! * Comments attach by adjacency; license headers are never used as
//!   descriptions.
//! * Ranges include decorators/annotations/closing delimiter.
//! Producer contract (P1): a producer returns a **finalized** tree —
//! post-processing (split/merge, see [`crate::rules::postprocess`])
//! applied. The CLI pipeline trusts the tree as returned.

use serde::Serialize;

/// Which tier produced a file's outline.
// P1 constructs only `Generic`; P2/P3 construct the other variants.
// `Mixed` is only ever set by `Stats::aggregate` (a run total over
// files of different tiers); no single file is ever `Mixed`.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Treesitter,
    Profile,
    #[default]
    Generic,
    Mixed,
}

impl Tier {
    /// Short label used in JSON output (`"tier":"treesitter"`) and
    /// `--stats`.
    pub fn label(self) -> &'static str {
        match self {
            Tier::Treesitter => "treesitter",
            Tier::Profile => "profile",
            Tier::Generic => "generic",
            Tier::Mixed => "mixed",
        }
    }
}

/// Where a section's attached [`Section::comment`] came from.
/// Renderers show a comment as a trailing `   // …` header suffix
/// only when it came from *above* the declaration: a docstring or
/// an inner-doc block lives *inside* the section's own body, so
/// repeating it on the header line duplicates body content the
/// viewer can already show (the TUI shows the docstring line
/// itself when the section is expanded). The comment text stays
/// in the model and in JSON either way; only the header suffix
/// is suppressed for `Body`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommentOrigin {
    /// A comment block above the declaration (the tier-2 and
    /// tier-3 attachment paths only ever produce this).
    #[default]
    Leading,
    /// Inside the body: a leading docstring (first string
    /// statement) or leading inner-doc (`//!`) comments.
    Body,
}

/// One grouped item inside a section: a member of an `imports`
/// group or of a merged `kind (N items)` group. The count that used
/// to live in the kind string (`code (4 items)`) now lives in
/// `Section.members.len()`; the JSON kind is the plain kind.
#[derive(Debug, Clone, Serialize)]
pub struct Member {
    /// 1-based line of the item.
    pub line: usize,
    /// The item's source text (whitespace-normalized description).
    pub text: String,
    /// The item's own kind (e.g. `code`, `import`).
    pub kind: String,
}

/// One section of a file outline.
#[derive(Debug, Clone, Serialize)]
pub struct Section {
    /// Kind label, e.g. `struct`, `fn`, `imports`, `top-level code`,
    /// `consts (12 items)`, `part 2/3`.
    pub kind: String,
    /// First line of the declaration, whitespace-normalized.
    /// Truncated to `--sig-len` (default 100) at render time.
    pub description: String,
    /// 1-based inclusive line range.
    pub start_line: usize,
    pub end_line: usize,
    /// Precise source span in byte offsets into the file
    /// (`start_byte` inclusive, `end_byte` exclusive), when the
    /// producing tier knows it (tree-sitter tier only, from the
    /// node's span). Line ranges are display coordinates: two
    /// sections can legitimately share a boundary line (e.g. a
    /// closing brace and the next item on one line, `}impl S {`),
    /// and their line ranges then cannot both be complete without
    /// overlapping — the byte span is the authoritative span, and
    /// it never overlaps between siblings. `None` when unknown
    /// (profile/generic tiers, gap leaves, imports). Omitted
    /// from JSON when unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_byte: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_byte: Option<usize>,
    /// Attached comment: first sentence, rendered with a `//` marker
    /// regardless of language. `None` when no comment attaches.
    pub comment: Option<String>,
    /// Origin of `comment` (see [`CommentOrigin`]). Render-time
    /// bookkeeping only: never serialized, so the JSON shape is
    /// unchanged.
    #[serde(skip)]
    pub comment_origin: CommentOrigin,
    /// 1-based inclusive line span of a `Body`-origin comment
    /// (the docstring / inner-doc lines themselves, inside this
    /// section's range), when the producing tier knows it
    /// (tier 1 only). The numbered text renderer uses it to show
    /// the docstring as the section's first body lines instead
    /// of the suppressed header suffix. Never serialized.
    #[serde(skip)]
    pub comment_lines: Option<(usize, usize)>,
    /// Child sections.
    pub children: Vec<Section>,
    /// Grouped items this section stands for (members of an
    /// `imports` group or of a merged `kind (N items)` group).
    /// Empty for ordinary sections; omitted from JSON when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Member>,
    /// True when the section does not correspond to a single
    /// declaration/heading in the source: gap sections, `part k/n`
    /// splits, and merged `kind (N items)` groups.
    pub synthetic: bool,
    /// True when the section exists only to fill a gap between
    /// declarations (a subset of synthetic sections). Used for the
    /// `synthetic_gap_line_share` stat. Part-splits and merges are
    /// synthetic but not gaps.
    #[serde(skip)]
    pub gap: bool,
    /// Kind labels of the synthetic-wrapper ancestors between this
    /// section and its nearest non-wrapper ancestor, outermost
    /// first (e.g. `["if", "else"]` for a function in the `else`
    /// branch of a top-level `if`). Empty for ordinary sections.
    /// The wrapper ancestors themselves are real nodes in the
    /// tree (see `is_wrapper_link`); this records the promotion
    /// so JSON consumers see it without walking the tree.
    /// Omitted from JSON when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
    /// Number of descendants hidden when this section is folded at the
    /// requested depth. Computed at render time, not stored by producers.
    #[serde(skip)]
    pub hidden_descendants: usize,
}

impl Drop for Section {
    /// Iterative destruction: a deeply nested tree (10,000 levels)
    /// must not overflow the stack when dropped. The derived `Drop`
    /// recurses once per nesting level through `children` — the
    /// 10,000-level tier-1/tier-3 tests overflowed a 1 MiB thread
    /// (Windows `STATUS_STACK_OVERFLOW`) at destruction time, after
    /// construction, traversal and validation had all completed on
    /// the same stack. Draining each node's children onto an
    /// explicit heap stack keeps destruction O(1) in stack: a node
    /// whose children were drained drops shallowly (its own `Drop`
    /// then runs on an empty `children` vec and returns at once).
    /// The other fields (`members`, `skipped`) are flat vecs of
    /// leaves and never recurse.
    fn drop(&mut self) {
        let mut stack = std::mem::take(&mut self.children);
        while let Some(mut node) = stack.pop() {
            stack.extend(node.children.drain(..));
        }
    }
}

impl Section {
    pub fn new(kind: &str, description: &str, start_line: usize, end_line: usize) -> Self {
        Self {
            kind: kind.to_string(),
            description: description.to_string(),
            start_line,
            end_line,
            start_byte: None,
            end_byte: None,
            comment: None,
            comment_origin: CommentOrigin::Leading,
            comment_lines: None,
            children: Vec::new(),
            members: Vec::new(),
            synthetic: false,
            gap: false,
            skipped: Vec::new(),
            hidden_descendants: 0,
        }
    }

    /// True when this section is a collapsible wrapper link: a
    /// synthetic wrapper, or a tier-3 structural grouping header
    /// (`code`/`text`), with exactly one child. Renderers fold
    /// such a node into its child — the child's displayed
    /// description is prefixed with the wrapper chain joined by
    /// ` › ` — instead of showing it as its own line. A real
    /// declaration (`fn`, `class`, …) never collapses, however
    /// few children it has: it always keeps its own line, so a
    /// function body gaining wrapper children does not change
    /// `-d1` output. See docs/archive/early-development/ASSUMPTIONS.md (Round D).
    pub fn is_wrapper_link(&self) -> bool {
        if self.children.len() != 1 {
            return false;
        }
        // Tier-1 synthetic wrappers (`if`/`object`/`call`/…)
        // and tier-3 grouping headers are structural scaffolding;
        // a single-child chain of them carries no branching
        // information, so joining it loses nothing. Gap leaves,
        // split parts and merged groups are childless, so they
        // never match; a `code`/`text` section with a child is a
        // tier-3 header (no tier-1/2 declaration uses those kinds).
        self.synthetic || matches!(self.kind.as_str(), "code" | "text")
    }

    /// The comment to render as this section's trailing
    /// `   // …` header suffix: the attached comment when it came
    /// from above the declaration, `None` for a docstring /
    /// inner-doc comment (that text is body content, shown as
    /// body lines where a renderer shows body lines — never
    /// duplicated on the header).
    pub fn header_comment(&self) -> Option<&str> {
        match self.comment_origin {
            CommentOrigin::Leading => self.comment.as_deref(),
            CommentOrigin::Body => None,
        }
    }

    /// Number of lines this section spans (inclusive).
    pub fn line_count(&self) -> usize {
        self.end_line.saturating_sub(self.start_line) + 1
    }

    /// True when this section has no children (a leaf of the tree).
    pub fn is_leaf(&self) -> bool {
        self.children.is_empty()
    }

    /// Total number of descendants (children, grandchildren, ...).
    /// Iterative (explicit stack): a 10,000-deep tree must not
    /// overflow. (Was recursive before P4; no caller was in a hot
    /// path, but the public API should not overflow on deep trees.)
    pub fn descendant_count(&self) -> usize {
        let mut n = 0;
        let mut stack: Vec<&Section> = self.children.iter().collect();
        while let Some(s) = stack.pop() {
            n += 1;
            stack.extend(s.children.iter());
        }
        n
    }
}

/// Total number of sections in the tree (all depths).
/// Iterative: a 10,000-deep tree must not overflow.
pub fn count_all(sections: &[Section]) -> usize {
    let mut n = 0;
    let mut stack: Vec<&Section> = sections.iter().collect();
    while let Some(s) = stack.pop() {
        n += 1;
        stack.extend(s.children.iter());
    }
    n
}

/// Pre-order flattening of the whole tree.
/// Iterative: a 10,000-deep tree must not overflow.
pub fn flatten<'a>(sections: &'a [Section], out: &mut Vec<&'a Section>) {
    let mut stack: Vec<&'a Section> = sections.iter().rev().collect();
    while let Some(s) = stack.pop() {
        out.push(s);
        stack.extend(s.children.iter().rev());
    }
}

/// Number of sections at each depth: index `d - 1` holds the count at
/// depth `d` (top-level sections are depth 1).
/// Iterative: a 10,000-deep tree must not overflow.
pub fn sections_by_depth(sections: &[Section]) -> Vec<usize> {
    let mut counts = Vec::new();
    let mut stack: Vec<(&Section, usize)> = sections.iter().map(|s| (s, 1)).collect();
    while let Some((s, depth)) = stack.pop() {
        if counts.len() < depth {
            counts.resize(depth, 0);
        }
        counts[depth - 1] += 1;
        stack.extend(s.children.iter().map(|c| (c, depth + 1)));
    }
    counts
}

/// Coverage statistics for one file (spec section 4). Computed by
/// [`Stats::compute`] from the finalized tree plus the source lines.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Stats {
    /// Total lines in the file (including blanks).
    pub total_lines: usize,
    /// Non-blank lines in the file.
    pub non_blank_lines: usize,
    /// Total sections (all depths).
    pub total_sections: usize,
    /// Section counts by depth (index `d - 1` = depth `d`).
    pub sections_by_depth: Vec<usize>,
    /// Median section length in lines (over all sections).
    pub median_section_len: f64,
    /// Longest section in lines.
    pub max_section_len: usize,
    /// Non-blank lines covered by synthetic gap sections.
    pub synthetic_gap_lines: usize,
    /// Share of non-blank lines in synthetic gap sections (0.0–1.0).
    pub synthetic_gap_line_share: f64,
    /// Number of `part k/n` sections created by splitting oversized
    /// leaves.
    pub splits: usize,
    /// Number of groups formed by merging tiny one-line runs.
    pub merges: usize,
    /// Tier that produced the outline.
    pub tier: Tier,
    /// Lines inside parse-error regions (0.0 for the generic tier,
    /// which has no parser errors).
    pub error_region_lines: usize,
    /// Share of lines in error regions (0.0–1.0).
    pub error_region_line_share: f64,
    /// Wall time spent outlining this file, milliseconds.
    pub parse_time_ms: f64,
}

impl Stats {
    /// Compute stats from a finalized tree and the file's normalized
    /// lines. `splits`/`merges` come from the producer's post-processing
    /// counts; `error_region_line_share` is 0.0 for tiers without a
    /// parser (generic) and supplied by tree-sitter tiers in P2.
    #[allow(clippy::too_many_arguments)]
    pub fn compute(
        sections: &[Section],
        lines: &[String],
        splits: usize,
        merges: usize,
        tier: Tier,
        error_region_lines: usize,
        parse_time_ms: f64,
    ) -> Stats {
        let total_lines = lines.len();
        let non_blank_lines = lines.iter().filter(|l| !l.trim().is_empty()).count();
        let mut all: Vec<&Section> = Vec::new();
        flatten(sections, &mut all);
        let mut lengths: Vec<usize> = all.iter().map(|s| s.line_count()).collect();
        lengths.sort_unstable();
        let median_section_len = if lengths.is_empty() {
            0.0
        } else if lengths.len() % 2 == 1 {
            lengths[lengths.len() / 2] as f64
        } else {
            let m = lengths.len() / 2;
            (lengths[m - 1] + lengths[m]) as f64 / 2.0
        };
        let max_section_len = lengths.last().copied().unwrap_or(0);
        // Gap lines: non-blank lines inside gap *leaf* sections only,
        // so nested gap sections (should not occur) cannot double-count.
        let mut synthetic_gap_lines = 0;
        for s in &all {
            if s.gap && s.is_leaf() {
                // Defensive slicing: a malformed tree (start 0, end
                // past the file) must not panic stats computation —
                // clamp to the file instead of indexing directly.
                let lo = s.start_line.saturating_sub(1);
                let hi = s.end_line.min(lines.len());
                if lo < hi {
                    synthetic_gap_lines += lines[lo..hi]
                        .iter()
                        .filter(|l| !l.trim().is_empty())
                        .count();
                }
            }
        }
        let synthetic_gap_line_share = if non_blank_lines == 0 {
            0.0
        } else {
            synthetic_gap_lines as f64 / non_blank_lines as f64
        };
        let error_region_line_share = if total_lines == 0 {
            0.0
        } else {
            error_region_lines as f64 / total_lines as f64
        };
        Stats {
            total_lines,
            non_blank_lines,
            total_sections: all.len(),
            sections_by_depth: sections_by_depth(sections),
            median_section_len,
            max_section_len,
            synthetic_gap_lines,
            synthetic_gap_line_share,
            splits,
            merges,
            tier,
            error_region_lines,
            error_region_line_share,
            parse_time_ms,
        }
    }

    /// Aggregate per-file stats into a run total. Medians do not
    /// aggregate, so the total median is the median of the per-file
    /// medians — an approximation, labelled as such in the text
    /// rendering by the caller when it matters; prefer recomputing
    /// from the pooled trees for an exact total median.
    pub fn aggregate(files: &[Stats]) -> Stats {
        let mut depths: Vec<usize> = Vec::new();
        for s in files {
            if depths.len() < s.sections_by_depth.len() {
                depths.resize(s.sections_by_depth.len(), 0);
            }
            for (i, c) in s.sections_by_depth.iter().enumerate() {
                depths[i] += c;
            }
        }
        let mut medians: Vec<f64> = files.iter().map(|s| s.median_section_len).collect();
        medians.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median_section_len = if medians.is_empty() {
            0.0
        } else if medians.len() % 2 == 1 {
            medians[medians.len() / 2]
        } else {
            let m = medians.len() / 2;
            (medians[m - 1] + medians[m]) / 2.0
        };
        let total_lines: usize = files.iter().map(|s| s.total_lines).sum();
        let non_blank_lines: usize = files.iter().map(|s| s.non_blank_lines).sum();
        let synthetic_gap_lines: usize = files.iter().map(|s| s.synthetic_gap_lines).sum();
        let error_region_lines: usize = files.iter().map(|s| s.error_region_lines).sum();
        Stats {
            total_lines,
            non_blank_lines,
            total_sections: files.iter().map(|s| s.total_sections).sum(),
            sections_by_depth: depths,
            median_section_len,
            max_section_len: files.iter().map(|s| s.max_section_len).max().unwrap_or(0),
            synthetic_gap_lines,
            synthetic_gap_line_share: if non_blank_lines == 0 {
                0.0
            } else {
                synthetic_gap_lines as f64 / non_blank_lines as f64
            },
            splits: files.iter().map(|s| s.splits).sum(),
            merges: files.iter().map(|s| s.merges).sum(),
            // The run total's tier is the common tier when every
            // file agrees, else `Mixed` (it used to hardcode
            // `Generic`, which misreported once tier 1 landed).
            tier: match files.first() {
                Some(first) if files.iter().all(|s| s.tier == first.tier) => first.tier,
                Some(_) => Tier::Mixed,
                None => Tier::default(),
            },
            error_region_lines,
            error_region_line_share: if total_lines == 0 {
                0.0
            } else {
                error_region_lines as f64 / total_lines as f64
            },
            parse_time_ms: files.iter().map(|s| s.parse_time_ms).sum(),
        }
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
    /// Short content hash (first 6 hex chars), in JSON output and
    /// for `rrg get --hash` staleness warnings.
    pub hash: String,
    /// Top-level sections (children of the implicit file root).
    pub sections: Vec<Section>,
    /// Coverage statistics for this file.
    pub stats: Stats,
    /// Why the outline fell back to a lower tier (`None` when the
    /// tier in `tier` is the intended one for the language).
    /// Values: tier-1 health-check reasons (`"error-share"`,
    /// `"no-sections"`, `"parse-timeout-or-no-grammar"`),
    /// `"no-grammar"` / `"no-profile"` (an explicit `--tier`
    /// request could not be satisfied), `"tier-panic"`. A
    /// downstream consumer (PREX) must treat a present reason as
    /// a degraded outline, not a complete structural
    /// representation. Omitted from JSON when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    /// True when the requested/detected language is not a
    /// recognized language (no grammar, no profile, no known
    /// generic handling): the outline is generic line structure
    /// for an unsupported language. Omitted from JSON when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lang_unknown: bool,
}

/// Split/merge thresholds from the spec (P1 makes them configurable via
/// `--max-section-lines` / `--merge-min`; these are the defaults).
pub mod defaults {
    /// Oversized leaves split above this many lines.
    pub const MAX_LEAF_LINES: usize = 150;
    /// Tiny same-kind one-line runs merge at this count and above.
    pub const MERGE_RUN_MIN: usize = 4;
    /// Files larger than this are skipped (2 MB).
    pub const MAX_FILE_BYTES: usize = 2_000_000;
    /// A line longer than this makes its paragraph one opaque
    /// `minified` section. 2,000 was picked from the eval corpus
    /// (2026-11-30): the longest legitimate code line in 2,943 text
    /// files is 1,926 chars (a Tcl test); the minified lodash.js is
    /// 4,143 and single-line SVGs are 3,400–10,600.
    pub const MAX_LINE_CHARS: usize = 2_000;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_comment_only_for_leading_origin() {
        let mut s = Section::new("class", "class Item:", 11, 22);
        s.comment = Some("A line item on an order.".to_string());
        // Default origin is Leading: the suffix shows.
        assert_eq!(s.header_comment(), Some("A line item on an order."));
        // A docstring-sourced comment stays in the model but
        // never becomes a header suffix.
        s.comment_origin = CommentOrigin::Body;
        assert_eq!(s.header_comment(), None);
        assert_eq!(s.comment.as_deref(), Some("A line item on an order."));
        // Neither origin field is serialized: the JSON shape is
        // exactly the pre-origin shape.
        let v = serde_json::to_value(&s).expect("section serializes");
        assert_eq!(v["comment"], "A line item on an order.");
        assert!(v.get("comment_origin").is_none());
        assert!(v.get("comment_lines").is_none());
    }

    #[test]
    fn aggregate_tier_is_common_tier_or_mixed() {
        let ts = Stats { tier: Tier::Treesitter, ..Default::default() };
        let gen = Stats { tier: Tier::Generic, ..Default::default() };
        assert_eq!(Stats::aggregate(&[ts.clone(), ts.clone()]).tier, Tier::Treesitter);
        assert_eq!(Stats::aggregate(&[gen.clone(), gen.clone()]).tier, Tier::Generic);
        assert_eq!(Stats::aggregate(&[ts, gen]).tier, Tier::Mixed);
        assert_eq!(Stats::aggregate(&[]).tier, Tier::Generic);
        assert_eq!(Tier::Mixed.label(), "mixed");
    }
}
