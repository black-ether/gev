//! Worktree file tracking deltas.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// ---- Worktree file tracking (v3 Part 1) ----

fn git_available() -> bool {
    std::process::Command::new("git")
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn git_ok(dir: &Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn init_git_repo(dir: &Path) {
    assert!(git_ok(dir, &["init", "--quiet"]));
    assert!(git_ok(dir, &["config", "user.email", "fixture@example.invalid"]));
    assert!(git_ok(dir, &["config", "user.name", "Fixture"]));
    assert!(git_ok(dir, &["config", "core.autocrlf", "false"]));
    assert!(git_ok(dir, &["config", "commit.gpgsign", "false"]));
}

fn commit_git_repo(dir: &Path, message: &str) {
    assert!(git_ok(dir, &["add", "-A"]));
    assert!(git_ok(dir, &["commit", "--quiet", "-m", message]));
}

#[derive(Clone, Default)]
struct FileTrackingExecutor {
    actions: Arc<Mutex<std::collections::VecDeque<Box<dyn FnOnce() + Send>>>>,
}

impl FileTrackingExecutor {
    fn new(actions: Vec<Box<dyn FnOnce() + Send>>) -> Self {
        Self {
            actions: Arc::new(Mutex::new(actions.into_iter().collect())),
        }
    }
}

impl ShellExecutor for FileTrackingExecutor {
    fn execute(
        &self,
        req: PreparedExecRequest,
        control: ExecControl,
        _sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        if control.is_cancelled() {
            return ExecResult::new(req.execution_id, ExecOutcome::Cancelled);
        }
        let action = {
            let mut queue = lock_unpoisoned(&self.actions);
            queue.pop_front()
        };
        if let Some(action) = action {
            action();
        }
        ExecResult::new(req.execution_id, ExecOutcome::Exited(0))
    }

    fn custody_status(&self, _id: gev_ai::exec::CustodyId) -> Option<gev_ai::exec::CustodyReport> {
        None
    }

    fn outstanding_custody(&self) -> Vec<gev_ai::exec::CustodyReport> {
        Vec::new()
    }

    fn shutdown(&self, _deadline: Duration) -> gev_ai::exec::ShutdownOutcome {
        gev_ai::exec::ShutdownOutcome::Drained
    }

    fn abandon_custody(
        &self,
        _id: gev_ai::exec::CustodyId,
    ) -> Option<gev_ai::exec::CustodyReport> {
        None
    }
}

fn file_changes(
    outcomes: &[Outcome],
) -> Vec<(u64, u64, u64, Vec<gev_ai::session::FileChange>)> {
    outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::FileChanges {
                source: gev_ai::session::FileChangeSource::ObservedWorktree,
                batch_id,
                turn_id,
                request_id,
                files,
                ..
            } => Some((*batch_id, *turn_id, *request_id, files.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn file_tracking_closes_and_reopens_at_edit_barriers() {
    if !git_available() {
        return;
    }
    let repo = TempDir::new("file-tracking-edit-barrier");
    let root = repo.0.path();
    init_git_repo(root);
    std::fs::write(root.join("edit.txt"), "original\n").unwrap();
    commit_git_repo(root, "initial");

    let tmp = TempDir::new("file-tracking-edit-config");
    let stub = start_stub(vec![
        tool_reply(
            &[
                native_call(0, "before", r#"{"command":"before"}"#),
                edit_call_with(1, "edit", &serde_json::json!({"files": [
                    {"path": "edit.txt", "edits": [{"old": "original", "new": "changed\nextra"}]}
                ]})),
                native_call(2, "after", r#"{"command":"after"}"#),
            ],
            "",
            (0, 0),
        ),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let before = root.join("edit.txt");
    let after = before.clone();
    let logger = make_logger(&tmp);
    let executor = Arc::new(FileTrackingExecutor::new(vec![
        Box::new(move || std::fs::write(before, "original\nfrom shell\n").unwrap()),
        Box::new(move || {
            assert_eq!(std::fs::read_to_string(&after).unwrap(), "changed\nextra\nfrom shell\n");
            std::fs::write(after, "original\n").unwrap();
        }),
    ]));
    let mut session = shell_session(&cfg, scope(&repo, shell_file(&tmp)), Some(logger.clone()), Some(executor));
    session.enable_embedded_cli_edits();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let changes = file_changes(&outcomes);
    assert_eq!(std::fs::read_to_string(root.join("edit.txt")).unwrap(), "original\n");
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].3.len(), 1);
    assert_eq!(changes[0].3[0].path, "edit.txt");
    assert_eq!((changes[0].3[0].added_lines, changes[0].3[0].removed_lines), (1, 0));
    assert_eq!(changes[1].3.len(), 1);
    assert_eq!(changes[1].3[0].path, "edit.txt");
    assert_eq!((changes[1].3[0].added_lines, changes[1].3[0].removed_lines), (1, 3));

    let records = events(&logger);
    let ledger: Vec<_> = records.iter().filter(|e| {
        matches!(e["kind"].as_str(), Some("file_changes" | "edit_applied"))
    }).collect();
    assert_eq!(ledger.len(), 3);
    for (row, ordinal) in [(ledger[0], 1), (ledger[2], 2)] {
        assert_eq!(row["source"], "observed_worktree");
        assert_eq!(row["shell_segment_ordinal"], ordinal);
        assert_eq!(row["batch_id"], ledger[1]["batch_id"]);
        assert_eq!(row["files"][0]["path"], "edit.txt");
        assert!(row["files"][0].get("source").is_none());
    }
    assert_eq!(ledger[1]["source"], "direct_edit");
    assert_eq!(ledger[1]["file_index"], 1);
    assert_eq!(ledger[1]["added_lines"], 2);
    assert_eq!(ledger[1]["removed_lines"], 1);
}

#[test]
fn inspect_drains_prior_shell_and_records_no_file_event() {
    let repo = TempDir::new("inspect-barrier");
    let file = repo.0.path().join("range.txt");
    std::fs::write(&file, "before\n").unwrap();
    let tmp = TempDir::new("inspect-barrier-config");
    let mut inspect = native_call(
        1,
        "inspect",
        r#"{"op":"inspect","source":{"path":"range.txt","start":1,"end":1,"first":"settled","last":"settled"}}"#,
    );
    inspect["function"]["name"] = "edit".into();
    let stub = start_stub(vec![
        tool_reply(
            &[
                native_call(0, "before-inspect", r#"{"command":"before"}"#),
                inspect,
                native_call(2, "after-inspect", r#"{"command":"after"}"#),
            ],
            "",
            (0, 0),
        ),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let before = file.clone();
    let after = file.clone();
    let executor = Arc::new(FileTrackingExecutor::new(vec![
        Box::new(move || {
            std::thread::sleep(Duration::from_millis(75));
            std::fs::write(before, "settled\n").unwrap();
        }),
        Box::new(move || {
            std::fs::write(after, "after\n").unwrap();
        }),
    ]));
    let mut session = shell_session(
        &cfg, scope(&repo, shell_file(&tmp)), Some(logger.clone()), Some(executor),
    );
    session.enable_embedded_cli_edits();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "after\n");
    assert!(!outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::FileChanges { source: gev_ai::session::FileChangeSource::DirectEdit, .. }
    )));

    let rows = events(&logger);
    assert!(events_of(&rows, "edit_applied").is_empty());
    let results = events_of(&rows, "native_result");
    let result_ids: Vec<_> = results.iter().map(|row| row["provider_call_id"].as_str().unwrap()).collect();
    assert_eq!(result_ids, ["before-inspect", "inspect", "after-inspect"]);
    assert_eq!(results[1]["status"], "succeeded");
    let digest = gev_ai::ailog::sha256_hex(b"settled\n");
    assert_eq!(results[1]["range_edit"]["result"]["fingerprint"], format!("rf1.1.{}", &digest[..32]));
}

#[test]
fn snapshot_failure_disables_only_its_shell_segment() {
    if !git_available() {
        return;
    }
    let repo = TempDir::new("file-tracking-initial-snapshot-failure");
    let root = repo.0.path();
    init_git_repo(root);
    // The first baseline fails because HEAD does not exist yet.
    std::fs::write(root.join("edit.txt"), "before\n").unwrap();
    let tmp = TempDir::new("file-tracking-snapshot-config");
    let stub = start_stub(vec![
        tool_reply(&[
            native_call(0, "initial", r#"{"command":"initial"}"#),
            edit_call(1, "edit", "edit.txt", "before", "after"),
            native_call(2, "tracked", r#"{"command":"tracked"}"#),
        ], "", (0, 0)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let initial = root.to_owned();
    let later = root.join("later.txt");
    let executor = Arc::new(FileTrackingExecutor::new(vec![
        Box::new(move || commit_git_repo(&initial, "first HEAD")),
        Box::new(move || std::fs::write(later, "tracked\n").unwrap()),
    ]));
    let mut session = shell_session(&cfg, scope(&repo, shell_file(&tmp)), None, Some(executor));
    session.enable_embedded_cli_edits();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let observed = file_changes(&outcomes);
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].3.len(), 1);
    assert_eq!(observed[0].3[0].path, "later.txt");
    assert!(outcomes.iter().any(|row| matches!(row, Outcome::FileChanges {
        shell_segment_ordinal: Some(2), ..
    })));
}

#[test]
fn file_tracking_batch_reports_created_modified_deleted_files_and_logs_event() {
    if !git_available() {
        return;
    }
    let repo = TempDir::new("file-tracking-cmd");
    let root_dir = repo.0.path();
    init_git_repo(root_dir);
    std::fs::write(root_dir.join("modify.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(root_dir.join("delete.txt"), "a\nb\nc\nd\n").unwrap();
    commit_git_repo(root_dir, "initial");

    let cfg_tmp = TempDir::new("file-tracking-cmd-cfg");
    let stub = start_stub(vec![
        reply_shell(&shell_json("apply", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&cfg_tmp, &stub.base_url, true);
    let logger = make_logger(&cfg_tmp);
    let exe = shell_file(&cfg_tmp);
    let root = root_dir.to_path_buf();
    let executor = Arc::new(FileTrackingExecutor::new(vec![Box::new(move || {
        std::fs::write(root.join("new.txt"), "first\nsecond\n").unwrap();
        std::fs::write(root.join("modify.txt"), "one\nTWO\nthree\nfour\n").unwrap();
        std::fs::remove_file(root.join("delete.txt")).unwrap();
    })]));
    let mut session = shell_session(&cfg, scope(&repo, exe), Some(logger.clone()), Some(executor));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let changes = file_changes(&outcomes);
    assert_eq!(changes.len(), 1, "{outcomes:?}");
    let (batch_id, turn_id, request_id, files) = &changes[0];
    assert_eq!(files.len(), 3, "{files:?}");
    let by_path = |path: &str| {
        files
            .iter()
            .find(|change| change.path == path)
            .unwrap_or_else(|| panic!("missing {path}: {files:?}"))
    };
    let created = by_path("new.txt");
    assert_eq!(
        created.classification,
        gev_ai::session::FileChangeClassification::Created
    );
    assert_eq!(created.added_lines, 2);
    assert_eq!(created.removed_lines, 0);
    assert!(!created.binary);
    let modified = by_path("modify.txt");
    assert_eq!(
        modified.classification,
        gev_ai::session::FileChangeClassification::Modified
    );
    assert_eq!(modified.added_lines, 2);
    assert_eq!(modified.removed_lines, 1);
    assert!(!modified.binary);
    let deleted = by_path("delete.txt");
    assert_eq!(
        deleted.classification,
        gev_ai::session::FileChangeClassification::Deleted
    );
    assert_eq!(deleted.added_lines, 0);
    assert_eq!(deleted.removed_lines, 4);
    assert!(!deleted.binary);

    let log = events(&logger);
    let logged = events_of(&log, "file_changes");
    assert_eq!(logged.len(), 1, "{log:?}");
    assert_eq!(logged[0]["batch_id"], *batch_id);
    assert_eq!(logged[0]["turn_id"], *turn_id);
    assert_eq!(logged[0]["request_id"], *request_id);
    assert_eq!(logged[0]["files"], serde_json::to_value(files).unwrap());
}

#[test]
fn file_tracking_parallel_batch_is_one_combined_delta() {
    if !git_available() {
        return;
    }
    let repo = TempDir::new("file-tracking-parallel");
    let root_dir = repo.0.path();
    init_git_repo(root_dir);
    std::fs::write(root_dir.join("one.txt"), "one\n").unwrap();
    commit_git_repo(root_dir, "initial");

    let cfg_tmp = TempDir::new("file-tracking-parallel-cfg");
    let batch = tool_reply(
        &[
            native_call(0, "first", &shell_json("write second", None, None)),
            native_call(1, "second", &shell_json("extend first", None, None)),
        ],
        "",
        (10, 2),
    );
    let stub = start_stub(vec![batch, reply_one("done")]);
    let cfg = config(&cfg_tmp, &stub.base_url, true);
    let exe = shell_file(&cfg_tmp);
    let root_a = root_dir.to_path_buf();
    let root_b = root_dir.to_path_buf();
    let executor = Arc::new(FileTrackingExecutor::new(vec![
        Box::new(move || {
            std::fs::write(root_a.join("second.txt"), "a\nb\nc\n").unwrap();
        }),
        Box::new(move || {
            std::fs::write(root_b.join("one.txt"), "one\ntwo\nthree\n").unwrap();
        }),
    ]));
    let mut session = shell_session(&cfg, scope(&repo, exe), None, Some(executor));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let changes = file_changes(&outcomes);
    assert_eq!(changes.len(), 1, "one combined delta per batch: {outcomes:?}");
    let files = &changes[0].3;
    assert_eq!(files.len(), 2, "{files:?}");
    let second = files.iter().find(|c| c.path == "second.txt").unwrap();
    assert_eq!(
        second.classification,
        gev_ai::session::FileChangeClassification::Created
    );
    assert_eq!(second.added_lines, 3);
    assert_eq!(second.removed_lines, 0);
    let first = files.iter().find(|c| c.path == "one.txt").unwrap();
    assert_eq!(
        first.classification,
        gev_ai::session::FileChangeClassification::Modified
    );
    assert_eq!(first.added_lines, 2);
    assert_eq!(first.removed_lines, 0);
}

#[test]
fn file_tracking_pre_dirtied_file_contributes_only_batch_delta() {
    if !git_available() {
        return;
    }
    let repo = TempDir::new("file-tracking-dirty");
    let root_dir = repo.0.path();
    init_git_repo(root_dir);
    std::fs::write(root_dir.join("dirty.txt"), "base\n").unwrap();
    commit_git_repo(root_dir, "initial");
    std::fs::write(root_dir.join("dirty.txt"), "base\npre\n").unwrap();

    let cfg_tmp = TempDir::new("file-tracking-dirty-cfg");
    let stub = start_stub(vec![
        reply_shell(&shell_json("extend", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&cfg_tmp, &stub.base_url, true);
    let exe = shell_file(&cfg_tmp);
    let root = root_dir.to_path_buf();
    let executor = Arc::new(FileTrackingExecutor::new(vec![Box::new(move || {
        std::fs::write(root.join("dirty.txt"), "base\npre\nbatch\n").unwrap();
    })]));
    let mut session = shell_session(&cfg, scope(&repo, exe), None, Some(executor));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let changes = file_changes(&outcomes);
    assert_eq!(changes.len(), 1, "{outcomes:?}");
    let files = &changes[0].3;
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].path, "dirty.txt");
    assert_eq!(
        files[0].classification,
        gev_ai::session::FileChangeClassification::Modified
    );
    assert_eq!(files[0].added_lines, 1);
    assert_eq!(files[0].removed_lines, 0);
    assert!(!files[0].binary);
}

#[test]
fn file_tracking_binary_file_is_counted_without_line_counts() {
    if !git_available() {
        return;
    }
    let repo = TempDir::new("file-tracking-binary");
    let root_dir = repo.0.path();
    init_git_repo(root_dir);
    std::fs::write(root_dir.join("seed.txt"), "seed\n").unwrap();
    commit_git_repo(root_dir, "initial");

    let cfg_tmp = TempDir::new("file-tracking-binary-cfg");
    let stub = start_stub(vec![
        reply_shell(&shell_json("write binary", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&cfg_tmp, &stub.base_url, true);
    let exe = shell_file(&cfg_tmp);
    let root = root_dir.to_path_buf();
    let executor = Arc::new(FileTrackingExecutor::new(vec![Box::new(move || {
        std::fs::write(root.join("blob.bin"), b"head\0tail\nsecond\n").unwrap();
    })]));
    let mut session = shell_session(&cfg, scope(&repo, exe), None, Some(executor));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let changes = file_changes(&outcomes);
    assert_eq!(changes.len(), 1, "{outcomes:?}");
    let files = &changes[0].3;
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].path, "blob.bin");
    assert_eq!(
        files[0].classification,
        gev_ai::session::FileChangeClassification::Created
    );
    assert_eq!(files[0].added_lines, 0);
    assert_eq!(files[0].removed_lines, 0);
    assert!(files[0].binary);
}

#[test]
fn file_tracking_non_repository_produces_no_outcome_and_no_error() {
    if !git_available() {
        return;
    }
    let plain = TempDir::new("file-tracking-nonrepo");
    let cfg_tmp = TempDir::new("file-tracking-nonrepo-cfg");
    let stub = start_stub(vec![
        reply_shell(&shell_json("touch", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&cfg_tmp, &stub.base_url, true);
    let exe = shell_file(&cfg_tmp);
    let root = plain.0.path().to_path_buf();
    let executor = Arc::new(FileTrackingExecutor::new(vec![Box::new(move || {
        std::fs::write(root.join("changed.txt"), "changed\n").unwrap();
    })]));
    let mut session = shell_session(&cfg, scope(&plain, exe), None, Some(executor));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(file_changes(&outcomes).is_empty(), "{outcomes:?}");
    assert!(
        outcomes.iter().any(|o| matches!(
            o,
            Outcome::AnswerCompleted {
                disposition: AnswerDisposition::Final,
                ..
            }
        )),
        "{outcomes:?}"
    );
    assert!(!outcomes.iter().any(|o| matches!(o, Outcome::Notice(_))), "{outcomes:?}");
}

#[test]
fn file_tracking_unchanged_worktree_produces_no_outcome_or_log_event() {
    if !git_available() {
        return;
    }
    let repo = TempDir::new("file-tracking-unchanged");
    let root_dir = repo.0.path();
    init_git_repo(root_dir);
    std::fs::write(root_dir.join("stable.txt"), "stable\n").unwrap();
    commit_git_repo(root_dir, "initial");

    let cfg_tmp = TempDir::new("file-tracking-unchanged-cfg");
    let stub = start_stub(vec![
        reply_shell(&shell_json("noop", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&cfg_tmp, &stub.base_url, true);
    let logger = make_logger(&cfg_tmp);
    let exe = shell_file(&cfg_tmp);
    let executor = Arc::new(FileTrackingExecutor::new(vec![Box::new(|| {})]));
    let mut session = shell_session(&cfg, scope(&repo, exe), Some(logger.clone()), Some(executor));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(file_changes(&outcomes).is_empty(), "{outcomes:?}");
    let log = events(&logger);
    assert!(events_of(&log, "file_changes").is_empty(), "{log:?}");
}

#[test]
fn baseline_change_marks_observation_unavailable_without_false_modifications() {
    if !git_available() {
        return;
    }
    let repo = TempDir::new("file-tracking-baseline");
    let root = repo.0.path();
    init_git_repo(root);
    std::fs::write(root.join("edit.txt"), "keep\ndelete\ntail\n").unwrap();
    commit_git_repo(root, "initial");

    let tmp = TempDir::new("file-tracking-baseline-config");
    let stub = start_stub(vec![
        tool_reply(
            &[
                edit_call(0, "edit", "edit.txt", "delete\n", ""),
                native_call(1, "commit", r#"{"command":"commit"}"#),
            ],
            "",
            (0, 0),
        ),
        reply_shell(&shell_json("later", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let commit_root = root.to_path_buf();
    let later = root.join("later.txt");
    let executor = Arc::new(FileTrackingExecutor::new(vec![
        Box::new(move || commit_git_repo(&commit_root, "commit edit")),
        Box::new(move || std::fs::write(later, "observed\n").unwrap()),
    ]));
    let mut session = shell_session(
        &cfg,
        scope(&repo, shell_file(&tmp)),
        Some(logger.clone()),
        Some(executor),
    );
    session.enable_embedded_cli_edits();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        std::fs::read_to_string(root.join("edit.txt")).unwrap(),
        "keep\ntail\n"
    );
    let changes = file_changes(&outcomes);
    assert_eq!(changes.len(), 1, "{outcomes:?}");
    assert_eq!(changes[0].3.len(), 1);
    assert_eq!(changes[0].3[0].path, "later.txt");
    assert_eq!(
        changes[0].3[0].classification,
        gev_ai::session::FileChangeClassification::Created
    );
    assert_eq!((changes[0].3[0].added_lines, changes[0].3[0].removed_lines), (1, 0));

    let records = events(&logger);
    let observed = events_of(&records, "file_changes");
    assert_eq!(observed.len(), 1, "{records:?}");
    assert!(observed[0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .all(|file| file["path"] != "edit.txt"));
    let unavailable = events_of(&records, "file_observation_unavailable");
    assert_eq!(unavailable.len(), 1, "{records:?}");
    assert_eq!(unavailable[0]["source"], "observed_worktree");
    assert_eq!(unavailable[0]["reason"], "baseline_changed");
    assert_eq!(unavailable[0]["shell_segment_ordinal"], 1);
    let direct = events_of(&records, "edit_applied");
    assert_eq!(direct.len(), 1, "{records:?}");
    assert_eq!(direct[0]["removed_lines"], 1);
}
