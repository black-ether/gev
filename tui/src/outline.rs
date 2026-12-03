//! File loading and outline production for the viewer.
//!
//! This mirrors the CLI's own pipeline (`src/cli.rs` in the `rrg`
//! crate: `load_text_file` + `outline_loaded` with default
//! options, `--tier auto`) using only the library's public API,
//! because `outline_loaded` itself is private to the CLI module.
//! The mirroring is deliberate and narrow: same size limit, same
//! binary check, same detection, same tier dispatch (tree-sitter
//! when a grammar is linked, then the profile tier, then generic),
//! same tier-1 health-check fallback routing, same panic
//! isolation. If the CLI's dispatch changes, this file must be
//! re-checked against it — the parity tests in `tests/parity.rs`
//! are the tripwire.

use std::path::Path;
use std::time::Instant;

use rrg::detect::{detect_with_content, LangKind};
use rrg::model::{FileOutline, Section, Tier};
use rrg::rules::{fnv1a_hex, normalize_lines};
use rrg::tier2::LazyProfiles;

/// Why a file could not be loaded (before outlining).
pub enum LoadError {
    /// Failed with a reason (missing file, directory, read error).
    Failed(String),
    /// Skipped with a notice (binary, over the size limit).
    Skipped(String),
}

/// Read a file's bytes, enforcing the CLI's size limit and binary
/// (NUL) check. Returns the raw bytes and the lossily decoded text.
/// Mirrors `load_text_file` in the CLI (without the memory-map
/// fast path, which does not affect the result).
pub fn load_text_file(display: &str, max_bytes: usize) -> Result<(Vec<u8>, String), LoadError> {
    let path = Path::new(display);
    let md = std::fs::metadata(path)
        .map_err(|e| LoadError::Failed(format!("cannot read file: {e}")))?;
    if md.is_dir() {
        return Err(LoadError::Failed("is a directory".to_string()));
    }
    let size = md.len() as usize;
    if size > max_bytes {
        return Err(LoadError::Skipped(format!(
            "NOTICE {display} skipped: file is {size} bytes, over the {max_bytes}-byte limit"
        )));
    }
    let bytes = std::fs::read(path)
        .map_err(|e| LoadError::Failed(format!("cannot read file: {e}")))?;
    if bytes.contains(&0) {
        return Err(LoadError::Skipped(format!(
            "NOTICE {display} skipped: binary file (contains NUL bytes)"
        )));
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok((bytes, text))
}

/// Outline already-loaded file content with the CLI's default
/// options (`--tier auto`, comments dropped, split leaf sections
/// above 150 lines, merge runs of 4+). Returns the outline and the
/// file's normalized source lines.
///
/// Mirrors `outline_loaded` in `src/cli.rs`; see this module's
/// docs. Panics inside a tier are isolated exactly as the CLI
/// isolates them; a panic in the dispatch itself propagates to the
/// caller (the CLI marks the file failed in that case; the viewer
/// reports the error and exits).
pub fn outline_loaded(
    display: &str,
    bytes: &[u8],
    text: &str,
    profiles: &LazyProfiles,
) -> (FileOutline, Vec<String>) {
    let detected = detect_with_content(display, text);
    let lines = normalize_lines(text);
    let max_section_lines = rrg::model::defaults::MAX_LEAF_LINES;
    let merge_min = rrg::model::defaults::MERGE_RUN_MIN;
    let t3opts = rrg::tier3::Tier3Options {
        lang: detected.lang.clone(),
        max_section_lines,
        merge_run_min: merge_min,
        show_comments: false,
    };
    let t1opts = rrg::tier1::Tier1Options {
        lang: detected.lang.clone(),
        max_section_lines,
        merge_run_min: merge_min,
        standalone_comments: false,
        show_comments: false,
        ..rrg::tier1::Tier1Options::default()
    };
    let t2opts = rrg::tier2::Tier2Options {
        lang: detected.lang.clone(),
        max_section_lines,
        merge_run_min: merge_min,
        standalone_comments: false,
        show_comments: false,
    };
    let has_grammar = rrg::tier1::has_grammar(&detected.lang);
    let started = Instant::now();

    type Parts = (
        Vec<Section>,
        usize,
        usize,
        Tier,
        usize,
        Option<String>,
    );

    // Generic tier, panic-isolated (mirrors the CLI's `generic`).
    let generic = |reason: Option<&'static str>| -> Parts {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rrg::tier3::outline_generic(text, &t3opts)
        })) {
            Ok(o) => (
                o.sections,
                o.splits,
                o.merges,
                Tier::Generic,
                0,
                reason.map(|r| r.to_string()),
            ),
            Err(_) => (
                Vec::new(),
                0,
                0,
                Tier::Generic,
                0,
                reason.map(|r| r.to_string()),
            ),
        }
    };
    // Profile tier, panic-isolated. `None` when there is no profile
    // or the tier panicked (the caller then falls back to generic).
    let try_profile = |reason: Option<&'static str>| -> Option<Parts> {
        let p = profiles
            .get()
            .for_lang(&detected.lang)
            .or_else(|| profiles.get().for_path(display))?;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rrg::tier2::outline_profile(text, &p, &t2opts)
        })) {
            Ok(t2) => Some((
                t2.sections,
                t2.splits,
                t2.merges,
                t2.tier,
                0,
                reason.map(|r| r.to_string()),
            )),
            Err(_) => None,
        }
    };

    let (sections, splits, merges, tier, error_lines, fallback_reason) = if has_grammar {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rrg::tier1::outline_treesitter(text, &t1opts)
        })) {
            Ok(o) if !o.fallback => (o.sections, o.splits, o.merges, o.tier, o.error_region_lines, None),
            Ok(o) => {
                // Tier-1 health-check fallback: prefer tier 2 when
                // a profile exists for this language. The fallback
                // reason is tier 1's, whichever tier wins.
                let reason = o.fallback_reason.map(|r| r.to_string());
                match try_profile(None) {
                    Some(t2) if t2.3 == Tier::Profile => {
                        (t2.0, t2.1, t2.2, t2.3, t2.4, reason)
                    }
                    _ => (o.sections, o.splits, o.merges, o.tier, o.error_region_lines, reason),
                }
            }
            Err(_) => generic(Some("tier-panic")),
        }
    } else if let Some(t2) = try_profile(None) {
        t2
    } else {
        generic(None)
    };
    let parse_ms = started.elapsed().as_secs_f64() * 1000.0;
    let stats = rrg::model::Stats::compute(&sections, &lines, splits, merges, tier, error_lines, parse_ms);
    let lang_unknown = detected.kind == LangKind::Unknown;
    (
        FileOutline {
            path: display.to_string(),
            lang: detected.lang,
            total_lines: lines.len(),
            tier,
            hash: fnv1a_hex(bytes),
            sections,
            stats,
            fallback_reason,
            lang_unknown,
        },
        lines,
    )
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

/// Load and outline one file end to end, panic-isolated as a
/// whole (mirrors the CLI's `process_file`).
pub fn process_file(display: &str, profiles: &LazyProfiles) -> Result<Loaded, LoadError> {
    let (bytes, text) = load_text_file(display, rrg::model::defaults::MAX_FILE_BYTES)?;
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        outline_loaded(display, &bytes, &text, profiles)
    })) {
        Ok((outline, lines)) => Ok(finish(outline, lines)),
        Err(_) => Err(LoadError::Failed(
            "internal error while outlining (isolated)".to_string(),
        )),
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
}
