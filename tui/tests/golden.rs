//! Golden tests for the TUI's own `--dump` format.
//!
//! CLI byte-parity was retired by Jojo's decision (2026-12-04):
//! the TUI now has its own display defaults (start-line gutter
//! instead of ranges; comments shown by default via the TUI's
//! own `OutlineOptions`), so its collapsed rows deliberately
//! diverge from the CLI's text rendering. These goldens pin
//! the TUI's own format instead: each file is loaded through
//! the viewer's real path (`outline::process_file`, then
//! `app::Model::new`) and the joined row texts — each row plus
//! `'\n'`, exactly what `gev --dump` prints — are compared
//! against a committed golden file in `tests/golden/`.
//!
//! A second, smaller set (`COMPACT_CASES`) pins the
//! `--compact` dump shape (root line rows omitted) for one
//! file.
//!
//! Regenerate the goldens (after an intentional format change)
//! with:
//!
//! ```sh
//! UPDATE_GOLDENS=1 cargo test --test golden
//! ```

use std::path::PathBuf;

use gev::app::Model;
use gev::outline::process_file;
use gev::theme::LoadedTheme;

/// (display path passed to `process_file`, golden file name).
/// The display paths are relative to the crate dir (`tui/`),
/// which is also the working directory `cargo test` runs in,
/// so the golden's first row contains that relative path —
/// stable in this layout, and intended.
const CASES: &[(&str, &str)] = &[
    ("../src/model.rs", "model.rs.txt"),
    ("../src/tier1.rs", "tier1.rs.txt"),
    ("../fixtures/go/sample.go", "sample.go.txt"),
    ("../fixtures/python/sample.py", "sample.py.txt"),
    // `../../powerpath/pp.ps1` from the crate dir is
    // ~/workspace/powerpath/pp.ps1.
    ("../../powerpath/pp.ps1", "pp.ps1.txt"),
];

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
        .join(name)
}

/// Compact-mode cases: the same collapsed dump with
/// `--compact` (root line rows omitted). At least one file
/// pins the flag's output shape.
const COMPACT_CASES: &[(&str, &str)] = &[("../fixtures/python/sample.py", "sample.py.compact.txt")];

fn dump_for(display: &str) -> String {
    dump_for_mode(display, false)
}

fn dump_for_mode(display: &str, compact: bool) -> String {
    // Fail with a message naming the expected path when the
    // source file is missing (it lives outside this crate, or
    // the layout changed).
    let expected = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(display);
    assert!(
        expected.is_file(),
        "golden source file missing: {} (display path {display})",
        expected.display()
    );
    let profiles = rrg::tier2::LazyProfiles::new(None);
    let loaded = process_file(display, &profiles)
        .unwrap_or_else(|_| panic!("could not outline golden source file: {display}"));
    // The built-in theme is used, which --dump ignores.
    let model = Model::with_options(loaded, LoadedTheme::built_in(), compact);
    let mut out = String::new();
    for row in &model.rows {
        out.push_str(&row.text);
        out.push('\n');
    }
    out
}

fn check_cases(cases: &[(&str, &str)], compact: bool) {
    let bless = std::env::var_os("UPDATE_GOLDENS").is_some_and(|v| v == "1");
    for (display, name) in cases {
        let actual = dump_for_mode(display, compact);
        let path = golden_path(name);
        if bless {
            std::fs::create_dir_all(path.parent().expect("golden dir")).expect("create golden dir");
            std::fs::write(&path, &actual)
                .unwrap_or_else(|e| panic!("write golden {}: {e}", path.display()));
            continue;
        }
        let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "read golden {}: {e} (regenerate with UPDATE_GOLDENS=1 cargo test --test golden)",
                path.display()
            )
        });
        // The fixture's bytes depend on checkout line-ending
        // conversion: a Windows checkout with core.autocrlf=true
        // serves CRLF for an unpinned text file. The dump is LF
        // by construction (rows joined with '\n' over input rrg
        // already normalized), so normalize the fixture side
        // only — every other byte (whitespace, indentation,
        // line numbers, trailing spaces) is still compared
        // exactly, and a generation-side ending change still
        // fails. `.gitattributes` also pins these fixtures to
        // eol=lf; this normalization is the backstop for an
        // existing CRLF checkout the attributes have not
        // rewritten.
        let expected = expected.replace("\r\n", "\n");
        assert_eq!(
            actual, expected,
            "golden diverged for {display} (golden file {name}); \
             if the change is intentional, regenerate with \
             UPDATE_GOLDENS=1 cargo test --test golden"
        );
    }
}

#[test]
fn golden_dump_outputs() {
    check_cases(CASES, false);
}

#[test]
fn golden_dump_compact_outputs() {
    check_cases(COMPACT_CASES, true);
}
