//! Golden snapshot tests for `rrg` (P2).
//!
//! Each case runs the built binary on a committed fixture at depth 3
//! and compares stdout byte-for-byte with `fixtures/<lang>/expected.txt`.
//! The expected files were generated from the binary and reviewed by
//! hand. If a deliberate outline change makes them stale, regenerate
//! them with:
//!
//! ```sh
//! for lang in rust python javascript typescript go c cpp java csharp ruby php swift scala lua markdown json yaml toml powershell; do
//!   f=$(ls fixtures/$lang/sample.* fixtures/$lang/Makefile 2>/dev/null | head -1)
//!   ./target/debug/rrg "$f" -d 3 > fixtures/$lang/expected.txt
//! done
//! ```
//!
//! and review the diff before committing. Fixture paths are passed
//! relative to the crate root so the header line is identical on
//! every machine (the content hash in the header is deterministic).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// (language, fixture path relative to the crate root).
const CASES: &[(&str, &str)] = &[
    ("rust", "fixtures/rust/sample.rs"),
    ("python", "fixtures/python/sample.py"),
    ("javascript", "fixtures/javascript/sample.js"),
    ("typescript", "fixtures/typescript/sample.ts"),
    ("go", "fixtures/go/sample.go"),
    ("c", "fixtures/c/sample.c"),
    ("cpp", "fixtures/cpp/sample.cpp"),
    ("java", "fixtures/java/sample.java"),
    ("csharp", "fixtures/csharp/sample.cs"),
    ("ruby", "fixtures/ruby/sample.rb"),
    ("php", "fixtures/php/sample.php"),
    ("swift", "fixtures/swift/sample.swift"),
    ("scala", "fixtures/scala/sample.scala"),
    ("lua", "fixtures/lua/sample.lua"),
    ("markdown", "fixtures/markdown/sample.md"),
    ("json", "fixtures/json/sample.json"),
    ("yaml", "fixtures/yaml/sample.yaml"),
    ("toml", "fixtures/toml/sample.toml"),
    ("powershell", "fixtures/powershell/sample.ps1"),
];

#[test]
fn golden_snapshots() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_rrg"));
    let mut failures: Vec<String> = Vec::new();
    for (lang, rel) in CASES {
        let out = Command::new(&bin)
            .args([rel, "-d", "3"])
            .current_dir(&manifest)
            .output()
            .expect("spawn rrg");
        assert!(
            out.status.success(),
            "{lang}: rrg failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let actual = String::from_utf8_lossy(&out.stdout).into_owned();
        let expected_path = manifest.join(format!("fixtures/{lang}/expected.txt"));
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|_| panic!("{lang}: missing {}", expected_path.display()));
        // Line endings are normalized before comparison: rrg always
        // emits LF and the golden files are stored LF, but a Windows
        // checkout with `core.autocrlf=true` converts them to CRLF
        // (see .gitattributes, which pins them to LF — this is the
        // backstop). Only the `\r` of a CRLF pair is normalized;
        // indentation, trailing spaces and all other bytes compare
        // exactly.
        if normalize_line_endings(&actual) != normalize_line_endings(&expected) {
            failures.push(format!("--- {lang} ({rel}) ---\n{}", diff(&expected, &actual)));
        }
    }
    assert!(
        failures.is_empty(),
        "{} snapshot(s) differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Normalize line endings for comparison: CRLF becomes LF. Only the
/// `\r` of a CRLF pair is touched — a lone `\r` (not followed by
/// `\n`) is preserved, as is every other byte.
fn normalize_line_endings(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// Render a line with invisible characters visible, so a snapshot
/// diff never shows identical-looking lines on both sides when the
/// bytes differ: CR as `\r`, tab as `\t`, trailing spaces/tabs
/// counted explicitly.
fn show_line(line: &str) -> String {
    let mut out = String::new();
    for ch in line.chars() {
        match ch {
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    let trailing = line.chars().rev().take_while(|c| *c == ' ' || *c == '\t').count();
    if trailing > 0 {
        out.push_str(&format!(" [trailing-ws:{trailing}]"));
    }
    out
}

/// Split into lines without stripping a trailing `\r` (unlike
/// `str::lines`, which hides CRs): a line ending is exactly the
/// `\n` that terminates it.
fn split_lines(s: &str) -> Vec<&str> {
    let mut v: Vec<&str> = s.split('\n').collect();
    if v.last() == Some(&"") {
        v.pop();
    }
    v
}

/// Compact line diff: the first differing hunk, with up to 3 lines
/// of context on each side. Lines are shown with invisible
/// characters escaped (see `show_line`), so CR / trailing
/// whitespace differences are explicitly visible.
fn diff(expected: &str, actual: &str) -> String {
    let e: Vec<&str> = split_lines(expected);
    let a: Vec<&str> = split_lines(actual);
    let mut i = 0;
    while i < e.len().min(a.len()) && e[i] == a[i] {
        i += 1;
    }
    let start = i.saturating_sub(3);
    let mut out = String::new();
    if expected.contains('\r') || actual.contains('\r') {
        out.push_str("  (note: CR characters present — shown as \\r below)\n");
    }
    for (n, line) in e.iter().enumerate().take(i + 3) {
        if n >= start {
            out.push_str(&format!("  E{n}: {}\n", show_line(line)));
        }
    }
    for (n, line) in a.iter().enumerate().take(i + 3) {
        if n >= start {
            out.push_str(&format!("  A{n}: {}\n", show_line(line)));
        }
    }
    if e.len() != a.len() {
        out.push_str(&format!(
            "  (line counts differ: expected {}, actual {})\n",
            e.len(),
            a.len()
        ));
    }
    out
}

/// Golden snapshot tests for `--tree` (tree output mode).
///
/// Each case runs the built binary with `--tree` at the default
/// depth (1) on a committed fixture and compares stdout byte-for-byte
/// with `fixtures/<lang>/expected-tree.txt`. The expected files were
/// generated from the binary and reviewed by hand. If a deliberate
/// tree-render change makes them stale, regenerate them with:
///
/// ```sh
/// for lang in powershell python rust; do
///   f=$(ls fixtures/$lang/sample.* | head -1)
///   ./target/debug/rrg --tree "$f" > fixtures/$lang/expected-tree.txt
/// done
/// ```
///
/// and review the diff before committing.
const TREE_CASES: &[(&str, &str)] = &[
    ("powershell", "fixtures/powershell/sample.ps1"),
    ("python", "fixtures/python/sample.py"),
    ("rust", "fixtures/rust/sample.rs"),
];

#[test]
fn golden_tree_snapshots() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_rrg"));
    let mut failures: Vec<String> = Vec::new();
    for (lang, rel) in TREE_CASES {
        let out = Command::new(&bin)
            .args([rel, "--tree"])
            .current_dir(&manifest)
            .output()
            .expect("spawn rrg");
        assert!(
            out.status.success(),
            "{lang}: rrg --tree failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let actual = String::from_utf8_lossy(&out.stdout).into_owned();
        let expected_path = manifest.join(format!("fixtures/{lang}/expected-tree.txt"));
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|_| panic!("{lang}: missing {}", expected_path.display()));
        // Line endings normalized as in `golden_snapshots` above.
        if normalize_line_endings(&actual) != normalize_line_endings(&expected) {
            failures.push(format!("--- {lang} ({rel}) --tree ---\n{}", diff(&expected, &actual)));
        }
    }
    assert!(
        failures.is_empty(),
        "{} tree snapshot(s) differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
