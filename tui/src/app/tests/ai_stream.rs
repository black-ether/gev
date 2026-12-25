//! Editor AI panel conversation/stream regressions restored from the
//! retired NEED fetch-stream fixture: payload pinning, cancellation,
//! cancel-claim logging, error history and worker disconnect shapes.

use super::super::ai_panel::AiEntry;
use super::*;
use crate::ai;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

// ---- Payload pin (Full policy) ----

/// The Full-policy first user message for
/// `two_root_model` with the cursor on the file
/// header (target: the first section), byte for
/// byte.
const FULL_FIRST_MESSAGE: &str = "File: two.rs (rust)\n\nOutline:\n>>> 1-3  fn a() {\n    5-7  fn b() {\n\nTarget: two.rs › fn a() { (lines 1-3)\n```rust\nfn a() {\n    x();\n}\n```\n\nQuestion: What does a do?";

#[test]
fn full_policy_first_message_is_byte_pinned() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Plain answer."])]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(m.ai.session.history()[0].content(), FULL_FIRST_MESSAGE);
    let bodies = lock_unpoisoned(&bodies);
    assert_eq!(bodies.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(
        messages[1],
        serde_json::json!({"role": "user", "content": FULL_FIRST_MESSAGE})
    );
}

/// One SSE `data:` payload carrying a reasoning
/// delta.
fn sse_reasoning(text: &str) -> String {
    serde_json::json!({"choices": [{"delta": {"reasoning": text}}]}).to_string()
}

/// The transcript's answer entries as
/// (text, usage_present, cancelled) triples.
fn ai_answer_entries(m: &Model) -> Vec<(String, bool, bool)> {
    m.ai.entries
        .iter()
        .filter_map(|e| match e {
            AiEntry::Answer {
                text,
                usage,
                cancelled,
            } => Some((text.clone(), usage.is_some(), *cancelled)),
            _ => None,
        })
        .collect()
}

/// The transcript's thinking entries as
/// (text, expanded) pairs.
fn ai_thinking_entries(m: &Model) -> Vec<(String, bool)> {
    m.ai.entries
        .iter()
        .filter_map(|e| match e {
            AiEntry::Thinking { text, expanded } => Some((text.clone(), *expanded)),
            _ => None,
        })
        .collect()
}

// ---- Group 1: panel cancel shapes (logging off) ----

#[test]
fn ai_cancel_partial_answer_stays_in_history_marked_cancelled() {
    let url = ai_stub_drip(vec![], &[sse_content("par"), sse_content("tial")]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.streaming(), "the send dispatched a request");
    ai_wait_until(&mut m, "the partial answer to land", |m| {
        ai_answers(m) == vec!["partial".to_string()]
    });
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.streaming(), "Esc cancelled the request");
    // The partial text stays as the transcript's
    // answer entry, marked cancelled, with no
    // usage attached — and no "cancelled" notice
    // is drawn (that notice belongs to the
    // no-answer branch only).
    assert_eq!(
        ai_answer_entries(&m),
        vec![("partial".to_string(), false, true)],
        "partial kept, usage absent, entry marked cancelled"
    );
    assert!(
        ai_notices(&m).is_empty(),
        "no notice for a kept partial: {:?}",
        ai_notices(&m)
    );
    // History: the context question and the partial
    // as the assistant's message.
    assert_eq!(m.ai.session.history().len(), 2);
    assert_eq!(m.ai.session.history()[0].content(), FULL_FIRST_MESSAGE);
    assert!(matches!(
        m.ai.session.history()[1],
        gev_ai::client::Message::Assistant { .. }
    ));
    assert_eq!(m.ai.session.history()[1].content(), "partial");
}

#[test]
fn ai_cancel_before_the_first_token_pops_the_question() {
    // The drip sends a head and nothing else: the
    // request is genuinely in flight but no event
    // has ever arrived.
    let url = ai_stub_drip(vec![], &[]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.streaming(), "the send dispatched a request");
    // Give any (non-)events a chance to arrive.
    for _ in 0..20 {
        m.poll_ai_events();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(ai_answers(&m).is_empty(), "no token ever landed");
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.streaming(), "Esc cancelled the request");
    // With no answer text, the pending question
    // leaves history again — the wire record never
    // holds an unanswered user message from a
    // cancelled turn.
    assert!(
        m.ai.session.history().is_empty(),
        "the pending question was popped: {:?}",
        m.ai.session.history()
    );
    assert!(ai_answer_entries(&m).is_empty(), "no answer entry was created");
    assert_eq!(ai_notices(&m), vec!["cancelled".to_string()]);
}

#[test]
fn ai_cancel_thinking_only_stream_pops_the_question() {
    let url = ai_stub_drip(vec![], &[sse_reasoning("pondering")]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_until(&mut m, "the reasoning fragment to land", |m| {
        ai_thinking_entries(m) == vec![("pondering".to_string(), true)]
    });
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.streaming(), "Esc cancelled the request");
    // Reasoning alone is not an answer: the same
    // history rule as the no-token cancel applies,
    // and the thinking block is left collapsed.
    assert!(m.ai.session.history().is_empty(), "the pending question was popped");
    assert!(ai_answer_entries(&m).is_empty(), "no answer entry was created");
    assert_eq!(
        ai_thinking_entries(&m),
        vec![("pondering".to_string(), false)],
        "the thinking block stays, collapsed"
    );
    assert_eq!(ai_notices(&m), vec!["cancelled".to_string()]);
}

// ---- Group 2: cancel-claim content equivalence ----

#[test]
fn ai_logging_cancel_claim_equals_the_transcript_partial() {
    let url = ai_stub_drip(
        vec![],
        &[sse_reasoning("deep thought"), sse_content("partial answer")],
    );
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let (home, log_dir) = ai_log_home(&url);
    let home_env = EnvRestore::set("HOME", home.as_os_str());
    let log_env = EnvRestore::set("GEV_AI_LOG_DIR", log_dir.as_os_str());
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    drop(log_env);
    assert!(m.ai.session.logger().is_some(), "logging configured → logger created");
    m.ai.input = "Slow question?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_until(&mut m, "the partial answer to land", |m| {
        ai_answers(m) == vec!["partial answer".to_string()]
    });
    assert_eq!(
        ai_thinking_entries(&m),
        vec![("deep thought".to_string(), true)],
        "the reasoning fragment landed too"
    );
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.streaming(), "Esc cancelled the request");
    // The transcript side of the equivalence: the
    // partial is the answer entry, marked
    // cancelled; the thinking entry is collapsed.
    assert_eq!(
        ai_answer_entries(&m),
        vec![("partial answer".to_string(), false, true)]
    );
    assert_eq!(
        ai_thinking_entries(&m),
        vec![("deep thought".to_string(), false)]
    );
    assert_eq!(m.ai.session.history().len(), 2);
    assert!(matches!(
        m.ai.session.history()[1],
        gev_ai::client::Message::Assistant { .. }
    ));
    assert_eq!(m.ai.session.history()[1].content(), "partial answer");
    // The claim side: the panel-claimed request_end
    // records exactly what the transcript holds —
    // this is the property the A5 session
    // accumulator must reproduce from its own
    // buffers.
    let session = only_session_dir(&log_dir);
    let events = read_log_events(&session);
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        ["session_start", "metadata_update", "turn_start", "request_start", "request_end", "turn_end"],
        "the claimed cancel still closes its records in order"
    );
    assert_eq!(events[4]["outcome"], "cancelled");
    assert_eq!(events[5]["outcome"], "cancelled");
    let resp: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(session.join("payloads/t1-r1-response.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(resp["partial"], true, "the claimed response is marked partial");
    assert_eq!(
        resp["content"], "partial answer",
        "the claim's content equals the transcript's answer text"
    );
    assert_eq!(
        resp["reasoning"], "deep thought",
        "the claim's reasoning equals the transcript's thinking text"
    );
    std::fs::remove_dir_all(&home).ok();
}

// ---- Group 5: the error-arm history rule ----

#[test]
fn ai_error_reply_leaves_the_question_without_an_assistant_message() {
    let err_body = r#"{"error":{"message":"boom"}}"#;
    let err = format!(
        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        err_body.len(),
        err_body
    );
    let (url, bodies) = ai_stub_recording(vec![err, ai_sse(&["Second answer."])]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(!m.ai.streaming());
    assert_eq!(
        ai_notices(&m),
        vec!["error — HTTP 500: boom".to_string()],
        "the provider's error surfaces as a notice"
    );
    assert!(ai_answers(&m).is_empty(), "no answer entry for an errored turn");
    // The asymmetry, pinned: the question STAYS in
    // history with no assistant message after it.
    assert_eq!(m.ai.session.history().len(), 1);
    assert!(matches!(
        m.ai.session.history()[0],
        gev_ai::client::Message::User(_)
    ));
    assert_eq!(m.ai.session.history()[0].content(), FULL_FIRST_MESSAGE);
    // The next send's payload reflects exactly
    // that: system, the unanswered question, the
    // new question — no phantom assistant turn.
    m.ai.input = "Second question?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["Second answer.".to_string()]);
    assert_eq!(m.ai.session.history().len(), 3);
    let bodies = lock_unpoisoned(&bodies);
    assert_eq!(bodies.len(), 2);
    let first: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    let second: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
    assert_eq!(
        second["messages"],
        serde_json::json!([
            first["messages"][0],
            {"role": "user", "content": FULL_FIRST_MESSAGE},
            {"role": "user", "content": "Second question?"}
        ]),
        "the follow-up request carries the unanswered question verbatim"
    );
}

// ---- Group 6: worker disconnect at the drain ----

#[test]
fn ai_worker_disconnect_surfaces_the_unexpected_end_notice() {
    // Pinned at the drain level with a dropped
    // receiver (the sanctioned substitute for a
    // panicking worker, which a stub cannot
    // reproduce): the channel disconnects without
    // a Done, and the drain must surface the
    // notice and finish the turn, never hang.
    let mut m = two_root_model();
    open_ai(&mut m, "http://127.0.0.1:9/v1");
    m.ai.session.seed_history(ai::ChatMessage::user("q".to_string()));
    m.ai.entries.push(AiEntry::Thinking {
        text: "pondering".to_string(),
        expanded: true,
    });
    let (tx, rx) = std::sync::mpsc::channel::<ai::AiEvent>();
    drop(tx);
    m.ai.session
        .install_request(rx, Arc::new(AtomicBool::new(false)));
    assert!(m.ai.streaming(), "a request is in flight");
    m.poll_ai_events();
    assert!(!m.ai.streaming(), "the disconnect finished the turn");
    assert_eq!(
        ai_notices(&m),
        vec!["error — the request ended unexpectedly".to_string()]
    );
    assert_eq!(
        ai_thinking_entries(&m),
        vec![("pondering".to_string(), false)],
        "the thinking block is collapsed as the turn closes"
    );
    // History is untouched by the disconnect arm:
    // the user message stays, no assistant added.
    assert_eq!(m.ai.session.history().len(), 1);
    assert!(matches!(
        m.ai.session.history()[0],
        gev_ai::client::Message::User(_)
    ));
}

// ---- Transcript entry indices after a disconnect ----

#[test]
fn ai_disconnect_resets_entry_indices_for_the_next_send() {
    // The Disconnected arm resets the panel's
    // thinking/answer entry indices with its notice,
    // like every other terminal arm (Notice,
    // completion, error and cancel all reset or take
    // them). The next send's deltas therefore start
    // fresh entries instead of resolving the dead
    // turn's indices and appending to its entries.
    // (The defect this guards was display-only since
    // A5d: history and the cancel claim read the
    // session's accumulators, not the entries.)
    let reasoning = sse_reasoning("second thought");
    let content = sse_content("Second answer.");
    let url = ai_stub(vec![ai_sse_events(&[
        reasoning.as_str(),
        content.as_str(),
    ])]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    // First turn, driven at the drain level (the
    // sanctioned disconnect pattern, as in the pin
    // above): reasoning and answer deltas land,
    // creating the thinking and answer entries and
    // setting both entry indices.
    m.ai.session
        .seed_history(ai::ChatMessage::user("First question?".to_string()));
    m.ai.entries
        .push(AiEntry::Question("First question?".to_string()));
    let (tx, rx) = std::sync::mpsc::channel::<ai::AiEvent>();
    tx.send(ai::AiEvent::Reasoning("pondering".to_string()))
        .unwrap();
    tx.send(ai::AiEvent::Token("First answer.".to_string()))
        .unwrap();
    m.ai.session
        .install_request(rx, Arc::new(AtomicBool::new(false)));
    m.poll_ai_events();
    assert_eq!(
        ai_thinking_entries(&m),
        vec![("pondering".to_string(), true)]
    );
    assert_eq!(ai_answers(&m), vec!["First answer.".to_string()]);
    // The worker vanishes: the channel disconnects
    // without a Done. The turn ends with the notice
    // and a collapsed thinking block — and the entry
    // indices are reset with the notice.
    drop(tx);
    m.poll_ai_events();
    assert!(!m.ai.streaming(), "the disconnect finished the turn");
    assert_eq!(
        ai_notices(&m),
        vec!["error — the request ended unexpectedly".to_string()]
    );
    assert_eq!(
        ai_thinking_entries(&m),
        vec![("pondering".to_string(), false)],
        "the disconnect collapsed the thinking block"
    );
    // Second turn, sent for real against the stub.
    m.ai.input = "Second question?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.streaming(), "the second send dispatched a request");
    ai_wait_idle(&mut m);
    // Each turn has its OWN thinking and answer
    // entries: the second turn's reasoning and answer
    // started fresh entries below its question,
    // leaving the first turn's entries exactly as
    // the disconnect left them.
    assert_eq!(
        ai_thinking_entries(&m),
        vec![
            ("pondering".to_string(), false),
            ("second thought".to_string(), false)
        ],
        "the second turn's reasoning got its own entry"
    );
    assert_eq!(
        ai_answers(&m),
        vec![
            "First answer.".to_string(),
            "Second answer.".to_string()
        ],
        "the second turn's answer got its own entry"
    );
}

#[test]
fn editor_shell_capability_without_executor_advertises_shell() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Plain editor answer."])]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    let mut cfg = ai_test_config(&url);
    cfg.capabilities.shell = true;
    m.ai.session.set_config(cfg);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["Plain editor answer.".to_string()]);
    let bodies = lock_unpoisoned(&bodies);
    assert_eq!(bodies.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(
        body["tools"][0]["function"]["name"], "shell",
        "editor advertises SHELL when the capability is enabled"
    );
}

#[test]
fn editor_tool_free_turn_rejects_an_unsolicited_native_call() {
    let event = serde_json::json!({
        "choices": [{
            "delta": {"tool_calls": [{
                "index": 0, "id": "call_fixture", "type": "function",
                "function": {"name": "shell", "arguments": "{\"command\":\"echo nope\"}"},
            }]},
            "finish_reason": "tool_calls",
        }]
    })
    .to_string();
    let url = ai_stub(vec![ai_sse_events(&[&event])]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    let mut cfg = ai_test_config(&url);
    cfg.capabilities.shell = false;
    m.ai.session.set_config(cfg);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(ai_answers(&m).is_empty(), "no assistant answer committed");
    assert!(
        ai_notices(&m)
            .iter()
            .any(|notice| notice.contains("unsolicited tool call")),
        "{:?}",
        ai_notices(&m)
    );
    assert_eq!(m.ai.session.history().len(), 1);
    assert!(matches!(
        m.ai.session.history()[0],
        gev_ai::client::Message::User(_)
    ));
}
