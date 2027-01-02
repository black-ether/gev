use crate::lifecycle::{live_session_for_set_config, set_directory_modified};
use crate::support::*;
use gev_ai::ailog::AiLogger;
use gev_ai::client::{AiConfig, Capabilities, ContextManagement, SegmentRetention};
use gev_ai::exec::mock::MockExecutor;
use gev_ai::exec::{CleanupStatus, ExecOutcome};
use gev_ai::session::segments::SOLICITATION_NOTE;
use gev_ai::session::{AnswerDisposition, Outcome, SendOutcome, Session};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

fn numbered_trim_output(lines: usize) -> String {
    (1..=lines)
        .map(|n| format!("line {n:03} exact payload {}", "x".repeat(70)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn trim_test_config(tmp: &TempDir, base_url: &str) -> AiConfig {
    let mut cfg = config(tmp, base_url);
    cfg.capabilities = Capabilities { shell: true };
    cfg.context_window = None;
    cfg
}

fn tool_messages(body: &[u8]) -> Vec<String> {
    let request: serde_json::Value = serde_json::from_slice(body).unwrap();
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str().map(str::to_string))
        .collect()
}

fn trim_outcomes_of(outcomes: &[Outcome]) -> Vec<(String, PathBuf, String)> {
    outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::ToolResultTrim {
                call_id,
                path,
                summary,
            } => Some((call_id.clone(), path.clone(), summary.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn long_tool_result_first_presentation_then_summary_replacement_and_saved_full_output() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-summary");
    let long_output = numbered_trim_output(100);
    assert!(long_output.len() >= 8192);
    let stub = start_stub(vec![
        tool_reply(
            &[native_call(0, "call_3", r#"{"command":"echo long"}"#)],
            "",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=trim_1>One parser test failed.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later answer", 10),
    ]);
    let cfg = trim_test_config(&tmp, &stub.base_url);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mock = Arc::new(MockExecutor::new());
    mock.script_result_with(
        ExecOutcome::Exited(0),
        large_output(&long_output),
        CleanupStatus::Complete,
        0,
    );
    let mut session = shell_session(&tmp, &cfg, Some(logger.clone()), Some(mock));

    assert_eq!(send(&mut session, &cfg, "run long command"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let trims = trim_outcomes_of(&outcomes);
    assert_eq!(trims.len(), 1, "{outcomes:?}");
    assert_eq!(trims[0].0, "call_3");
    assert_eq!(trims[0].2, "One parser test failed.");
    let saved = &trims[0].1;
    let canonical_output = session
        .history()
        .iter()
        .find_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => {
                results.first().map(|result| result.bounded_text.clone())
            }
            _ => None,
        })
        .expect("canonical tool result");
    assert!(canonical_output.contains(&long_output));
    assert_eq!(std::fs::read_to_string(saved).unwrap(), canonical_output);
    assert_eq!(
        saved.parent().unwrap().file_name().unwrap().to_string_lossy(),
        "trimmed-results"
    );

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 2, "tool batch plus follow-up");
    let first = tool_messages(&bodies[1]);
    assert_eq!(first.len(), 1);
    let canonical_lines: Vec<&str> = canonical_output.lines().collect();
    let width = canonical_lines.len().to_string().len();
    let mut expected_presentation = "[tool result: call_3]".to_string();
    for (index, line) in canonical_lines.iter().enumerate() {
        expected_presentation.push_str(&format!(
            "\n{:>width$}| {line}",
            index + 1,
            width = width
        ));
    }
    assert_eq!(first[0], expected_presentation);
    assert_no_in_result_note(&first[0]);
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_output])]);
    drop(bodies);

    assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(trim_outcomes_of(&outcomes).is_empty());
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 3);
    assert!(trim_notes_of(&bodies[2]).is_empty());
    let second = tool_messages(&bodies[2]);
    assert_eq!(
        second[0],
        format!(
            "[tool result: call_3]\nOne parser test failed.\nFull output: {}",
            saved.display()
        )
    );
    let request: serde_json::Value = serde_json::from_slice(&bodies[2]).unwrap();
    let assistant_contents: Vec<&str> = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "assistant")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert!(
        assistant_contents.iter().any(|text| text.contains("Done.")),
        "{assistant_contents:?}"
    );
    assert!(
        assistant_contents
            .iter()
            .all(|text| !text.contains("<tool_result_sum")),
        "consumed block stripped from later projection: {assistant_contents:?}"
    );
    drop(bodies);

    // Canonical history and recording keep the raw assistant text.
    let raw_assistant = session
        .history()
        .iter()
        .find_map(|message| match message {
            gev_ai::client::Message::Assistant { text: Some(text), .. }
                if text.contains("<tool_result_sum") =>
            {
                Some(text.clone())
            }
            _ => None,
        })
        .expect("raw canonical assistant text remains");
    assert!(raw_assistant.contains("<tool_result_sum call=trim_1>One parser test failed.</tool_result_sum>"));
    let raw_payload = std::fs::read_to_string(
        logger.session_dir().join("payloads").join("t1-r2-response.json"),
    )
    .unwrap();
    assert!(
        raw_payload.contains("<tool_result_sum call=trim_1>One parser test failed.</tool_result_sum>"),
        "{raw_payload}"
    );
    let rows = events(&logger);
    let trim_events: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "tool_result_trim")
        .collect();
    assert_eq!(trim_events.len(), 1, "{rows:?}");
    assert_eq!(trim_events[0]["call_id"], "call_3");
    assert_eq!(trim_events[0]["path"], saved.display().to_string());
}


#[test]
fn tool_result_trim_note_precedes_checkpoint_note_and_both_extractions_resolve() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-both-notes");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_both", r#"{"command":"echo both"}"#)],
            "",
            (70, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"call_both\">Both resolved.</tool_result_sum>\nDone.\ncheckpoint\nBoth notes handled. Next.",
            10,
        ),
        reply_one_usage("final later answer", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) = start_trim_session(
        &tmp,
        script,
        std::slice::from_ref(&output),
        |cfg| {
            cfg.context_window = Some(1000);
        },
    );
    assert_eq!(send(&mut session, &cfg, "q1 both"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let trims = trim_outcomes_of(&outcomes);
    assert_eq!(trims.len(), 1, "{outcomes:?}");
    assert_eq!(trims[0].0, "call_both");
    assert_eq!(trims[0].2, "Both resolved.");
    assert!(trims[0].1.is_file());
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((1, 2, Some("Both notes handled. Next.".to_string())))
    );
    let canonical = canonical_tool_output(&session);
    assert_eq!(std::fs::read_to_string(&trims[0].1).unwrap(), canonical);
    {
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(bodies.len(), 2, "tool batch plus armed follow-up");
        let request: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
        let messages = request["messages"].as_array().unwrap();
        assert!(messages.len() >= 2);
        let previous = &messages[messages.len() - 2];
        let last = messages.last().unwrap();
        assert_eq!(previous["role"], "user");
        assert_eq!(previous["content"], trim_note_for(&[&canonical_tool_output(&session)]));
        assert_eq!(last["role"], "user");
        assert_eq!(last["content"], SOLICITATION_NOTE);
        let tool = &tool_messages(&bodies[1])[0];
        assert!(tool.starts_with("[tool result: call_both]\n"));
        assert_no_in_result_note(tool);
    }
    assert_eq!(send(&mut session, &cfg, "q2 later"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 3);
    assert!(trim_notes_of(&bodies[2]).is_empty());
    let request: serde_json::Value = serde_json::from_slice(&bodies[2]).unwrap();
    let assistant_contents: Vec<&str> = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "assistant")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert!(
        assistant_contents.iter().any(|text| text.contains("Done.")),
        "{assistant_contents:?}"
    );
    assert!(
        assistant_contents
            .iter()
            .all(|text| !text.contains("<tool_result_sum") && !text.contains("checkpoint")),
        "{assistant_contents:?}"
    );
    assert!(!outbound_text(&bodies[2]).contains("Both notes handled."));
    assert_eq!(
        tool_messages(&bodies[2])[0],
        canonical,
        "closed segment pins result full"
    );
    let rows = events(&logger);
    assert!(rows.iter().any(|row| row["kind"] == "tool_result_trim"));
    assert!(rows.iter().any(|row| row["kind"] == "checkpoint"));
    assert!(std::fs::read_to_string(&trims[0].1).unwrap() == canonical);
}

fn start_trim_session(
    tmp: &TempDir,
    script: Vec<String>,
    outputs: &[String],
    adjust: impl FnOnce(&mut AiConfig),
) -> (AiConfig, Stub, Arc<AiLogger>, Arc<MockExecutor>, Session) {
    let stub = start_stub(script);
    let mut cfg = trim_test_config(tmp, &stub.base_url);
    adjust(&mut cfg);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mock = Arc::new(MockExecutor::new());
    for output in outputs {
        mock.script_result_with(
            ExecOutcome::Exited(0),
            large_output(output),
            CleanupStatus::Complete,
            0,
        );
    }
    let session = shell_session(tmp, &cfg, Some(logger.clone()), Some(mock.clone()));
    (cfg, stub, logger, mock, session)
}

fn canonical_tool_output(session: &Session) -> String {
    session
        .history()
        .iter()
        .find_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => {
                results.first().map(|result| result.bounded_text.clone())
            }
            _ => None,
        })
        .expect("canonical tool result")
}

fn assert_long_result_bypassed(
    tag: &str,
    command: &str,
    adjust: impl FnOnce(&mut AiConfig),
) {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new(tag);
    let output = numbered_trim_output(100);
    let arguments = serde_json::json!({"command": command}).to_string();
    let script = vec![
        tool_reply(
            &[native_call(0, "call_bp", &arguments)],
            "",
            (10, 2),
        ),
        reply_one_usage("Done.", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) =
        start_trim_session(&tmp, script, std::slice::from_ref(&output), adjust);
    assert_eq!(send(&mut session, &cfg, "q1 tool"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(trim_outcomes_of(&outcomes).is_empty(), "{tag}: {outcomes:?}");
    let canonical = canonical_tool_output(&session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 2, "{tag}");
    assert!(
        trim_notes_of(&bodies[1]).is_empty(),
        "{tag}: bypassed result was noted"
    );
    let tool = &tool_messages(&bodies[1])[0];
    assert_eq!(tool, &canonical, "{tag}: bypassed result stays full");
    assert!(!tool.contains("[tool result:"), "{tag}: {tool}");
    assert_no_in_result_note(tool);
    assert!(
        !logger.session_dir().join("trimmed-results").exists(),
        "{tag}: bypassed result wrote a saved file"
    );
    let rows = events(&logger);
    assert!(
        rows.iter().all(|row| row["kind"] != "tool_result_trim"),
        "{tag}: {rows:?}"
    );
}

#[test]
fn tool_result_trim_keep_attribute_is_ignored_and_summary_used() {
    for (tag, keep_attr) in [("ranges", "keep=\"2-4\""), ("all", "keep=\"all\"")] {
        let _guard = lock_unpoisoned(&ENV_LOCK);
        let tmp = TempDir::new(&format!("trim-keep-ignored-{tag}"));
        let output = numbered_trim_output(100);
        let script = vec![
            tool_reply(
                &[native_call(0, "call_r", r#"{"command":"echo ranged"}"#)],
                "",
                (10, 2),
            ),
            reply_one_usage(
                &format!(
                    "<tool_result_sum call=\"trim_1\" {keep_attr}>Summary lines.</tool_result_sum>\nDone."
                ),
                10,
            ),
            reply_one_usage("later answer", 10),
        ];
        let (cfg, stub, _logger, _mock, mut session) =
            start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
        assert_eq!(send(&mut session, &cfg, "run keep attr"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        let trims = trim_outcomes_of(&outcomes);
        assert_eq!(trims.len(), 1, "{tag}: {outcomes:?}");
        assert_eq!(trims[0].0, "call_r");
        assert_eq!(trims[0].2, "Summary lines.");
        let saved = trims[0].1.clone();
        assert_eq!(std::fs::read_to_string(&saved).unwrap().lines().count(), 101);
        assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&session)])], "{tag}");
        let tool = &tool_messages(&bodies[2])[0];
        assert_eq!(
            tool,
            &format!(
                "[tool result: call_r]\nSummary lines.\nFull output: {}",
                saved.display()
            ),
            "{tag}"
        );
    }
}

#[test]
fn tool_result_trim_keep_all_standalone_projects_unmodified_never_renoted() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-keepall-standalone");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_k", r#"{"command":"echo keep"}"#)],
            "",
            (10, 2),
        ),
        reply_one_usage("  KEEP ALL  \nDone.", 10),
        reply_one_usage("later answer", 10),
        reply_one_usage("again answer", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) =
        start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
    assert_eq!(send(&mut session, &cfg, "run keep all"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(trim_outcomes_of(&outcomes).is_empty(), "{outcomes:?}");
    assert!(
        !logger.session_dir().join("trimmed-results").exists(),
        "keep-all writes no saved file"
    );
    let canonical = canonical_tool_output(&session);
    assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    assert_eq!(send(&mut session, &cfg, "again"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 4);
    let first_presentation = &tool_messages(&bodies[1])[0];
    assert!(first_presentation.starts_with("[tool result: call_k]\n"));
    assert_no_in_result_note(first_presentation);
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    assert!(trim_notes_of(&bodies[2]).is_empty());
    assert!(trim_notes_of(&bodies[3]).is_empty());
    for index in [2usize, 3] {
        let tool = &tool_messages(&bodies[index])[0];
        assert_eq!(tool, &canonical, "request {} unmodified", index + 1);
        assert!(!tool.contains("[tool result:"));
        assert_no_in_result_note(tool);
    }
    let request: serde_json::Value = serde_json::from_slice(&bodies[3]).unwrap();
    let assistant_contents: Vec<&str> = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "assistant")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert!(
        assistant_contents
            .iter()
            .all(|text| !text.to_ascii_lowercase().contains("keep all")
                && !text.contains("<tool_result_sum")),
        "{assistant_contents:?}"
    );
}

#[test]
fn tool_result_trim_irrelevant_summary_replaces_like_any_summary() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-irrelevant");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_i", r#"{"command":"echo noise"}"#)],
            "",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"call_i\">This output is irrelevant because it only lists passing tests.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, _logger, _mock, mut session) =
        start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
    assert_eq!(send(&mut session, &cfg, "run noise"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(trim_outcomes_of(&outcomes).len(), 1, "{outcomes:?}");
    assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    let tool = &tool_messages(&bodies[2])[0];
    assert!(
        tool.contains("This output is irrelevant because it only lists passing tests."),
        "{tool}"
    );
    assert!(tool.starts_with("[tool result: call_i]\n"));
}

#[test]
fn tool_result_trim_missing_block_declines_and_never_renotes() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-missing");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_m", r#"{"command":"echo missing"}"#)],
            "",
            (10, 2),
        ),
        reply_one_usage("No summary block here.", 10),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) =
        start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
    assert_eq!(send(&mut session, &cfg, "run missing"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(trim_outcomes_of(&outcomes).is_empty());
    let canonical = canonical_tool_output(&session);
    assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    assert!(trim_notes_of(&bodies[2]).is_empty());
    let tool = &tool_messages(&bodies[2])[0];
    assert_eq!(tool, &canonical);
    assert!(!tool.contains("[tool result:"));
    assert_no_in_result_note(tool);
    assert!(!logger.session_dir().join("trimmed-results").exists());
}

#[test]
fn tool_result_trim_multi_result_aliases_map_to_real_ids_and_ignore_keep() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-alias-multi");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[
                native_call(0, "call_bad", r#"{"command":"echo bad"}"#),
                native_call(1, "call_good", r#"{"command":"echo good"}"#),
            ],
            "",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"trim_1\" keep=\"1-2\">First summary.</tool_result_sum>\n<tool_result_sum call=trim_2>Second summary.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) = start_trim_session(
        &tmp,
        script,
        &[output.clone(), output.clone()],
        |_| {},
    );
    assert_eq!(send(&mut session, &cfg, "run two"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let mut trims = trim_outcomes_of(&outcomes);
    trims.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(trims.len(), 2, "{outcomes:?}");
    assert_eq!(trims[0].0, "call_bad");
    assert_eq!(trims[0].2, "First summary.");
    assert_eq!(trims[1].0, "call_good");
    assert_eq!(trims[1].2, "Second summary.");
    assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(
        trim_notes_of(&bodies[1]),
        vec![trim_note_for(&[&canonical_tool_output(&session), &canonical_tool_output(&session)])]
    );
    assert!(trim_notes_of(&bodies[2]).is_empty());
    let tools = tool_messages(&bodies[2]);
    assert_eq!(tools.len(), 2);
    assert!(tools[0].starts_with("[tool result: call_bad]\nFirst summary.\nFull output: "), "{}", tools[0]);
    assert!(tools[1].starts_with("[tool result: call_good]\nSecond summary.\nFull output: "), "{}", tools[1]);
    assert!(!tools[0].contains("Other lines omitted"));
    assert!(!tools[1].contains("Other lines omitted"));
    let files: Vec<_> = std::fs::read_dir(logger.session_dir().join("trimmed-results"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(files.len(), 2);
}

#[test]
fn tool_result_trim_sequential_ids_use_trim_aliases_without_collision() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-alias-sequential");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[
                native_call(0, "call_2", r#"{"command":"echo two"}"#),
                native_call(1, "call_3", r#"{"command":"echo three"}"#),
            ],
            "",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"trim_1\">First summary.</tool_result_sum>\n<tool_result_sum call=\"trim_2\">Second summary.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, _logger, _mock, mut session) = start_trim_session(
        &tmp,
        script,
        &[output.clone(), output.clone()],
        |_| {},
    );
    assert_eq!(send(&mut session, &cfg, "run sequential"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let mut trims = trim_outcomes_of(&outcomes);
    trims.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(trims.len(), 2, "{outcomes:?}");
    assert_eq!(trims[0].0, "call_2");
    assert_eq!(trims[0].2, "First summary.");
    assert_eq!(trims[1].0, "call_3");
    assert_eq!(trims[1].2, "Second summary.");
    assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    let notes = trim_notes_of(&bodies[1]);
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("trim_1 (") && notes[0].contains("call=\"trim_1\""), "{}", notes[0]);
    assert!(notes[0].contains("trim_2 (") && notes[0].contains("call=\"trim_2\""), "{}", notes[0]);
    let tools = tool_messages(&bodies[2]);
    assert_eq!(tools.len(), 2);
    assert!(tools[0].starts_with("[tool result: call_2]\nFirst summary.\nFull output: "), "{}", tools[0]);
    assert!(tools[1].starts_with("[tool result: call_3]\nSecond summary.\nFull output: "), "{}", tools[1]);
}

#[test]
fn tool_result_trim_single_pending_infers_alias_and_accepts_real_id() {
    for (tag, call_attr, expected_summary) in [
        ("alias", "call=\"trim_1\"", "Alias summary."),
        ("real", "call=\"call_real\"", "Real id summary."),
        ("wrong", "call=\"call_999\"", "Inferred summary."),
        ("unquoted", "call=unknown", "Unquoted summary."),
        ("missing", "", "Missing attr summary."),
    ] {
        let _guard = lock_unpoisoned(&ENV_LOCK);
        let tmp = TempDir::new(&format!("trim-infer-{tag}"));
        let output = numbered_trim_output(100);
        let attr = if call_attr.is_empty() {
            String::new()
        } else {
            format!(" {call_attr}")
        };
        let script = vec![
            tool_reply(
                &[native_call(0, "call_real", r#"{"command":"echo infer"}"#)],
                "",
                (10, 2),
            ),
            reply_one_usage(
                &format!(
                    "<tool_result_sum{attr}>{expected_summary}</tool_result_sum>\nDone."
                ),
                10,
            ),
            reply_one_usage("later answer", 10),
        ];
        let (cfg, stub, _logger, _mock, mut session) =
            start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
        assert_eq!(send(&mut session, &cfg, "run infer"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        let trims = trim_outcomes_of(&outcomes);
        assert_eq!(trims.len(), 1, "{tag}: {outcomes:?}");
        assert_eq!(trims[0].0, "call_real", "{tag}");
        assert_eq!(trims[0].2, expected_summary, "{tag}");
        assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let bodies = lock_unpoisoned(&stub.bodies);
        let tool = &tool_messages(&bodies[2])[0];
        assert!(
            tool.starts_with(&format!("[tool result: call_real]\n{expected_summary}\nFull output: ")),
            "{tag}: {tool}"
        );
    }
}

#[test]
fn tool_result_trim_placeholder_or_empty_summary_is_rejected_and_full_output_stays() {
    for (tag, body) in [
        ("placeholder", "<tool_result_sum call=\"call_ph\">...</tool_result_sum>"),
        ("empty", "<tool_result_sum call=\"call_ph\">   </tool_result_sum>"),
    ] {
        let _guard = lock_unpoisoned(&ENV_LOCK);
        let tmp = TempDir::new(&format!("trim-reject-{tag}"));
        let output = numbered_trim_output(100);
        let script = vec![
            tool_reply(
                &[native_call(0, "call_ph", r#"{"command":"echo reject"}"#)],
                "",
                (10, 2),
            ),
            reply_one_usage(&format!("{body}\nDone."), 10),
            reply_one_usage("later answer", 10),
        ];
        let (cfg, stub, logger, _mock, mut session) =
            start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
        assert_eq!(send(&mut session, &cfg, "run reject"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert!(trim_outcomes_of(&outcomes).is_empty(), "{tag}: {outcomes:?}");
        assert!(
            !logger.session_dir().join("trimmed-results").exists(),
            "{tag}: rejected summary must not save or replace"
        );
        let canonical = canonical_tool_output(&session);
        assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let bodies = lock_unpoisoned(&stub.bodies);
        assert!(trim_notes_of(&bodies[2]).is_empty(), "{tag}");
        assert_eq!(tool_messages(&bodies[2])[0], canonical, "{tag}");
    }
}

#[test]
fn tool_result_trim_save_failure_declines_without_outcome_or_replacement() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-save-fail");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_f", r#"{"command":"echo fail save"}"#)],
            "",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"call_f\">Would trim.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) =
        start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
    let blocker = logger.session_dir().join("trimmed-results");
    std::fs::write(&blocker, b"block trimmed-results directory").unwrap();
    assert_eq!(send(&mut session, &cfg, "run save failure"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(trim_outcomes_of(&outcomes).is_empty(), "{outcomes:?}");
    let canonical = canonical_tool_output(&session);
    assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    assert!(trim_notes_of(&bodies[2]).is_empty());
    let first_presentation = &tool_messages(&bodies[1])[0];
    assert!(first_presentation.starts_with("[tool result: call_f]\n"));
    assert_no_in_result_note(first_presentation);
    assert_eq!(tool_messages(&bodies[2])[0], canonical);
    assert!(blocker.is_file());
    let rows = events(&logger);
    assert!(
        rows.iter().all(|row| row["kind"] != "tool_result_trim"),
        "{rows:?}"
    );
}

#[test]
fn tool_result_trim_foreign_block_stays_prose_while_consumed_block_is_stripped() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-foreign");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_fg", r#"{"command":"echo foreign"}"#)],
            "",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"foreign\">Foreign.</tool_result_sum>\n<tool_result_sum call=\"call_fg\">Short summary.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, _logger, _mock, mut session) =
        start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
    assert_eq!(send(&mut session, &cfg, "run foreign"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(trim_outcomes_of(&outcomes).len(), 1);
    assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    assert!(trim_notes_of(&bodies[2]).is_empty());
    let first_presentation = &tool_messages(&bodies[1])[0];
    assert_no_in_result_note(first_presentation);
    let request: serde_json::Value = serde_json::from_slice(&bodies[2]).unwrap();
    let assistant_contents: Vec<&str> = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "assistant")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert!(
        assistant_contents
            .iter()
            .any(|text| text.contains("<tool_result_sum call=\"foreign\">Foreign.</tool_result_sum>")),
        "{assistant_contents:?}"
    );
    assert!(
        assistant_contents
            .iter()
            .all(|text| !text.contains("call=\"call_fg\"")),
        "{assistant_contents:?}"
    );
}

#[test]
fn tool_result_trim_long_result_in_closed_segment_is_never_noted() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-pinned-never");
    let output = numbered_trim_output(100);
    let mut script: Vec<String> = (1..=4)
        .map(|round| reply_one_usage(&format!("answer {round}"), if round == 4 { 70 } else { 10 }))
        .collect();
    script.push(tool_reply(
        &[native_call(0, "call_pin", r#"{"command":"echo pinned"}"#)],
        "boundary\ncheckpoint\nSegment closed. Next.",
        (10, 2),
    ));
    script.push(reply_one_usage("after pinned tool", 10));
    let (cfg, stub, logger, _mock, mut session) = start_trim_session(
        &tmp,
        script,
        std::slice::from_ref(&output),
        |cfg| {
            cfg.context_window = Some(1000);
        },
    );
    for round in 1..=4 {
        assert_eq!(send(&mut session, &cfg, &format!("q{round}")), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None);
    }
    assert_eq!(send(&mut session, &cfg, "q5 tool"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((1, 5, Some("Segment closed. Next.".to_string())))
    );
    assert!(trim_outcomes_of(&outcomes).is_empty());
    let canonical = canonical_tool_output(&session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 6);
    assert!(trim_notes_of(&bodies[5]).is_empty());
    let tool = &tool_messages(&bodies[5])[0];
    assert_eq!(tool, &canonical);
    assert!(!tool.contains("[tool result:"));
    assert_no_in_result_note(tool);
    assert!(!logger.session_dir().join("trimmed-results").exists());
}

#[test]
fn tool_result_trim_before_segment_close_projects_full_again_once_pinned() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-pinned-before");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_pt", r#"{"command":"echo trimmed before"}"#)],
            "",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"call_pt\">Trimmed before close.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("answer 2", 70),
        reply_one_usage("close\ncheckpoint\nClosed after trim. Next.", 10),
        reply_one_usage("after close", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) = start_trim_session(
        &tmp,
        script,
        std::slice::from_ref(&output),
        |cfg| {
            cfg.context_window = Some(1000);
        },
    );
    assert_eq!(send(&mut session, &cfg, "q1 tool"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let trims = trim_outcomes_of(&outcomes);
    assert_eq!(trims.len(), 1, "{outcomes:?}");
    let saved = trims[0].1.clone();
    assert_eq!(send(&mut session, &cfg, "q2"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let canonical = canonical_tool_output(&session);
    {
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(bodies.len(), 3);
        assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
        assert!(trim_notes_of(&bodies[2]).is_empty());
        let first_presentation = &tool_messages(&bodies[1])[0];
        assert!(first_presentation.starts_with("[tool result: call_pt]\n"));
        assert_no_in_result_note(first_presentation);
        let tool = &tool_messages(&bodies[2])[0];
        assert_eq!(
            tool,
            &format!(
                "[tool result: call_pt]\nTrimmed before close.\nFull output: {}",
                saved.display()
            )
        );
    }
    assert_eq!(send(&mut session, &cfg, "q3"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((1, 4, Some("Closed after trim. Next.".to_string())))
    );
    assert_eq!(send(&mut session, &cfg, "q4"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 5);
    assert!(trim_notes_of(&bodies[4]).is_empty());
    let tool = &tool_messages(&bodies[4])[0];
    assert_eq!(tool, &canonical, "pinned result projects full again after close");
    assert!(!tool.contains("Trimmed before close."));
    assert!(logger.session_dir().join("trimmed-results").exists());
    assert!(saved.is_file());
}

#[test]
fn tool_result_trim_cancelled_batch_resolves_nothing_and_pending_survives() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-cancel-batch");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_ca", r#"{"command":"echo long a"}"#)],
            "",
            (10, 2),
        ),
        tool_reply(
            &[native_call(0, "call_cb", r#"{"command":"echo long b"}"#)],
            "<tool_result_sum call=\"call_ca\">Dropped block.</tool_result_sum>",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"call_ca\">Recovered summary.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later after cancel", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) = start_trim_session(
        &tmp,
        script,
        &[output.clone(), output.clone()],
        |_| {},
    );
    assert_eq!(send(&mut session, &cfg, "q1 tool"), SendOutcome::Dispatched);
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut tool_batches = 0usize;
    let mut seen = Vec::new();
    loop {
        let batch = session.poll();
        for outcome in &batch {
            if matches!(
                outcome,
                Outcome::AnswerCompleted {
                    disposition: AnswerDisposition::ToolBatch,
                    ..
                }
            ) {
                tool_batches += 1;
            }
        }
        seen.extend(batch);
        if tool_batches >= 2 {
            break;
        }
        assert!(Instant::now() < deadline, "second tool batch did not arrive: {seen:?}");
        std::thread::sleep(Duration::from_millis(3));
    }
    let _ = session.cancel();
    wait_until("custody settlement after cancel", Duration::from_secs(5), || {
        session.execution_hold().is_none()
    });
    assert!(trim_outcomes_of(&seen).is_empty());
    assert!(!logger.session_dir().join("trimmed-results").exists());
    let canonical = canonical_tool_output(&session);
    assert_eq!(send(&mut session, &cfg, "q2 after cancel"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let trims = trim_outcomes_of(&outcomes);
    assert_eq!(trims.len(), 1, "{outcomes:?}");
    assert_eq!(trims[0].0, "call_ca");
    assert_eq!(trims[0].2, "Recovered summary.");
    assert_eq!(send(&mut session, &cfg, "q3 later"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 4);
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    assert_eq!(trim_notes_of(&bodies[2]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    let before = &tool_messages(&bodies[2])[0];
    assert!(before.starts_with("[tool result: call_ca]\n"));
    assert_no_in_result_note(before);
    let after = &tool_messages(&bodies[3])[0];
    assert!(after.starts_with("[tool result: call_ca]\nRecovered summary.\nFull output: "));
    assert!(trim_notes_of(&bodies[3]).is_empty());
    assert_eq!(std::fs::read_to_string(&trims[0].1).unwrap(), canonical);
}

#[test]
fn tool_result_trim_length_rejected_first_presentation_renotes_on_retry() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-len-reject");
    let output = (1..=12)
        .map(|n| format!("short output line number {n:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let script = vec![
        tool_reply(
            &[native_call(0, "call_lr", r#"{"command":"echo short long"}"#)],
            "",
            (10, 2),
        ),
        openai_length_reply(),
        reply_one_usage(
            "<tool_result_sum call=\"call_lr\">Resolved on retry.</tool_result_sum>",
            10,
        ),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, _logger, _mock, mut session) = start_trim_session(
        &tmp,
        script,
        std::slice::from_ref(&output),
        |cfg| {
            cfg.intelligent_tool_result_trim_threshold_bytes = 40;
        },
    );
    assert_eq!(send(&mut session, &cfg, "q1 tool"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let trims = trim_outcomes_of(&outcomes);
    assert_eq!(trims.len(), 1, "{outcomes:?}");
    assert_eq!(trims[0].2, "Resolved on retry.");
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 3, "initial, rejected first presentation, retry");
    let first = &tool_messages(&bodies[1])[0];
    let retry = &tool_messages(&bodies[2])[0];
    assert!(first.starts_with("[tool result: call_lr]\n"));
    assert_no_in_result_note(first);
    assert!(retry.starts_with("[tool result: call_lr]\n"));
    assert_no_in_result_note(retry);
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    assert_eq!(trim_notes_of(&bodies[2]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    drop(bodies);
    assert_eq!(send(&mut session, &cfg, "q2 later"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert!(trim_notes_of(&bodies[3]).is_empty());
    assert_eq!(
        tool_messages(&bodies[3])[0],
        format!(
            "[tool result: call_lr]\nResolved on retry.\nFull output: {}",
            trims[0].1.display()
        )
    );
}

#[test]
fn tool_result_trim_stubbed_first_presentation_does_not_decline_pending() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-stub-pending");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_st", r#"{"command":"echo big"}"#)],
            "",
            (10, 2),
        ),
        openai_length_reply(),
        reply_one_usage(
            "<tool_result_sum call=\"call_st\">Ignored while capped.</tool_result_sum>",
            10,
        ),
        reply_one_usage(
            "<tool_result_sum call=\"call_st\">Late summary.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) =
        start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
    assert_eq!(send(&mut session, &cfg, "q1 tool"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(trim_outcomes_of(&outcomes).is_empty());
    assert!(!logger.session_dir().join("trimmed-results").exists());
    assert_eq!(send(&mut session, &cfg, "q2 retry later"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let trims = trim_outcomes_of(&outcomes);
    assert_eq!(trims.len(), 1, "{outcomes:?}");
    assert_eq!(trims[0].2, "Late summary.");
    assert_eq!(send(&mut session, &cfg, "q3 later"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 5);
    let capped = &tool_messages(&bodies[2])[0];
    assert!(capped.contains("[output shortened]"), "{capped}");
    assert!(!capped.contains("line 100 exact payload"), "{capped}");
    assert_no_in_result_note(capped);
    assert_eq!(trim_notes_of(&bodies[2]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    let renoted = &tool_messages(&bodies[3])[0];
    assert!(renoted.starts_with("[tool result: call_st]\n"), "{renoted}");
    assert!(renoted.contains("line 100 exact payload"), "{renoted}");
    assert_no_in_result_note(renoted);
    assert_eq!(trim_notes_of(&bodies[3]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    let replaced = &tool_messages(&bodies[4])[0];
    assert!(replaced.starts_with("[tool result: call_st]\nLate summary.\nFull output: "));
    assert!(trim_notes_of(&bodies[4]).is_empty());
    let last_request: serde_json::Value = serde_json::from_slice(&bodies[4]).unwrap();
    let assistant_contents: Vec<&str> = last_request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "assistant")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert!(
        assistant_contents
            .iter()
            .any(|text| text.contains("Ignored while capped.")),
        "block for stubbed call must not be consumed: {assistant_contents:?}"
    );
}

#[test]
fn tool_result_trim_off_projects_raw_tool_result_and_writes_nothing() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-off");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_off", r#"{"command":"echo raw"}"#)],
            "",
            (10, 2),
        ),
        reply_one_usage("No block while off.", 10),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) = start_trim_session(
        &tmp,
        script,
        std::slice::from_ref(&output),
        |cfg| {
            cfg.intelligent_tool_result_trim = gev_ai::client::IntelligentToolResultTrim::Off;
        },
    );
    assert_eq!(send(&mut session, &cfg, "q1 tool"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(trim_outcomes_of(&outcomes).is_empty());
    let canonical = canonical_tool_output(&session);
    assert_eq!(send(&mut session, &cfg, "q2"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 3);
    for index in [1usize, 2] {
        let tool = &tool_messages(&bodies[index])[0];
        assert_eq!(tool, &canonical);
        assert!(!tool.contains("[tool result:"));
        assert_no_in_result_note(tool);
        assert!(trim_notes_of(&bodies[index]).is_empty());
    }
    assert!(!logger.session_dir().join("trimmed-results").exists());
    let rows = events(&logger);
    assert!(rows.iter().all(|row| row["kind"] != "tool_result_trim"));
}

#[test]
fn tool_result_trim_works_with_context_management_off_and_records_no_checkpoints() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-cm-off");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_cm", r#"{"command":"echo cm off"}"#)],
            "",
            (900, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"call_cm\">Summary while CM off.</tool_result_sum>\nDone.",
            900,
        ),
        reply_one_usage("later answer", 900),
    ];
    let (cfg, stub, logger, _mock, mut session) = start_trim_session(
        &tmp,
        script,
        std::slice::from_ref(&output),
        |cfg| {
            cfg.context_window = Some(1000);
            cfg.context_management = ContextManagement::Off;
        },
    );
    assert_eq!(send(&mut session, &cfg, "q1 tool"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let trims = trim_outcomes_of(&outcomes);
    assert_eq!(trims.len(), 1, "{outcomes:?}");
    assert_eq!(trims[0].2, "Summary while CM off.");
    assert_eq!(checkpoint_of(&outcomes), None);
    assert!(collapses_of(&outcomes).is_empty());
    assert_eq!(send(&mut session, &cfg, "q2"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    assert!(trim_notes_of(&bodies[2]).is_empty());
    let first_presentation = &tool_messages(&bodies[1])[0];
    assert!(first_presentation.starts_with("[tool result: call_cm]\n"));
    assert_no_in_result_note(first_presentation);
    let tool = &tool_messages(&bodies[2])[0];
    assert!(tool.starts_with("[tool result: call_cm]\nSummary while CM off.\nFull output: "));
    assert!(!logger.session_dir().join("segments").exists());
    let rows = events(&logger);
    assert!(
        rows.iter().all(|row| !matches!(
            row["kind"].as_str(),
            Some("checkpoint" | "collapsed" | "context_recovery")
        )),
        "{rows:?}"
    );
}

#[test]
fn tool_result_trim_threshold_is_inclusive_at_exact_byte_length() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-threshold");
    let output = numbered_trim_output(100);
    let script = || {
        vec![
            tool_reply(
                &[native_call(0, "call_th", r#"{"command":"echo threshold"}"#)],
                "",
                (10, 2),
            ),
            reply_one_usage("No block.", 10),
            reply_one_usage("later answer", 10),
        ]
    };
    // Probe the exact canonical bounded_text byte length on this temp path.
    let (probe_cfg, probe_stub, _probe_logger, _probe_mock, mut probe_session) =
        start_trim_session(
            &tmp,
            script(),
            std::slice::from_ref(&output),
            |cfg| {
                cfg.intelligent_tool_result_trim_threshold_bytes = 1_000_000;
            },
        );
    assert_eq!(send(&mut probe_session, &probe_cfg, "probe"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut probe_session);
    let canonical_len = canonical_tool_output(&probe_session).len();
    {
        let bodies = lock_unpoisoned(&probe_stub.bodies);
        assert_eq!(tool_messages(&bodies[1])[0], canonical_tool_output(&probe_session));
        assert!(trim_notes_of(&bodies[1]).is_empty());
    }
    drop(probe_session);

    // One byte above the result length: untouched.
    let (below_cfg, below_stub, _below_logger, _below_mock, mut below_session) =
        start_trim_session(
            &tmp,
            script(),
            std::slice::from_ref(&output),
            |cfg| {
                cfg.intelligent_tool_result_trim_threshold_bytes = canonical_len + 1;
            },
        );
    assert_eq!(send(&mut below_session, &below_cfg, "below"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut below_session);
    {
        let bodies = lock_unpoisoned(&below_stub.bodies);
        let tool = &tool_messages(&bodies[1])[0];
        assert!(!tool.contains("[tool result:"), "below threshold untouched");
        assert!(trim_notes_of(&bodies[1]).is_empty());
    }
    drop(below_session);

    // Exactly at the result length: noted.
    let (at_cfg, at_stub, _at_logger, _at_mock, mut at_session) = start_trim_session(
        &tmp,
        script(),
        std::slice::from_ref(&output),
        |cfg| {
            cfg.intelligent_tool_result_trim_threshold_bytes = canonical_len;
        },
    );
    assert_eq!(send(&mut at_session, &at_cfg, "at"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut at_session);
    let bodies = lock_unpoisoned(&at_stub.bodies);
    let tool = &tool_messages(&bodies[1])[0];
    assert!(tool.starts_with("[tool result: call_th]\n"), "at threshold noted: {tool}");
    assert_no_in_result_note(tool);
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&at_session)])]);
}

#[test]
fn segment_retention_sweeps_and_drops_trimmed_results_like_segments() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-retention-days");
    let root = tmp.0.join("sessions");
    std::fs::create_dir_all(&root).unwrap();
    let old_dir = root.join("20260101-010101-oldoldoldoldoldold");
    let recent_dir = root.join("20260101-020202-recentrecentrecent");
    let live_id = "fedcba9876543210";
    let live_dir = root.join(format!("20260101-030303-{live_id}"));
    for (dir, file) in [
        (&old_dir, "old.txt"),
        (&recent_dir, "recent.txt"),
        (&live_dir, "live.txt"),
    ] {
        std::fs::create_dir_all(dir.join("trimmed-results")).unwrap();
        std::fs::write(dir.join("trimmed-results").join(file), b"trimmed output").unwrap();
        std::fs::write(dir.join("events.jsonl"), b"{}\n").unwrap();
    }
    std::fs::create_dir_all(old_dir.join("payloads")).unwrap();
    std::fs::write(old_dir.join("payloads").join("payload.bin"), b"log payload").unwrap();
    let now = SystemTime::now();
    let old_time = now - Duration::from_secs(10 * 24 * 60 * 60);
    set_directory_modified(&old_dir, old_time);
    set_directory_modified(&live_dir, old_time);
    set_directory_modified(&recent_dir, now);

    let live_session = Session::with_id(live_id.to_string());
    let mut cfg = config(&tmp, "http://127.0.0.1:1/v1");
    cfg.log_dir = Some(root.display().to_string());
    cfg.segment_retention = SegmentRetention::Days(7);
    live_session_for_set_config(live_session, &cfg);
    assert!(!old_dir.join("trimmed-results").join("old.txt").exists());
    assert!(old_dir.join("events.jsonl").exists());
    assert!(old_dir.join("payloads").join("payload.bin").exists());
    assert!(recent_dir.join("trimmed-results").join("recent.txt").exists());
    assert!(live_dir.join("trimmed-results").join("live.txt").exists());

    let keep_dir = root.join("20260101-040404-keepkeepkeepkeep");
    std::fs::create_dir_all(keep_dir.join("trimmed-results")).unwrap();
    std::fs::write(keep_dir.join("trimmed-results").join("keep.txt"), b"keep").unwrap();
    set_directory_modified(&keep_dir, old_time);
    let mut keep_cfg = cfg.clone();
    keep_cfg.segment_retention = SegmentRetention::Keep;
    let mut keep_session = Session::new();
    keep_session.set_config(keep_cfg);
    drop(keep_session);
    assert!(keep_dir.join("trimmed-results").join("keep.txt").exists());

    let tmp2 = TempDir::new("trim-retention-with-session");
    let logger = AiLogger::create(&tmp2.0.join("logs")).unwrap();
    let mut with_cfg = config(&tmp2, "http://127.0.0.1:1/v1");
    with_cfg.segment_retention = SegmentRetention::WithSession;
    let mut session = Session::new();
    session.set_config(with_cfg);
    session.attach_logger(logger.clone()).unwrap();
    let trimmed = logger.session_dir().join("trimmed-results");
    std::fs::create_dir_all(&trimmed).unwrap();
    let trimmed_file = trimmed.join("live.txt");
    std::fs::write(&trimmed_file, b"trimmed").unwrap();
    assert!(trimmed_file.exists(), "live session keeps trimmed-results files");
    drop(session);
    assert!(!trimmed_file.exists(), "with-session removes trimmed-results after drop");
    assert!(logger.session_dir().join("events.jsonl").exists());
}
#[test]
fn tool_result_trim_bypass_path_skips_noting_and_trimming() {
    assert_long_result_bypassed("trim-bypass-path", "cat docs/A9-PLAN.md", |cfg| {
        cfg.intelligent_tool_result_trim_bypass_paths =
            vec!["docs/A9-PLAN.md".to_string()];
    });
}

#[test]
fn tool_result_trim_bypass_extension_covers_backslash_and_quoted_variants() {
    for (tag, command) in [
        ("trim-bypass-ext-plain", "cat src/notes.md"),
        ("trim-bypass-ext-backslash", r"cat .\docs\A9-PLAN.md"),
        ("trim-bypass-ext-quoted", r#"cat "docs/A9-PLAN.md""#),
    ] {
        assert_long_result_bypassed(tag, command, |cfg| {
            cfg.intelligent_tool_result_trim_bypass_extensions = vec![".md".to_string()];
        });
    }
}

#[test]
fn tool_result_trim_bypass_path_matches_absolute_separator_normalized_reference() {
    assert_long_result_bypassed(
        "trim-bypass-absolute",
        r"cat C:\repo\docs\A9-PLAN.md",
        |cfg| {
            cfg.intelligent_tool_result_trim_bypass_paths =
                vec!["docs/A9-PLAN.md".to_string()];
        },
    );
}

#[test]
fn tool_result_trim_bypass_mixed_batch_keeps_bypassed_full_and_trims_sibling() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-bypass-mixed");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[
                native_call(0, "call_bypass", r#"{"command":"cat docs/A9-PLAN.md"}"#),
                native_call(1, "call_sibling", r#"{"command":"cat src/main.rs"}"#),
            ],
            "",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"call_sibling\">Sibling summary.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, logger, _mock, mut session) = start_trim_session(
        &tmp,
        script,
        &[output.clone(), output.clone()],
        |cfg| {
            cfg.intelligent_tool_result_trim_bypass_paths =
                vec!["docs/A9-PLAN.md".to_string()];
        },
    );
    assert_eq!(send(&mut session, &cfg, "q1 mixed"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let trims = trim_outcomes_of(&outcomes);
    assert_eq!(trims.len(), 1, "{outcomes:?}");
    assert_eq!(trims[0].0, "call_sibling");
    assert_eq!(trims[0].2, "Sibling summary.");
    let canonical = canonical_tool_output(&session);
    assert_eq!(send(&mut session, &cfg, "q2 later"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 3);
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&[&canonical_tool_output(&session)])]);
    assert!(trim_notes_of(&bodies[2]).is_empty());
    let first = tool_messages(&bodies[1]);
    assert_eq!(first.len(), 2);
    assert_eq!(first[0], canonical, "bypassed result stays full in first follow-up");
    assert!(first[1].starts_with("[tool result: call_sibling]\n"), "{}", first[1]);
    assert_no_in_result_note(&first[1]);
    let later = tool_messages(&bodies[2]);
    assert_eq!(later[0], canonical, "bypassed result stays full after sibling replacement");
    assert!(
        later[1].starts_with("[tool result: call_sibling]\nSibling summary.\nFull output: "),
        "{}",
        later[1]
    );
    let files: Vec<_> = std::fs::read_dir(logger.session_dir().join("trimmed-results"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file_name(), "call_sibling.txt");
    let rows = events(&logger);
    let trim_rows: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "tool_result_trim")
        .collect();
    assert_eq!(trim_rows.len(), 1, "{rows:?}");
    assert_eq!(trim_rows[0]["call_id"], "call_sibling");
}

#[test]
fn tool_result_trim_bypass_multi_file_command_bypasses_whole_result() {
    assert_long_result_bypassed(
        "trim-bypass-multi",
        "cat docs/A9-PLAN.md src/main.rs",
        |cfg| {
            cfg.intelligent_tool_result_trim_bypass_paths =
                vec!["docs/A9-PLAN.md".to_string()];
        },
    );
}

#[test]
fn tool_result_trim_bypass_nonmatching_and_empty_lists_keep_part1_behaviour() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    for (tag, extensions, paths) in [
        ("trim-bypass-empty", Vec::new(), Vec::new()),
        (
            "trim-bypass-nomatch",
            vec![".md".to_string()],
            vec!["docs/A9-PLAN.md".to_string()],
        ),
    ] {
        let tmp = TempDir::new(tag);
        let output = numbered_trim_output(100);
        let script = vec![
            tool_reply(
                &[native_call(0, "call_n", r#"{"command":"cat src/main.rs"}"#)],
                "",
                (10, 2),
            ),
            reply_one_usage(
                "<tool_result_sum call=\"call_n\">Normal summary.</tool_result_sum>\nDone.",
                10,
            ),
            reply_one_usage("later answer", 10),
        ];
        let (cfg, stub, logger, _mock, mut session) = start_trim_session(
            &tmp,
            script,
            std::slice::from_ref(&output),
            |cfg| {
                cfg.intelligent_tool_result_trim_bypass_extensions = extensions.clone();
                cfg.intelligent_tool_result_trim_bypass_paths = paths.clone();
            },
        );
        assert_eq!(send(&mut session, &cfg, "q1"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        let trims = trim_outcomes_of(&outcomes);
        assert_eq!(trims.len(), 1, "{tag}: {outcomes:?}");
        assert_eq!(trims[0].0, "call_n");
        assert_eq!(trims[0].2, "Normal summary.");
        assert_eq!(send(&mut session, &cfg, "q2"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(bodies.len(), 3, "{tag}");
        assert_eq!(
            trim_notes_of(&bodies[1]),
            vec![trim_note_for(&[&canonical_tool_output(&session)])],
            "{tag}"
        );
        assert!(trim_notes_of(&bodies[2]).is_empty(), "{tag}");
        let first = &tool_messages(&bodies[1])[0];
        assert!(first.starts_with("[tool result: call_n]\n"), "{tag}: {first}");
        assert_no_in_result_note(first);
        let later = &tool_messages(&bodies[2])[0];
        assert!(
            later.starts_with("[tool result: call_n]\nNormal summary.\nFull output: "),
            "{tag}: {later}"
        );
        assert!(
            logger.session_dir().join("trimmed-results").exists(),
            "{tag}"
        );
    }
}