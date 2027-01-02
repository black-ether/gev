//! Parallel execution core, capacity, and real platform batches.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

#[test]
fn edit_barriers_keep_shell_parallel_and_defer_post_barrier_cwd_preparation() {
    use gev_ai::client::{Message, ToolStatus};

    let tmp = TempDir::new("edit-parallel");
    let root = tmp.0.path().to_path_buf();
    let path = root.join("fixture.txt");
    std::fs::write(&path, "initial").unwrap();
    let mut malformed = native_call(4, "malformed-edit", r#"{"path":"fixture.txt","edits":[]}"#);
    malformed["function"]["name"] = "edit".into();
    let stub = start_stub(vec![
        tool_reply(
            &[
                native_call(0, "before-reader", r#"{"command":"read before"}"#),
                native_call(1, "before-writer", r#"{"command":"write before"}"#),
                edit_call(2, "first-edit", "fixture.txt", "shell", "first"),
                edit_call(3, "second-edit", "fixture.txt", "first", "second"),
                malformed,
                native_call(5, "after", r#"{"command":"read after","cwd":"created"}"#),
            ],
            "",
            (0, 0),
        ),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let release = Arc::new(AtomicBool::new(false));
    let worker_release = release.clone();
    let workspace = root.clone();
    let executor = ProbeExecutor::new(move |req, control| {
        let file = workspace.join("fixture.txt");
        if req.command == "read after" {
            assert_eq!(
                req.cwd.canonicalize().unwrap(),
                workspace.join("created").canonicalize().unwrap()
            );
            let text = std::fs::read_to_string(file).unwrap();
            return text_result(req.execution_id, ExecOutcome::Exited(0), &text);
        }
        let deadline = Instant::now() + Duration::from_secs(6);
        while !worker_release.load(Ordering::Acquire) && !control.is_cancelled() {
            assert!(
                Instant::now() < deadline,
                "pre-edit shells were not admitted together"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        if req.command == "write before" {
            std::fs::create_dir(workspace.join("created")).unwrap();
            std::fs::write(file, "shell").unwrap();
        }
        text_result(req.execution_id, ExecOutcome::Exited(0), "before settled")
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(executor.clone()),
    );
    session.enable_embedded_cli_edits();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let mut outcomes = drive_until(&mut session, |_| executor.max_active() == 2);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "initial");
    assert_eq!(executor.calls(), 2);
    assert!(!root.join("created").exists());
    release.store(true, Ordering::Release);
    outcomes.extend(wait_turn_end(&mut session));
    assert_eq!(executor.calls(), 3);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "second");
    let results = session
        .history()
        .iter()
        .find_map(|message| match message {
            Message::ToolResults(results) => Some(results),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        results
            .iter()
            .map(|r| r.provider_call_id.as_str())
            .collect::<Vec<_>>(),
        [
            "before-reader",
            "before-writer",
            "first-edit",
            "second-edit",
            "malformed-edit",
            "after"
        ]
    );
    assert_eq!(results[2].status, ToolStatus::Succeeded);
    assert_eq!(results[3].status, ToolStatus::Succeeded);
    assert!(results[4].bounded_text.contains("1–32 pairs"));
    assert_eq!(results[4].status, ToolStatus::Refused);
    assert!(results[5].bounded_text.contains("second"));
    let malformed_settled = outcomes.iter().position(|event| matches!(event,
        Outcome::NativeToolSettled { invocation_id, .. } if *invocation_id == results[4].invocation_id
    )).unwrap();
    let later_start = outcomes
        .iter()
        .position(|event| {
            matches!(event,
                Outcome::ExecutionStarted { command, .. } if command == "read after"
            )
        })
        .unwrap();
    assert!(malformed_settled < later_start);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
}

#[cfg(windows)]
#[test]
fn later_shell_observes_only_the_committed_prefix_after_a_real_publish_failure() {
    use gev_ai::client::{Message, ToolStatus};
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let tmp = TempDir::new("edit-partial-rename");
    let root = tmp.0.path().to_path_buf();
    for path in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(root.join(path), "before").unwrap();
    }
    // Allow all opens used in validation and recheck, but deny the rename.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(root.join("b.txt"))
        .unwrap();
    let files: Vec<_> = ["a.txt", "b.txt", "c.txt"]
        .into_iter()
        .map(|path| serde_json::json!({"path":path,"edits":[{"old":"before","new":"after"}]}))
        .collect();
    let stub = start_stub(vec![
        tool_reply(
            &[
                edit_call_with(0, "batch", &serde_json::json!({"files":files})),
                native_call(1, "read", r#"{"command":"read every file"}"#),
            ],
            "",
            (0, 0),
        ),
        reply_one("done"),
    ]);
    let executor = ProbeExecutor::new(move |request, _| {
        let read = |path| std::fs::read_to_string(root.join(path)).unwrap();
        let contents = format!("{},{},{}", read("a.txt"), read("b.txt"), read("c.txt"));
        text_result(request.execution_id, ExecOutcome::Exited(0), &contents)
    });
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(executor),
    );
    session.enable_embedded_cli_edits();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    wait_turn_end(&mut session);
    drop(held);
    let results = session
        .history()
        .iter()
        .find_map(|message| match message {
            Message::ToolResults(results) => Some(results),
            _ => None,
        })
        .unwrap();
    assert_eq!(results[0].status, ToolStatus::Failed);
    let report: serde_json::Value = serde_json::from_str(&results[0].bounded_text).unwrap();
    assert_eq!(report["status"], "partial");
    assert_eq!(report["files"][0]["status"], "committed");
    assert_eq!(report["files"][1]["phase"], "publish");
    assert_eq!(report["files"][2]["status"], "not_attempted");
    assert!(results[1].bounded_text.contains("after,before,before"));

    let rows = events(&logger);
    let writes = events_of(&rows, "edit_applied");
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["write_ordinal"], 1);
    let recorded = events_of(&rows, "native_result");
    assert_eq!(recorded[0]["invocation_id"], writes[0]["invocation_id"]);
    assert_eq!(recorded[0]["batch_edit"]["files"], report["files"]);
    assert!(!std::fs::read_dir(tmp.0.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".gev-edit-")
    }));
}

// ---- NT6 Part 1: parallel execution core ----

#[test]
fn parallel_batch_executes_concurrently_and_preserves_invocation_order() {
    use std::sync::Condvar;
    struct OrderState {
        arrived: usize,
        released: Vec<String>,
    }
    let tmp = TempDir::new("nt6-order");
    let commands: Vec<String> = vec![
        "echo one".into(),
        "echo two".into(),
        "echo three".into(),
    ];
    let stub = start_stub(vec![batch_reply(&commands), reply_one("final")]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let order = Arc::new((Mutex::new(OrderState { arrived: 0, released: Vec::new() }), Condvar::new()));
    let closure_order = order.clone();
    let executor = ProbeExecutor::new(move |req, _control| {
        let (lock, cv) = &*closure_order;
        let mut state = lock_unpoisoned(lock);
        state.arrived += 1;
        cv.notify_all();
        let deadline = Instant::now() + Duration::from_secs(5);
        while state.arrived < 3 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return text_result(req.execution_id, ExecOutcome::Uncertain("siblings did not overlap".into()), "");
            }
            let (guard, _) = cv.wait_timeout(state, left).unwrap();
            state = guard;
        }
        while !state.released.iter().any(|command| command == &req.command) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return text_result(req.execution_id, ExecOutcome::Uncertain("completion order stalled".into()), "");
            }
            let (guard, _) = cv.wait_timeout(state, left).unwrap();
            state = guard;
        }
        drop(state);
        text_result(req.execution_id, ExecOutcome::Exited(0), &format!("done:{}", req.command))
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(executor.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let release = |command: &str| {
        let (lock, cv) = &*order;
        lock_unpoisoned(lock).released.push(command.to_string());
        cv.notify_all();
    };
    // Release call_2, call_1, call_0 in turn, each only after Session has
    // observed the previous call's completion.
    release("echo three");
    let mut next_release = ["echo two", "echo one"].into_iter();
    let mut completions = 0usize;
    let outcomes = drive_until(&mut session, |outcomes| {
        let observed = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, Outcome::ExecutionCompleted { .. }))
            .count();
        while completions < observed {
            completions += 1;
            if let Some(command) = next_release.next() {
                release(command);
            }
        }
        outcomes
            .iter()
            .any(|outcome| matches!(outcome, Outcome::TurnEnded))
    });
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
    )));
    assert_eq!(executor.max_active(), 3, "all three siblings ran concurrently");
    assert_eq!(executor.calls(), 3);
    let results = session
        .history()
        .iter()
        .find_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results.clone()),
            _ => None,
        })
        .expect("tool result message");
    let texts: Vec<_> = results.iter().map(|result| result.bounded_text.as_str()).collect();
    assert_eq!(texts.len(), 3);
    assert!(texts[0].contains("done:echo one"), "{texts:?}");
    assert!(texts[1].contains("done:echo two"), "{texts:?}");
    assert!(texts[2].contains("done:echo three"), "{texts:?}");
    assert_eq!(
        results.iter().map(|r| r.provider_call_id.as_str()).collect::<Vec<_>>(),
        ["call_0", "call_1", "call_2"]
    );
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2, "one redispatch after the batch drains");
    let rows = events(&logger);
    let invocations = events_of(&rows, "native_invocation");
    let starts = events_of(&rows, "execution_start");
    let ends = events_of(&rows, "execution_end");
    assert_eq!(starts.len(), 3);
    assert_eq!(ends.len(), 3);
    let start_invocations: Vec<_> = starts.iter().map(|row| row["invocation_id"].clone()).collect();
    let expected: Vec<_> = invocations.iter().map(|row| row["invocation_id"].clone()).collect();
    assert_eq!(start_invocations, expected, "execution_start follows admission order");
    let by_id: std::collections::HashMap<_, _> = invocations
        .iter()
        .map(|row| (row["invocation_id"].clone(), row["provider_call_id"].clone()))
        .collect();
    let end_calls: Vec<_> = ends
        .iter()
        .map(|row| by_id[&row["invocation_id"]].clone())
        .collect();
    assert_eq!(
        end_calls,
        vec![
            serde_json::json!("call_2"),
            serde_json::json!("call_1"),
            serde_json::json!("call_0")
        ],
        "execution_end follows completion order"
    );
}

#[test]
fn parallel_sibling_failure_is_isolated() {
    let tmp = TempDir::new("nt6-sibling-fail");
    let commands: Vec<String> = vec![
        "echo ok-one".into(),
        "echo fail-two".into(),
        "echo ok-three".into(),
    ];
    let stub = start_stub(vec![batch_reply(&commands), reply_one("final")]);
    let cfg = config(&tmp, &stub.base_url, true);
    let executor = ProbeExecutor::new(|req, _control| {
        if req.command.contains("fail") {
            text_result(req.execution_id, ExecOutcome::Exited(7), "sibling failed")
        } else {
            text_result(req.execution_id, ExecOutcome::Exited(0), &format!("ok:{}", req.command))
        }
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(executor.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(executor.calls(), 3);
    assert_eq!(
        outcomes.iter().filter(|o| matches!(o, Outcome::ExecutionCompleted { .. })).count(),
        3
    );
    assert!(!outcomes.iter().any(|o| matches!(o, Outcome::ExecutionRefused { .. })));
    let results = session
        .history()
        .iter()
        .find_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].status, gev_ai::client::ToolStatus::Succeeded);
    assert_eq!(results[1].status, gev_ai::client::ToolStatus::Failed);
    assert_eq!(results[2].status, gev_ai::client::ToolStatus::Succeeded);
    assert!(results[0].bounded_text.contains("ok:echo ok-one"));
    assert!(results[1].bounded_text.contains("exited 7"));
    assert!(results[2].bounded_text.contains("ok:echo ok-three"));
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
}

#[test]
fn parallel_over_limit_batches_queue_and_complete_before_one_redispatch() {
    use std::sync::Condvar;
    for (limit, count) in [(10usize, 12usize), (32usize, 32usize)] {
        let tmp = TempDir::new(&format!("nt6-limit-{limit}-{count}"));
        let commands: Vec<String> = (0..count).map(|n| format!("echo n{n}")).collect();
        let stub = start_stub(vec![batch_reply(&commands), reply_one("done")]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_parallel_shell_calls = limit;
        let barrier = Arc::new((
            Mutex::new((0usize, 0usize)),
            Condvar::new(),
        ));
        let closure_barrier = barrier.clone();
        let executor = ProbeExecutor::new(move |req, _control| {
            let (lock, cv) = &*closure_barrier;
            let mut state = lock_unpoisoned(lock);
            state.0 += 1;
            state.1 = state.1.max(state.0);
            cv.notify_all();
            let deadline = Instant::now() + Duration::from_secs(3);
            while state.1 < limit {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return text_result(req.execution_id, ExecOutcome::Uncertain("parallel peak not reached".into()), "");
                }
                let (guard, _) = cv.wait_timeout(state, left).unwrap();
                state = guard;
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(3));
            {
                let mut state = lock_unpoisoned(lock);
                state.0 -= 1;
                cv.notify_all();
            }
            text_result(req.execution_id, ExecOutcome::Exited(0), &format!("ok:{}", req.command))
        });
        let logger = make_logger(&tmp);
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            Some(logger.clone()),
            Some(executor.clone()),
        );
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert!(outcomes.iter().any(|o| matches!(
            o,
            Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
        )), "{outcomes:?}");
        assert_eq!(executor.calls(), count, "limit {limit}: all queued calls executed");
        assert_eq!(executor.max_active(), limit, "limit {limit}: peak concurrency");
        assert_eq!(
            lock_unpoisoned(&stub.bodies).len(),
            2,
            "limit {limit}: no redispatch before the whole batch drained"
        );
        let results = session
            .history()
            .iter()
            .find_map(|message| match message {
                gev_ai::client::Message::ToolResults(results) => Some(results.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(results.len(), count);
        for (index, result) in results.iter().enumerate() {
            assert!(result.bounded_text.contains(&format!("ok:echo n{index}")), "{index}: {}", result.bounded_text);
        }
        let rows = events(&logger);
        assert_eq!(events_of(&rows, "execution_start").len(), count);
        assert_eq!(events_of(&rows, "execution_end").len(), count);
        let invocations = events_of(&rows, "native_invocation");
        let starts = events_of(&rows, "execution_start");
        let start_ids: Vec<_> = starts.iter().map(|row| row["invocation_id"].clone()).collect();
        let expected_ids: Vec<_> = invocations.iter().map(|row| row["invocation_id"].clone()).collect();
        assert_eq!(start_ids, expected_ids, "admission order at limit {limit}");
    }
}

#[test]
fn parallel_limit_one_runs_each_call_strictly_sequentially() {
    let tmp = TempDir::new("nt6-limit-one");
    let commands: Vec<String> = vec!["echo a".into(), "echo b".into(), "echo c".into()];
    let stub = start_stub(vec![batch_reply(&commands), reply_one("done")]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_parallel_shell_calls = 1;
    let executor = ProbeExecutor::new(|req, _control| {
        std::thread::sleep(Duration::from_millis(5));
        text_result(req.execution_id, ExecOutcome::Exited(0), &format!("ok:{}", req.command))
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(executor.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    assert_eq!(executor.calls(), 3);
    assert_eq!(executor.max_active(), 1, "limit 1 never overlaps calls");
    let results = session
        .history()
        .iter()
        .find_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results.clone()),
            _ => None,
        })
        .unwrap();
    for (index, command) in ["echo a", "echo b", "echo c"].iter().enumerate() {
        assert!(results[index].bounded_text.contains(&format!("ok:{command}")));
    }
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
}

#[test]
fn parallel_cancel_running_and_queued_terminates_under_custody() {
    let tmp = TempDir::new("nt6-cancel-running");
    let commands: Vec<String> = vec!["echo one".into(), "echo two".into(), "echo three".into()];
    let stub = start_stub(vec![batch_reply(&commands)]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_parallel_shell_calls = 2;
    let logger = make_logger(&tmp);
    let executor = ProbeExecutor::new(|req, control| {
        while !control.is_cancelled() {
            std::thread::sleep(Duration::from_millis(2));
        }
        text_result(req.execution_id, ExecOutcome::Cancelled, "cancelled")
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(executor.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = drive_until(&mut session, |batch| {
        batch.iter().any(|o| matches!(o, Outcome::AnswerCompleted { .. }))
    });
    wait_until("two siblings running", Duration::from_secs(5), || executor.calls() == 2);
    let _ = session.cancel();
    wait_hold_cleared(&mut session);
    wait_until("both execution_end records", Duration::from_secs(5), || {
        events_of(&events(&logger), "execution_end").len() == 2
    });
    assert_eq!(executor.calls(), 2, "queued third call never started");
    assert_eq!(executor.max_active(), 2);
    assert!(session.history().is_empty());
    let rows = events(&logger);
    let results = events_of(&rows, "native_result");
    assert_eq!(results.len(), 3);
    assert!(results.iter().all(|row| row["status"] == "cancelled"), "{results:?}");
    let starts = events_of(&rows, "execution_start");
    let ends = events_of(&rows, "execution_end");
    assert_eq!(starts.len(), 2);
    assert_eq!(ends.len(), 2);
    assert!(ends.iter().all(|row| row["outcome"] == "cancelled"));
}

#[test]
fn parallel_cancel_admitted_not_launched_never_calls_executor() {
    let tmp = TempDir::new("nt6-cancel-admitted");
    let stub = start_stub(vec![batch_reply(&["echo one".to_string()])]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock.clone()),
    );
    let release = gate_worker(&mut session);
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let (_, id, _) = wait_dispatch(&mut session);
    let _ = session.cancel();
    release.send(()).unwrap();
    wait_hold_cleared(&mut session);
    wait_until("admitted start/end", Duration::from_secs(5), || {
        events_of(&events(&logger), "execution_end").len() == 1
    });
    assert_eq!(mock.calls(), 0);
    assert!(!session.cancel_execution(id));
    let rows = events(&logger);
    assert_eq!(events_of(&rows, "execution_start").len(), 1);
    let ends = events_of(&rows, "execution_end");
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0]["outcome"], "cancelled");
    let results = events_of(&rows, "native_result");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["status"], "cancelled");
}

#[test]
fn parallel_cancel_finished_but_unsettled_keeps_one_result_and_proves_termination() {
    let tmp = TempDir::new("nt6-cancel-unsettled");
    let stub = start_stub(vec![batch_reply(&["echo one".to_string()])]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock.clone()),
    );
    let (sent, wait) = std::sync::mpsc::channel();
    let (release, gate) = std::sync::mpsc::channel();
    session.gate_worker_return(sent, gate);
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = drive_until(&mut session, |batch| {
        batch.iter().any(|o| matches!(o, Outcome::AnswerCompleted { .. }))
    });
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(mock.calls(), 1);
    let _ = session.cancel();
    release.send(()).unwrap();
    wait_hold_cleared(&mut session);
    wait_until("finished execution_end", Duration::from_secs(5), || {
        events_of(&events(&logger), "execution_end").len() == 1
    });
    assert!(session.history().is_empty());
    let rows = events(&logger);
    let results = events_of(&rows, "native_result");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["status"], "cancelled");
    assert_eq!(events_of(&rows, "execution_start").len(), 1);
    assert_eq!(events_of(&rows, "execution_end").len(), 1);
}

#[test]
fn parallel_cancel_completed_but_uncommitted_keeps_single_result_per_call() {
    let tmp = TempDir::new("nt6-cancel-completed");
    let commands: Vec<String> = vec!["echo fast".into(), "echo slow".into()];
    let stub = start_stub(vec![batch_reply(&commands)]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let executor = ProbeExecutor::new(|req, control| {
        if req.command.contains("fast") {
            text_result(req.execution_id, ExecOutcome::Exited(0), "fast done")
        } else {
            while !control.is_cancelled() {
                std::thread::sleep(Duration::from_millis(2));
            }
            text_result(req.execution_id, ExecOutcome::Cancelled, "cancelled")
        }
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(executor.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = drive_until(&mut session, |batch| {
        batch.iter().any(|outcome| matches!(outcome, Outcome::ExecutionCompleted { .. }))
    });
    assert_eq!(executor.calls(), 2);
    assert_eq!(session.history().len(), 1, "exchange not committed yet");
    let _ = session.cancel();
    wait_hold_cleared(&mut session);
    wait_until("second execution_end", Duration::from_secs(5), || {
        events_of(&events(&logger), "execution_end").len() == 2
    });
    assert!(session.history().is_empty());
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1, "cancelled exchange never redispatched");
    let rows = events(&logger);
    let results = events_of(&rows, "native_result");
    assert_eq!(results.len(), 2);
    let mut statuses: Vec<_> = results.iter().map(|row| row["status"].as_str().unwrap().to_string()).collect();
    statuses.sort();
    assert_eq!(statuses, vec!["cancelled".to_string(), "succeeded".to_string()]);
    assert_eq!(events_of(&rows, "execution_start").len(), 2);
    assert_eq!(events_of(&rows, "execution_end").len(), 2);
}

struct CapacityExecutor {
    initial_ready: bool,
    admission_checks: AtomicUsize,
    released: AtomicBool,
    calls: AtomicUsize,
}

impl CapacityExecutor {
    fn new(initial_ready: bool) -> Arc<Self> {
        Arc::new(Self {
            initial_ready,
            admission_checks: AtomicUsize::new(0),
            released: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
        })
    }
}

impl ShellExecutor for CapacityExecutor {
    fn custody_status(&self, _id: gev_ai::exec::CustodyId) -> Option<gev_ai::exec::CustodyReport> {
        None
    }

    fn outstanding_custody(&self) -> Vec<gev_ai::exec::CustodyReport> {
        Vec::new()
    }

    fn shutdown(&self, _deadline: Duration) -> gev_ai::exec::ShutdownOutcome {
        gev_ai::exec::ShutdownOutcome::Drained
    }

    fn abandon_custody(&self, _id: gev_ai::exec::CustodyId) -> Option<gev_ai::exec::CustodyReport> {
        None
    }

    fn admission_status(&self) -> gev_ai::exec::AdmissionStatus {
        if self.released.load(Ordering::SeqCst) {
            return gev_ai::exec::AdmissionStatus::Ready;
        }
        if self.initial_ready {
            if self.admission_checks.fetch_add(1, Ordering::SeqCst) == 0 {
                return gev_ai::exec::AdmissionStatus::Ready;
            }
        }
        gev_ai::exec::AdmissionStatus::CapacityFull
    }

    fn execute(
        &self,
        req: PreparedExecRequest,
        _control: ExecControl,
        _sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        self.calls.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(20));
        self.released.store(true, Ordering::SeqCst);
        text_result(req.execution_id, ExecOutcome::Exited(0), &format!("ok:{}", req.command))
    }
}

#[test]
fn parallel_full_registry_queues_while_batch_runs_and_errors_when_idle() {
    // While a sibling is running, a full registry queues the queued call
    // until capacity returns; no refusal occurs.
    {
        let tmp = TempDir::new("nt6-capacity-queue");
        let commands: Vec<String> = vec!["echo first".into(), "echo second".into()];
        let stub = start_stub(vec![batch_reply(&commands), reply_one("done")]);
        let cfg = config(&tmp, &stub.base_url, true);
        let executor = CapacityExecutor::new(true);
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            None,
            Some(executor.clone()),
        );
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(executor.calls.load(Ordering::SeqCst), 2);
        assert!(!outcomes.iter().any(|o| matches!(o, Outcome::ExecutionRefused { .. })));
        assert!(outcomes.iter().any(|o| matches!(
            o,
            Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
        )));
        assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
    }
    // When the batch has nothing running and the registry has no slot, the
    // call returns an error result instead of waiting.
    {
        let tmp = TempDir::new("nt6-capacity-idle");
        let commands: Vec<String> = vec!["echo first".into(), "echo second".into()];
        let stub = start_stub(vec![batch_reply(&commands), reply_one("done")]);
        let cfg = config(&tmp, &stub.base_url, true);
        let executor = CapacityExecutor::new(false);
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            None,
            Some(executor.clone()),
        );
        let started = Instant::now();
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert!(started.elapsed() < Duration::from_secs(3), "no hang waiting on full registry");
        assert_eq!(executor.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            outcomes.iter().filter(|o| matches!(o, Outcome::ExecutionRefused { .. })).count(),
            2
        );
        assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
        let follow: serde_json::Value =
            serde_json::from_slice(&lock_unpoisoned(&stub.bodies)[1]).unwrap();
        let tools: Vec<_> = follow["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "tool")
            .collect();
        assert_eq!(tools.len(), 2);
        assert!(tools.iter().all(|tool| tool["content"].as_str().unwrap().contains("execution refused")));
        assert!(tools.iter().all(|tool| tool["content"].as_str().unwrap().contains("capacity")));
    }
}

#[cfg(any(unix, windows))]
fn assert_real_platform_batch(session: &mut Session, cfg: &AiConfig, stub: &Stub) {
    assert_eq!(send(session, cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(session);
    assert_eq!(
        outcomes.iter().filter(|o| matches!(o, Outcome::ExecutionCompleted { .. })).count(),
        2,
        "{outcomes:?}"
    );
    assert!(!outcomes.iter().any(|o| matches!(o, Outcome::ExecutionRefused { .. })));
    let results = session
        .history()
        .iter()
        .find_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(results.len(), 2);
    assert!(results[0].bounded_text.contains("one"), "{}", results[0].bounded_text);
    assert!(results[1].bounded_text.contains("two"), "{}", results[1].bounded_text);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
    wait_until("real executor custody settled", Duration::from_secs(5), || {
        let _ = session.poll();
        session.execution_hold().is_none() && session.custody_status().is_none()
    });
}

#[cfg(any(unix, windows))]
#[test]
fn real_platform_executor_runs_batch_siblings_concurrently_and_settles_custody() {
    let tmp = TempDir::new("nt6-real-platform");
    #[cfg(unix)]
    let commands: Vec<String> = vec![
        "sleep 0.25; printf one".into(),
        "sleep 0.05; printf two".into(),
    ];
    #[cfg(windows)]
    let commands: Vec<String> = vec![
        "Start-Sleep -Milliseconds 250; Write-Output one".into(),
        "Start-Sleep -Milliseconds 50; Write-Output two".into(),
    ];
    let stub = start_stub(vec![batch_reply(&commands), reply_one("done")]);
    let cfg = config(&tmp, &stub.base_url, true);
    #[cfg(unix)]
    {
        use gev_ai::exec::unix_shell::{resolve_unix_shell, ShellSelection, UnixShellExecutor};
        let env = vec![(OsString::from("PATH"), OsString::from("/usr/bin:/bin"))];
        let shell = resolve_unix_shell(
            ShellSelection::Auto,
            &std::env::vars_os().collect::<Vec<_>>(),
        )
        .unwrap();
        let scope = ExecScope::new(tmp.0.path().to_path_buf(), shell, env);
        let executor: Arc<dyn ShellExecutor> = Arc::new(UnixShellExecutor::new());
        let mut session = shell_session(&cfg, scope, None, Some(executor));
        assert_real_platform_batch(&mut session, &cfg, &stub);
    }
    #[cfg(windows)]
    {
        use gev_ai::exec::windows_shell::{prepare_shell_and_env, ShellSelection};
        use gev_ai::exec::WindowsShellExecutor;
        let mut env = Vec::new();
        if let Some(path) = std::env::var_os("PATH") {
            env.push((OsString::from("Path"), path));
        }
        if let Some(root) = std::env::var_os("SystemRoot") {
            env.push((OsString::from("SystemRoot"), root));
        }
        let prepared = prepare_shell_and_env(ShellSelection::Explicit("pwsh"), &env, &[], &[])
            .expect("pwsh must be resolvable");
        let scope = ExecScope::new(tmp.0.path().to_path_buf(), prepared.shell, prepared.env);
        let executor: Arc<dyn ShellExecutor> = Arc::new(WindowsShellExecutor::new());
        let mut session = shell_session(&cfg, scope, None, Some(executor));
        assert_real_platform_batch(&mut session, &cfg, &stub);
    }
}
