use super::*;
use crate::temp::TestDir;
use std::fs::{self, File};
use std::io::{self, Write as _};

fn request(path: &str, pairs: &[(&str, &str)]) -> ExactEdit {
    ExactEdit {
        path: path.into(),
        edits: pairs
            .iter()
            .map(|&(old, new)| Replacement {
                old: old.into(),
                new: new.into(),
            })
            .collect(),
    }
}

fn fixture(contents: impl AsRef<[u8]>) -> (TestDir, PathBuf) {
    let dir = TestDir::new("exact-edit");
    let path = dir.join("fixture.txt");
    fs::write(&path, contents).unwrap();
    (dir, path)
}

fn assert_no_stage(dir: &Path) {
    assert!(!fs::read_dir(dir).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".gev-edit-")
    }));
}

#[test]
fn byte_fixtures() {
    for (before, old, new, after) in [
        (
            "\u{feff}start\r\nfin",
            "start\n",
            "next\n",
            "\u{feff}next\r\nfin",
        ),
        (
            "\u{feff}héllo\r\n終",
            "終",
            "尾\n",
            "\u{feff}héllo\r\n尾\r\n",
        ),
        (
            "a\r\nb\r\nc\r\nend",
            "a\nb\nc\n",
            "A\nB\nC\nD\n",
            "A\r\nB\r\nC\r\nD\r\nend",
        ),
        ("a\nb\nc", "b\r\nc", "B\r\nC", "a\nB\nC"),
        (
            "a\r\nb\nc\r\nend",
            "a\nb\nc\n",
            "A\nB\nC\nD\n",
            "A\r\nB\nC\r\nD\r\nend",
        ),
        ("a\r\nb\nc\r\nend", "b\nc\n", "B\n", "a\r\nB\nend"),
        ("a\r\nb\nx", "x", "X\nY", "a\r\nb\nX\nY"),
        ("a\r\nb\r\nx\n", "x", "X\nY", "a\r\nb\r\nX\r\nY\n"),
        ("a\nb\nx\r\n", "x", "X\nY", "a\nb\nX\nY\r\n"),
        ("rad\rhello\nlast", "d\rh", "D\rH", "raD\rHello\nlast"),
        ("a\r\r\nb", "a\r\r\nb", "A\r\r\nB", "A\r\r\nB"),
        ("a\r\nb\n", "\nb", "\nB", "a\r\nB\n"),
        ("a\r\nb\n", "a", "A", "A\r\nb\n"),
        ("α[hello]ω", "[hello]", "", "αω"),
        ("without newline", "newline", "EOF\n", "without EOF\n"),
        ("take out\r\n", "take out\n", "", ""),
        ("\u{feff}remove", "remove", "", "\u{feff}"),
    ] {
        let (dir, path) = fixture(before);
        let applied = request("fixture.txt", &[(old, new)])
            .apply(Some(&dir))
            .unwrap();
        assert_eq!(applied.path, path.canonicalize().unwrap());
        assert_eq!(applied.before, before.as_bytes());
        assert_eq!(applied.after, after.as_bytes(), "{before:?}, {old:?}");
        assert_eq!(fs::read(path).unwrap(), after.as_bytes());
        assert_no_stage(&dir);
    }
}

#[test]
fn uses_one_snapshot_and_applies_adjacent_spans_in_file_order() {
    let (dir, path) = fixture("α\r\nβ\nγ");
    request("fixture.txt", &[("β\n", "B\n"), ("α\n", "β\n"), ("γ", "C")])
        .apply(Some(&dir))
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "β\r\nB\nC");
    let refused = request("fixture.txt", &[("β", "delta"), ("delta", "D")])
        .apply(Some(&dir))
        .unwrap_err();
    assert!(refused.contains("Edit 2: not found"), "{refused}");
    assert_eq!(fs::read_to_string(path).unwrap(), "β\r\nB\nC");
    assert_no_stage(&dir);
}

#[test]
fn reports_all_invalid_pairs_and_overlap_indices() {
    let (dir, path) = fixture("\u{feff}aaa\r\nxyz\nxxxx\nzzzzzzz");
    let pairs = [
        ("aa", "b"),
        ("", "anything"),
        ("\u{feff}aaa", "x"),
        ("aaa\n", "aaa\r\n"),
        ("missing", "found"),
        ("xyz", "a"),
        ("xy", "b"),
        ("xyz", "c"),
        ("zz", "q"),
    ];
    let refused = request("fixture.txt", &pairs)
        .apply(Some(&dir))
        .unwrap_err();
    for index in 0..pairs.len() {
        let label = if pairs[index].0 == "missing" {
            "Edit 5: not found.".to_owned()
        } else {
            format!("edits[{index}] ")
        };
        assert!(refused.contains(&label), "{refused}");
    }
    for expected in [
        "matches 2 times",
        "matches at least 5 times",
        "overlaps edits[6] at line 2",
        "Extend ambiguous old",
        "Combine overlapping",
        "Nothing written",
        "Reread",
    ] {
        assert!(refused.contains(expected), "{refused}");
    }
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "\u{feff}aaa\r\nxyz\nxxxx\nzzzzzzz"
    );
    assert_no_stage(&dir);
}

#[test]
fn caps_the_pair_count_and_reports_every_index_in_a_full_batch() {
    let (dir, path) = fixture("abc");
    for count in [0, 33] {
        let refused = request("fixture.txt", &vec![("abc", "hi"); count])
            .apply(Some(&dir))
            .unwrap_err();
        assert!(refused.contains("1–32 pairs"), "{refused}");
    }
    let pairs = vec![("missing", "anything"); 32];
    let refused = request("fixture.txt", &pairs)
        .apply(Some(&dir))
        .unwrap_err();
    for index in 0..32 {
        assert!(
            refused.contains(&format!("Edit {}: not found.", index + 1)),
            "{refused}"
        );
    }
    let edits: Vec<_> = (0..32)
        .map(|i| Replacement {
            old: format!("<{i}>"),
            new: format!("[{i}]"),
        })
        .collect();
    let before: String = edits.iter().map(|pair| pair.old.as_str()).collect();
    let after: String = edits.iter().map(|pair| pair.new.as_str()).collect();
    fs::write(&path, &before).unwrap();
    ExactEdit {
        path: "fixture.txt".into(),
        edits,
    }
    .apply(Some(&dir))
    .unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), after);
    assert_no_stage(&dir);
}

#[test]
fn strict_schema_gives_shape_specific_corrections() {
    for (input, expected) in [
        (r#"{"path":"a","old":"a","new":"b"}"#, "Wrap the pair"),
        (
            r#"{"path":"a","edits":{"old":"a","new":"b"}}"#,
            "must be an array",
        ),
        (
            r#"{"path":"a","edits":[{"oldText":"a","new":"b"}]}"#,
            "Use \"old\" and \"new\"",
        ),
        (
            r#"{"path":"a","edits":[{"old_string":"a","new":"b"}]}"#,
            "Use \"old\" and \"new\"",
        ),
        (
            r#"{"path":"a","edits":[{"old":"a","new":"b","other":0}]}"#,
            "unknown field `other`, expected `old` or `new`",
        ),
        (
            r#"{"path":"a","path":"b","edits":[]}"#,
            "duplicate field `path`",
        ),
        (
            r#"{"path":"a","edits":[{"old":"a","old":"b","new":"c"}]}"#,
            "duplicate field `old`",
        ),
        (
            r#"{"path":"a","edits":[{"old":"a","new":2}]}"#,
            "expected a string",
        ),
        (
            r#"{"path":"a","edits":[{"old":"a"}]}"#,
            "edits[0] is missing \"new\"",
        ),
        (r#"["a", []]"#, "expected an object"),
        (
            r#"{"path":"a","edits":[["a","b"]]}"#,
            "expected an object",
        ),
        (r#"{"path":"a","edits":[]} true"#, "trailing characters"),
    ] {
        let refused = crate::client::EditArguments::decode(input).err().unwrap();
        assert!(refused.contains(expected), "{refused}");
    }
    assert!(crate::client::EditArguments::decode(r#"{"path":"a","edits":[{"old":"a","new":"b"}]}"#).is_ok());
}

#[test]
fn schema_refusals_name_encoded_and_separated_shapes_without_echoing_values() {
    let huge = "DO-NOT-ECHO ".repeat(300);
    let double_encoded = serde_json::json!({
        "path": "file.py",
        "edits": format!(r#"[{{"old":"{huge}","new":"B"}}]"#),
    })
    .to_string();
    let separated = format!(
        r#"{{"path":"file.py","edits":[{{"old":"{huge}"}},{{"new":"B"}}]}}"#
    );
    for (input, expected) in [
        (double_encoded, "\"edits\" must be an array, not a JSON string."),
        (
            separated,
            "edits[0] is missing \"new\". Each array item must contain both \"old\" and \"new\"",
        ),
    ] {
        let refused = crate::client::EditArguments::decode(&input).err().unwrap();
        assert!(refused.contains("Invalid edit arguments."), "{refused}");
        assert!(refused.contains("Nothing written"), "{refused}");
        assert!(refused.contains(expected), "{refused}");
        assert!(refused.contains("Correct format:"), "{refused}");
        assert!(
            refused.contains(r#"{"path":"file.py","edits":[{"old":"A","new":"B"}]}"#),
            "{refused}"
        );
        assert!(!refused.contains("DO-NOT-ECHO"), "{refused}");
        assert!(refused.len() <= 4096, "{}: {refused}", refused.len());
    }
}

#[test]
fn success_message_lists_post_edit_coordinates_and_readable_supplied_path() {
    let (dir, _) = fixture("a\nb\nc\nd\ne\nf\ng\nh\n");
    let applied = request("fixture.txt", &[("b\n", "B2\nB3\n"), ("h\n", "H\n")])
        .apply(Some(&dir))
        .unwrap();
    let message = applied.message("src/main.rs", 2);
    assert_eq!(
        message,
        "Edited src/main.rs: 2 replacements (lines 2–3, 9)."
    );
    assert!(!message.contains('\n') && !message.contains("@@"), "{message}");

    let (dir, _) = fixture("a\nb\nc\n");
    let deleted = request("fixture.txt", &[("b\n", "")])
        .apply(Some(&dir))
        .unwrap();
    assert_eq!(
        deleted.message("src/main.rs", 1),
        "Edited src/main.rs: 1 replacement (line 2)."
    );

    let (dir, _) = fixture("before\n");
    let applied = request("fixture.txt", &[("before", "after")])
        .apply(Some(&dir))
        .unwrap();
    let path = r"C:\Users\ncode\file.txt";
    let message = applied.message(path, 1);
    assert_eq!(
        message,
        format!("Edited {path}: 1 replacement (line 1).")
    );
    assert!(!message.contains("\\\\"));
}

#[test]
fn success_message_caps_the_coordinate_list() {
    let before: String = (1..=12).map(|n| format!("line-{n:02}\n")).collect();
    let (dir, _) = fixture(&before);
    let edits: Vec<_> = (1..=10)
        .map(|n| (format!("line-{n:02}"), format!("LINE-{n:02}")))
        .collect();
    let pairs: Vec<_> = edits
        .iter()
        .map(|(old, new)| (old.as_str(), new.as_str()))
        .collect();
    let applied = request("fixture.txt", &pairs)
        .apply(Some(&dir))
        .unwrap();
    let message = applied.message("src/main.rs", 10);
    assert_eq!(
        message,
        "Edited src/main.rs: 10 replacements (lines 1, 2, 3, 4, 5, 6, 7, 8, …)."
    );
}

#[test]
fn closest_block_classifies_differences_and_marks_copy_boundaries() {
    for (file, old, expected, block) in [
        (
            "section\r\n    item();\r\nend\r\n",
            "section\n\titem();\nend\n",
            "indentation",
            "section\n    item();\nend\n",
        ),
        (
            "  item();  \n",
            "  item();\n",
            "trailing whitespace",
            "  item();  \n",
        ),
        ("x\t= y\n", "x  = y\n", "tabs versus spaces", "x\t= y\n"),
        (
            "echo HELLO\n",
            "echo hello\n",
            "letter case",
            "echo HELLO\n",
        ),
        (
            "write “text”\n",
            "write \"text\"\n",
            "U+201C",
            "write “text”\n",
        ),
        (
            "use\u{a0}spaces\n",
            "use spaces\n",
            "U+00A0",
            "use\u{a0}spaces\n",
        ),
        (
            "begin apples section\nextra\nend apples section\n",
            "begin apples section\nend apples section\n",
            "Extra file line",
            "begin apples section\nextra\nend apples section\n",
        ),
        (
            "begin apples section\nend apples section\n",
            "begin apples section\nmissing\nend apples section\n",
            "Expected line missing",
            "begin apples section\nend apples section\n",
        ),
        (
            "fn sample() { write(“héllo”); }\n",
            "write(\"héllo\")",
            "Unicode punctuation",
            "write(“héllo”)\n",
        ),
        (
            "préfix start block\nsecond line\nend block suffix\n",
            "start block\nsecond LINE\nend block",
            "letter case",
            "start block\nsecond line\nend block\n",
        ),
        (
            "final line",
            "final line\n",
            "final newline",
            "final line\n",
        ),
    ] {
        let refused = request("p", &[(old, "replacement")])
            .replacement_bytes(Path::new("p"), file.as_bytes())
            .unwrap_err();
        assert!(refused.contains(expected), "{file:?}: {refused}");
        assert!(
            refused.contains(&format!("{block}If this is the code you meant")),
            "{file:?}: {refused}"
        );
        assert!(refused.contains("If this is the code you meant, copy old from it."), "{refused}");
    }
}

#[test]
fn closest_block_prefers_shift_recovering_a_trimmed_or_folded_line() {
    for (old, file, difference, block, last) in [
        (
            "begin apples section\nexpected middle\nend apples section\n",
            "begin apples section\n    end apples section\nunrelated next line\n",
            "Expected line missing near line 2.",
            "begin apples section\n    end apples section\n",
            2,
        ),
        (
            "begin apples section\nend apples section\n",
            "begin apples section\nextra line within the block\nEND APPLES SECTION\nunrelated next line\n",
            "Extra file line at line 2.",
            "begin apples section\nextra line within the block\nEND APPLES SECTION\n",
            3,
        ),
    ] {
        let refused = request("p", &[(old, "replacement")])
            .replacement_bytes(Path::new("p"), file.as_bytes())
            .unwrap_err();
        assert!(refused.contains(difference), "{refused}");
        assert!(
            refused.contains(&format!(
                "Closest block, lines 1–{last} (may not be your target):\n{block}If this is the code you meant"
            )),
            "{refused}"
        );
        assert!(!refused.contains("unrelated next line"), "{refused}");
    }

    let old = "begin apples section\nend apples section\n";
    let file = b"begin apples section\nunrelated next line\n";
    let refused = request("p", &[(old, "replacement")])
        .replacement_bytes(Path::new("p"), file)
        .unwrap_err();
    assert!(refused.contains("Escaped excerpt"), "{refused}");
    assert!(refused.contains("Reread"), "{refused}");
    assert!(!refused.contains("If this is the code you meant, copy old from it."), "{refused}");
}

#[test]
fn closest_block_distinguishes_scoring_boundary_from_eof() {
    let prefix = format!("{}\n{}\n", "a".repeat(8191), "b".repeat(8191));
    assert_eq!(prefix.len(), 16 * 1024);
    let file = format!("{prefix}actual third line\n");
    let old = format!("{prefix}expected third line\n");
    let edit = request("p", &[(&old, "replacement")]);

    let limited = edit
        .replacement_bytes(Path::new("p"), file.as_bytes())
        .unwrap_err();
    assert!(limited.contains("comparison limit"), "{limited}");
    assert!(
        limited.contains("Comparison stopped before line 3."),
        "{limited}"
    );
    assert!(limited.contains("Reread"), "{limited}");
    assert!(!limited.contains("Expected line missing"), "{limited}");
    assert!(!limited.contains("If this is the code you meant, copy old from it."), "{limited}");

    let eof = edit
        .replacement_bytes(Path::new("p"), prefix.as_bytes())
        .unwrap_err();
    assert!(eof.contains("Expected line missing near line 3."), "{eof}");
    assert!(!eof.contains("comparison limit"), "{eof}");
}

#[test]
fn diagnostics_cap_evidence_and_distinguish_insufficient_searches() {
    let huge = format!("{}file", "界".repeat(100_000));
    let old = format!("{}expected", "界".repeat(100_000));
    let mut pairs = vec![(old.as_str(), "change")];
    pairs.resize(32, ("missing", "replacement"));
    let path = PathBuf::from("🛠".repeat(2500));
    let refused = request("p", &pairs)
        .replacement_bytes(&path, huge.as_bytes())
        .unwrap_err();
    assert!(refused.len() <= 4096);
    assert!(refused.contains("Edit 32: not found."), "{refused}");
    assert!(refused.contains("Escaped excerpt"), "{refused}");
    assert!(refused.contains("…"), "{refused}");
    assert!(refused.contains("Reread"), "{refused}");
    assert!(!refused.contains("If this is the code you meant, copy old from it."), "{refused}");

    let unrelated = request("p", &[("nothing similar", "replacement")]);
    let refused = unrelated
        .replacement_bytes(&path, b"totally different")
        .unwrap_err();
    assert!(refused.contains("No similar block"), "{refused}");
    let refused = unrelated
        .replacement_bytes(&path, huge.as_bytes())
        .unwrap_err();
    assert!(refused.contains("budget exhausted"), "{refused}");

    let repeated = "same short line\nextra\n".repeat(100);
    let refused = request(
        "p",
        &[("same short line\nmissing\nmissing\n", "replacement")],
    )
    .replacement_bytes(&path, repeated.as_bytes())
    .unwrap_err();
    assert!(refused.contains("budget exhausted"), "{refused}");

    let refused = request("p", &[("expected\nnext line inside block", "replacement")])
        .replacement_bytes(&path, b"actual\r\r\nnext line inside block")
        .unwrap_err();
    assert!(refused.contains("Escaped excerpt"), "{refused}");
    assert!(refused.contains("\\r"), "{refused}");
}

#[test]
fn edits_large_files_and_streams_the_recheck() {
    let mut before = "keep this line\r\n".repeat(720_000);
    before.push_str("replace here!");
    let (dir, path) = fixture(&before);
    let applied = request("fixture.txt", &[("replace here!", "done")])
        .apply(Some(&dir))
        .unwrap();
    assert_eq!(applied.before.as_slice(), before.as_bytes());
    assert_eq!(applied.after, fs::read(path).unwrap());
    assert!(applied.after.ends_with(b"keep this line\r\ndone"));
    assert_no_stage(&dir);
}

#[test]
fn file_level_refusals_distinguish_missing_invalid_read_only_and_invalid_base() {
    let (dir, path) = fixture(b"ok\r\n\xff");
    let refused = request("fixture.txt", &[("ok", "b")])
        .apply(Some(&dir))
        .unwrap_err();
    assert!(
        refused.contains("Invalid UTF-8 at byte offset 4"),
        "{refused}"
    );
    assert!(refused.contains("Nothing written"), "{refused}");
    assert_eq!(fs::read(&path).unwrap(), b"ok\r\n\xff");
    let refused = request("missing", &[("a", "b")])
        .apply(Some(&dir))
        .unwrap_err();
    assert!(refused.contains("Missing file or directory"), "{refused}");
    assert!(
        refused.contains(dir.file_name().unwrap().to_str().unwrap()),
        "{refused}"
    );
    let refused = request(".", &[("a", "b")]).apply(Some(&dir)).unwrap_err();
    assert!(refused.contains("regular file"), "{refused}");
    let relative = request("fixture.txt", &[("ok", "b")]);
    for base in [None, Some(Path::new(".")), Some(path.as_path())] {
        let refused = relative.apply(base).unwrap_err();
        assert!(refused.contains("No valid pinned directory"), "{refused}");
    }
    fs::write(&path, "ok").unwrap();
    let original = fs::metadata(&path).unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&path, read_only).unwrap();
    let refusal = relative.apply(Some(&dir));
    fs::set_permissions(&path, original).unwrap();
    assert!(refusal.unwrap_err().contains("read-only"));
    assert_eq!(fs::read_to_string(path).unwrap(), "ok");
    assert_no_stage(&dir);
}

#[test]
fn failed_stage_write_and_denied_write_remove_owned_stage() {
    let (dir, path) = fixture("before");
    let edit = request("fixture.txt", &[("before", "after")]);
    for kind in [io::ErrorKind::WriteZero, io::ErrorKind::PermissionDenied] {
        let refused = edit
            .apply_with(
                Some(&dir),
                |file, _| {
                    file.write_all(b"partial staging bytes")?;
                    Err(io::Error::new(kind, "injected write failure"))
                },
                || panic!("must refuse after a staging failure"),
            )
            .unwrap_err();
        assert!(refused.contains("write staging file"), "{refused}");
        assert_eq!(
            refused.contains("Permission denied"),
            kind == io::ErrorKind::PermissionDenied
        );
        assert!(refused.contains("Nothing written"), "{refused}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "before");
        assert_no_stage(&dir);
    }
}

#[test]
fn refuses_contents_changed_at_pre_rename_boundary() {
    for change in ["BEFORE", "befor", "before!"] {
        let (dir, path) = fixture("before");
        let refused = request("fixture.txt", &[("before", "after")])
            .apply_with(Some(&dir), File::write_all, || {
                fs::write(&path, change).unwrap()
            })
            .unwrap_err();
        assert!(refused.contains("changed during the edit"), "{refused}");
        assert_eq!(fs::read_to_string(path).unwrap(), change);
        assert_no_stage(&dir);
    }
}

#[test]
fn refuses_rebound_file_with_identical_bytes() {
    let (dir, path) = fixture("before");
    let moved = dir.join("moved.txt");
    let refused = request("fixture.txt", &[("before", "after")])
        .apply_with(Some(&dir), File::write_all, || {
            fs::rename(&path, &moved).unwrap();
            fs::write(&path, "before").unwrap();
        })
        .unwrap_err();
    assert!(refused.contains("changed during the edit"), "{refused}");
    assert_eq!(fs::read_to_string(path).unwrap(), "before");
    assert_eq!(fs::read_to_string(moved).unwrap(), "before");
    assert_no_stage(&dir);
}

#[test]
fn edits_symlink_target_and_preserves_link() {
    let (dir, target) = fixture("before");
    let link = dir.join("link.txt");
    #[cfg(unix)]
    std::os::unix::fs::symlink("fixture.txt", &link).unwrap();
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_file(&target, &link) {
        // Windows hosts without developer mode or SeCreateSymbolicLinkPrivilege.
        if error.raw_os_error() == Some(1314) {
            eprintln!("link fixture unavailable on this host: {error}");
            return;
        }
        panic!("create symlink: {error}");
    }
    let canonical = target.canonicalize().unwrap();
    let result = request("link.txt", &[("before", "after")])
        .apply(Some(&dir))
        .unwrap();
    assert_eq!(result.path, canonical);
    assert!(fs::symlink_metadata(link).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(target).unwrap(), "after");
    assert_no_stage(&dir);
}

#[cfg(unix)]
#[test]
fn refuses_retargeted_link_and_preserves_unix_mode() {
    use std::os::unix::fs::{symlink, PermissionsExt as _};
    let (dir, path) = fixture("before");
    let link = dir.join("link");
    let other = dir.join("other");
    fs::write(&other, "before").unwrap();
    symlink(&path, &link).unwrap();
    let refused = request("link", &[("before", "after")])
        .apply_with(Some(&dir), File::write_all, || {
            fs::remove_file(&link).unwrap();
            symlink(&other, &link).unwrap();
        })
        .unwrap_err();
    assert!(refused.contains("changed during the edit"), "{refused}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "before");
    assert_eq!(fs::read_to_string(&other).unwrap(), "before");

    fs::set_permissions(&other, fs::Permissions::from_mode(0o751)).unwrap();
    request("link", &[("before", "after")])
        .apply(Some(&dir))
        .unwrap();
    assert_eq!(
        fs::metadata(&other).unwrap().permissions().mode() & 0o777,
        0o751
    );
    assert_no_stage(&dir);
}

#[cfg(unix)]
#[test]
fn refuses_changed_permissions_and_real_access_denial() {
    use std::os::unix::fs::PermissionsExt as _;
    let (dir, path) = fixture("before");
    let edit = request("fixture.txt", &[("before", "after")]);
    let mode = fs::Permissions::from_mode(0o420);
    let refused = edit
        .apply_with(Some(&dir), File::write_all, || {
            fs::set_permissions(&path, mode).unwrap();
        })
        .unwrap_err();
    assert!(refused.contains("changed during the edit"), "{refused}");
    assert_no_stage(&dir);

    // SAFETY: geteuid queries the process credentials without changing them.
    if unsafe { libc::geteuid() } != 0 {
        let refused = edit.apply(Some(&dir)).unwrap_err();
        assert!(refused.contains("Permission denied"), "{refused}");
    }
    assert_eq!(fs::read_to_string(path).unwrap(), "before");
    assert_no_stage(&dir);
}

#[cfg(windows)]
#[test]
fn windows_paths_and_open_target_refusal() {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    let (dir, path) = fixture("before");
    for invalid in [r"C:fixture.txt", r"\fixture.txt", "/fixture.txt"] {
        let refused = request(invalid, &[("before", "after")])
            .apply(Some(&dir))
            .unwrap_err();
        assert!(
            refused.contains("fully qualified Windows path"),
            "{refused}"
        );
    }
    for invalid in [
        r"\\.\PhysicalDrive0",
        r"\\?\GLOBALROOT\Device",
        "fixture.txt:stream",
    ] {
        let refused = request(invalid, &[("before", "after")])
            .apply(Some(&dir))
            .unwrap_err();
        assert!(refused.contains("regular Windows file path"), "{refused}");
    }
    let handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&path)
        .unwrap();
    let refused = request("fixture.txt", &[("before", "after")])
        .apply(Some(&dir))
        .unwrap_err();
    assert!(refused.contains("locked"), "{refused}");
    assert!(refused.contains("replace target"), "{refused}");
    assert!(refused.contains("Nothing written"), "{refused}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "before");
    assert_no_stage(&dir);

    drop(handle);
    request(path.to_str().unwrap(), &[("before", "middle")])
        .apply(None)
        .unwrap();
    request(
        path.canonicalize().unwrap().to_str().unwrap(),
        &[("middle", "after")],
    )
    .apply(None)
    .unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "after");
    assert_no_stage(&dir);
}
