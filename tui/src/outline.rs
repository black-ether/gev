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
    /// `Some(message)` when `verify_tree` rejected the outline:
    /// the viewer then shows a flat line list instead of the
    /// section tree.
    pub tree_error: Option<String>,
}

/// Verify a produced outline against the library's partition
/// contract and package it for the viewer. The producers are
/// verified only by the library's own tests — nothing in the
/// library's production path calls `verify_tree` — so the viewer
/// checks every tree it consumes (the foundation review's S5)
/// and refuses to render a malformed one.
pub fn finish(outline: FileOutline, lines: Vec<String>) -> Loaded {
    let tree_error =
        match rrg::rules::verify_tree(&outline.sections, outline.total_lines, &lines) {
            Ok(()) => None,
            Err(e) => Some(e),
        };
    Loaded {
        outline,
        lines,
        tree_error,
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
        assert_eq!(loaded.tree_error, None);
    }

    #[test]
    fn finish_rejects_overlapping_siblings() {
        // Two sibling sections covering the same lines: the
        // partition guarantee says every non-blank line is
        // covered exactly once, so this must be rejected.
        let lines: Vec<String> = vec!["fn a() {".into(), "}".into()];
        let tree = vec![
            Section::new("fn", "fn a() {", 1, 2),
            Section::new("fn", "fn a() {", 1, 2),
        ];
        let loaded = finish(hand_outline(tree, &lines), lines);
        assert!(
            loaded.tree_error.is_some(),
            "overlapping siblings must fail verification"
        );
    }
}
