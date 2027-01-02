use super::*;
use crate::client::{Destination, EditArguments};
use crate::temp::TestDir;
use serde_json::{json, Value};
use std::fs;
use std::io::Write as _;

const FILE: &str = "fixture.txt";

fn fixture(text: impl AsRef<[u8]>) -> TestDir {
    let dir = TestDir::new("range-edit");
    fs::write(dir.join(FILE), text).unwrap();
    dir
}

fn decode(value: &Value) -> Result<EditArguments, String> {
    EditArguments::decode(&value.to_string())
}

fn apply(dir: &TestDir, value: Value) -> RangeOutcome {
    let EditArguments::Range(edit) = decode(&value).unwrap() else {
        panic!("expected a range edit");
    };
    edit.apply(Some(dir.path()))
}

fn inspect_call(start: usize, end: usize, first: &str, last: &str) -> Value {
    json!({"op":"inspect", "source":{"path":FILE,"start":start,"end":end,"first":first,"last":last}})
}

fn token(dir: &TestDir, start: usize, end: usize, first: &str, last: &str) -> String {
    let outcome = apply(dir, inspect_call(start, end, first, last));
    assert!(outcome.result.unwrap().applied.is_none());
    outcome.details.result.unwrap().fingerprint
}

fn mutation(op: &str, start: usize, end: usize, token: &str) -> Value {
    let mut call =
        json!({"op":op, "source":{"path":FILE, "start":start, "end":end, "fingerprint":token}});
    match op {
        "move" | "copy" => call["destination"] = json!({"path":FILE, "before":1, "anchor":"first"}),
        "replace_range" => call["new"] = json!("new"),
        _ => {}
    }
    call
}

fn refused(dir: &TestDir, call: Value, failure: &str, corrected: bool) -> String {
    let before = fs::read(dir.join(FILE)).unwrap();
    let outcome = apply(dir, call);
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), before);
    assert_eq!(
        fs::read_dir(dir.path())
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".gev-edit-")
            })
            .count(),
        0
    );
    assert_eq!(outcome.details.failure, Some(failure));
    assert_eq!(outcome.details.correction_offered, corrected);
    assert!(outcome.details.result.is_none());
    let message = outcome.result.unwrap_err();
    assert!(message.contains("Nothing written"), "{message}");
    assert!(message.len() <= 4096, "{message}");
    message
}

#[test]
fn strict_operation_schemas() {
    let legacy = json!({"path":FILE,"edits":[{"old":"a","new":"b"}]});
    let mut explicit = legacy.clone();
    explicit["op"] = json!("replace");
    let dir = fixture("a");
    for (call, before, after) in [(legacy.clone(), "a", "b"), (explicit.clone(), "a", "b")] {
        let EditArguments::Exact(edit) = decode(&call).unwrap() else {
            panic!("expected exact edit");
        };
        fs::write(dir.join(FILE), before).unwrap();
        assert_eq!(
            edit.apply(Some(dir.path())).unwrap().after,
            after.as_bytes()
        );
    }
    for op in [
        json!("unknown"),
        Value::Null,
        json!(false),
        json!(["replace"]),
    ] {
        explicit["op"] = op;
        assert!(decode(&explicit).is_err(), "{explicit}");
    }
    for field in ["source", "destination", "new"] {
        let mut call = legacy.clone();
        call[field] = if field == "new" {
            json!("stray")
        } else {
            json!({})
        };
        assert!(decode(&call).is_err(), "{call}");
    }
    let inspect = inspect_call(1, 1, "x", "x");
    for field in ["first", "last"] {
        let mut call = inspect.clone();
        call["source"].as_object_mut().unwrap().remove(field);
        assert!(decode(&call)
            .unwrap_err()
            .contains(&format!("source.{field}")));
    }
    let proof = "rf1.1.00000000000000000000000000000000";
    for field in ["fingerprint", "unrelated"] {
        let mut call = inspect.clone();
        call["source"][field] = json!(proof);
        let refusal = decode(&call).unwrap_err();
        assert!(refusal.contains(field), "{refusal}");
        assert!(!refusal.contains(proof), "{refusal}");
    }
    for (key, value) in [
        ("edits", legacy["edits"].clone()),
        ("path", json!(FILE)),
        ("new", json!("new")),
        (
            "destination",
            json!({"path":FILE, "before":1, "anchor":"x"}),
        ),
    ] {
        let mut call = inspect.clone();
        call[key] = value;
        assert!(decode(&call).unwrap_err().contains(key), "{call}");
    }

    for op in ["move", "copy", "delete", "replace_range"] {
        let valid = mutation(op, 1, 1, proof);
        assert!(decode(&valid).is_ok(), "{valid}");
        for field in ["first", "last"] {
            let mut call = valid.clone();
            call["source"][field] = json!("");
            assert!(
                decode(&call)
                    .unwrap_err()
                    .contains(&format!("source.{field}")),
                "{call}"
            );
        }
        let mut missing = valid.clone();
        missing["source"]
            .as_object_mut()
            .unwrap()
            .remove("fingerprint");
        let error = decode(&missing).unwrap_err();
        assert!(
            error.contains("source.fingerprint") && error.contains("Check the preview"),
            "{error}"
        );
        for bad in [
            json!(""),
            json!(0),
            Value::Null,
            json!([]),
            json!(proof.replace("rf1", "rf2")),
            json!(proof.replace(".1.", ".0.")),
            json!(proof.replace(".1.", ".+1.")),
            json!("rf1.1.00"),
            json!(proof.replace("0000", "xxxx")),
        ] {
            let mut call = valid.clone();
            call["source"]["fingerprint"] = bad;
            assert!(decode(&call).unwrap_err().contains("fingerprint"), "{call}");
        }
        for field in ["path", "start", "end"] {
            let mut call = valid.clone();
            call["source"].as_object_mut().unwrap().remove(field);
            assert!(decode(&call).unwrap_err().contains(field), "{call}");
        }
    }
    for invalid in [
        r#"{"op":"inspect","op":"inspect","source":{}}"#,
        r#"{"op":"inspect","source":["fixture.txt",1,1,"x","x"]}"#,
        r#"{"op":"inspect","source":{"path":"a","start":1,"start":2,"end":2,"first":"x","last":"x"}}"#,
        r#"{"op":"inspect","source":{"path":"a","start":"1","end":2,"first":"x","last":"x"}}"#,
        r#"{"op":"inspect","source":{"path":"a","start":1,"end":1,"first":null,"last":"x"}}"#,
    ] {
        assert!(EditArguments::decode(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn inspect_requires_both_full_boundaries_and_bounds_its_preview() {
    let first = format!("first {}", "é".repeat(2500));
    let last = format!("last {}", "ç".repeat(2500));
    let text = format!("\u{feff}{first}\r\n\r\nthird\n4\n5\n6\n7\n{last}");
    let dir = fixture(&text);
    for (given_first, given_last, first_wrong, last_wrong) in [
        ("first", last.as_str(), true, false),
        (first.as_str(), "last", false, true),
        ("first", "last", true, true),
    ] {
        let message = refused(
            &dir,
            inspect_call(1, 8, given_first, given_last),
            "inspect_boundary_mismatch",
            false,
        );
        assert_eq!(
            message.contains("`source.first` does not match line 1"),
            first_wrong
        );
        assert_eq!(
            message.contains("`source.last` does not match line 8"),
            last_wrong
        );
        assert!(message.contains("Current text:") && message.contains("retry inspect"));
        assert!(
            message.len() < 800 && !message.contains("rf1."),
            "{message}"
        );
    }
    let outcome = apply(&dir, inspect_call(1, 8, &first, &last));
    let result = outcome.result.unwrap();
    assert!(result.applied.is_none());
    assert!(result.message.contains("Check the preview before mutating"));
    assert!(result.message.contains("Read more source context"));
    assert!(result.message.contains("\n3: \"third\"\n…\n6:"));
    assert!(result.message.len() < 1000);
    let proof = outcome.details.result.unwrap();
    assert_eq!(proof.coordinates, Coordinates { start: 1, end: 8 });
    assert_eq!(proof.byte_count, text.len() - 3);
    assert_eq!(
        proof.fingerprint,
        format!(
            "rf1.8.{}",
            &crate::ailog::sha256_hex(&text.as_bytes()[3..])[..32]
        )
    );
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), text.as_bytes());

    let blank = token(&dir, 2, 2, "", "");
    assert_eq!(
        blank,
        format!("rf1.1.{}", &crate::ailog::sha256_hex(b"\r\n")[..32])
    );
    let message = refused(
        &dir,
        inspect_call(2, 2, "", "wrong"),
        "inspect_boundary_mismatch",
        false,
    );
    assert!(message.contains("source.last") && !message.contains("source.first"));
    let dir = fixture(b"lone\rcontent");
    assert!(token(&dir, 1, 1, "lone\rcontent", "lone\rcontent").starts_with("rf1.1."));
}

#[test]
fn stale_sources_never_write_and_only_proven_unique_matches_get_coordinates() {
    let dir = fixture("top\nA\nB\nend\n");
    let proof = token(&dir, 2, 3, "A", "B");
    fs::write(dir.join(FILE), "top\nother\nA\nB\nend\n").unwrap();
    for (start, end) in [(2, 2), (50, 51)] {
        let message = refused(
            &dir,
            mutation("delete", start, end, &proof),
            "range_shifted",
            true,
        );
        assert!(
            message.contains("source.start 3, source.end 4, and the original fingerprint"),
            "{message}"
        );
        assert!(!message.contains("rf1."));
    }
    for (body, kind, expected) in [
        (
            "top\nA\nDIFFERENT\nend\n",
            "range_out_of_bounds",
            "No matching block",
        ),
        (
            "top\nA\nB\nA\nB\nend\n",
            "range_ambiguous",
            "Several blocks",
        ),
    ] {
        fs::write(dir.join(FILE), body).unwrap();
        let message = refused(&dir, mutation("delete", 50, 51, &proof), kind, false);
        assert!(
            message.contains(expected) && message.contains("lines.") && message.contains("\"end\""),
            "{message}"
        );
        assert!(
            message.contains("call inspect") && !message.contains("rf1."),
            "{message}"
        );
    }
    fs::write(dir.join(FILE), format!("A\nB\n{}", "filler\n".repeat(4200))).unwrap();
    let message = refused(
        &dir,
        mutation("delete", 5, 6, &proof),
        "range_search_exhausted",
        false,
    );
    assert!(
        message.contains("before uniqueness could be established")
            && message.contains("5: \"filler\""),
        "{message}"
    );
    assert!(
        message.contains("call inspect")
            && !message.contains("rf1.")
            && !message.contains("only matching")
    );

    let mut file = fs::File::create(dir.join(FILE)).unwrap();
    file.write_all(b"A\nB\n").unwrap();
    file.write_all(&vec![b'x'; 16 * 1024 * 1024]).unwrap();
    file.write_all(b"\nend\n").unwrap();
    drop(file);
    let message = refused(
        &dir,
        mutation("delete", 3, 4, &proof),
        "range_search_exhausted",
        false,
    );
    assert!(
        message.contains("3: \"xxx") && message.len() < 1000 && message.contains("call inspect")
    );
}

#[test]
fn destination_guards_are_independent_and_append_never_relocates() {
    let dir = fixture("first\n\nsrc\nend");
    let proof = token(&dir, 3, 3, "src", "src");
    let mut call = mutation("copy", 3, 3, &proof);
    call["destination"] = json!({"path":FILE, "before":2, "anchor":"end"});
    let message = refused(&dir, call.clone(), "destination_anchor_mismatch", true);
    assert!(message.contains("Current text: \"\"") && message.contains("destination.before 4"));
    call["destination"] = json!({"path":FILE, "before":5, "anchor":"first"});
    let message = refused(&dir, call.clone(), "destination_anchor_mismatch", false);
    assert!(message.contains("at EOF") && message.contains("last line (4): \"end\""));
    assert!(!message.contains("destination.before 1"));
    call["destination"] = json!({"path":FILE, "before":2, "anchor":""});
    assert!(apply(&dir, call).result.unwrap().applied.is_some());
    assert_eq!(
        fs::read_to_string(dir.join(FILE)).unwrap(),
        "first\nsrc\n\nsrc\nend"
    );
}

#[test]
fn same_file_move_and_copy_preserve_original_bytes_and_return_reusable_proofs() {
    for (op, text, source, before, anchor, expected, result, separator) in [
        (
            "move",
            "head\r\nA\nB\r\ntail",
            (2, 3, "A", "B"),
            1,
            "head",
            "A\nB\r\nhead\r\ntail",
            (1, 2),
            None,
        ),
        (
            "move",
            "head\r\nA\nB\r\ntail",
            (2, 3, "A", "B"),
            5,
            "tail",
            "head\r\ntail\r\nA\nB\r\n",
            (3, 4),
            Some("CRLF separator before"),
        ),
        (
            "move",
            "\u{feff}head\r\nend",
            (2, 2, "end", "end"),
            1,
            "head",
            "\u{feff}end\r\nhead\r\n",
            (1, 1),
            Some("CRLF separator after"),
        ),
        (
            "copy",
            "head\r\nA\nB\r\ntail",
            (2, 3, "A", "B"),
            3,
            "B",
            "head\r\nA\nA\nB\r\nB\r\ntail",
            (3, 4),
            None,
        ),
        (
            "copy",
            "\u{feff}tail",
            (1, 1, "tail", "tail"),
            2,
            "tail",
            "\u{feff}tail\ntail",
            (2, 2),
            Some("LF separator before"),
        ),
        (
            "copy",
            "head\nend",
            (2, 2, "end", "end"),
            1,
            "head",
            "end\nhead\nend",
            (1, 1),
            Some("LF separator after"),
        ),
    ] {
        let dir = fixture(text);
        let (start, end, first, last) = source;
        let proof = token(&dir, start, end, first, last);
        let mut call = mutation(op, start, end, &proof);
        call["destination"] = json!({"path":"./fixture.txt", "before":before, "anchor":anchor});
        let outcome = apply(&dir, call);
        let success = outcome.result.unwrap();
        assert!(success.applied.is_some());
        assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), expected);
        if let Some(separator) = separator {
            assert!(success.message.contains(separator), "{}", success.message);
        }
        let proof = outcome.details.result.unwrap();
        assert_eq!((proof.coordinates.start, proof.coordinates.end), result);
        assert!(success.message.contains(&proof.fingerprint));
        let delete = apply(
            &dir,
            mutation("delete", result.0, result.1, &proof.fingerprint),
        );
        assert!(delete.result.unwrap().applied.is_some());
        assert!(delete.details.result.is_none());
    }
}

#[test]
fn move_rejects_no_op_inside_and_distinct_targets() {
    let dir = fixture("first\nA\nB\nend\n");
    let proof = token(&dir, 2, 3, "A", "B");
    let mut call = mutation("move", 2, 3, &proof);
    for (before, anchor, kind) in [
        (2, "A", "move_no_op"),
        (3, "B", "move_inside_source"),
        (4, "end", "move_no_op"),
    ] {
        call["destination"] = json!({"path":FILE, "before":before, "anchor":anchor});
        refused(&dir, call.clone(), kind, false);
    }
    fs::write(dir.join("other"), "other\n").unwrap();
    call["destination"] = json!({"path":"other", "before":1, "anchor":"other"});
    let message = refused(&dir, call.clone(), "cross_file_move", false);
    assert!(message.contains("only within one file"));
    assert!(message.contains("call copy and wait for success"));
    assert!(message.contains("original source range with its original fingerprint"));
    assert_eq!(fs::read_to_string(dir.join("other")).unwrap(), "other\n");

    fs::hard_link(dir.join(FILE), dir.join("hardlink")).unwrap();
    call["destination"]["path"] = json!("hardlink");
    refused(&dir, call.clone(), "hardlink_alias", false);
    call["op"] = json!("copy");
    refused(&dir, call, "hardlink_alias", false);
    assert_eq!(
        fs::read_to_string(dir.join("hardlink")).unwrap(),
        "first\nA\nB\nend\n"
    );
}

#[test]
fn cross_file_copy_preserves_raw_bytes_and_assigns_only_required_separators() {
    for (source, range, dest, before, anchor, expected, result, note) in [
        (
            "\u{feff}A\r\nB\nsuffix\r\n",
            (1, 2, "A", "B"),
            "first\nlast\r\n",
            2,
            "last",
            "first\nA\r\nB\nlast\r\n",
            (2, 3),
            None,
        ),
        (
            "first\ntail",
            (2, 2, "tail", "tail"),
            "front\r\nlast\r\n",
            2,
            "last",
            "front\r\ntail\r\nlast\r\n",
            (2, 2),
            Some("CRLF separator after"),
        ),
        (
            "tail",
            (1, 1, "tail", "tail"),
            "front\nlast",
            3,
            "last",
            "front\nlast\ntail",
            (3, 3),
            Some("LF separator before"),
        ),
        (
            "tail",
            (1, 1, "tail", "tail"),
            "",
            1,
            "",
            "tail",
            (1, 1),
            None,
        ),
        (
            "tail",
            (1, 1, "tail", "tail"),
            "\u{feff}",
            1,
            "",
            "\u{feff}tail",
            (1, 1),
            None,
        ),
    ] {
        let dir = fixture(source);
        let path = dir.join(FILE);
        let other = "destination.txt";
        fs::write(dir.join(other), dest).unwrap();
        let (start, end, first, last) = range;
        let proof = token(&dir, start, end, first, last);
        let mut call = mutation("copy", start, end, &proof);
        call["destination"] = json!({"path":other, "before":before, "anchor":anchor});

        // Copy requires read access to its source, even for a later relocation.
        let permissions = fs::metadata(&path).unwrap().permissions();
        let mut read_only = permissions.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&path, read_only).unwrap();
        let outcome = apply(&dir, call);
        fs::set_permissions(&path, permissions).unwrap();
        let success = outcome.result.unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
        assert_eq!(fs::read_to_string(dir.join(other)).unwrap(), expected);
        let applied = success.applied.unwrap();
        assert_eq!(applied.before, dest.as_bytes());
        assert_eq!(applied.after, expected.as_bytes());
        assert_eq!(outcome.details.role, Some("destination"));
        if let Some(note) = note {
            assert!(success.message.contains(note), "{}", success.message);
        }
        let proof = outcome.details.result.unwrap();
        assert_eq!((proof.coordinates.start, proof.coordinates.end), result);
        assert!(success
            .message
            .contains(&format!("Destination fingerprint {}", proof.fingerprint)));
        let mut verify = inspect_call(result.0, result.1, first, last);
        verify["source"]["path"] = json!(other);
        assert_eq!(
            apply(&dir, verify).details.result.unwrap().fingerprint,
            proof.fingerprint
        );
    }
}

#[test]
fn cross_file_copy_rechecks_both_snapshots_after_staging() {
    let source = "header\nblock\n";
    let destination = "anchor\nfooter\n";
    let other = "destination.txt";
    for (changed_file, changed_bytes) in [(FILE, "edited\nblock\n"), (other, "anchor\nedited\n")] {
        let dir = fixture(source);
        fs::write(dir.join(other), destination).unwrap();
        let proof = token(&dir, 2, 2, "block", "block");
        let mut call = mutation("copy", 2, 2, &proof);
        call["destination"] = json!({"path":other, "before":1, "anchor":"wrong anchor"});
        refused(&dir, call.clone(), "destination_anchor_mismatch", false);
        assert_eq!(fs::read_to_string(dir.join(other)).unwrap(), destination);
        call["destination"]["anchor"] = json!("anchor");
        let EditArguments::Range(edit) = decode(&call).unwrap() else {
            panic!("expected a range edit");
        };
        let outcome = edit.apply_with(Some(dir.path()), || {
            assert!(fs::read_dir(dir.path()).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".gev-edit-")
            }));
            fs::write(dir.join(changed_file), changed_bytes).unwrap();
        });
        let message = outcome.result.unwrap_err();
        assert!(
            message.contains(changed_file) && message.contains("changed during the edit"),
            "{message}"
        );
        assert_eq!(outcome.details.failure, Some("changed_during_edit"));
        assert!(outcome.details.role.is_none());
        for (file, original) in [(FILE, source), (other, destination)] {
            let expected = if file == changed_file {
                changed_bytes
            } else {
                original
            };
            assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), expected);
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}

#[test]
fn symlink_spellings_commit_to_the_same_target() {
    let dir = fixture("first\nend\n");
    let alias = dir.join("alias.txt");
    #[cfg(unix)]
    std::os::unix::fs::symlink(FILE, &alias).unwrap();
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_file(dir.join(FILE), &alias) {
        if error.raw_os_error() == Some(1314) {
            return; // Creating symlinks requires Developer Mode or privilege.
        }
        panic!("{error}");
    }
    let proof = token(&dir, 1, 1, "first", "first");
    let mut call = mutation("move", 1, 1, &proof);
    call["destination"] = json!({"path":"alias.txt", "before":3, "anchor":"end"});
    assert!(apply(&dir, call).result.unwrap().applied.is_some());
    assert!(fs::symlink_metadata(&alias).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(alias).unwrap(), "end\nfirst\n");
}

#[test]
fn empty_bom_only_and_read_only_files() {
    for text in ["", "\u{feff}"] {
        let dir = fixture(text);
        let message = refused(
            &dir,
            inspect_call(1, 1, "", ""),
            "range_out_of_bounds",
            false,
        );
        assert!(message.contains("0 lines"));
        let map = LineMap::new(text);
        let destination = Destination {
            path: FILE.into(),
            before: 1,
            anchor: String::new(),
        };
        assert_eq!(destination_slot(&map, &destination).unwrap(), text.len());
        refused(
            &dir,
            mutation("delete", 1, 1, "rf1.1.00000000000000000000000000000000"),
            "range_out_of_bounds",
            false,
        );
    }
    let dir = fixture("read only");
    let path = dir.join(FILE);
    let original = fs::metadata(&path).unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&path, read_only).unwrap();
    let outcome = apply(&dir, inspect_call(1, 1, "read only", "read only"));
    fs::set_permissions(&path, original).unwrap();
    assert!(outcome.result.is_ok());
}

#[test]
fn replace_and_delete_follow_ending_rules_and_report_only_surviving_lines() {
    let dir = fixture("\u{feff}head\nA\r\nB\ntail");
    let proof = token(&dir, 2, 3, "A", "B");
    let mut call = mutation("replace_range", 2, 3, &proof);
    call["new"] = json!("x\ny\nz\nw");
    let outcome = apply(&dir, call);
    assert!(outcome.result.unwrap().applied.is_some());
    let expected = "\u{feff}head\nx\r\ny\nz\nwtail";
    assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), expected);
    let proof = outcome.details.result.unwrap();
    assert_eq!(proof.coordinates, Coordinates { start: 2, end: 5 });
    assert_eq!(proof.fingerprint, token(&dir, 2, 5, "x", "wtail"));
    let mut call = mutation("replace_range", 2, 5, &proof.fingerprint);
    call["new"] = json!("");
    let outcome = apply(&dir, call);
    let success = outcome.result.unwrap();
    assert!(success.message.contains("preceding line's ending"));
    assert!(outcome.details.result.is_none());
    assert_eq!(
        fs::read_to_string(dir.join(FILE)).unwrap(),
        "\u{feff}head\n"
    );
    let proof = token(&dir, 1, 1, "head", "head");
    let outcome = apply(&dir, mutation("delete", 1, 1, &proof));
    assert!(outcome.result.unwrap().applied.is_some());
    assert!(outcome.details.result.is_none());
    assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), "\u{feff}");
}

#[test]
fn commit_recheck_records_a_changed_target_without_a_write() {
    let dir = fixture("original\n");
    let proof = token(&dir, 1, 1, "original", "original");
    let EditArguments::Range(edit) = decode(&mutation("delete", 1, 1, &proof)).unwrap() else {
        panic!("expected a range edit");
    };
    let outcome = edit.apply_with(Some(dir.path()), || {
        fs::write(dir.join(FILE), b"outside change\n").unwrap();
    });
    assert!(outcome
        .result
        .unwrap_err()
        .contains("changed during the edit"));
    let details = json!(outcome.details);
    assert_eq!(details["failure"], "changed_during_edit");
    assert_eq!(details["correction_offered"], false);
    assert!(details.get("role").is_none());
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), b"outside change\n");
}
