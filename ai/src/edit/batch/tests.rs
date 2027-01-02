use std::fs;

use serde_json::{json, Value};

use super::*;
use crate::client::EditArguments;
use crate::temp::TestDir;

fn edits(paths: &[&str]) -> Vec<ExactEdit> {
    let files: Vec<_> = paths
        .iter()
        .map(|path| {
            json!({
                "path": path,
                "edits": [{"old":"before","new":"after"}],
            })
        })
        .collect();
    let input = json!({"files":files}).to_string();
    let EditArguments::Files(edits) = EditArguments::decode(&input).unwrap() else {
        panic!("expected a files call");
    };
    edits
}

fn fixture(paths: &[&str]) -> TestDir {
    let dir = TestDir::new("multi-edit");
    for path in paths {
        fs::write(dir.join(path), "before").unwrap();
    }
    dir
}

fn assert_contents(dir: &Path, expected: &[(&str, &str)]) {
    for (file, text) in expected {
        assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), *text, "{file}");
    }
    assert!(!fs::read_dir(dir).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".gev-edit-")
    }));
}

fn result(report: &BatchReport) -> Value {
    serde_json::from_str(&report.text()).unwrap()
}

#[test]
fn one_entry_matches_the_legacy_byte_splice_and_reports_one_row_or_no_write() {
    let dir = fixture(&["legacy.txt", "list.txt"]);
    let contents = "\u{feff}header\r\nbefore";
    for path in ["legacy.txt", "list.txt"] {
        fs::write(dir.join(path), contents).unwrap();
    }
    let legacy = &edits(&["legacy.txt"])[0];
    let list = edits(&["list.txt"]);
    let expected = legacy.apply(Some(dir.path())).unwrap().after;
    let report = apply(&list, Some(dir.path()), |index, _, actual| {
        assert_eq!(index, 1);
        assert_eq!(actual.after, expected);
    });
    assert_eq!(
        result(&report)["files"],
        json!([{
            "index": 1, "path": "list.txt", "status":"committed", "replacements":1,
        }])
    );
    let missed = apply(&list, Some(dir.path()), |_, _, _| {
        panic!("unexpected commit")
    });
    let missed = result(&missed);
    assert_eq!(missed["status"], "refused");
    assert_eq!(missed["files"][0]["phase"], "validate");
    assert_eq!(missed["files"][0]["reason"], "exact_match_failed");
    assert!(missed["message"]
        .as_str()
        .unwrap()
        .contains("Edit 1: not found."));
    assert_contents(
        dir.path(),
        &[
            ("legacy.txt", "\u{feff}header\r\nafter"),
            ("list.txt", "\u{feff}header\r\nafter"),
        ],
    );
}

#[test]
fn one_entry_is_exempt_from_multi_file_buffer_budget() {
    let dir = fixture(&["a", "b"]);
    let path = dir.join("b");
    let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len((BYTE_BUDGET / 2) as u64).unwrap();
    file.write_all(b"before").unwrap();
    drop(file);
    let blocked = apply(&edits(&["a", "b"]), Some(dir.path()), |_, _, _| {
        panic!("unexpected commit")
    });
    assert_eq!(result(&blocked)["files"][1]["reason"], "batch_size_limit");
    let single = apply(&edits(&["b"]), Some(dir.path()), |_, _, _| {});
    assert_eq!(single.status(), ToolStatus::Succeeded);
    assert_eq!(
        fs::metadata(path).unwrap().len(),
        (BYTE_BUDGET / 2 - 1) as u64
    );
    assert_eq!(fs::read_to_string(dir.join("a")).unwrap(), "before");
}

#[test]
fn duplicate_aliases_and_invalid_replacements_never_stage() {
    let dir = fixture(&["a", "b"]);
    fs::hard_link(dir.join("a"), dir.join("alias")).unwrap();
    for (second, reason) in [
        ("./a", "duplicate_identity"),
        ("alias", "duplicate_identity"),
        ("missing", "io"),
        ("b", "exact_match_failed"),
    ] {
        fs::write(dir.join("b"), "before before").unwrap();
        let report = apply_with(
            &edits(&["a", second]),
            Some(dir.path()),
            |_, _, _| panic!("unexpected commit"),
            |_, _| panic!("validation failure must precede staging"),
        );
        let rows = result(&report)["files"].clone();
        assert_eq!(rows[0]["status"], "not_attempted");
        assert_eq!(rows[1]["phase"], "validate");
        assert_eq!(rows[1]["reason"], reason);
        assert_contents(
            dir.path(),
            &[("a", "before"), ("b", "before before"), ("alias", "before")],
        );
    }
    if dir.join("A").exists() {
        let report = apply(&edits(&["a", "A"]), Some(dir.path()), |_, _, _| {
            panic!("case aliases must be refused");
        });
        assert_eq!(result(&report)["files"][1]["reason"], "duplicate_identity");
    }
    let path = dir.join("b");
    fs::write(&path, b"before").unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    let previous = permissions.clone();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        permissions.set_mode(0o444);
    }
    #[cfg(windows)]
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    let report = apply(&edits(&["a", "b"]), Some(dir.path()), |_, _, _| {
        panic!("unexpected commit")
    });
    fs::set_permissions(&path, previous).unwrap();
    assert_eq!(result(&report)["files"][1]["reason"], "permission_denied");
    assert_contents(
        dir.path(),
        &[("a", "before"), ("b", "before"), ("alias", "before")],
    );
}

#[test]
fn all_destinations_stay_unchanged_after_staging_or_global_recheck_failure() {
    for phase in [Phase::Stage, Phase::Recheck] {
        let dir = fixture(&["a", "b"]);
        let report = apply_with(
            &edits(&["a", "b"]),
            Some(dir.path()),
            |_, _, _| panic!("unexpected commit"),
            |step, index| {
                if step == phase && index == 2 {
                    if phase == Phase::Recheck {
                        fs::write(dir.join("b"), "external").unwrap();
                    } else {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                }
                Ok(())
            },
        );
        let value = result(&report);
        assert_eq!(value["files"][0]["status"], "not_attempted");
        assert_eq!(value["files"][1]["status"], "failed");
        if phase == Phase::Stage {
            assert_eq!(value["status"], "failed");
            assert_contents(dir.path(), &[("a", "before"), ("b", "before")]);
        } else {
            assert_eq!(value["status"], "refused");
            assert_eq!(value["files"][1]["reason"], "snapshot_changed");
            assert_contents(dir.path(), &[("a", "before"), ("b", "external")]);
        }
    }
}

#[test]
fn publication_stops_at_failure_and_keeps_the_committed_prefix() {
    for failed_index in [1, 2] {
        let dir = fixture(&["a", "b", "c"]);
        let mut writes = Vec::new();
        let report = apply_with(
            &edits(&["a", "b", "c"]),
            Some(dir.path()),
            |index, _, _| writes.push(index),
            |step, index| {
                if step == Phase::Publish && index == failed_index {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                Ok(())
            },
        );
        assert_eq!(report.status(), ToolStatus::Failed);
        let value = result(&report);
        assert_eq!(
            value["status"],
            if failed_index == 1 {
                "failed"
            } else {
                "partial"
            }
        );
        assert_eq!(value["files"][failed_index - 1]["phase"], "publish");
        assert_eq!(
            value["files"][failed_index - 1]["reason"],
            "permission_denied"
        );
        assert_eq!(value["files"][2]["status"], "not_attempted");
        let a = if failed_index == 1 {
            assert!(writes.is_empty());
            "before"
        } else {
            assert_eq!(writes, [1]);
            assert_eq!(value["files"][0]["status"], "committed");
            assert!(value["message"]
                .as_str()
                .unwrap()
                .contains("only unfinished indices 2, 3"));
            "after"
        };
        assert_contents(dir.path(), &[("a", a), ("b", "before"), ("c", "before")]);
    }
}

#[test]
fn each_file_is_rechecked_again_after_the_global_preflight() {
    let dir = fixture(&["a", "b", "c"]);
    let report = apply(&edits(&["a", "b", "c"]), Some(dir.path()), |index, _, _| {
        assert_eq!(index, 1);
        fs::write(dir.join("b"), "external").unwrap();
    });
    let value = result(&report);
    assert_eq!(value["status"], "partial");
    assert_eq!(value["files"][1]["phase"], "recheck");
    assert_eq!(value["files"][1]["reason"], "snapshot_changed");
    assert_eq!(value["files"][2]["status"], "not_attempted");
    assert_contents(
        dir.path(),
        &[("a", "after"), ("b", "external"), ("c", "before")],
    );
}

#[test]
fn reports_cleanup_failure_without_removing_a_substituted_stage_name() {
    let dir = fixture(&["a", "b"]);
    fs::create_dir(dir.join("second")).unwrap();
    fs::rename(dir.join("b"), dir.join("second/b")).unwrap();
    let mut substituted = None;
    let report = apply_with(
        &edits(&["a", "second/b"]),
        Some(dir.path()),
        |_, _, _| panic!("the first publication must fail"),
        |phase, index| {
            if phase == Phase::Publish && index == 1 {
                let stage = fs::read_dir(dir.path())
                    .unwrap()
                    .find_map(|entry| {
                        let entry = entry.unwrap();
                        entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".gev-edit-")
                            .then(|| entry.path())
                    })
                    .unwrap();
                #[cfg(windows)]
                assert!(
                    fs::read(&stage).is_err(),
                    "the staged data must remain private"
                );
                fs::rename(&stage, dir.join("external-moved-stage")).unwrap();
                fs::write(&stage, "external entry").unwrap();
                substituted = Some(stage);
            }
            Ok(())
        },
    );
    let value = result(&report);
    let failed = value["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["status"] == "failed")
        .unwrap();
    assert_eq!(failed["phase"], "publish");
    assert_eq!(value["cleanup_failed"], json!([failed["index"]]));
    let substituted = substituted.unwrap();
    assert_eq!(fs::read_to_string(&substituted).unwrap(), "external entry");
    fs::remove_file(substituted).unwrap();
    assert_eq!(fs::read_dir(dir.join("second")).unwrap().count(), 1);
    assert_contents(dir.path(), &[("a", "before"), ("second/b", "before")]);
}

#[test]
fn result_budget_preserves_eight_rows_and_the_retry_message() {
    let path = "\\\"\t🛠\u{1b}".repeat(4096);
    let files = edits(&[path.as_str(); 8]);
    let mut report = BatchReport::new(&files);
    report.mark_failed(2, WriteFailure::exact("🛠\n".repeat(4096)));
    let text = report.text();
    assert!(text.len() <= diagnostic::LIMIT);
    let value = result(&report);
    assert_eq!(value["files"].as_array().unwrap().len(), 8);
    assert_eq!(value["files"][2]["status"], "failed");
    assert_eq!(value["files"][7]["index"], 8);
    assert!(value["message"]
        .as_str()
        .unwrap()
        .contains("retry unfinished indices"));
}
