//! Regression tests for Module D (CLI structure extraction) against
//! the supplied fixtures. The Python prototypes' section output was
//! compared name-for-name during development; the remaining
//! differences are asserted here so they stay deliberate.

use std::path::PathBuf;

use rrg::extract::{extract_cli, CommandKind, Evidence, NameSource, SourceInput};

fn fixture(name: &str) -> String {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "fixtures",
        "extraction",
        "cli",
        name,
    ]
    .iter()
    .collect();
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn extract(name: &str) -> rrg::extract::CliExtraction {
    let content = fixture(name);
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "fixtures",
        "extraction",
        "cli",
        name,
    ]
    .iter()
    .collect();
    extract_cli(SourceInput::new(&content).with_path(&path))
}

fn flag_displays(out: &rrg::extract::CliExtraction) -> Vec<&str> {
    out.flags.iter().map(|f| f.display.as_str()).collect()
}

fn command_names(out: &rrg::extract::CliExtraction) -> Vec<&str> {
    out.commands.iter().map(|c| c.name.as_str()).collect()
}

#[test]
fn argparse_fixture_matches_prototype_names() {
    let out = extract("supplied-sample_argparse.py");
    assert_eq!(command_names(&out), vec!["add", "remove", "list"]);
    assert_eq!(flag_displays(&out), vec!["--verbose"]);
    assert!(out
        .commands
        .iter()
        .all(|c| c.evidence == Evidence::Observed));
}

#[test]
fn click_fixture_merges_short_and_long_into_one_flag() {
    // The prototype emits '-v' and '--verbose' as two tokens; the
    // structured model keeps one flag with both names (deliberate
    // architectural improvement, recorded in the compat report).
    let out = extract("supplied-sample_click.py");
    let verbose = out
        .flags
        .iter()
        .find(|f| f.long.as_deref() == Some("verbose"))
        .unwrap();
    assert_eq!(verbose.short.as_deref(), Some("v"));
    assert_eq!(command_names(&out), vec!["hello"]);
    // Click options live inside the command's decorator span.
    assert_eq!(verbose.command, Some(0));
}

#[test]
fn click_group_fixture_finds_group_and_members() {
    let out = extract("supplied-sample_click_group.py");
    assert_eq!(command_names(&out).len(), 4);
    assert!(out.commands.iter().any(|c| c.kind == CommandKind::Group));
}

#[test]
fn clap_builder_chain_fixture() {
    // supplied-sample_clap.rs is a builder chain: Arg::new with
    // .long/.short on the same line.
    let out = extract("supplied-sample_clap.rs");
    assert_eq!(out.flags.len(), 3);
    assert!(out.flags.iter().all(|f| f.framework == "clap-builder"));
}

#[test]
fn clap_derive_fixture_authored() {
    // No supplied derive fixture exists; this authored one covers
    // derived kebab names, explicit long names, defaults, and
    // Subcommand enum variants.
    let out = extract("clap-derive.rs");
    assert_eq!(out.flags.len(), 2);
    let verbose = &out.flags[0];
    assert_eq!(verbose.long.as_deref(), Some("verbose-flag"));
    assert_eq!(verbose.name_source, NameSource::Derived);
    assert_eq!(verbose.short.as_deref(), Some("v"));
    assert_eq!(verbose.value_type.as_deref(), Some("bool"));
    assert_eq!(command_names(&out), vec!["add-note", "list-all"]);
    assert!(out
        .commands
        .iter()
        .all(|c| c.name_source == NameSource::Derived));
}

#[test]
fn clap_builder_fixture() {
    let out = extract("supplied-sample_clap_builder.rs");
    assert_eq!(out.flags.len(), 3);
    assert_eq!(out.commands.len(), 3);
    assert!(out
        .commands
        .iter()
        .all(|c| c.kind == CommandKind::Subcommand));
}

#[test]
fn cobra_fixture_commands_with_parameters() {
    let out = extract("supplied-sample_cobra.go");
    assert_eq!(command_names(&out), vec!["notes", "add", "list"]);
}

#[test]
fn flagset_fixture_receivers_and_types() {
    let out = extract("supplied-sample_flagset.go");
    assert_eq!(out.flags.len(), 6);
    assert!(out
        .flags
        .iter()
        .any(|f| f.value_type.as_deref() == Some("string")));
}

#[test]
fn handrolled_go_dispatch_includes_plain_word_labels() {
    // flag_scan defers plain-word case labels to the command side;
    // the combined module records them as heuristic dispatch
    // commands (the two prototypes together dropped them).
    let out = extract("supplied-sample_handrolled.go");
    assert_eq!(out.flags.len(), 3);
    assert_eq!(command_names(&out), vec!["go", "show"]);
    assert!(out
        .commands
        .iter()
        .all(|c| c.evidence == Evidence::Heuristic));
    assert!(out.commands.iter().all(|c| c.kind == CommandKind::Dispatch));
}

#[test]
fn commander_fixture() {
    let out = extract("supplied-sample_commander.js");
    assert_eq!(command_names(&out), vec!["serve", "build"]);
}

#[test]
fn shell_dispatch_fixture_is_heuristic() {
    let out = extract("supplied-sample_dispatch.sh");
    assert_eq!(command_names(&out).len(), 3);
    assert!(out
        .commands
        .iter()
        .all(|c| c.evidence == Evidence::Heuristic));
}

#[test]
fn coverage_is_never_claimed_complete() {
    let out = extract("supplied-sample_argparse.py");
    assert!(!out.coverage_notes.is_empty());
}
