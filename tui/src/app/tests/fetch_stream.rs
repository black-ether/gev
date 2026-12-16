use super::super::ai_panel::AiEntry;
use super::*;
use crate::ai;
use crate::outline::finish;
use rrg::model::{Section, Stats, Tier};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

// ------------------------------------------------
// A4 characterization: the NEED fetch resolution
// (`ai_fetch`) pinned end-to-end through the panel
// — the exact chunk that re-enters history and the
// exact transcript notice — for all three NEED
// forms, before the host-document seam is cut.
// Expectations are literals derived from the
// fixture documents, never from the code under
// test.
// ------------------------------------------------

/// A fixture model over `src` with an authored
/// section tree (the `two_root_model` pattern,
/// parameterized).
fn fetch_fixture(path: &str, src: &str, sections: Vec<Section>) -> Model {
    let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
    let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
    let outline = FileOutline {
        path: path.to_string(),
        lang: "rust".to_string(),
        total_lines: lines.len(),
        tier: Tier::Generic,
        hash: String::new(),
        sections,
        stats,
        fallback_reason: None,
        lang_unknown: false,
    };
    Model::new(finish(outline, lines))
}

/// Drive one NEED fetch through the panel: the
/// stub replies with `need_reply`, then a final
/// answer. Returns (the fetched chunk exactly as
/// it entered history, the transcript notice).
fn fetch_round(m: &mut Model, need_reply: &str) -> (String, String) {
    let url = ai_stub(vec![ai_sse(&[need_reply]), ai_sse(&["Done."])]);
    open_ai(m, &url);
    m.ai.input = "q".to_string();
    m.ai.input_cursor = 1;
    press(m, KeyCode::Enter);
    ai_wait_idle(m);
    assert_eq!(
        m.ai.session.history().len(),
        4,
        "context question, NEED reply, fetched chunk, answer"
    );
    assert_eq!(ai_answers(m), vec!["Done.".to_string()]);
    let notices = ai_notices(m);
    assert_eq!(notices.len(), 1, "exactly the fetch notice: {notices:?}");
    (m.ai.session.history()[2].content.clone(), notices.into_iter().next().unwrap())
}

const FETCH_NESTED_SRC: &str = "fn outer() {\n    setup();\n    fn inner() {\n        deep();\n    }\n}\nfn other() {\n    z();\n}\n";

fn fetch_nested_model() -> Model {
    let mut outer = Section::new("fn", "fn outer() {", 1, 6);
    outer.children = vec![Section::new("fn", "fn inner() {", 3, 5)];
    fetch_fixture(
        "nested.rs",
        FETCH_NESTED_SRC,
        vec![outer, Section::new("fn", "fn other() {", 7, 9)],
    )
}

// ---- NEED: lines ----

#[test]
fn fetch_lines_in_range_returns_the_numbered_slice() {
    let mut m = two_root_model();
    let (content, notice) = fetch_round(&mut m, "NEED: lines 2-3");
    assert_eq!(content, "[gev fetched: lines 2–3]\n2:     x();\n3: }");
    assert_eq!(notice, "fetching lines 2–3 · +2 lines");
}

#[test]
fn fetch_lines_reversed_range_is_normalized() {
    let mut m = two_root_model();
    let (content, notice) = fetch_round(&mut m, "NEED: lines 3-2");
    assert_eq!(content, "[gev fetched: lines 2–3]\n2:     x();\n3: }");
    assert_eq!(notice, "fetching lines 2–3 · +2 lines");
}

#[test]
fn fetch_lines_single_number_fetches_that_line() {
    let mut m = two_root_model();
    let (content, notice) = fetch_round(&mut m, "NEED: lines 5");
    assert_eq!(content, "[gev fetched: lines 5–5]\n5: fn b() {");
    assert_eq!(notice, "fetching lines 5–5 · +1 lines");
}

#[test]
fn fetch_lines_first_and_last_line() {
    let mut m = two_root_model();
    let (content, _) = fetch_round(&mut m, "NEED: lines 1-1");
    assert_eq!(content, "[gev fetched: lines 1–1]\n1: fn a() {");
    let mut m = two_root_model();
    let (content, _) = fetch_round(&mut m, "NEED: lines 7-7");
    assert_eq!(content, "[gev fetched: lines 7–7]\n7: }");
}

#[test]
fn fetch_lines_past_eof_clamps_to_the_file_end() {
    let mut m = two_root_model();
    let (content, notice) = fetch_round(&mut m, "NEED: lines 6-99");
    assert_eq!(content, "[gev fetched: lines 6–7]\n6:     y();\n7: }");
    assert_eq!(notice, "fetching lines 6–7 · +2 lines");
}

#[test]
fn fetch_lines_outside_the_file_reports_its_length() {
    let mut m = two_root_model();
    let (content, notice) = fetch_round(&mut m, "NEED: lines 8-9");
    assert_eq!(
        content,
        "[gev fetched: lines 8–9]\nThat range is outside the file (7 lines)."
    );
    assert_eq!(notice, "fetching lines 8–9 · nothing found");
}

#[test]
fn fetch_lines_blank_line_keeps_its_number_prefix() {
    let mut m = two_root_model();
    let (content, notice) = fetch_round(&mut m, "NEED: lines 4-4");
    // Line 4 is blank: the numbered chunk line is
    // the bare prefix, trailing space included.
    assert_eq!(content, "[gev fetched: lines 4–4]\n4: ");
    assert_eq!(notice, "fetching lines 4–4 · +1 lines");
}

// ---- NEED: section ----

#[test]
fn fetch_section_by_full_breadcrumb_path() {
    let mut m = fetch_nested_model();
    let (content, notice) = fetch_round(
        &mut m,
        "NEED: section \"fn outer() { > fn inner() {\"",
    );
    assert_eq!(
        content,
        "[gev fetched: section \"fn outer() { > fn inner() {\" (lines 3–5)]\n3:     fn inner() {\n4:         deep();\n5:     }"
    );
    assert_eq!(
        notice,
        "fetching section \"fn outer() { > fn inner() {\" · +3 lines"
    );
}

#[test]
fn fetch_section_by_unique_leaf_name() {
    let mut m = fetch_nested_model();
    let (content, notice) = fetch_round(&mut m, "NEED: section \"fn inner() {\"");
    // The header names the path as requested (the
    // bare leaf), while the chunk is the matched
    // section's range.
    assert_eq!(
        content,
        "[gev fetched: section \"fn inner() {\" (lines 3–5)]\n3:     fn inner() {\n4:         deep();\n5:     }"
    );
    assert_eq!(notice, "fetching section \"fn inner() {\" · +3 lines");
}

#[test]
fn fetch_section_unquoted_name() {
    let mut m = fetch_nested_model();
    let (content, notice) = fetch_round(&mut m, "NEED: section fn other() {");
    assert_eq!(
        content,
        "[gev fetched: section \"fn other() {\" (lines 7–9)]\n7: fn other() {\n8:     z();\n9: }"
    );
    assert_eq!(notice, "fetching section \"fn other() {\" · +3 lines");
}

#[test]
fn fetch_section_no_match_lists_available_sections() {
    let mut m = two_root_model();
    let (content, notice) = fetch_round(&mut m, "NEED: section \"fn nope() {\"");
    assert_eq!(
        content,
        "[gev fetched: section \"fn nope() {\"]\nNo section matches that path. Sections include:\nfn a() {\nfn b() {"
    );
    assert_eq!(notice, "fetching section \"fn nope() {\" · nothing found");
}

#[test]
fn fetch_section_ambiguous_leaf_name_matches_nothing() {
    let src = "fn left() {\n    fn inner() {\n        l();\n    }\n}\nfn right() {\n    fn inner() {\n        r();\n    }\n}\n";
    let mut left = Section::new("fn", "fn left() {", 1, 5);
    left.children = vec![Section::new("fn", "fn inner() {", 2, 4)];
    let mut right = Section::new("fn", "fn right() {", 6, 10);
    right.children = vec![Section::new("fn", "fn inner() {", 7, 9)];
    let mut m = fetch_fixture("ambig.rs", src, vec![left, right]);
    let (content, notice) = fetch_round(&mut m, "NEED: section \"fn inner() {\"");
    // Two sections share the leaf name, so the
    // fallback refuses and the reply lists every
    // breadcrumb path in tree order.
    assert_eq!(
        content,
        "[gev fetched: section \"fn inner() {\"]\nNo section matches that path. Sections include:\nfn left() {\nfn left() { > fn inner() {\nfn right() {\nfn right() { > fn inner() {"
    );
    assert_eq!(notice, "fetching section \"fn inner() {\" · nothing found");
}

#[test]
fn fetch_section_listing_truncates_at_twenty() {
    let names: Vec<String> = (1..=25).map(|i| format!("fn s{i:02}() {{}}")).collect();
    let src = names
        .iter()
        .map(|n| format!("{n}\n"))
        .collect::<String>();
    let sections: Vec<Section> = names
        .iter()
        .enumerate()
        .map(|(i, n)| Section::new("fn", n, i + 1, i + 1))
        .collect();
    let mut m = fetch_fixture("many.rs", &src, sections);
    let (content, notice) = fetch_round(&mut m, "NEED: section \"fn absent() {\"");
    let listing = names[..20].join("\n");
    assert_eq!(
        content,
        format!(
            "[gev fetched: section \"fn absent() {{\"]\nNo section matches that path. Sections include:\n{listing}"
        )
    );
    assert_eq!(notice, "fetching section \"fn absent() {\" · nothing found");
}

#[test]
fn fetch_section_range_is_clamped_by_the_load_pipeline() {
    // Characterization finding: an authored range
    // past EOF (1–99 over a 3-line file) never
    // reaches the fetch — `outline::finish` clamps
    // every section into the file at load time, so
    // the header reports the clamped range and the
    // chunk is the whole file.
    let mut m = fetch_fixture(
        "short.rs",
        "fn a() {\n    x();\n}\n",
        vec![Section::new("fn", "fn a() {", 1, 99)],
    );
    let (content, notice) = fetch_round(&mut m, "NEED: section \"fn a() {\"");
    assert_eq!(
        content,
        "[gev fetched: section \"fn a() {\" (lines 1–3)]\n1: fn a() {\n2:     x();\n3: }"
    );
    assert_eq!(notice, "fetching section \"fn a() {\" · +3 lines");
}

#[test]
fn fetch_section_starting_past_eof_is_clamped_to_the_last_line() {
    let mut outer = Section::new("fn", "fn outer() {", 1, 6);
    outer.children = vec![Section::new("fn", "fn inner() {", 3, 5)];
    let mut m = fetch_fixture(
        "nested.rs",
        FETCH_NESTED_SRC,
        vec![
            outer,
            Section::new("fn", "fn other() {", 7, 9),
            Section::new("fn", "fn ghost() {", 20, 22),
        ],
    );
    let (content, notice) = fetch_round(&mut m, "NEED: section \"fn ghost() {\"");
    // Same clamp, at the range's start: the
    // authored 20–22 collapses to the file's last
    // line (9–9) at load time, so the fetch
    // returns that line — the fetch's own
    // past-EOF handling is unreachable through
    // the panel today.
    assert_eq!(
        content,
        "[gev fetched: section \"fn ghost() {\" (lines 9–9)]\n9: }"
    );
    assert_eq!(notice, "fetching section \"fn ghost() {\" · +1 lines");
}

#[test]
fn fetch_section_end_before_start_fetches_the_start_line() {
    let mut m = fetch_fixture(
        "two.rs",
        TWO_ROOT_SRC,
        vec![
            Section::new("fn", "fn a() {", 1, 3),
            Section::new("fn", "fn b() {", 5, 3),
        ],
    );
    let (content, notice) = fetch_round(&mut m, "NEED: section \"fn b() {\"");
    assert_eq!(
        content,
        "[gev fetched: section \"fn b() {\" (lines 5–5)]\n5: fn b() {"
    );
    assert_eq!(notice, "fetching section \"fn b() {\" · +1 lines");
}

// ---- NEED: find ----

#[test]
fn fetch_find_returns_matching_lines_numbered() {
    let mut m = two_root_model();
    let (content, notice) = fetch_round(&mut m, "NEED: find \"x();\"");
    assert_eq!(content, "[gev fetched: find \"x();\"]\n2:     x();");
    assert_eq!(notice, "fetching find \"x();\" · +1 lines");
}

#[test]
fn fetch_find_no_matches() {
    let mut m = two_root_model();
    let (content, notice) = fetch_round(&mut m, "NEED: find \"absent\"");
    assert_eq!(
        content,
        "[gev fetched: find \"absent\"]\nNo matches in this file."
    );
    assert_eq!(notice, "fetching find \"absent\" · nothing found");
}

const ZZ_SRC: &str = "fn a() {\n    zz zz zz\n}\nfn b() {\n    zz\n}\n";

fn zz_model() -> Model {
    fetch_fixture(
        "zz.rs",
        ZZ_SRC,
        vec![
            Section::new("fn", "fn a() {", 1, 3),
            Section::new("fn", "fn b() {", 4, 6),
        ],
    )
}

#[test]
fn fetch_find_dedupes_lines_with_multiple_matches() {
    let mut m = zz_model();
    let (content, notice) = fetch_round(&mut m, "NEED: find \"zz\"");
    // Line 2 matches three times; it is fetched
    // once. Each matching line appears exactly
    // once, in file order.
    assert_eq!(
        content,
        "[gev fetched: find \"zz\"]\n2:     zz zz zz\n5:     zz"
    );
    assert_eq!(notice, "fetching find \"zz\" · +2 lines");
}

#[test]
fn fetch_find_uppercase_query_is_case_sensitive() {
    let mut m = zz_model();
    let (content, notice) = fetch_round(&mut m, "NEED: find \"ZZ\"");
    assert_eq!(
        content,
        "[gev fetched: find \"ZZ\"]\nNo matches in this file."
    );
    assert_eq!(notice, "fetching find \"ZZ\" · nothing found");
}

#[test]
fn fetch_find_caps_at_fifty_lines_and_reports_the_rest() {
    let src = (1..=60)
        .map(|i| format!("needle {i}\n"))
        .collect::<String>();
    let mut m = fetch_fixture(
        "needles.rs",
        &src,
        vec![Section::new("fn", "all", 1, 60)],
    );
    let (content, notice) = fetch_round(&mut m, "NEED: find \"needle\"");
    let mut parts: Vec<String> = (1..=50)
        .map(|i| format!("{i}: needle {i}"))
        .collect();
    parts.push("… and 10 more matching lines".to_string());
    assert_eq!(
        content,
        format!("[gev fetched: find \"needle\"]\n{}", parts.join("\n"))
    );
    // The count is the lines shown (50), not the
    // total matched (60) and not the content's
    // line count (the "more" line is extra).
    assert_eq!(notice, "fetching find \"needle\" · +50 lines");
}

#[test]
fn fetch_find_exactly_fifty_matches_has_no_more_line() {
    let src = (1..=50)
        .map(|i| format!("needle {i}\n"))
        .collect::<String>();
    let mut m = fetch_fixture(
        "needles.rs",
        &src,
        vec![Section::new("fn", "all", 1, 50)],
    );
    let (content, notice) = fetch_round(&mut m, "NEED: find \"needle\"");
    let parts: Vec<String> = (1..=50)
        .map(|i| format!("{i}: needle {i}"))
        .collect();
    assert_eq!(
        content,
        format!("[gev fetched: find \"needle\"]\n{}", parts.join("\n"))
    );
    assert_eq!(notice, "fetching find \"needle\" · +50 lines");
}

// ---- Payload pins (Full policy) ----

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
    assert_eq!(m.ai.session.history()[0].content, FULL_FIRST_MESSAGE);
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

#[test]
fn fetch_round_second_request_is_byte_pinned() {
    let (url, bodies) = ai_stub_recording(vec![
        ai_sse(&["NEED: lines 1-2"]),
        ai_sse(&["Fetched answer."]),
    ]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let bodies = lock_unpoisoned(&bodies);
    assert_eq!(bodies.len(), 2);
    let first: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    let second: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
    // The follow-up request is the stable system
    // prefix, the first message, the NEED reply
    // itself, and the fetched chunk as a user
    // message — nothing else, byte for byte.
    assert_eq!(
        second["messages"],
        serde_json::json!([
            first["messages"][0],
            {"role": "user", "content": FULL_FIRST_MESSAGE},
            {"role": "assistant", "content": "NEED: lines 1-2"},
            {"role": "user", "content": "[gev fetched: lines 1–2]\n1: fn a() {\n2:     x();"}
        ])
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
    assert_eq!(m.ai.session.history()[0].content, FULL_FIRST_MESSAGE);
    assert_eq!(m.ai.session.history()[1].role, "assistant");
    assert_eq!(m.ai.session.history()[1].content, "partial");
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

#[test]
fn ai_cancel_during_a_need_rounds_second_request() {
    let url = ai_stub_drip(
        vec![ai_sse(&["NEED: lines 1-2"])],
        &[sse_content("part")],
    );
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    // The NEED round completes its fetch and the
    // follow-up request starts streaming.
    ai_wait_until(&mut m, "the follow-up request's partial token", |m| {
        ai_answers(m) == vec!["part".to_string()]
    });
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.streaming(), "Esc cancelled the follow-up request");
    // The fetched chunk stays in history; the
    // partial follow-up answer is kept by the same
    // rule as any partial.
    assert_eq!(m.ai.session.history().len(), 4);
    assert_eq!(m.ai.session.history()[0].content, FULL_FIRST_MESSAGE);
    assert_eq!(m.ai.session.history()[1].role, "assistant");
    assert_eq!(m.ai.session.history()[1].content, "NEED: lines 1-2");
    assert!(
        m.ai.session.history()[2].content.starts_with("[gev fetched: lines 1–2]"),
        "the fetched chunk stayed: {}",
        m.ai.session.history()[2].content
    );
    assert_eq!(m.ai.session.history()[3].role, "assistant");
    assert_eq!(m.ai.session.history()[3].content, "part");
    assert_eq!(
        ai_answer_entries(&m),
        vec![("part".to_string(), false, true)],
        "the follow-up partial is the only answer entry, marked cancelled"
    );
    assert_eq!(
        ai_notices(&m),
        vec!["fetching lines 1–2 · +2 lines".to_string()],
        "only the fetch notice; no cancelled notice for a kept partial"
    );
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
    assert_eq!(m.ai.session.history()[1].role, "assistant");
    assert_eq!(m.ai.session.history()[1].content, "partial answer");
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

// ---- Group 3: multi-round NEED chain ----

#[test]
fn need_chain_two_rounds_pins_second_and_third_request_bodies() {
    let (url, bodies) = ai_stub_recording(vec![
        ai_sse(&["NEED: lines 1-2"]),
        ai_sse(&["NEED: lines 5-6"]),
        ai_sse(&["Final answer."]),
    ]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let bodies = lock_unpoisoned(&bodies);
    assert_eq!(bodies.len(), 3, "two fetches → three requests");
    let first: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    let second: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
    let third: serde_json::Value = serde_json::from_slice(&bodies[2]).unwrap();
    let chunk1 = "[gev fetched: lines 1–2]\n1: fn a() {\n2:     x();";
    let chunk2 = "[gev fetched: lines 5–6]\n5: fn b() {\n6:     y();";
    // The second request: system, first message,
    // first NEED reply, first fetched chunk.
    assert_eq!(
        second["messages"],
        serde_json::json!([
            first["messages"][0],
            {"role": "user", "content": FULL_FIRST_MESSAGE},
            {"role": "assistant", "content": "NEED: lines 1-2"},
            {"role": "user", "content": chunk1}
        ])
    );
    // The third request appends the second round
    // in the same shape — nothing else, byte for
    // byte.
    assert_eq!(
        third["messages"],
        serde_json::json!([
            first["messages"][0],
            {"role": "user", "content": FULL_FIRST_MESSAGE},
            {"role": "assistant", "content": "NEED: lines 1-2"},
            {"role": "user", "content": chunk1},
            {"role": "assistant", "content": "NEED: lines 5-6"},
            {"role": "user", "content": chunk2}
        ])
    );
    drop(bodies);
    assert_eq!(
        ai_notices(&m),
        vec![
            "fetching lines 1–2 · +2 lines".to_string(),
            "fetching lines 5–6 · +2 lines".to_string()
        ],
        "both fetch notices, in order"
    );
    assert_eq!(ai_answers(&m), vec!["Final answer.".to_string()]);
    assert_eq!(m.ai.session.history().len(), 6);
    assert_eq!(m.ai.session.history()[5].role, "assistant");
    assert_eq!(m.ai.session.history()[5].content, "Final answer.");
}

// ---- Group 4: cap exhaustion (the observed sequence) ----

/// The must-answer injection, verbatim as the
/// panel appends it when the fetch rounds run
/// out.
const MUST_ANSWER_INJECTION: &str = "You have used all your fetches for this question. Answer with what you have, and say what you could not verify.";

#[test]
fn fetch_cap_exhaustion_pins_the_actual_sequence() {
    // The observed state machine (MAX_FETCH_ROUNDS
    // = 4): NEED replies 1–4 each fetch (rounds
    // 0→4); the FIFTH NEED reply finds the rounds
    // spent, so the injection — not a fetch —
    // follows it; the SIXTH reply is then accepted
    // as the final answer even though it contains
    // a NEED line. Six requests in total.
    let (url, bodies) = ai_stub_recording(vec![
        ai_sse(&["NEED: lines 1-1"]),
        ai_sse(&["NEED: lines 2-2"]),
        ai_sse(&["NEED: lines 3-3"]),
        ai_sse(&["NEED: lines 5-5"]),
        ai_sse(&["NEED: lines 6-6"]),
        ai_sse(&["Final answer.\nNEED: lines 7-7"]),
    ]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let bodies = lock_unpoisoned(&bodies);
    assert_eq!(
        bodies.len(),
        6,
        "four fetches + the cap-triggering reply + the must-answer request"
    );
    let parsed: Vec<serde_json::Value> = bodies
        .iter()
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    let system = parsed[0]["messages"][0].clone();
    let msg = |role: &str, content: &str| serde_json::json!({"role": role, "content": content});
    let c1 = "[gev fetched: lines 1–1]\n1: fn a() {";
    let c2 = "[gev fetched: lines 2–2]\n2:     x();";
    let c3 = "[gev fetched: lines 3–3]\n3: }";
    let c4 = "[gev fetched: lines 5–5]\n5: fn b() {";
    // Request 5 goes out after the FOURTH fetch:
    // four NEED/chunk rounds behind it.
    assert_eq!(
        parsed[4]["messages"],
        serde_json::json!([
            system,
            msg("user", FULL_FIRST_MESSAGE),
            msg("assistant", "NEED: lines 1-1"),
            msg("user", c1),
            msg("assistant", "NEED: lines 2-2"),
            msg("user", c2),
            msg("assistant", "NEED: lines 3-3"),
            msg("user", c3),
            msg("assistant", "NEED: lines 5-5"),
            msg("user", c4)
        ]),
        "the fifth request still fetches — the cap has not bitten yet"
    );
    // Request 6: the fifth NEED reply stayed as an
    // assistant message and the injection follows
    // it as the last user message, byte for byte.
    assert_eq!(
        parsed[5]["messages"],
        serde_json::json!([
            system,
            msg("user", FULL_FIRST_MESSAGE),
            msg("assistant", "NEED: lines 1-1"),
            msg("user", c1),
            msg("assistant", "NEED: lines 2-2"),
            msg("user", c2),
            msg("assistant", "NEED: lines 3-3"),
            msg("user", c3),
            msg("assistant", "NEED: lines 5-5"),
            msg("user", c4),
            msg("assistant", "NEED: lines 6-6"),
            msg("user", MUST_ANSWER_INJECTION)
        ]),
        "the injection is the sixth request's last user message"
    );
    drop(bodies);
    // History mirrors the wire: the cap-triggering
    // NEED reply is a committed assistant message,
    // the injection follows it, and the final
    // reply — NEED line and all — closes the turn.
    assert_eq!(m.ai.session.history().len(), 12);
    assert_eq!(m.ai.session.history()[9].role, "assistant");
    assert_eq!(m.ai.session.history()[9].content, "NEED: lines 6-6");
    assert_eq!(m.ai.session.history()[10].role, "user");
    assert_eq!(m.ai.session.history()[10].content, MUST_ANSWER_INJECTION);
    assert_eq!(m.ai.session.history()[11].role, "assistant");
    assert_eq!(m.ai.session.history()[11].content, "Final answer.\nNEED: lines 7-7");
    // Transcript: exactly four fetch notices (the
    // fifth NEED reply fetched nothing); the
    // cap-triggering NEED reply's entry is NOT
    // removed (only fetched NEED replies are), and
    // the final answer stands verbatim.
    assert_eq!(
        ai_notices(&m),
        vec![
            "fetching lines 1–1 · +1 lines".to_string(),
            "fetching lines 2–2 · +1 lines".to_string(),
            "fetching lines 3–3 · +1 lines".to_string(),
            "fetching lines 5–5 · +1 lines".to_string()
        ]
    );
    assert_eq!(
        ai_answers(&m),
        vec![
            "NEED: lines 6-6".to_string(),
            "Final answer.\nNEED: lines 7-7".to_string()
        ],
        "the un-fetched NEED reply and the final answer both stay as answers"
    );
}

#[test]
fn fetch_cap_exhaustion_turn_ends_cap_stopped_under_logging() {
    let url = ai_stub(vec![
        ai_sse(&["NEED: lines 1-1"]),
        ai_sse(&["NEED: lines 2-2"]),
        ai_sse(&["NEED: lines 3-3"]),
        ai_sse(&["NEED: lines 5-5"]),
        ai_sse(&["NEED: lines 6-6"]),
        ai_sse(&["Final answer.\nNEED: lines 7-7"]),
    ]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let (home, log_dir) = ai_log_home(&url);
    let home_env = EnvRestore::set("HOME", home.as_os_str());
    let log_env = EnvRestore::set("GEV_AI_LOG_DIR", log_dir.as_os_str());
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    drop(log_env);
    assert!(m.ai.session.logger().is_some(), "logging configured → logger created");
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(
        ai_answers(&m),
        vec![
            "NEED: lines 6-6".to_string(),
            "Final answer.\nNEED: lines 7-7".to_string()
        ],
        "the same sequence ran under logging"
    );
    let session = only_session_dir(&log_dir);
    let events = read_log_events(&session);
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    let mut expected = vec!["session_start", "metadata_update", "turn_start"];
    for _ in 0..4 {
        expected.extend(["request_start", "request_end", "retrieval"]);
    }
    expected.extend(["request_start", "request_end", "request_start", "request_end", "turn_end"]);
    assert_eq!(kinds, expected, "four retrievals across six requests, in order");
    assert_eq!(events[1]["title"], "What does a do?");
    let turn = events.last().unwrap();
    assert_eq!(turn["outcome"], "cap_stopped");
    assert_eq!(turn["requests"], 6);
    assert_eq!(turn["need_rounds"], 4);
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
    assert_eq!(m.ai.session.history()[0].role, "user");
    assert_eq!(m.ai.session.history()[0].content, FULL_FIRST_MESSAGE);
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
    assert_eq!(m.ai.session.history()[0].role, "user");
}

// ---- Transcript entry indices after a disconnect
// (the stale-index fix, rrg-stale-index-fix-brief.md:
// characterized first in a2abcbb, where this test
// pinned the defective append-to-old-entries
// behavior; the fix flipped exactly the two
// expectations at the end) ----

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
