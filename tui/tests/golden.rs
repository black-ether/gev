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
use gev::outline::Loaded;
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
];

/// Vendored-input cases: (fixture path relative to the crate
/// dir, display path the golden pins, golden file name).
///
/// pp.ps1's golden was blessed against a live copy of the file
/// outside this repository (`../../powerpath/pp.ps1` from the
/// crate dir), and that copy has since diverged, so the case
/// failed on any machine whose neighbour copy differed from
/// the blessed one. The input is now vendored beside its
/// golden (`tests/golden/pp.ps1`, a byte-identical copy of the
/// file the golden was blessed from), which makes the case
/// hermetic. The outline is still built through the viewer's
/// real path (`process_file`); only the loaded outline's
/// display path is set back to the blessed string, because the
/// golden's first row pins that string — so the golden file
/// itself is unchanged.
const VENDORED_CASES: &[(&str, &str, &str)] = &[
    ("tests/golden/pp.ps1", "../../powerpath/pp.ps1", "pp.ps1.txt"),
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
    dump_loaded(loaded, compact)
}

fn dump_for_vendored(fixture: &str, display: &str, compact: bool) -> String {
    // As in `dump_for_mode`, fail with a message naming the
    // expected path when the fixture is missing.
    let expected = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(fixture);
    assert!(
        expected.is_file(),
        "vendored golden fixture missing: {} (fixture path {fixture})",
        expected.display()
    );
    let profiles = rrg::tier2::LazyProfiles::new(None);
    let mut loaded = process_file(fixture, &profiles)
        .unwrap_or_else(|_| panic!("could not outline vendored golden fixture: {fixture}"));
    // The golden pins the display path it was blessed under;
    // the outline content comes from the vendored bytes.
    loaded.outline.path = display.to_string();
    dump_loaded(loaded, compact)
}

fn dump_loaded(loaded: Loaded, compact: bool) -> String {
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
    for (display, name) in cases {
        let actual = dump_for_mode(display, compact);
        check_one(actual, display, name);
    }
}

fn check_vendored_cases(cases: &[(&str, &str, &str)], compact: bool) {
    for (fixture, display, name) in cases {
        let actual = dump_for_vendored(fixture, display, compact);
        check_one(actual, display, name);
    }
}

fn check_one(actual: String, display: &str, name: &str) {
    let bless = std::env::var_os("UPDATE_GOLDENS").is_some_and(|v| v == "1");
    let path = golden_path(name);
    if bless {
        std::fs::create_dir_all(path.parent().expect("golden dir")).expect("create golden dir");
        std::fs::write(&path, &actual)
            .unwrap_or_else(|e| panic!("write golden {}: {e}", path.display()));
        return;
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

#[test]
fn golden_dump_outputs() {
    check_cases(CASES, false);
    check_vendored_cases(VENDORED_CASES, false);
}

#[test]
fn golden_dump_compact_outputs() {
    check_cases(COMPACT_CASES, true);
}
