//! Live dispatch listing, execution output events, and batch result trimming.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// ---- NT6 Part 3: remaining surfaces ----

#[test]
fn nt6_part3_live_dispatches_lists_each_running_batch_command() {
    use std::sync::Condvar;
    let tmp = TempDir::new("nt6-p3-live-dispatches");
    let commands: Vec<String> = (0..3).map(|i| format!("echo live-{i}")).collect();
    let stub = start_stub(vec![batch_reply(&commands), reply_one("final")]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_parallel_shell_calls = 3;
    let barrier = Arc::new((Mutex::new(0usize), Condvar::new()));
    let closure_barrier = barrier.clone();
    let executor = ProbeExecutor::new(move |req, _control| {
        let (lock, cv) = &*closure_barrier;
        let mut arrived = lock_unpoisoned(lock);
        *arrived += 1;
        cv.notify_all();
        while *arrived < 3 {
            let (next, timeout) = cv.wait_timeout(arrived, Duration::from_secs(5)).unwrap();
            arrived = next;
            assert!(!timeout.timed_out(), "all three siblings overlap");
        }
        drop(arrived);
        let text = format!("ran {}", req.command);
        let mut result = ExecResult::new(req.execution_id, ExecOutcome::Exited(0));
        result.output = gev_ai::exec::collect_for_request(req, &[text.as_bytes()]);
        result
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(executor.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = wait_dispatch(&mut session);
    let live = session.live_dispatches();
    let listed: Vec<&str> = live.iter().map(|d| d.command.text.as_str()).collect();
    let expected: Vec<&str> = commands.iter().map(String::as_str).collect();
    assert_eq!(listed, expected, "preview lists every running command in the batch");
    assert_eq!(
        live.iter()
            .map(|d| d.execution_id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        3,
        "each running command keeps its execution identity: {live:?}"
    );
    assert_eq!(
        session.live_dispatch().map(|d| d.command.text),
        Some(commands[0].clone()),
        "singular accessor remains the first live dispatch"
    );
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(executor.calls(), 3, "{outcomes:?}");
    assert!(session.live_dispatches().is_empty());
}

#[test]
fn nt6_part3_execution_output_events_carry_execution_identity() {
    let tmp = TempDir::new("nt6-p3-output-events");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo progress", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.script_progress(OutputSnapshot {
        text: "partial output".to_string(),
        observed_bytes: 14,
        observed_lines: 1,
        truncated: false,
    });
    mock.script_result_with(
        ExecOutcome::Exited(0),
        text_result(ExecutionId(0), ExecOutcome::Exited(0), "partial output done").output,
        CleanupStatus::Complete,
        0,
    );
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let completed_id = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ExecutionCompleted { execution_id, .. } => Some(*execution_id),
            _ => None,
        })
        .expect("execution completed");
    assert!(
        outcomes.iter().any(|o| matches!(
            o,
            Outcome::ExecutionOutput { execution_id, snapshot }
                if *execution_id == completed_id && snapshot.text == "partial output"
        )),
        "live progress carries the execution id: {outcomes:?}"
    );
}

fn large_output_excerpt(prefix: &str, bytes: usize) -> gev_ai::exec::OutputExcerpt {
    let mut text = String::with_capacity(bytes);
    text.push_str(prefix);
    while text.len() < bytes {
        text.push('x');
    }
    let len = text.len();
    gev_ai::exec::OutputExcerpt {
        text,
        raw_bytes_observed: len,
        sanitised_bytes_produced: len,
        retained_bytes: len,
        omitted_bytes: 0,
        sanitised_lines_produced: 1,
        retained_lines: 1,
        omitted_lines: 0,
        capture: gev_ai::exec::CaptureStatus::Complete,
    }
}

#[test]
fn nt6_part3_trimming_preserves_every_batch_result_entry() {
    let tmp = TempDir::new("nt6-p3-trim-batch");
    let old_ids: Vec<String> = (0..4).map(|i| format!("old_call_{i}")).collect();
    let new_ids: Vec<String> = (0..2).map(|i| format!("new_call_{i}")).collect();
    let old_calls: Vec<_> = old_ids
        .iter()
        .enumerate()
        .map(|(index, id)| native_call(index, id, &shell_json(&format!("echo old{index}"), None, None)))
        .collect();
    let new_calls: Vec<_> = new_ids
        .iter()
        .enumerate()
        .map(|(index, id)| native_call(index, id, &shell_json(&format!("echo new{index}"), None, None)))
        .collect();
    let mut script = checkpoint_setup_replies();
    script.extend([
        tool_reply(&old_calls, "", (10, 2)),
        tool_reply(&new_calls, "", (10, 2)),
        reply_one("done"),
    ]);
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.context_window = Some(1000);
    cfg.max_inline_output_bytes = 1024 * 1024;
    cfg.max_inline_output_lines = 100_000;
    cfg.max_parallel_shell_calls = 10;
    let mock = Arc::new(MockExecutor::new());
    for i in 0..4 {
        mock.script_result_with(
            ExecOutcome::Exited(0),
            large_output_excerpt(&format!("old-output-{i}:"), 480_000),
            CleanupStatus::Complete,
            0,
        );
    }
    for i in 0..2 {
        mock.script_result_with(
            ExecOutcome::Exited(0),
            large_output_excerpt(&format!("new-output-{i}:"), 600_000),
            CleanupStatus::Complete,
            0,
        );
    }
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock.clone()),
    );
    drive_checkpoint_setup(&mut session, &cfg);
    let question = format!("Q{}", "q".repeat(5_400_000));
    assert!(matches!(send(&mut session, &cfg, &question), SendOutcome::CapWarning { .. }));
    assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(
        outcomes.iter().any(|o| matches!(
            o,
            Outcome::Notice(text) if text.contains("context trimmed")
        )),
        "{outcomes:?}"
    );
    assert_eq!(mock.calls(), 6, "all batch commands ran");
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 8, "five setup rounds, two batch replies and one final answer");
    for body in bodies.iter() {
        assert!(body.len() <= 8 * 1024 * 1024, "request exceeded bound: {}", body.len());
    }
    let trimmed: serde_json::Value = serde_json::from_slice(&bodies[7]).unwrap();
    let messages = trimmed["messages"].as_array().unwrap();
    let mut assistant_calls: Vec<(Vec<String>, bool)> = Vec::new();
    let mut tool_results: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for message in messages {
        if message["role"] == "assistant" {
            if let Some(calls) = message["tool_calls"].as_array() {
                if !calls.is_empty() {
                    let ids: Vec<String> = calls
                        .iter()
                        .map(|call| call["id"].as_str().unwrap().to_string())
                        .collect();
                    assistant_calls.push((ids, calls.len() > 1));
                }
            }
        } else if message["role"] == "tool" {
            let id = message["tool_call_id"].as_str().unwrap().to_string();
            let content = message["content"].as_str().unwrap_or_default().to_string();
            tool_results.entry(id).or_default().push(content);
        }
    }
    assert!(
        assistant_calls.iter().any(|(ids, multi)| *multi
            && ids.iter().all(|id| ids.iter().filter(|other| *other == id).count() == 1)
            && ids.iter().any(|id| id.starts_with("old_call_"))
            && ids.iter().all(|id| tool_results.contains_key(id))),
        "multi-call assistant message retained with every result entry: {assistant_calls:?} / {:?}",
        tool_results.keys().collect::<Vec<_>>()
    );
    for (ids, _) in &assistant_calls {
        for id in ids {
            assert_eq!(
                tool_results.get(id).map(Vec::len),
                Some(1),
                "assistant call {id} must keep exactly one result entry"
            );
        }
    }
    for ids in [&old_ids, &new_ids] {
        for id in ids {
            assert!(
                tool_results.contains_key(id)
                    || !assistant_calls.iter().any(|(calls, _)| calls.contains(id)),
                "no assistant message may survive after losing one of its result entries ({id})"
            );
        }
    }
    assert!(
        tool_results.values().flatten().any(|content| content.contains("output removed")),
        "older batch result contents are stubbed while keeping entries"
    );
    let new_survivor = new_ids.iter().all(|id| tool_results.contains_key(id));
    assert!(new_survivor, "newest batch keeps all result entries");
}
