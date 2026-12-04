//! File loading and outline production for the viewer.
//!
//! Since B1 this is a thin wrapper over the library's published
//! pipeline (`rrg::cli::outline_file` / `rrg::cli::outline_text`):
//! file loading, detection, tier dispatch (tree-sitter when a
//! grammar is linked, then the profile tier, then generic), the
//! tier-1 health-check fallback routing and both layers of
//! panic isolation live in the library now, shared with the
//! CLI (B1). The pipeline is the library's, but the options are
//! the TUI's own display defaults — comments shown, everything
//! else at the CLI defaults (see `tui_options`). What stays in
//! this file is viewer policy only: `finish` (advisory
//! `verify_tree` + range clamping) and the `Loaded` packaging.

use rrg::cli::{OutlineOptions, OutlineOutcome};
use rrg::model::{FileOutline, Section};
use rrg::tier2::LazyProfiles;

use crate::rawfile::RawFile;

/// Why a file could not be loaded or outlined.
pub enum LoadError {
    /// Failed with a reason (missing file, directory, read
    /// error, internal pipeline error).
    Failed(String),
    /// Skipped with a notice (binary, over the size limit).
    Skipped(String),
}

/// The TUI's own display options: the pipeline is the
/// library's (shared, B1), but the options are the TUI's own
/// display defaults — comments shown, everything else at the
/// CLI defaults. `standalone_comments` stays false: attached
/// doc comments become a trailing `// {first line}` annotation
/// on the item's row, and unattached comment blocks become
/// their own `comment` sections.
fn tui_options() -> OutlineOptions {
    OutlineOptions {
        show_comments: true,
        ..OutlineOptions::default()
    }
}

/// Outline already-loaded file content with the TUI's own
/// display options (see `tui_options`). Returns the outline
/// and the file's normalized source lines. (Kept under the
/// name and shape the golden tests and app tests use.)
///
/// The library entry point isolates panics and reports them as
/// `OutlineOutcome::Failed`; this wrapper's original contract
/// let a dispatch-level panic propagate, and its callers still
/// treat one as a hard failure — so a `Failed` outcome panics
/// here with the library's reason.
pub fn outline_loaded(
    display: &str,
    bytes: &[u8],
    text: &str,
    profiles: &LazyProfiles,
) -> (FileOutline, Vec<String>) {
    match rrg::cli::outline_text(display, bytes, text, &tui_options(), profiles) {
        OutlineOutcome::Outlined(outline, _note, lines) => (outline, lines),
        OutlineOutcome::Failed(reason) => panic!("{reason}"),
        // The in-memory entry never skips: the content is
        // already loaded, so there is nothing to skip.
        OutlineOutcome::Skipped(notice) => panic!("{notice}"),
    }
}

/// A loaded and outlined file, with the tree-verification
/// outcome.
pub struct Loaded {
    pub outline: FileOutline,
    /// The file's normalized source lines.
    pub lines: Vec<String>,
    /// `Some(message)` when `verify_tree` rejected the outline
    /// (its first violation). Advisory only: the header badges
    /// it and the tree renders anyway (see `finish`).
    pub tree_warning: Option<String>,
    /// The file's raw-byte facts, captured at open by
    /// `process_file` for Step 1's editing (BOM, per-line
    /// endings, content hash — see `rawfile`). `None` for
    /// in-memory loads, which have no disk backing, and
    /// when the raw read failed (see `process_file`).
    pub raw: Option<RawFile>,
}

/// Verify a produced outline against the library's partition
/// contract and package it for the viewer. The producers are
/// verified only by the library's own tests — nothing in the
/// library's production path calls `verify_tree` — so the viewer
/// checks every tree it consumes (the foundation review's S5).
///
/// The check is **advisory** (Jojo's decision, 2026-12-04):
/// genuine producer output can violate the strict contract —
/// overlapping chain-merge siblings in pp.ps1, duplicate
/// same-line enum-variant siblings in the library's own
/// src/tier2.rs (the latter deliberate, documented behaviour) —
/// so a failure badges the header with the first violation and
/// the tree renders normally, keeping the viewer's output
/// byte-identical to the CLI's. Refusing to render cost more
/// (a flat line list for real files) than the violations do.
///
/// One hard guard remains, applied after verification so the
/// warning describes the tree as produced: every section range
/// is clamped into the file's line bounds. The row builder
/// iterates section ranges (`body_lines`, `decl_line` in
/// model.rs), so a wildly out-of-bounds end line would hang it
/// and a 0 line number would underflow its `n - 1` indexing;
/// clamping bounds both by the real line count. It is a no-op
/// for every in-bounds tree — overlaps and duplicates, the
/// violations real producers actually emit, are untouched.
pub fn finish(mut outline: FileOutline, lines: Vec<String>) -> Loaded {
    let tree_warning =
        match rrg::rules::verify_tree(&outline.sections, outline.total_lines, &lines) {
            Ok(()) => None,
            Err(e) => Some(e),
        };
    clamp_ranges(&mut outline.sections, outline.total_lines);
    Loaded {
        outline,
        lines,
        tree_warning,
        // In-memory loads have no disk backing, so there
        // are no raw bytes to capture; `process_file`
        // attaches the facts for real files.
        raw: None,
    }
}

/// Clamp every section's range into `1..=total_lines` (and
/// `start <= end`), iteratively — a section tree can be 10,000
/// levels deep. See `finish` for why this guard exists.
fn clamp_ranges(sections: &mut [Section], total_lines: usize) {
    let hi = total_lines.max(1);
    let mut stack: Vec<&mut Section> = sections.iter_mut().collect();
    while let Some(s) = stack.pop() {
        s.start_line = s.start_line.clamp(1, hi);
        s.end_line = s.end_line.clamp(s.start_line, hi);
        stack.extend(s.children.iter_mut());
    }
}

/// Load and outline one file end to end via the library's
/// published [`outline_file`](rrg::cli::outline_file) (which
/// carries the panic isolation), then apply the viewer's
/// `finish` policy.
pub fn process_file(display: &str, profiles: &LazyProfiles) -> Result<Loaded, LoadError> {
    match rrg::cli::outline_file(display, &tui_options(), profiles) {
        OutlineOutcome::Outlined(outline, _note, lines) => {
            let mut loaded = finish(outline, lines);
            // Capture the raw-byte facts for Step 1's
            // editing, alongside the pipeline's own load.
            // A failed read (the file raced us, say) must
            // not break viewing: the facts are simply
            // absent, as for an in-memory load.
            if let Ok(bytes) = std::fs::read(display) {
                loaded.raw = Some(RawFile::parse(&bytes));
            }
            Ok(loaded)
        }
        OutlineOutcome::Skipped(notice) => Err(LoadError::Skipped(notice)),
        OutlineOutcome::Failed(reason) => Err(LoadError::Failed(reason)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rrg::model::{Section, Stats, Tier};

    /// A hand-built outline over `lines`, for exercising
    /// `finish` with trees no real producer would emit.
    fn hand_outline(sections: Vec<Section>, lines: &[String]) -> FileOutline {
        let stats = Stats::compute(&sections, lines, 0, 0, Tier::Generic, 0, 0.0);
        FileOutline {
            path: "hand.rs".to_string(),
            lang: "rust".to_string(),
            total_lines: lines.len(),
            tier: Tier::Generic,
            hash: String::new(),
            sections,
            stats,
            fallback_reason: None,
            lang_unknown: false,
        }
    }

    #[test]
    fn finish_accepts_a_valid_tree() {
        let lines: Vec<String> = vec!["fn a() {".into(), "}".into()];
        let tree = vec![Section::new("fn", "fn a() {", 1, 2)];
        let loaded = finish(hand_outline(tree, &lines), lines);
        assert_eq!(loaded.tree_warning, None);
    }

    #[test]
    fn finish_reports_overlapping_siblings_but_keeps_the_tree() {
        // Two sibling sections covering the same lines violate
        // the partition guarantee, so verification must report
        // it — but under the advisory policy (see `finish`) the
        // tree is kept intact for rendering, ranges included:
        // overlaps are not the out-of-bounds class the clamp
        // guards against.
        let lines: Vec<String> = vec!["fn a() {".into(), "}".into()];
        let tree = vec![
            Section::new("fn", "fn a() {", 1, 2),
            Section::new("fn", "fn a() {", 1, 2),
        ];
        let loaded = finish(hand_outline(tree, &lines), lines);
        let warning = loaded
            .tree_warning
            .expect("overlapping siblings must fail verification");
        assert!(
            warning.contains("overlap"),
            "unexpected violation message: {warning}"
        );
        assert_eq!(loaded.outline.sections.len(), 2);
        assert_eq!(
            (
                loaded.outline.sections[1].start_line,
                loaded.outline.sections[1].end_line
            ),
            (1, 2),
            "in-bounds ranges pass through unclamped"
        );
    }

    #[test]
    fn finish_clamps_out_of_bounds_ranges() {
        // The one class verification failure must not hand to
        // the row builder raw: ranges escaping the file (a huge
        // end line would hang its range iteration; a 0 line
        // number would underflow its indexing). The warning
        // still reports the tree as produced; the ranges are
        // clamped into the file's bounds.
        let lines: Vec<String> = vec!["fn a() {".into(), "}".into()];
        let inner = Section::new("fn", "fn inner() {", 0, 2);
        let mut tree = vec![Section::new("fn", "fn a() {", 1, 999)];
        tree[0].children = vec![inner];
        let loaded = finish(hand_outline(tree, &lines), lines);
        assert!(loaded.tree_warning.is_some());
        let outer = &loaded.outline.sections[0];
        assert_eq!((outer.start_line, outer.end_line), (1, 2));
        let child = &outer.children[0];
        assert_eq!((child.start_line, child.end_line), (1, 2));
    }

    #[test]
    fn process_file_captures_raw_facts_with_the_outlines_hash() {
        // A real file on disk: `process_file` attaches the
        // raw-byte facts, and their hash is the outline's
        // own hash — the two are computed by the same
        // function over the same bytes, so the save path's
        // changed-on-disk guard can compare them directly.
        let path = std::env::temp_dir().join(format!(
            "rrg-view-rawfile-test-{}.rs",
            std::process::id()
        ));
        std::fs::write(&path, "fn a() {\r\n    x();\n}\r\n").expect("temp file writes");
        let display = path.to_string_lossy().into_owned();
        let profiles = rrg::tier2::LazyProfiles::new(None);
        let loaded = match process_file(&display, &profiles) {
            Ok(loaded) => loaded,
            Err(_) => panic!("temp file must outline"),
        };
        let raw = loaded.raw.as_ref().expect("raw facts are captured");
        let raw_hash = raw.hash.clone();
        let outline_hash = loaded.outline.hash.clone();
        let reconstructed = raw.reconstruct();
        std::fs::remove_file(&path).expect("temp file is cleaned up");
        assert_eq!(raw_hash, outline_hash);
        assert_eq!(reconstructed, b"fn a() {\r\n    x();\n}\r\n");
    }
}
