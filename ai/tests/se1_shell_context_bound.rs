//! Context-bound trimming and oldest-result stubbing.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// ---- Step 3 verification additions ----

#[test]
fn native_context_bound_shortens_newest_batch_and_keeps_later_sends_available() {
    let tmp = TempDir::new("native-context-newest");
    let req = shell_json("echo big", None, None);
    let two = tool_reply(
        &[
            native_call(0, "call_one", &req),
            native_call(1, "call_two", &req),
        ],
        "",
        (10, 2),
    );
    let mut script = checkpoint_setup_replies();
    script.extend([
        two,
        reply_one("after trim"),
        reply_one("later send ok"),
    ]);
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.context_window = Some(1000);
    // This fixture pins the native context-bound ladder's shortening of the
    // newest batch, not intelligent tool-result trimming.
    cfg.intelligent_tool_result_trim = gev_ai::client::IntelligentToolResultTrim::Off;
    let logger = make_logger(&tmp);
    let mock = Arc::new(MockExecutor::new());
    for _ in 0..2 {
        mock.script_result_with(
            ExecOutcome::Exited(0),
            big_excerpt(),
            CleanupStatus::Complete,
            0,
        );
    }
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock.clone()),
    );
    drive_checkpoint_setup(&mut session, &cfg);
    let question = "q".repeat(8 * 1024 * 1024 - 20 * 1024);
    assert!(matches!(send(&mut session, &cfg, &question), SendOutcome::CapWarning { .. }));
    assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
    let outcomes = wait_turn_end_within(&mut session, Duration::from_secs(60));
    assert!(
        outcomes.iter().any(|outcome| matches!(outcome,
            Outcome::Notice(text) if text.contains("context trimmed")
                && text.contains("shortened 2 newest-batch results")
        )),
        "{outcomes:?}"
    );
    assert_eq!(mock.calls(), 2);
    let requests = lock_unpoisoned(&stub.bodies);
    assert_eq!(requests.len(), 7, "five setup rounds plus the trimmed follow-up");
    assert!(requests[5].len() <= 8 * 1024 * 1024);
    assert!(requests[6].len() <= 8 * 1024 * 1024);
    let follow: serde_json::Value = serde_json::from_slice(&requests[6]).unwrap();
    let tools: Vec<&str> = follow["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert_eq!(tools.len(), 2, "one result remains for every call");
    assert!(tools.iter().all(|text| text.ends_with("[output shortened]")), "{tools:?}");
    for text in &tools {
        assert!(text.len() < 50 * 1024, "newest results shortened: {}", text.len());
    }
    drop(requests);

    // The complete untrimmed exchange stays in canonical history and the log.
    let history_results: Vec<_> = session
        .history()
        .iter()
        .filter_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results),
            _ => None,
        })
        .collect();
    assert_eq!(history_results.len(), 1);
    assert_eq!(history_results[0].len(), 2);
    assert!(history_results[0]
        .iter()
        .all(|result| result.bounded_text.len() > 32 * 1024));
    let evs = events(&logger);
    assert_eq!(events_of(&evs, "native_result").len(), 2);
    assert_eq!(events_of(&evs, "request_start").len(), 7);
    assert!(!all_logger_text(&logger).is_empty());

    // Later sends trim again instead of hitting a reset block.
    assert!(matches!(send(&mut session, &cfg, "small again"), SendOutcome::CapWarning { .. }));
    assert_eq!(send(&mut session, &cfg, "small again"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end_within(&mut session, Duration::from_secs(60));
    assert!(outcomes.iter().any(|outcome| matches!(outcome,
        Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
    )));
    let requests = lock_unpoisoned(&stub.bodies);
    assert_eq!(requests.len(), 8);
    assert!(requests[7].len() <= 8 * 1024 * 1024);
}

#[test]
fn native_context_bound_replaces_old_tool_results_with_saved_path() {
    let tmp = TempDir::new("native-context-old-result");
    let first_args = shell_json("echo first", None, None);
    let second_args = shell_json("echo second", None, None);
    let mut script = checkpoint_setup_replies();
    script.extend([
        tool_reply(&[native_call(0, "call_first", &first_args)], "", (10, 2)),
        tool_reply(&[native_call(0, "call_second", &second_args)], "", (10, 2)),
        reply_one("done"),
        reply_one("turn two done"),
    ]);
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.context_window = Some(1000);
    cfg.max_inline_output_bytes = 64 * 1024;
    cfg.max_inline_output_lines = 10000;
    let logger = make_logger(&tmp);
    let text = file_lines(8000);
    let exec = CollectorExecutor::new_many(vec![
        output_script(ExecOutcome::Exited(0), &[&text]),
        output_script(ExecOutcome::Exited(0), &["ok"]),
    ]);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(exec),
    );
    drive_checkpoint_setup(&mut session, &cfg);
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let result_messages: Vec<_> = session
        .history()
        .iter()
        .filter_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(result_messages.len(), 2);
    let first = &result_messages[0][0];
    let first_path = first
        .artifact
        .as_ref()
        .expect("first result artifact reference")
        .path
        .clone();
    assert!(first_path.exists(), "saved artifact exists before trimming");
    let original_first_text = first.bounded_text.clone();
    assert!(original_first_text.len() > 2048, "{}", original_first_text.len());
    let second_call_id = result_messages[1][0].provider_call_id.clone();
    let second_text = result_messages[1][0].bounded_text.clone();

    let question = "q".repeat(8 * 1024 * 1024 - original_first_text.len());
    assert!(matches!(send(&mut session, &cfg, &question), SendOutcome::CapWarning { .. }));
    assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(
        outcomes.iter().any(|outcome| matches!(outcome,
            Outcome::Notice(text) if text.contains("context trimmed")
                && text.contains("replaced 1 oldest tool result with output removed")
        )),
        "{outcomes:?}"
    );
    let requests = lock_unpoisoned(&stub.bodies);
    assert_eq!(requests.len(), 9);
    assert!(requests[8].len() <= 8 * 1024 * 1024);
    let body: serde_json::Value = serde_json::from_slice(&requests[8]).unwrap();
    let messages = body["messages"].as_array().unwrap();
    let first_tool = messages
        .iter()
        .find(|message| {
            message["role"] == "tool"
                && message["tool_call_id"] == first.provider_call_id.as_str()
        })
        .expect("old first tool result remains");
    let first_content = first_tool["content"].as_str().unwrap();
    assert!(first_content.contains("output removed"), "{first_content}");
    assert!(
        first_content.contains(&first_path.to_string_lossy().to_string()),
        "{first_content}"
    );
    let second_tool = messages
        .iter()
        .find(|message| {
            message["role"] == "tool" && message["tool_call_id"] == second_call_id.as_str()
        })
        .expect("newest batch tool result remains");
    assert_eq!(second_tool["content"].as_str().unwrap(), second_text);
    let summaries = turn_summaries(&outcomes);
    assert_eq!(summaries.len(), 1, "{outcomes:?}");
    assert_eq!(summaries[0].trim_count, 1, "{summaries:?}");
    assert_eq!(
        summaries[0].trim_bytes,
        (original_first_text.len() - first_content.len()) as u64,
        "trim bytes match the content actually dropped"
    );
    drop(requests);

    // Trimming is outbound-only: canonical history and the research log retain
    // the untrimmed result.
    let after: Vec<_> = session
        .history()
        .iter()
        .filter_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(after[0][0].bounded_text, original_first_text);
    assert!(!after[0][0].bounded_text.contains("output removed"));
    let evs = events(&logger);
    assert_eq!(events_of(&evs, "native_result").len(), 2);
    assert_eq!(events_of(&evs, "request_start").len(), 9);
}

#[test]
fn native_context_bound_drops_oldest_complete_exchanges_on_send() {
    let tmp = TempDir::new("native-context-drop");
    // Assistant answer text is capped at 1 MiB per response; nine ~1 MB
    // answers push the tenth request over 8 MiB while user messages stay
    // pinned and the oldest assistant exchange becomes droppable.
    let chunk = "x".repeat(250_000);
    let script: Vec<String> = (1..=10)
        .map(|round| {
            if round <= 9 {
                let marker = format!("A{round}-MARKER");
                let body = format!("{marker}{}", &chunk[marker.len()..]);
                let parts = [body.as_str(), chunk.as_str(), chunk.as_str(), chunk.as_str()];
                reply(&parts, (10, 2))
            } else {
                reply_one("answer ten")
            }
        })
        .collect();
    let stub = start_stub(script);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(mock));
    for round in 1..=10 {
        let question = format!("Q{round}-MARKER");
        let outcome = send(&mut session, &cfg, &question);
        if matches!(outcome, SendOutcome::CapWarning { .. }) {
            assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        } else {
            assert_eq!(outcome, SendOutcome::Dispatched);
        }
        let outcomes = wait_turn_end(&mut session);
        if round == 10 {
            assert!(
                outcomes.iter().any(|outcome| matches!(outcome,
                    Outcome::Notice(text) if text.contains("context trimmed")
                        && text.contains("dropped ")
                        && text.contains("oldest complete exchange")
                )),
                "{outcomes:?}"
            );
        }
    }
    let requests = lock_unpoisoned(&stub.bodies);
    assert_eq!(requests.len(), 10);
    assert!(requests[9].len() <= 8 * 1024 * 1024);
    let body = String::from_utf8_lossy(&requests[9]);
    for round in 1..=10 {
        assert!(
            body.contains(&format!("Q{round}-MARKER")),
            "pinned user message {round} is never dropped"
        );
    }
    assert!(!body.contains("A1-MARKER"), "oldest assistant exchange dropped");
    assert!(body.contains("A2-MARKER"), "newer assistant exchange remains");
    assert_eq!(session.history().len(), 20, "canonical history remains intact");
    assert!(session.history()[0].content().starts_with("Q1-MARKER"));
    assert!(session.history()[1].content().starts_with("A1-MARKER"));
}

#[test]
fn native_context_bound_refusal_does_not_block_later_sends() {
    let tmp = TempDir::new("native-context-refusal");
    let stub = start_stub(vec![reply_one("old answer"), reply_one("later answer")]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(mock));
    assert_eq!(send(&mut session, &cfg, "old question"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let huge = "H".repeat(8 * 1024 * 1024 + 1);
    assert!(matches!(send(&mut session, &cfg, &huge), SendOutcome::CapWarning { .. }));
    assert_eq!(send(&mut session, &cfg, &huge), SendOutcome::Refused(Refusal::ContextTooLarge));
    assert_eq!(session.history().len(), 2, "refused send leaves history unchanged");
    assert_eq!(send(&mut session, &cfg, "later question"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(outcome,
        Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
    )));
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
}

// ---- CM Part 2 F1 regression: the first-segment pin attaches at close ----
//
// Before segment 1 closes there is no pinned range, so the byte ladder
// treats tool results exactly as it did before context management: the
// oldest result is stubbed and the send dispatches. Two variants: no
// declared window (no segment ever closes) and a declared window whose
// 7% activation is never crossed.

fn old_result_stub_scenario(name: &str, window: Option<u64>) {
    let tmp = TempDir::new(name);
    let first_args = shell_json("echo first", None, None);
    let second_args = shell_json("echo second", None, None);
    let script = vec![
        tool_reply(&[native_call(0, "call_first", &first_args)], "", (10, 2)),
        tool_reply(&[native_call(0, "call_second", &second_args)], "", (10, 2)),
        reply_one("done"),
        reply_one("turn two done"),
    ];
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.context_window = window;
    cfg.max_inline_output_bytes = 64 * 1024;
    cfg.max_inline_output_lines = 10000;
    let logger = make_logger(&tmp);
    let text = file_lines(8000);
    let exec = CollectorExecutor::new_many(vec![
        output_script(ExecOutcome::Exited(0), &[&text]),
        output_script(ExecOutcome::Exited(0), &["ok"]),
    ]);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(exec),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let result_messages: Vec<_> = session
        .history()
        .iter()
        .filter_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(result_messages.len(), 2);
    let first = &result_messages[0][0];
    let first_path = first
        .artifact
        .as_ref()
        .expect("first result artifact reference")
        .path
        .clone();
    assert!(first_path.exists(), "saved artifact exists before trimming");
    let original_first_text = first.bounded_text.clone();
    assert!(original_first_text.len() > 2048, "{}", original_first_text.len());
    let second_call_id = result_messages[1][0].provider_call_id.clone();
    let second_text = result_messages[1][0].bounded_text.clone();

    let question = "q".repeat(8 * 1024 * 1024 - original_first_text.len());
    assert!(matches!(send(&mut session, &cfg, &question), SendOutcome::CapWarning { .. }));
    assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(
        outcomes.iter().any(|outcome| matches!(outcome,
            Outcome::Notice(text) if text.contains("context trimmed")
                && text.contains("replaced 1 oldest tool result with output removed")
        )),
        "{outcomes:?}"
    );
    let requests = lock_unpoisoned(&stub.bodies);
    assert_eq!(requests.len(), 4);
    assert!(requests[3].len() <= 8 * 1024 * 1024);
    let body: serde_json::Value = serde_json::from_slice(&requests[3]).unwrap();
    let messages = body["messages"].as_array().unwrap();
    let first_tool = messages
        .iter()
        .find(|message| {
            message["role"] == "tool"
                && message["tool_call_id"] == first.provider_call_id.as_str()
        })
        .expect("old first tool result remains");
    let first_content = first_tool["content"].as_str().unwrap();
    assert!(first_content.contains("output removed"), "{first_content}");
    assert!(
        first_content.contains(&first_path.to_string_lossy().to_string()),
        "{first_content}"
    );
    let second_tool = messages
        .iter()
        .find(|message| {
            message["role"] == "tool" && message["tool_call_id"] == second_call_id.as_str()
        })
        .expect("newest batch tool result remains");
    assert_eq!(second_tool["content"].as_str().unwrap(), second_text);
    let summaries = turn_summaries(&outcomes);
    assert_eq!(summaries.len(), 1, "{outcomes:?}");
    assert_eq!(summaries[0].trim_count, 1, "{summaries:?}");
    assert_eq!(
        summaries[0].trim_bytes,
        (original_first_text.len() - first_content.len()) as u64,
        "trim bytes match the content actually dropped"
    );
    drop(requests);

    // Trimming is outbound-only: canonical history retains the full result.
    let after: Vec<_> = session
        .history()
        .iter()
        .filter_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(after[0][0].bounded_text, original_first_text);
    let evs = events(&logger);
    assert_eq!(events_of(&evs, "native_result").len(), 2);
    assert_eq!(events_of(&evs, "request_start").len(), 4);
}

#[test]
fn native_context_bound_stubs_oldest_result_with_no_window_before_any_segment() {
    old_result_stub_scenario("native-context-old-result-no-window", None);
}

#[test]
fn native_context_bound_stubs_oldest_result_with_unactivated_window() {
    old_result_stub_scenario(
        "native-context-old-result-unactivated",
        Some(1_000_000),
    );
}
