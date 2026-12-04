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
//! `'\n'`, exactly what `rrg-view --dump` prints — are compared
//! against a committed golden file in `tests/golden/`.
//!
//! Regenerate the goldens (after an intentional format change)
//! with:
//!
//! ```sh
//! UPDATE_GOLDENS=1 cargo test --test golden
//! ```

use std::path::PathBuf;

use rrg_view::app::Model;
use rrg_view::outline::process_file;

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

fn dump_for(display: &str) -> String {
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
    // Model::new uses the built-in theme, which --dump ignores.
    let model = Model::new(loaded);
    let mut out = String::new();
    for row in &model.rows {
        out.push_str(&row.text);
        out.push('\n');
    }
    out
}

#[test]
fn golden_dump_outputs() {
    let bless = std::env::var_os("UPDATE_GOLDENS").is_some_and(|v| v == "1");
    for (display, name) in CASES {
        let actual = dump_for(display);
        let path = golden_path(name);
        if bless {
            std::fs::create_dir_all(path.parent().expect("golden dir"))
                .expect("create golden dir");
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
        assert_eq!(
            actual, expected,
            "golden diverged for {display} (golden file {name}); \
             if the change is intentional, regenerate with \
             UPDATE_GOLDENS=1 cargo test --test golden"
        );
    }
}
