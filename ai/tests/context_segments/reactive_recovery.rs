use gev_ai::ailog::AiLogger;
use gev_ai::client::{
    AiConfig, Capabilities,
};
use gev_ai::exec::mock::MockExecutor;
use gev_ai::exec::{
    CleanupStatus, ExecOutcome,
};
use gev_ai::session::{AnswerDisposition, Outcome, SendOutcome, Session};
use std::sync::Arc;
use crate::support::*;

fn setup_rounds_script(script: &mut Vec<String>) {
    for round in 1..=10 {
        let reply = match round {
            5 => "first segment\ncheckpoint\nFirst segment done. Next.".to_string(),
            10 => "second segment\ncheckpoint\nSecond segment done. Next.".to_string(),
            _ => format!("setup answer {round}"),
        };
        let usage = if round == 4 { 70 } else { 10 };
        script.push(reply_one_usage(&reply, usage));
    }
}

fn drive_setup_rounds(session: &mut Session, cfg: &AiConfig) {
    for round in 1..=10 {
        assert_eq!(
            send(session, cfg, &format!("setup question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(session);
        match round {
            5 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((1, 5, Some("First segment done. Next.".to_string())))
            ),
            10 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((6, 10, Some("Second segment done. Next.".to_string())))
            ),
            _ => assert_eq!(checkpoint_of(&outcomes), None, "round {round}"),
        }
    }
}

#[test]
fn reactive_recovery_on_opening_request_collapses_shortens_and_retries_once() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("recover-open");
    let mut script = Vec::new();
    setup_rounds_script(&mut script);
    script.push(tool_reply(
        &[native_call(0, "recovery_call", r#"{"command":"echo big"}"#)],
        "",
        (10, 2),
    ));
    script.push(reply_one_usage("tool turn final", 10));
    script.push(openai_length_reply());
    script.push(reply_one_usage("recovered opening answer", 10));
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.capabilities = Capabilities { shell: true };
    cfg.context_window = Some(1000);
    // Protection at the closed-segment count is ignored by reactive recovery.
    cfg.collapse_protect_recent_segments = 2;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mock = Arc::new(MockExecutor::new());
    let long_output = format!("{}TAIL-MARKER", "K".repeat(5000));
    mock.script_result_with(
        ExecOutcome::Exited(0),
        large_output(&long_output),
        CleanupStatus::Complete,
        0,
    );
    let mut session = shell_session(
        &tmp,
        &cfg,
        Some(logger.clone()),
        Some(mock.clone()),
    );
    drive_setup_rounds(&mut session, &cfg);

    assert_eq!(
        send(&mut session, &cfg, "tool question"),
        SendOutcome::Dispatched
    );
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )));
    assert_eq!(mock.calls(), 1, "the tool batch executed once");

    assert_eq!(
        send(&mut session, &cfg, "recovered question"),
        SendOutcome::Dispatched
    );
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )), "{outcomes:?}");
    let notices = notices_of(&outcomes);
    assert!(
        notices
            .iter()
            .any(|text| text.contains("rejected the request as too long")
                && text.contains("retried")),
        "{notices:?}"
    );
    let collapses = collapses_of(&outcomes);
    assert_eq!(
        collapses
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(1, 5), (6, 10)],
        "all eligible closed segments collapse during recovery"
    );
    assert_eq!(mock.calls(), 1, "the retry never re-runs the command");

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 14);
    let rejected = &bodies[12];
    let retried = &bodies[13];
    assert_ne!(rejected.len(), retried.len());
    let retried_text = outbound_text(retried);
    for collapse in &collapses {
        let file_text = std::fs::read_to_string(&collapse.2).unwrap();
        let header = file_text.lines().next().unwrap();
        assert!(retried_text.contains(header), "{header}");
    }
    assert!(retried_text.contains("recovered question"));
    for round in 1..=10 {
        assert!(
            retried_text.contains(&format!("setup question {round}")),
            "user message {round} intact"
        );
    }
    assert!(retried_text.contains("tool question"));
    assert!(retried_text.contains("[output shortened]"));
    assert!(!retried_text.contains(&long_output));
    let retried_json: serde_json::Value = serde_json::from_slice(retried).unwrap();
    let tool_messages: Vec<&str> = retried_json["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert_eq!(tool_messages.len(), 1, "one result per call");
    assert!(tool_messages[0].ends_with("[output shortened]"));
    assert!(
        tool_messages[0].len() <= 1024,
        "shortened tool output capped: {}",
        tool_messages[0].len()
    );
    drop(bodies);

    // Canonical history keeps the full untrimmed tool output.
    let history_results: Vec<_> = session
        .history()
        .iter()
        .filter_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results),
            _ => None,
        })
        .collect();
    assert_eq!(history_results.len(), 1);
    assert_eq!(history_results[0].len(), 1);
    assert!(history_results[0][0].bounded_text.ends_with(&long_output));
    assert!(history_results[0][0].bounded_text.contains(&"K".repeat(5000)));

    let collapsed_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert_eq!(collapsed_events.len(), 2, "{collapsed_events:?}");
    let recovery_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "context_recovery")
        .collect();
    assert_eq!(recovery_events.len(), 1, "{recovery_events:?}");
    let recovery = &recovery_events[0];
    assert_eq!(recovery["status"], 400);
    assert_eq!(recovery["segments_collapsed"], 2);
    assert!(recovery["bytes_shortened"].as_u64().unwrap() > 0);
    assert!(
        recovery["error"]
            .as_str()
            .unwrap()
            .contains("context_length_exceeded")
    );
}

#[test]
fn reactive_recovery_on_follow_up_does_not_rerun_batch_and_keeps_round_accounting() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("recover-follow-up");
    let mut script = Vec::new();
    setup_rounds_script(&mut script);
    script.push(tool_reply(
        &[native_call(0, "followup_call", r#"{"command":"echo followup"}"#)],
        "",
        (10, 2),
    ));
    script.push(openai_length_reply());
    script.push(reply_one_usage("recovered follow-up answer", 10));
    script.push(reply_one_usage("answer 13", 10));
    script.push(reply_one_usage("answer 14", 10));
    script.push(reply_one_usage(
        "segment three\ncheckpoint\nSegment three done. Next.",
        10,
    ));
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.capabilities = Capabilities { shell: true };
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mock = Arc::new(MockExecutor::new());
    let long_output = format!("{}FOLLOW-UP-TAIL", "L".repeat(5000));
    mock.script_result_with(
        ExecOutcome::Exited(0),
        large_output(&long_output),
        CleanupStatus::Complete,
        0,
    );
    let mut session = shell_session(
        &tmp,
        &cfg,
        Some(logger.clone()),
        Some(mock.clone()),
    );
    drive_setup_rounds(&mut session, &cfg);

    assert_eq!(
        send(&mut session, &cfg, "tool question"),
        SendOutcome::Dispatched
    );
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )), "{outcomes:?}");
    let notices = notices_of(&outcomes);
    assert!(
        notices
            .iter()
            .any(|text| text.contains("rejected the request as too long")
                && text.contains("retried")),
        "{notices:?}"
    );
    let collapses = collapses_of(&outcomes);
    assert_eq!(
        collapses
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(1, 5), (6, 10)]
    );
    assert_eq!(mock.calls(), 1, "batch command ran once, not again on retry");

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 13);
    let retried = &bodies[12];
    let retried_text = outbound_text(retried);
    assert!(retried_text.contains("[output shortened]"));
    assert!(!retried_text.contains(&long_output));
    assert!(retried_text.contains("tool question"));
    let retried_json: serde_json::Value = serde_json::from_slice(retried).unwrap();
    let tool_messages: Vec<&str> = retried_json["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert_eq!(tool_messages.len(), 1);
    assert!(tool_messages[0].ends_with("[output shortened]"));
    drop(bodies);

    for round in 13..=15 {
        assert_eq!(
            send(&mut session, &cfg, &format!("setup question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 15 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    11,
                    15,
                    Some("Segment three done. Next.".to_string())
                )),
                "failed follow-up attempt and retry count as one segment round"
            );
        } else {
            assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
        }
    }
    assert_eq!(session.history().len(), 30);
    let recovery_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "context_recovery")
        .collect();
    assert_eq!(recovery_events.len(), 1, "{recovery_events:?}");
    assert_eq!(recovery_events[0]["status"], 400);
    assert_eq!(recovery_events[0]["segments_collapsed"], 2);
    assert!(recovery_events[0]["bytes_shortened"].as_u64().unwrap() > 0);
}

#[test]
fn reactive_recovery_retry_failure_ends_turn_and_later_ask_works() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("recover-twice");
    let stub = start_stub(vec![
        openai_length_reply(),
        openai_length_reply(),
        reply_one_usage("next ask answer", 10),
    ]);
    let cfg = config(&tmp, &stub.base_url);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    assert_eq!(send(&mut session, &cfg, "first question"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(!outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )));
    let notices = notices_of(&outcomes);
    assert!(
        notices.iter().any(|text| text.contains("error —") && text.contains("context_length_exceeded")),
        "{notices:?}"
    );
    assert_eq!(
        lock_unpoisoned(&stub.bodies).len(),
        2,
        "only one retry per round"
    );
    let recovery_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "context_recovery")
        .collect();
    assert_eq!(recovery_events.len(), 1, "{recovery_events:?}");

    assert_eq!(send(&mut session, &cfg, "second question"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )));
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 3);
}

#[test]
fn non_length_errors_never_trigger_recovery_or_retry() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    for status in [401_u16, 429_u16] {
        let tmp = TempDir::new(&format!("non-length-{status}"));
        let stub = start_stub(vec![
            error_reply(status, "ordinary provider failure"),
            reply_one_usage("later answer", 10),
        ]);
        let cfg = config(&tmp, &stub.base_url);
        let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
        let mut session = Session::new();
        session.set_config(cfg.clone());
        session.attach_logger(logger.clone()).unwrap();

        assert_eq!(send(&mut session, &cfg, "first"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        let notices = notices_of(&outcomes);
        assert!(
            notices.iter().any(|text| text.contains("error —") && text.contains(&status.to_string())),
            "{status}: {notices:?}"
        );
        assert_eq!(
            lock_unpoisoned(&stub.bodies).len(),
            1,
            "status {status} did not retry"
        );
        assert!(events(&logger)
            .iter()
            .all(|row| row["kind"] != "context_recovery"));
        assert!(collapses_of(&outcomes).is_empty());

        assert_eq!(send(&mut session, &cfg, "second"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert!(outcomes.iter().any(|outcome| matches!(
            outcome,
            Outcome::AnswerCompleted {
                disposition: AnswerDisposition::Final,
                ..
            }
        )));
        assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
    }
}

#[test]
fn reactive_recovery_works_without_a_declared_window() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("recover-no-window");
    let stub = start_stub(vec![
        error_reply(413, "prompt is too long for this model"),
        reply_one_usage("no window recovered", 10),
    ]);
    let cfg = config(&tmp, &stub.base_url);
    assert_eq!(cfg.context_window, None);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    assert_eq!(send(&mut session, &cfg, "no window question"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )), "{outcomes:?}");
    assert!(notices_of(&outcomes)
        .iter()
        .any(|text| text.contains("rejected the request as too long")));
    assert!(collapses_of(&outcomes).is_empty());
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
    let recovery_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "context_recovery")
        .collect();
    assert_eq!(recovery_events.len(), 1, "{recovery_events:?}");
    assert_eq!(recovery_events[0]["status"], 413);
    assert_eq!(recovery_events[0]["segments_collapsed"], 0);
    assert_eq!(recovery_events[0]["bytes_shortened"], 0);
}

#[test]
fn declared_window_without_reported_usage_never_estimates_or_collapses() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("no-usage-collapse");
    let script: Vec<String> = (1..=12)
        .map(|round| reply_one_no_usage(&format!("no-usage answer {round}")))
        .collect();
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=12 {
        assert_eq!(
            send(&mut session, &cfg, &format!("no-usage question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        assert!(collapses_of(&outcomes).is_empty());
        assert_eq!(checkpoint_of(&outcomes), None);
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 12);
    assert!(bodies.iter().all(|body| !outbound_text(body).contains("collapsed rounds")));
    assert!(events(&logger)
        .iter()
        .all(|row| row["kind"] != "collapsed" && row["kind"] != "checkpoint"));
}

#[test]
fn first_segment_tool_results_stay_inline_when_first_segment_collapses() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-first-pins");
    let long_output = format!("PINNED-TOOL-TAIL{}", "P".repeat(5000));
    let mut script = Vec::new();
    script.push(tool_reply(
        &[native_call(0, "pin_call", r#"{"command":"echo pinned"}"#)],
        "",
        (10, 2),
    ));
    script.push(reply_one_usage("tool final", 10));
    script.push(reply_one_usage("answer 3", 10));
    script.push(reply_one_usage("answer 4", 70));
    script.push(reply_one_usage(
        "pin boundary\ncheckpoint\nFirst segment pinned. Next.",
        10,
    ));
    script.push(reply_one_usage("answer 6", 800));
    script.push(reply_one_usage("answer 7", 10));
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.capabilities = Capabilities { shell: true };
    cfg.context_window = Some(1000);
    // This fixture pins first-segment tool results when that segment collapses proactively.
    cfg.collapse_protect_recent_segments = 0;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mock = Arc::new(MockExecutor::new());
    mock.script_result_with(
        ExecOutcome::Exited(0),
        large_output(&long_output),
        CleanupStatus::Complete,
        0,
    );
    let mut session = shell_session(&tmp, &cfg, Some(logger.clone()), Some(mock.clone()));

    assert_eq!(
        send(&mut session, &cfg, "pin question 1"),
        SendOutcome::Dispatched
    );
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(checkpoint_of(&outcomes), None);
    for round in 2..=6 {
        assert_eq!(
            send(&mut session, &cfg, &format!("pin question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        match round {
            4 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((1, 5, Some("First segment pinned. Next.".to_string())))
            ),
            6 => assert_eq!(
                collapses_of(&outcomes)
                    .iter()
                    .map(|(first, last, _)| (*first, *last))
                    .collect::<Vec<_>>(),
                vec![(1, 5)]
            ),
            _ => assert_eq!(checkpoint_of(&outcomes), None, "round {round}"),
        }
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 7);
    let request7: serde_json::Value = serde_json::from_slice(&bodies[6]).unwrap();
    let messages = request7["messages"].as_array().unwrap();
    let user_contents: Vec<&str> = messages
        .iter()
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str())
        .collect();
    for round in 1..=6 {
        assert!(
            user_contents.contains(&format!("pin question {round}").as_str()),
            "user message {round} remains verbatim"
        );
    }
    assert!(user_contents
        .iter()
        .any(|content| content.starts_with("[rounds 1–5 · saved at ")));
    let tool_contents: Vec<&str> = messages
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert_eq!(tool_contents.len(), 1, "first-segment tool results stay inline");
    assert!(
        tool_contents[0].ends_with(&long_output),
        "pinned tool result is verbatim"
    );
    assert!(tool_contents[0].len() > long_output.len());
    assert!(!outbound_text(&bodies[6]).contains("tool final"));
    assert!(outbound_text(&bodies[6]).contains("answer 6"));
    drop(bodies);

    let history_results: Vec<_> = session
        .history()
        .iter()
        .filter_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results),
            _ => None,
        })
        .collect();
    assert_eq!(history_results.len(), 1);
    assert!(history_results[0][0].bounded_text.contains(&long_output));
    assert_eq!(mock.calls(), 1);
}

pub(crate) fn large_reply_usage(prefix: &str, prompt_tokens: u64) -> String {
    let chunk_size = 250_000;
    let chunk = "z".repeat(chunk_size);
    let first = format!(
        "{prefix}{}",
        "z".repeat(chunk_size.saturating_sub(prefix.len()))
    );
    let parts = [first.as_str(), chunk.as_str(), chunk.as_str(), chunk.as_str()];
    let mut events: Vec<serde_json::Value> = parts
        .iter()
        .map(|part| serde_json::json!({"choices": [{"delta": {"content": part}}]}))
        .collect();
    events.push(
        serde_json::json!({"choices": [], "usage": {"prompt_tokens": prompt_tokens, "completion_tokens": 2}}),
    );
    sse_response(&events)
}

pub(crate) fn send_maybe_cap(session: &mut Session, cfg: &AiConfig, question: &str) {
    match send(session, cfg, question) {
        SendOutcome::Dispatched => {}
        SendOutcome::CapWarning { .. } => {
            assert_eq!(send(session, cfg, question), SendOutcome::Dispatched);
        }
        other => panic!("unexpected send outcome: {other:?}"),
    }
}

#[test]
fn fileless_overflow_warning_falls_through_to_the_emergency_ladder() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("fileless-overflow");
    let script = vec![
        large_reply_usage("BIG-ASSISTANT-1:", 10),
        large_reply_usage("BIG-ASSISTANT-2:", 10),
        large_reply_usage("BIG-ASSISTANT-3:", 10),
        large_reply_usage("BIG-ASSISTANT-4:", 70),
        reply_one_usage(
            "fileless overflow\ncheckpoint\nFileless overflow. Next.",
            800,
        ),
        reply_one_usage("after overflow", 10),
    ];
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    // This fixture pins the fileless warning path into the emergency ladder.
    cfg.collapse_protect_recent_segments = 0;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    let huge = format!("Q-BIG-MARKER{}", "q".repeat(5 * 1024 * 1024));
    send_maybe_cap(&mut session, &cfg, &huge);
    let _ = wait_turn_end(&mut session);
    for round in 2..=4 {
        send_maybe_cap(&mut session, &cfg, &format!("overflow q{round}"));
        let _ = wait_turn_end(&mut session);
    }
    let segments_path = logger.session_dir().join("segments");
    std::fs::write(&segments_path, b"block segment directory").unwrap();
    send_maybe_cap(&mut session, &cfg, "overflow q5");
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((1, 5, Some("Fileless overflow. Next.".to_string())))
    );
    assert!(segments_path.is_file(), "segment write failed");
    std::fs::remove_file(&segments_path).unwrap();

    send_maybe_cap(&mut session, &cfg, "overflow q6");
    let outcomes = wait_turn_end(&mut session);
    assert!(collapses_of(&outcomes).is_empty(), "fileless segment never collapses");
    let notices = notices_of(&outcomes);
    assert!(
        notices.iter().any(|text| text.contains("rounds 1–5")
            && text.contains("could not be written")
            && text.contains("kept in full")),
        "{notices:?}"
    );
    assert!(
        notices.iter().any(|text| text.contains("context trimmed")
            && text.contains("dropped ")),
        "emergency ladder handled overflow: {notices:?}"
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 6);
    let request6 = &bodies[5];
    assert!(
        request6.len() <= 8 * 1024 * 1024,
        "request {} exceeds bound",
        request6.len()
    );
    let text = outbound_text(request6);
    assert!(text.contains("Q-BIG-MARKER"), "pinned user message survives");
    for round in 2..=6 {
        assert!(text.contains(&format!("overflow q{round}")));
    }
    assert!(!text.contains("[rounds 1–5 · saved at"));
    drop(bodies);
    assert_eq!(session.history().len(), 12, "canonical history stays complete");
    let collapsed_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert!(collapsed_events.is_empty());
}
