use super::*;
use crate::ailog;
use crate::outline::finish;
use rrg::model::{Section, Stats, Tier};

#[test]
fn need_shaped_reply_is_an_ordinary_final_answer() {
    // Retired NEED syntax is ordinary response text: no retrieval
    // runs and history holds exactly the question and the reply.
    let url = ai_stub(vec![ai_sse(&["NEED: lines 1-2"])]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.streaming(), "the send dispatched a request");
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["NEED: lines 1-2".to_string()]);
    assert!(
        ai_notices(&m).iter().all(|n| !n.contains("fetching")),
        "no retrieval ran: {:?}",
        ai_notices(&m)
    );
    assert_eq!(m.ai.session.history().len(), 2);
    assert_eq!(m.ai.session.history()[1].content(), "NEED: lines 1-2");
}

#[test]
fn ai_send_over_the_cap_warns_once_then_sends() {
    let url = ai_stub(vec![ai_sse(&["Big answer."])]);
    // A ~40k-char section: the assembled request
    // estimates well over the ~8k soft cap.
    let big = "x".repeat(40_000);
    let src = format!("fn a() {{\n    {big}\n}}\n");
    let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
    let sections = vec![Section::new("fn", "fn a() {", 1, 3)];
    let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
    let outline = FileOutline {
        path: "big.rs".to_string(),
        lang: "rust".to_string(),
        total_lines: lines.len(),
        tier: Tier::Generic,
        hash: String::new(),
        sections,
        stats,
        fallback_reason: None,
        lang_unknown: false,
    };
    let mut m = Model::new(finish(outline, lines));
    open_ai(&mut m, &url);
    // First Enter (empty input = the default
    // question) only warns: nothing is sent, no
    // question is recorded, the preview shows why.
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.session.cap_warned(), "the cap warning is armed");
    assert!(!m.ai.streaming(), "nothing was sent");
    assert!(m.ai.entries.is_empty(), "no question recorded yet");
    let preview = m.ai_preview();
    assert!(
        preview.contains("over the ~8k soft cap"),
        "preview shows the overage: {preview}"
    );
    // Second Enter sends anyway.
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.streaming(), "the second Enter sent");
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["Big answer.".to_string()]);
}

/// PG3 in the editor: the session log carries the
/// panel session's own identity — the directory is
/// named with `session.id()`, every record is stamped
/// with it, the turn record numbers the session's
/// first turn — and closing the session (dropping the
/// model) terminates the log with session_end, last
/// and exactly once.
#[test]
fn ai_logging_carries_the_session_identity_and_ends_once() {
    let (url, _bodies) = ai_stub_recording(vec![ai_sse_events(&[
        r#"{"choices":[{"delta":{"content":"Answer."}}]}"#,
        r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":2}}"#,
    ])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let (home, log_dir) = ai_log_home(&url);
    let home_env = EnvRestore::set("HOME", home.as_os_str());
    let log_env = EnvRestore::set("GEV_AI_LOG_DIR", log_dir.as_os_str());
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    drop(log_env);
    let session_id = m.ai.session.id().to_string();
    assert!(!session_id.is_empty());
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let session = only_session_dir(&log_dir);
    assert!(
        session.to_string_lossy().ends_with(&session_id),
        "log directory named with the session identity: {session:?}"
    );
    let events = read_log_events(&session);
    for event in &events {
        assert_eq!(event["session_id"], session_id, "record identity: {event}");
    }
    let turn_start = events.iter().find(|e| e["kind"] == "turn_start").unwrap();
    assert_eq!(turn_start["turn_id"], 1, "the log numbers the session's first turn");
    assert!(
        events.iter().all(|e| e["kind"] != "session_end"),
        "no session_end while the session is open"
    );
    // Session closure: dropping the model ends the
    // session; the log terminates with session_end.
    drop(m);
    let events = read_log_events(&session);
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds.last(), Some(&"session_end"), "session_end is last: {kinds:?}");
    assert_eq!(
        kinds.iter().filter(|k| **k == "session_end").count(),
        1,
        "session_end exactly once: {kinds:?}"
    );
}

#[test]
fn ai_logging_records_a_response_without_live_need_data() {
    let usage1 = serde_json::json!({
        "prompt_tokens": 100, "completion_tokens": 5, "cost": 0.001,
        "prompt_tokens_details": {"cached_tokens": 40},
        "completion_tokens_details": {"reasoning_tokens": 3}
    });
    let (url, bodies) = ai_stub_recording(vec![ai_sse_events(&[
        r#"{"choices":[{"delta":{"reasoning":"checking"}}]}"#,
        r#"{"choices":[{"delta":{"content":"NEED: lines 1-2"}}]}"#,
        &format!(r#"{{"choices":[],"usage":{usage1}}}"#),
    ])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let (home, log_dir) = ai_log_home(&url);
    let home_env = EnvRestore::set("HOME", home.as_os_str());
    let log_env = EnvRestore::set("GEV_AI_LOG_DIR", log_dir.as_os_str());
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    drop(log_env);
    assert!(m.ai.session.logger().is_some(), "logging configured → logger created");
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.starts_with("research logging on → ")),
        "the open announced logging: {:?}",
        ai_notices(&m)
    );
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["NEED: lines 1-2".to_string()]);

    let session = only_session_dir(&log_dir);
    let events = read_log_events(&session);
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "session_start",
            "metadata_update",
            "turn_start",
            "request_start",
            "request_end",
            "turn_end"
        ],
        "no live NEED retrieval event is recorded"
    );
    let start = &events[0];
    assert_eq!(start["provider"], "default");
    assert_eq!(start["model"], "stub/model");
    assert_eq!(start["key_present"], false);
    assert_eq!(start["file"]["language"], "rust");
    assert_eq!(start["context_policy"], "full");
    assert!(start["title"].is_null(), "no title at log start: {start}");
    assert_eq!(events[1]["kind"], "metadata_update");
    assert_eq!(events[1]["title"], "What does a do?");
    assert_eq!(events[2]["question"], "What does a do?");
    assert_eq!(events[2]["target"]["kind"], "section");
    let bodies = lock_unpoisoned(&bodies);
    let sidecar =
        std::fs::read(session.join("payloads/t1-r1-request.json")).unwrap();
    assert_eq!(sidecar, bodies[0], "request sidecar == wire bytes");
    let ev = &events[3];
    assert_eq!(ev["bytes"], bodies[0].len());
    assert_eq!(ev["sha256"], ailog::sha256_hex(&bodies[0]));
    let end = &events[4];
    assert_eq!(end["outcome"], "completed");
    assert_eq!(end["status"], 200);
    assert_eq!(end["usage"], usage1, "usage recorded verbatim");
    // New response sidecars omit the retired live `need` field.
    let resp: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(session.join("payloads/t1-r1-response.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(resp["content"], "NEED: lines 1-2");
    assert_eq!(resp["reasoning"], "checking");
    assert!(resp.get("need").is_none(), "no live need field: {resp}");
    // Historical aggregate fields remain in serialized output at zero.
    let turn = &events[5];
    assert_eq!(turn["outcome"], "answered");
    assert_eq!(turn["requests"], 1);
    assert_eq!(turn["need_rounds"], 0);
    assert_eq!(turn["usage"]["input_tokens"], 100);
    assert_eq!(turn["usage"]["output_tokens"], 5);
    assert_eq!(turn["usage"]["cache_read_tokens"], 40);
    assert_eq!(turn["usage"]["reasoning_tokens"], 3);
    assert!((turn["usage"]["cost"].as_f64().unwrap() - 0.001).abs() < 1e-9);
    assert_eq!(turn["fetched_lines"], 0);
    drop(m);
    let events = read_log_events(&session);
    let last = events.last().unwrap();
    assert_eq!(last["kind"], "session_end");
    assert_eq!(last["turns"], 1);
    assert_eq!(last["requests"], 1);
    assert_eq!(last["need_rounds"], 0);
    assert_eq!(last["log_errors"], 0);
    std::fs::remove_dir_all(&home).ok();
}

#[test]
fn ai_logging_off_by_default_creates_nothing() {
    let url = ai_stub(vec![ai_sse(&["Plain answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let (home, _log_dir) = ai_log_home(&url);
    let home_env = EnvRestore::set("HOME", home.as_os_str());
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    assert!(m.ai.session.logger().is_none(), "no log config → no logger");
    assert!(
        !ai_notices(&m).iter().any(|n| n.contains("research logging")),
        "no logging notice: {:?}",
        ai_notices(&m)
    );
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["Plain answer.".to_string()]);
    // Nothing but the config directory exists in
    // the temp HOME: no session dirs anywhere,
    // including the canonical ~/.gev/sessions root.
    let names: Vec<String> = std::fs::read_dir(&home)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, [".config".to_string()]);
    assert!(
        !home.join(".gev").exists(),
        "the editor never enables the canonical recording root automatically"
    );
    std::fs::remove_dir_all(&home).ok();
}

#[test]
fn ai_logging_editor_uses_config_override_and_env_precedence() {
    let url = ai_stub(vec![ai_sse(&["Plain answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let (home, _default_log_dir) = ai_log_home(&url);
    let config_logs = home.join("config-logs");
    let env_logs = home.join("env-logs");
    let ai_path = home.join(".config").join("gev").join("ai.toml");
    let text = std::fs::read_to_string(&ai_path).unwrap();
    std::fs::write(
        &ai_path,
        format!("log_dir = '{}'\n{text}", config_logs.display()),
    )
    .unwrap();
    let home_env = EnvRestore::set("HOME", home.as_os_str());
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.session.logger().is_some(), "configured editor logger attaches");
    let configured_session = m.ai.session.logger().unwrap().session_dir().to_path_buf();
    assert!(
        configured_session.starts_with(&config_logs),
        "ai.toml log_dir overrides the default: {configured_session:?}"
    );
    assert!(
        !home.join(".gev").exists(),
        "the default root stayed untouched"
    );

    // A fresh panel with GEV_AI_LOG_DIR set: the env override wins
    // over ai.toml's log_dir.
    drop(m);
    let _env_log_dir = EnvRestore::set("GEV_AI_LOG_DIR", env_logs.as_os_str());
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.session.logger().is_some(), "env-overridden editor logger attaches");
    let env_session = m.ai.session.logger().unwrap().session_dir().to_path_buf();
    assert!(
        env_session.starts_with(&env_logs),
        "GEV_AI_LOG_DIR beats ai.toml: {env_session:?}"
    );
    assert!(
        !home.join(".gev").exists(),
        "the default root stayed untouched under overrides"
    );
    drop(home_env);
    std::fs::remove_dir_all(&home).ok();
}

#[test]
fn ai_logging_records_a_cancelled_turn() {
    use std::io::{Read, Write};
    // A slow drip: one token, a long pause, then
    // the rest — cancelling mid-stream is the
    // point. (Own listener, not ai_stub — so the
    // proxy scrub is called explicitly.)
    scrub_proxy_env();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut buf = [0u8; 8192];
        let _ = stream.read(&mut buf);
        let head =
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        stream.write_all(head.as_bytes()).unwrap();
        stream
            .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"one\"}}]}\n\n")
            .unwrap();
        stream.flush().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
        let _ = stream.write_all(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"two\"}}]}\n\ndata: [DONE]\n\n",
        );
        let _ = stream.flush();
    });
    let url = format!("http://{addr}/v1");
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let (home, log_dir) = ai_log_home(&url);
    let home_env = EnvRestore::set("HOME", home.as_os_str());
    let log_env = EnvRestore::set("GEV_AI_LOG_DIR", log_dir.as_os_str());
    let mut m = two_root_model();
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    drop(log_env);
    assert!(m.ai.session.logger().is_some());
    m.ai.input = "Slow question?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    // Wait for the first token to land in the
    // transcript, then cancel with Esc.
    for _ in 0..500 {
        m.poll_ai_events();
        if ai_answers(&m).iter().any(|a| a.contains("one")) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(m.ai.streaming(), "the drip is still streaming");
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.streaming(), "Esc cancelled the request");
    let session = only_session_dir(&log_dir);
    let events = read_log_events(&session);
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        ["session_start", "metadata_update", "turn_start", "request_start", "request_end", "turn_end"],
        "a cancelled turn still closes its records"
    );
    assert_eq!(events[4]["outcome"], "cancelled");
    assert!(events[4]["time_to_first_token_ms"].is_number());
    assert_eq!(events[5]["outcome"], "cancelled");
    let resp: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(session.join("payloads/t1-r1-response.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(resp["partial"], true, "the partial response is marked");
    assert_eq!(resp["content"], "one", "what arrived is what is recorded");
    std::fs::remove_dir_all(&home).ok();
}

// ---- L4.3b.1: editor session identity/title presentation ----

#[test]
fn ai_panel_chrome_shows_short_native_session_id_before_inference_and_at_narrow_width() {
    // No request is sent: the native identity must already be visible in
    // the panel chrome, with logging off and before the first inference.
    let mut m = two_root_model();
    open_ai(&mut m, "http://127.0.0.1:9");
    assert!(m.ai.session.logger().is_none(), "logging is off in this fixture");
    let id = m.ai.session.id().to_string();
    let short = crate::app::ai_panel::short_session_id(&id);
    assert_eq!(
        short,
        format!("…{}", &id[id.len() - 8..]),
        "deterministic abbreviation: ellipsis plus the last 8 chars"
    );
    assert_eq!(m.ai.session.title(), None);

    let lines = draw_text(&mut m, 80, 24);
    let title_row = lines
        .iter()
        .find(|l| l.contains(" ask · "))
        .expect("panel chrome is drawn");
    assert!(title_row.contains(&short), "short native id in chrome: {title_row:?}");
    assert!(title_row.contains("stub"), "provider preserved: {title_row:?}");
    assert!(title_row.contains("stub/model"), "model preserved: {title_row:?}");
    assert!(
        title_row.contains("two.rs"),
        "opened filename is the transient pre-question label: {title_row:?}"
    );
    assert_eq!(m.ai.session.title(), None, "filename fallback is never stored as title");

    // Narrow terminal: the native id stays visible, the title label is
    // simply omitted for lack of room, and the panel height is unchanged.
    let lines = draw_text(&mut m, 20, 10);
    let title_row = lines
        .iter()
        .find(|l| l.contains(" ask · "))
        .expect("panel chrome is drawn at narrow width");
    assert!(title_row.contains(&short), "short native id survives narrow width: {title_row:?}");
    let outer = m.ai.outer_rect.expect("panel outer rect");
    assert_eq!(outer.height as usize, m.panel_rows(), "panel height unchanged");
}

#[test]
fn ai_panel_shows_accepted_question_title_and_clears_it_on_reset() {
    let url = ai_stub(vec![ai_sse(&["Answer."])]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    assert!(m.ai.session.logger().is_none(), "logging off: title still tracked");
    let id = m.ai.session.id().to_string();
    let short = crate::app::ai_panel::short_session_id(&id);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(m.ai.session.title(), Some("What does a do?"));
    let lines = draw_text(&mut m, 80, 24);
    let title_row = lines
        .iter()
        .find(|l| l.contains(" ask · "))
        .expect("panel chrome is drawn");
    assert!(title_row.contains(&short), "native id visible: {title_row:?}");
    assert!(title_row.contains("What does a do?"), "title visible: {title_row:?}");
    assert!(title_row.contains("stub") && title_row.contains("stub/model"));

    // A conversation reset clears the title (id preserved): chrome falls
    // back to the filename presentation label, not the stale title.
    m.reset_ai_conversation();
    assert_eq!(m.ai.session.id(), id, "native id preserved across reset");
    assert_eq!(m.ai.session.title(), None, "reset clears the title");
    let lines = draw_text(&mut m, 80, 24);
    let title_row = lines
        .iter()
        .find(|l| l.contains(" ask · "))
        .expect("panel chrome is drawn after reset");
    assert!(title_row.contains(&short));
    assert!(!title_row.contains("What does a do?"), "stale title removed: {title_row:?}");
    assert!(title_row.contains("two.rs"), "filename fallback returns: {title_row:?}");
}
