//! Coverage-guided fuzz target for `rrg` (P4).
//!
//! Feeds arbitrary bytes (lossily decoded) through the tier-3
//! generic outliner under several language gates, the tier-1
//! tree-sitter outliner (Rust), and the text/JSON renderers, and
//! asserts the core invariants on every input: never panic, range +
//! partition invariants hold, at least one section for non-empty
//! text. An assertion failure is a fuzzer crash (that is the point).
//!
//! Run: `cargo +nightly fuzz run outline -- -max_total_time=120`
//! (bounded; see fuzz/README.md). Seed corpus: `fuzz/corpus/outline/`
//! (checked in: the per-language fixtures, truncated).

#![no_main]

use libfuzzer_sys::fuzz_target;
use rrg::model::{FileOutline, Stats, Tier};
use rrg::output::{render_outline_json, render_outline_text, RenderOpts};
use rrg::rules::{normalize_lines, verify_tree};
use rrg::tier1::{outline_treesitter, Tier1Options};
use rrg::tier3::{outline_generic, Tier3Options};

fuzz_target!(|data: &[u8]| {
    let src = String::from_utf8_lossy(data).into_owned();
    let lines = normalize_lines(&src);
    let has_content = lines.iter().any(|l| !l.trim().is_empty());

    // Tier 3 under several language gates (heading/comment rules differ).
    for lang in ["text", "python", "markdown", "rust"] {
        let opts = Tier3Options { lang: lang.to_string(), ..Tier3Options::default() };
        let out = outline_generic(&src, &opts);
        if has_content {
            assert!(!out.sections.is_empty(), "tier3: empty outline for non-empty text");
        } else {
            assert!(out.sections.is_empty(), "tier3: sections for blank-only text");
        }
        assert!(
            verify_tree(&out.sections, lines.len(), &lines).is_ok(),
            "tier3 {lang}: partition/range violation"
        );
    }

    // Tier 1 (Rust): may fall back to generic, but the returned
    // tree must still satisfy the invariants.
    let t1 = outline_treesitter(
        &src,
        &Tier1Options { lang: "rust".to_string(), ..Tier1Options::default() },
    );
    if has_content {
        assert!(!t1.sections.is_empty(), "tier1: empty outline for non-empty text");
    }
    assert!(
        verify_tree(&t1.sections, lines.len(), &lines).is_ok(),
        "tier1: partition/range violation"
    );

    // Renderers must not panic on any outline, and JSON must parse.
    let outline = FileOutline {
        path: "fuzz.txt".to_string(),
        lang: "text".to_string(),
        total_lines: lines.len(),
        tier: Tier::Generic,
        hash: "aaaaaa".to_string(),
        sections: outline_generic(&src, &Tier3Options::default()).sections,
        stats: Stats::default(),
    };
    let render_opts =
        RenderOpts { depth: 3, sig_len: 100, comment_len: 80, max_tokens: None };
    let text = render_outline_text(&outline, &render_opts);
    assert!(text.text.contains("fuzz.txt"), "render lost the header");
    let json = render_outline_json(&outline, 3, 3, None);
    assert!(serde_json::from_str::<serde_json::Value>(&json).is_ok(), "invalid JSON");
});
