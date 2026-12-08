//! CLI-level state behaviour: a `--dump` run must
//! neither read nor write the persisted viewer state
//! (see `src/state.rs`) — dump output stays purely a
//! function of its flags, because scripts diff it.
//! These tests drive the real binary in a temp `HOME`,
//! so the state file it would consult is fully
//! controlled.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A fixture with a blank root line between the two
/// functions: the line renders as a numbered root row
/// in a plain dump and is omitted by `--compact`, so a
/// stored `compact = true` leaking into a dump would
/// change the output observably.
const FIXTURE: &str = "fn alpha() {\n    a();\n}\n\nfn beta() {\n    b();\n}\n";

fn temp_home(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gev-state-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_fixture(dir: &Path) -> PathBuf {
    let fixture = dir.join("fixture.rs");
    std::fs::write(&fixture, FIXTURE).unwrap();
    fixture
}

fn run_dump(home: &Path, fixture: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_gev-editor"))
        .arg("--dump")
        .arg(fixture)
        .env("HOME", home)
        .output()
        .expect("the gev-editor binary runs");
    assert!(out.status.success(), "dump exits cleanly: {out:?}");
    String::from_utf8(out.stdout).expect("dump output is UTF-8")
}

#[test]
fn dump_ignores_and_preserves_an_existing_state_file() {
    // Home A holds a stored state that would change the
    // dump if it were read (compact on, a preset chosen);
    // home B holds nothing. The outputs must be byte-
    // identical, and A's file byte-untouched.
    let home_a = temp_home("stored");
    let gev_dir = home_a.join(".config").join("gev");
    std::fs::create_dir_all(&gev_dir).unwrap();
    let state_path = gev_dir.join("state.toml");
    let stored = "preset = \"Matrix\"\ncompact = true\n";
    std::fs::write(&state_path, stored).unwrap();
    let home_b = temp_home("empty");
    let fixture = write_fixture(&home_a);

    let out_a = run_dump(&home_a, &fixture);
    let out_b = run_dump(&home_b, &fixture);
    assert_eq!(out_a, out_b, "the stored state must not reach a dump");
    assert!(
        out_a.lines().any(|l| l.trim_end() == "4   |"),
        "the blank root row is dumped (compact did not leak in): {out_a:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&state_path).unwrap(),
        stored,
        "a dump must not rewrite the state file"
    );
    std::fs::remove_dir_all(&home_a).ok();
    std::fs::remove_dir_all(&home_b).ok();
}

#[test]
fn dump_creates_no_state_file() {
    let home = temp_home("fresh");
    let fixture = write_fixture(&home);
    run_dump(&home, &fixture);
    assert!(
        !home.join(".config").join("gev").join("state.toml").exists(),
        "a dump run leaves no state file behind"
    );
    std::fs::remove_dir_all(&home).ok();
}
