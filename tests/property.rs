//! P4 property tests: mutate fixtures (delete chars/lines, truncate,
//! insert garbage, swap line endings) and check the invariants on
//! every mutated input: never panic, range + partition invariants
//! hold, at least one section for non-empty text.
//!
//! Run with `cargo test --test property`. proptest is the harness:
//! cargo-fuzz needs nightly (see `fuzz/` for the coverage-guided
//! target); these property tests run on stable and are deterministic
//! under `PROPTEST_CASES` / the default seed.
//!
//! Iteration counts (set in the configs below): tier 3 = 1,000
//! cases; tier 1, random bytes, and rendering = 256 cases each
//! (tree-sitter parse cost bounds the tier-1 count).

use proptest::prelude::*;
use rrg::model::count_all;
use rrg::rules::{normalize_lines, verify_tree};
use rrg::tier1::{outline_treesitter, Tier1Options};
use rrg::tier3::{outline_generic, Tier3Options};

// Seeds: small real sources across tiers, plus degenerate inputs.
fn seeds() -> Vec<&'static str> {
    vec![
        "import os\n\ndef foo():\n    x = 1\n    return x\n\ndef bar():\n    pass\n",
        "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n",
        "# Title\n\nintro text\n\n## Sub one\n\nbody one\n\n## Sub two\n\nbody two\n",
        "struct S {\n    f: i32,\n}\n\nimpl S {\n    fn new() -> Self {\n        Self { f: 0 }\n    }\n}\n",
        "x = 1\n",
        "# only a comment\n",
        "{\n}\n",
        "",
        "\n\n   \n",
        "a = 1\n\nb = 2\n\nc = 3\n\nd = 4\n\ne = 5\n",
    ]
}

/// One mutation operation, interpreted against the current string
/// with all positions clamped (so any generated op is applicable).
#[derive(Debug, Clone)]
enum Op {
    DelChar(usize),
    DelLine(usize),
    Trunc(usize),
    Ins(usize, char),
    SwapEol,
}

fn op_strategy() -> impl Strategy<Value = Op> {
    let garbage = prop_oneof![
        Just('x'),
        Just('{'),
        Just('}'),
        Just('#'),
        Just(' '),
        Just('\t'),
        Just('\r'),
        Just('\n'),
        Just('\u{feff}'),
        Just('é'),
        Just('\0'),
        Just('/'),
        Just('"'),
        Just('='),
    ];
    prop_oneof![
        (0..2000usize).prop_map(Op::DelChar),
        (0..200usize).prop_map(Op::DelLine),
        (0..2000usize).prop_map(Op::Trunc),
        (0..2000usize, garbage).prop_map(|(i, c)| Op::Ins(i, c)),
        Just(Op::SwapEol),
    ]
}

fn apply_op(s: &mut String, op: &Op) {
    match op {
        Op::DelChar(i) => {
            let mut chars: Vec<char> = s.chars().collect();
            if !chars.is_empty() {
                chars.remove(i % chars.len());
                *s = chars.into_iter().collect();
            }
        }
        Op::DelLine(i) => {
            let mut lines: Vec<&str> = s.split('\n').collect();
            if !lines.is_empty() {
                lines.remove(i % lines.len());
                *s = lines.join("\n");
            }
        }
        Op::Trunc(n) => {
            let cut = (*n).min(s.chars().count());
            *s = s.chars().take(cut).collect();
        }
        Op::Ins(i, c) => {
            let mut chars: Vec<char> = s.chars().collect();
            let at = (*i).min(chars.len());
            chars.insert(at, *c);
            *s = chars.into_iter().collect();
        }
        Op::SwapEol => {
            *s = s.replace("\r\n", "\n").replace('\n', "\r\n");
        }
    }
}

fn mutated_strategy() -> impl Strategy<Value = String> {
    (0..seeds().len(), prop::collection::vec(op_strategy(), 0..12)).prop_map(
        |(seed_idx, ops)| {
            let mut s = seeds()[seed_idx].to_string();
            for op in &ops {
                apply_op(&mut s, op);
            }
            s
        },
    )
}

fn assert_tier3_invariants(src: &str, lang: &str) {
    let opts = Tier3Options { lang: lang.to_string(), ..Tier3Options::default() };
    let out = outline_generic(src, &opts);
    let lines = normalize_lines(src);
    let has_content = lines.iter().any(|l| !l.trim().is_empty());
    if has_content {
        assert!(!out.sections.is_empty(), "non-empty text produced no sections: {src:?}");
        assert!(count_all(&out.sections) >= 1);
    } else {
        assert!(out.sections.is_empty(), "blank-only text produced sections: {src:?}");
    }
    assert!(
        verify_tree(&out.sections, lines.len(), &lines).is_ok(),
        "partition/range violation for {src:?}: {:?}",
        verify_tree(&out.sections, lines.len(), &lines)
    );
    // Ids are dense pre-order from 1.
    let mut flat = Vec::new();
    rrg::model::flatten(&out.sections, &mut flat);
    for (i, s) in flat.iter().enumerate() {
        assert_eq!(s.id, i + 1, "ids not dense for {src:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]
    #[test]
    fn mutated_inputs_keep_tier3_invariants(src in mutated_strategy()) {
        // Tier 3 is the fallback for every language, so mutate
        // under several language gates (heading/comment rules differ).
        assert_tier3_invariants(&src, "text");
        assert_tier3_invariants(&src, "python");
        assert_tier3_invariants(&src, "markdown");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]
    #[test]
    fn mutated_inputs_keep_tier1_invariants(src in mutated_strategy()) {
        // Tier 1 on Rust: parse may fall back to generic, but the
        // returned tree must still satisfy the invariants.
        let opts = Tier1Options { lang: "rust".to_string(), ..Tier1Options::default() };
        let out = outline_treesitter(&src, &opts);
        let lines = normalize_lines(&src);
        let has_content = lines.iter().any(|l| !l.trim().is_empty());
        if has_content {
            assert!(!out.sections.is_empty(), "non-empty text produced no sections: {src:?}");
        }
        assert!(
            verify_tree(&out.sections, lines.len(), &lines).is_ok(),
            "partition/range violation for {src:?}: {:?}",
            verify_tree(&out.sections, lines.len(), &lines)
        );
    }

    #[test]
    fn random_bytes_keep_tier3_invariants(bytes in prop::collection::vec(any::<u8>(), 0..2000)) {
        let src = String::from_utf8_lossy(&bytes).into_owned();
        assert_tier3_invariants(&src, "text");
        assert_tier3_invariants(&src, "rust");
    }

    #[test]
    fn mutated_inputs_render_without_panic(src in mutated_strategy()) {
        let opts = Tier3Options { lang: "text".to_string(), ..Tier3Options::default() };
        let out = outline_generic(&src, &opts);
        let lines = normalize_lines(&src);
        let outline = rrg::model::FileOutline {
            path: "fuzz.txt".to_string(),
            lang: "text".to_string(),
            total_lines: lines.len(),
            tier: rrg::model::Tier::Generic,
            hash: "aaaaaa".to_string(),
            sections: out.sections,
            stats: rrg::model::Stats::default(),
        };
        let render_opts = rrg::output::RenderOpts { depth: 3, sig_len: 100, comment_len: 80, max_tokens: None, show_ids: false };
        let text = rrg::output::render_outline_text(&outline, &render_opts);
        assert!(text.text.contains("fuzz.txt"), "render lost the header: {:?}", text.text);
        // JSON renders and parses back.
        let json = rrg::output::render_outline_json(&outline, 3, 3, None);
        let v: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(v["path"], "fuzz.txt");
    }
}
