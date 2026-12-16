use super::super::ai_panel::AiEntry;
use super::*;
use crate::ai;
use crate::ailog;
use std::sync::Arc;

/// A credential store that counts its reads and
/// hands out one fixed secret (E1 regression seam for
/// the panel's logger bootstrap). The counter is
/// shared with the test through an `Arc`, since the
/// session holds the store behind the trait object.
struct E1CountingStore {
    reads: Arc<std::sync::atomic::AtomicUsize>,
}

impl ai::CredentialStore for E1CountingStore {
    fn resolve_credential(&self, _credential: &str) -> Result<String, ai::StoreError> {
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok("sk-editor-test-secret".to_string())
    }

    fn get_credential(
        &self,
        _credential: &str,
    ) -> Result<ai::CredentialEnvelope, ai::CredentialError> {
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        ai::CredentialEnvelope::new("https://example.test", "sk-editor-test-secret")
    }
}

/// A temp HOME whose ai.toml names one stored
/// provider (origin https://example.test, matching
/// E1CountingStore's envelope), for the E1 logger
/// tests. Returns the home dir; the caller holds
/// HOME_LOCK and restores the env.
fn e1_log_home() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "gev-e1log-{}-{}",
        std::process::id(),
        ailog::new_session_id()
    ));
    let cfg_dir = dir.join(".config").join("gev");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(
        cfg_dir.join("ai.toml"),
        "base_url = \"https://example.test/v1\"\nmodel = \"stub/model\"\nauth = \"stored\"\ncredential = \"cred-1\"\nsystem_prompt_extra = \"the key is sk-editor-test-secret\"\n",
    )
    .unwrap();
    dir
}

fn e1_open_panel_reads(
    log_dir: Option<&std::path::Path>,
) -> (usize, Option<std::path::PathBuf>) {
    let mut m = two_root_model();
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let store: Arc<dyn ai::CredentialStore> = Arc::new(E1CountingStore {
        reads: reads.clone(),
    });
    m.ai.session.attach_store(store);
    let _log_env = match log_dir {
        Some(dir) => EnvRestore::set("GEV_AI_LOG_DIR", dir.as_os_str()),
        None => EnvRestore::set("GEV_AI_LOG_DIR", std::ffi::OsStr::new("")),
    };
    press(&mut m, KeyCode::Char('a'));
    let session_dir = m.ai.session.logger().map(|l| l.session_dir().to_path_buf());
    (reads.load(std::sync::atomic::Ordering::SeqCst), session_dir)
}

#[test]
fn e1_log_ensure_failure_adds_no_credential_resolutions() {
    // The panel open itself resolves the selected
    // provider's key for its own purposes (config and
    // state reconciliation) in every revision — the
    // E1 pin is comparative: with an uncreatable log
    // directory, ai_log_ensure must add ZERO
    // resolutions over that baseline, and with a
    // creatable one it must add some (its own), with
    // the secret registered before session_start.
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let home = e1_log_home();
    let _home_env = EnvRestore::set("HOME", home.as_os_str());

    let (baseline, no_logger) = e1_open_panel_reads(None);
    assert!(no_logger.is_none(), "no log config, no logger");

    let blocker = home.join("blocker");
    std::fs::write(&blocker, b"not a directory").unwrap();
    let (failure, no_logger) = e1_open_panel_reads(Some(&blocker.join("logs")));
    assert!(no_logger.is_none(), "uncreatable dir, no logger");
    assert_eq!(
        failure, baseline,
        "creation failure adds no credential resolutions (E1)"
    );

    let log_dir = home.join("logs");
    let (success, session_dir) = e1_open_panel_reads(Some(&log_dir));
    let session_dir = session_dir.expect("logger attaches on success");
    assert!(
        success > baseline,
        "the bootstrap resolves after creation ({success} > {baseline})"
    );
    let events = std::fs::read_to_string(session_dir.join("events.jsonl"))
        .expect("events.jsonl written");
    assert!(events.contains("\"session_start\""), "got: {events}");
    assert!(
        !events.contains("sk-editor-test-secret"),
        "secret leaked: {events}"
    );
    assert!(events.contains("[redacted]"), "redaction marked: {events}");
    let _ = std::fs::remove_dir_all(&home);
}

/// A counting stub for the C3.1 E1 revised
/// network contract: it records every request as
/// "METHOD path" (method + endpoint, so model
/// discovery is distinguishable from chat
/// dispatch), answers `GET …/models` with a model
/// list and anything else with an SSE answer, and
/// serves until the test process ends. A
/// connection that drops before a complete head
/// is recorded as DROPPED, never swallowed.
fn ai_stub_counting() -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{Read, Write};
    scrub_proxy_env();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = seen.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || loop {
        let (mut stream, _) = match listener.accept() {
            Ok(pair) => pair,
            Err(_) => continue,
        };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut head_at = None;
        while head_at.is_none() {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        head_at = Some(p + 4);
                    }
                }
                Err(_) => break,
            }
        }
        let Some(at) = head_at else {
            lock_unpoisoned(&record).push("DROPPED".to_string());
            continue;
        };
        let head = String::from_utf8_lossy(&buf[..at]).to_string();
        let request_line = head.lines().next().unwrap_or("").to_string();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("?").to_string();
        let path = parts.next().unwrap_or("?").to_string();
        let len: usize = head
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .and_then(|v| v.trim().parse().ok())
            })
            .unwrap_or(0);
        while buf.len() < at + len {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => break,
            }
        }
        lock_unpoisoned(&record).push(format!("{method} {path}"));
        let resp = if method == "GET" {
            let body = "{\"data\":[{\"id\":\"stub/model\"}]}";
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
        } else {
            ai_sse(&["answer"])
        };
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
    });
    (format!("http://{addr}/v1"), seen)
}

/// Pump the panel's poll paths (models, connection
/// test, session) for about a second, so any
/// background request a keypress set off has time
/// to reach the counting stub.
fn c31_e1_pump(m: &mut Model) {
    for _ in 0..100 {
        m.poll_ai_events();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn c31_navigation_completion_and_dismissal() {
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/");
    let hits = m.cmd_suggestions().expect("typing / opens the suggestions");
    assert_eq!(
        hits.len(),
        4,
        "bare / lists only the four top-level commands (C3.2 UX revision): {hits:?}"
    );
    assert_eq!(m.ai.cmd_selected, 0);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    assert_eq!(m.ai.cmd_selected, 2);
    press(&mut m, KeyCode::Up);
    assert_eq!(m.ai.cmd_selected, 1);
    // The selection clamps at both ends.
    for _ in 0..20 {
        press(&mut m, KeyCode::Down);
    }
    assert_eq!(m.ai.cmd_selected, 3);
    for _ in 0..20 {
        press(&mut m, KeyCode::Up);
    }
    assert_eq!(m.ai.cmd_selected, 0);
    // Editing refreshes the suggestions: "/m"
    // narrows by rank — /model (prefix),
    // /settings/ai/model (nested segment), then the
    // description-substring hits in registry order —
    // selection back at the top.
    type_text(&mut m, "m");
    let hits = m.cmd_suggestions().expect("still in command mode");
    assert_eq!(
        hits.iter().map(|s| s.path).collect::<Vec<_>>(),
        vec![
            "/model",
            "/settings/ai/model",
            "/settings/ai/prompt",
            "/settings/ui/theme",
            "/settings/ui/compact",
            "/settings/ui/chrome"
        ]
    );
    assert_eq!(m.ai.cmd_selected, 0);
    // Tab completes the highlighted canonical path.
    press(&mut m, KeyCode::Tab);
    assert_eq!(m.ai.input, "/model");
    assert_eq!(m.ai.input_cursor, 6);
    // Esc dismisses: input and conversation
    // untouched, nothing executed, panel still open.
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.cmd_dismissed);
    assert!(m.cmd_suggestions().is_none());
    assert_eq!(m.ai.input, "/model");
    assert!(m.ai.open, "the panel stays open");
    assert!(
        m.ai.entries.is_empty(),
        "dismissal executed and added nothing: {:?}",
        m.ai.entries
    );
    // A second Esc keeps its existing meaning:
    // close the panel.
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.open);
}

#[test]
fn c31_local_commands_make_no_chat_dispatches() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    // Control: one real send, so the recording
    // stub's silence afterwards is evidence, not
    // absence of it. The stub records chat-request
    // bodies; the model selector's discovery GET
    // (permitted under the revised E1/B3 network
    // contract) is counted by method and endpoint
    // in c31_e1_model_discovery_is_allowed_but_no_command_dispatches_chat.
    type_text(&mut m, "hello");
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(lock_unpoisoned(&bodies).len(), 1, "the control send went out");
    let history_len = m.ai.session.history().len();
    assert!(history_len > 0);

    assert_eq!(m.ai.session.history().len(), history_len, "no history entry");
    assert_eq!(lock_unpoisoned(&bodies).len(), 1, "no chat-completion request (the revised B3 contract: a command itself never dispatches chat)");

    // /model opens the existing model selector.
    c31_run(&mut m, "/model");
    assert_eq!(
        m.ai.dropdown.as_ref().map(|d| d.mode),
        Some(crate::app::ai_panel::DropMode::Models),
        "the model dropdown opened"
    );
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.dropdown.is_none());
    assert_eq!(lock_unpoisoned(&bodies).len(), 1);

    // /provider opens the existing provider selector.
    c31_run(&mut m, "/provider");
    assert_eq!(
        m.ai.dropdown.as_ref().map(|d| d.mode),
        Some(crate::app::ai_panel::DropMode::Providers),
        "the provider dropdown opened"
    );
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.dropdown.is_none());
    assert_eq!(m.ai.session.history().len(), history_len, "still no history entry");
    assert_eq!(lock_unpoisoned(&bodies).len(), 1);

    // /clear runs the existing conversation reset.
    c31_run(&mut m, "/clear");
    assert!(m.ai.session.history_is_empty(), "the history was dropped");
    assert_eq!(
        m.ai.entries.len(),
        1,
        "only the cleared notice stands: {:?}",
        m.ai.entries
    );
    assert!(
        ai_notices(&m).iter().any(|n| n == "conversation cleared"),
        "the reset is announced: {:?}",
        ai_notices(&m)
    );
    assert_eq!(
        lock_unpoisoned(&bodies).len(),
        1,
        "/clear made no chat-completion request"
    );
    // No command ever entered the transcript as a
    // question.
    assert!(
        !m.ai.entries
            .iter()
            .any(|e| matches!(e, AiEntry::Question(_))),
        "no command became a question entry"
    );
}

#[test]
fn c31_unknown_command_is_refused_locally_and_sent_literally_after_dismissal() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/bogus");
    let hits = m.cmd_suggestions().expect("command mode is active");
    assert!(hits.is_empty(), "the no-match state: {hits:?}");
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.ai.input, "/bogus", "the refused command keeps its text");
    assert!(!m.ai.streaming(), "nothing dispatched");
    assert!(
        lock_unpoisoned(&bodies).is_empty(),
        "the unknown command made no provider request"
    );
    assert!(m.ai.session.history_is_empty());
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("unknown command") && n.contains("/bogus")),
        "a local notice names the refusal and the way out: {:?}",
        ai_notices(&m)
    );
    // Esc dismisses command mode; Enter then sends
    // the text literally, as an ordinary message.
    press(&mut m, KeyCode::Esc);
    assert!(m.cmd_suggestions().is_none(), "command mode dismissed");
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let seen = lock_unpoisoned(&bodies);
    assert_eq!(seen.len(), 1, "the dismissed text went out as a message");
    assert!(
        String::from_utf8_lossy(&seen[0]).contains("/bogus"),
        "the literal text is on the wire"
    );
    drop(seen);
    assert!(
        m.ai.entries
            .iter()
            .any(|e| matches!(e, AiEntry::Question(q) if q == "/bogus")),
        "the literal send is a normal question entry"
    );
}

#[test]
fn c31_commands_are_unavailable_while_streaming() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "hello");
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.streaming(), "the send dispatched");
    type_text(&mut m, "/clear");
    press(&mut m, KeyCode::Enter);
    // Refused locally: the input is kept and the
    // in-flight conversation is untouched.
    assert_eq!(m.ai.input, "/clear");
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("unavailable while a request is streaming")),
        "the active-turn restriction is named: {:?}",
        ai_notices(&m)
    );
    ai_wait_idle(&mut m);
    assert_eq!(lock_unpoisoned(&bodies).len(), 1);
    assert!(!m.ai.session.history_is_empty(), "the turn completed normally");
    // Idle now: the same Enter executes the command.
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.input.is_empty(), "the command consumed the input");
    assert!(m.ai.session.history_is_empty(), "/clear ran after the turn");
    assert_eq!(
        lock_unpoisoned(&bodies).len(),
        1,
        "the command made no provider request"
    );
}

#[test]
fn c31_clear_releases_the_conversation_profile_binding() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let toml = format!(
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\nmodel = \"a/1\"\napi_key_env = \"\"\n"
    );
    let (home, mut m, _state_path) =
        a7f2_panel("c31-clear-binding", &toml, "profile_editor = \"work\"\n");
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(profiles.join("work.toml"), "provider = \"Alpha\"\n").unwrap();
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    m.open_ai_panel();
    // A real turn first, so the conversation has
    // history and a taken binding to release.
    m.ai.input = "hello".to_string();
    m.ai.input_cursor = 5;
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(lock_unpoisoned(&bodies).len(), 1);
    assert!(!m.ai.session.history_is_empty());
    assert_eq!(
        m.ai.bound_profile.as_deref(),
        Some("work"),
        "the conversation bound to its profile at its first resolution"
    );
    c31_run(&mut m, "/clear");
    assert!(m.ai.session.history_is_empty(), "/clear dropped the history");
    assert_eq!(
        m.ai.bound_profile, None,
        "/clear released the binding — the C1 E2/N1 conversation lifetime"
    );
    assert_eq!(
        lock_unpoisoned(&bodies).len(),
        1,
        "/clear made no provider request"
    );
    drop(m);
    drop(home);
}

#[test]
fn c31_ordinary_and_multiline_slash_text_still_sends() {
    let (url, bodies) = ai_stub_recording(vec![
        ai_sse(&["one"]),
        ai_sse(&["two"]),
        ai_sse(&["three"]),
    ]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    // A slash mid-message is ordinary text.
    type_text(&mut m, "what does a/b do?");
    assert!(m.cmd_suggestions().is_none());
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    // A multi-word message that STARTS with a
    // command name is not command-shaped (the space
    // ends the token): it sends literally and does
    // NOT clear the conversation.
    type_text(&mut m, "/clear now please");
    assert!(m.cmd_suggestions().is_none());
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(
        !m.ai.session.history_is_empty(),
        "the conversation was not cleared by the literal text"
    );
    // Pasted multiline text: newlines become spaces
    // on the way in (the existing paste behavior),
    // so a slash starting a later line is ordinary.
    m.handle_paste("first line\n/second line");
    assert_eq!(m.ai.input, "first line /second line");
    assert!(m.cmd_suggestions().is_none());
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(
        lock_unpoisoned(&bodies).len(),
        3,
        "all three ordinary messages went out"
    );
    let questions: Vec<&str> = m
        .ai
        .entries
        .iter()
        .filter_map(|e| match e {
            AiEntry::Question(q) => Some(q.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        questions,
        vec!["what does a/b do?", "/clear now please", "first line /second line"]
    );
}

#[test]
fn c31_suggestions_render_bounded_at_small_terminal_sizes() {
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/");
    // The full list renders at a normal size. (Two
    // draws: the first establishes the transcript
    // height the suggestion window is bounded by —
    // the same first-frame property the switcher
    // dropdown's windowing has.)
    let _ = draw_text(&mut m, 80, 24);
    let lines = draw_text(&mut m, 80, 24);
    let joined = lines.join("\n");
    assert!(
        !joined.contains("commands ·"),
        "no navigation-instruction header is drawn (C3.2 UX revision):\n{joined}"
    );
    assert!(joined.contains("/model"), "the first row is drawn:\n{joined}");
    assert!(
        !joined.contains("choose the model"),
        "rows show canonical paths only, no descriptions:\n{joined}"
    );
    // The panel is short, so the window is bounded
    // by the transcript height and follows the
    // selection: highlighting the last command
    // brings its row into view.
    for _ in 0..3 {
        press(&mut m, KeyCode::Down);
    }
    let lines = draw_text(&mut m, 80, 24);
    let joined = lines.join("\n");
    assert!(
        joined.contains("/settings"),
        "the window followed the selection to the last top-level row:\n{joined}"
    );
    press(&mut m, KeyCode::Up);
    press(&mut m, KeyCode::Up);
    press(&mut m, KeyCode::Up);
    // An out-of-range selection clamps instead of
    // panicking, and tiny terminals still draw.
    m.ai.cmd_selected = 99;
    for (w, h) in [(40, 10), (24, 6), (16, 4)] {
        let lines = draw_text(&mut m, w, h);
        assert_eq!(lines.len(), h as usize);
    }
    // The no-match line renders at a small size too
    // (one with a transcript row to hold it — at
    // heights where the panel has no transcript row
    // at all, no panel content renders, the
    // pre-existing degenerate case the switcher
    // dropdown shares).
    type_text(&mut m, "zzz");
    let _ = draw_text(&mut m, 40, 10);
    let lines = draw_text(&mut m, 40, 10);
    assert!(
        lines.join("\n").contains("no commands match"),
        "the no-match state is displayed"
    );
}

// ---- C3.1 E1 corrective round -----
//
// Regression tests for Hana's E1 blockers, written
// before the fixes: B1 repeated-slash execution,
// B2 Ctrl+T arm survival + hidden disclosure,
// B3 the revised network contract (discovery GET
// allowed, chat dispatch never), B4 invisible
// refusal notices, and Jojo's destructive-command
// ruling for /clear.

#[test]
fn c31_e1_repeated_slashes_do_not_execute() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    // A live conversation first: the E1 probe's
    // `///clear` destroyed exactly this.
    type_text(&mut m, "hello");
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(!m.ai.session.history_is_empty());
    type_text(&mut m, "///clear");
    let hits = m.cmd_suggestions().expect("command mode is active");
    assert!(hits.is_empty(), "the UI shows no-match: {hits:?}");
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.ai.input, "///clear", "the malformed token is kept");
    assert!(
        !m.ai.session.history_is_empty(),
        "execution must agree with the no-match display: ///clear must not clear"
    );
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("unknown command")),
        "the refusal is a local notice: {:?}",
        ai_notices(&m)
    );
    assert_eq!(
        lock_unpoisoned(&bodies).len(),
        1,
        "only the control send went out"
    );
    // A doubled slash on a harmless command refuses
    // the same way (nothing executes).
    m.ai.input = "//help".to_string();
    m.ai.input_cursor = 6;
    m.ai.cmd_dismissed = false;
    m.ai.cmd_selected = 0;
    press(&mut m, KeyCode::Enter);
    assert!(
        !ai_notices(&m).iter().any(|n| n.contains("local commands:")),
        "//help must not execute (and /help itself is no longer a command)"
    );
    assert_eq!(m.ai.input, "//help");
}

#[test]
fn c31_e1_command_keys_disarm_the_ctrl_t_arm() {
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    // Arm while the suggestions are visible: the
    // charge disclosure must render IN the
    // suggestion area, not hide behind it.
    type_text(&mut m, "/mod");
    press_ctrl(&mut m, KeyCode::Char('t'));
    let _ = draw_text(&mut m, 80, 24);
    let drawn = draw_text(&mut m, 80, 24).join("\n");
    assert!(
        drawn.contains("can incur a provider charge"),
        "the armed disclosure is visible while suggestions are active:\n{drawn}"
    );
    // Tab (command completion) disarms: the next
    // Ctrl+T re-arms instead of running the
    // charge-incurring test.
    press(&mut m, KeyCode::Tab);
    assert_eq!(m.ai.input, "/model");
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "Tab left the arm live and the second Ctrl+T ran the test: {:?}",
        lock_unpoisoned(&requests)
    );
    // Esc (command dismissal) disarms the arm that
    // Ctrl+T just re-set.
    press(&mut m, KeyCode::Esc);
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "Esc left the arm live and the second Ctrl+T ran the test: {:?}",
        lock_unpoisoned(&requests)
    );
    // Enter on a command-shaped input disarms too:
    // arm over an unknown command, refuse it with
    // Enter, and Ctrl+T must only re-arm. (A cursor
    // key first clears the arm the Esc scenario's
    // last Ctrl+T re-set, so the Ctrl+T below is a
    // first press again.)
    press(&mut m, KeyCode::Left);
    m.ai.input = "/bogus".to_string();
    m.ai.input_cursor = 6;
    m.ai.cmd_dismissed = false;
    m.ai.cmd_selected = 0;
    press_ctrl(&mut m, KeyCode::Char('t'));
    press(&mut m, KeyCode::Enter);
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "command Enter left the arm live and the second Ctrl+T ran the test: {:?}",
        lock_unpoisoned(&requests)
    );
}

#[test]
fn c31_e1_model_discovery_is_allowed_but_no_command_dispatches_chat() {
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    // /provider and /clear make no request of any
    // kind.
    c31_run(&mut m, "/provider");
    assert_eq!(
        m.ai.dropdown.as_ref().map(|d| d.mode),
        Some(crate::app::ai_panel::DropMode::Providers),
        "the provider dropdown opened"
    );
    press(&mut m, KeyCode::Esc);
    c31_run(&mut m, "/clear");
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "provider/clear requested nothing: {:?}",
        lock_unpoisoned(&requests)
    );
    assert!(m.ai.session.history_is_empty(), "no command entered history");
    assert!(
        !m.ai.entries
            .iter()
            .any(|e| matches!(e, AiEntry::Question(_))),
        "no command became a question entry"
    );
    // /model opens the existing selector; the
    // selector's own discovery fetch is permitted
    // by the revised contract — and it is the ONLY
    // request: a GET on the models endpoint, never
    // a chat completion.
    c31_run(&mut m, "/model");
    assert_eq!(
        m.ai.dropdown.as_ref().map(|d| d.mode),
        Some(crate::app::ai_panel::DropMode::Models),
        "the model dropdown opened"
    );
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models"],
        "exactly the selector's discovery fetch, no chat dispatch"
    );
    assert!(m.ai.session.history_is_empty(), "still no history");
    assert!(
        !m.ai.entries
            .iter()
            .any(|e| matches!(e, AiEntry::Question(_))),
        "still no question entry"
    );
    press(&mut m, KeyCode::Esc);
    // A second open is a cache hit: no further
    // discovery fetch, still no chat dispatch.
    c31_run(&mut m, "/model");
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models"],
        "the cached list is reused; nothing else was requested"
    );
    press(&mut m, KeyCode::Esc);
}

#[test]
fn c31_e1_refusal_notices_are_visible_while_command_mode_is_active() {
    let (url, _bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/bogus");
    press(&mut m, KeyCode::Enter);
    // The unknown-command notice is visible
    // immediately, in the area the suggestions
    // occupy — not only after dismissing them.
    let _ = draw_text(&mut m, 80, 24);
    let drawn = draw_text(&mut m, 80, 24).join("\n");
    assert!(
        drawn.contains("unknown command"),
        "the refusal notice renders while command mode is active:\n{drawn}"
    );
    // At a narrow width the literal-send
    // instruction stays readable as a whole,
    // not truncated mid-route (E3 wording: the
    // mirror names the real Esc-then-Enter
    // sequence).
    let _ = draw_text(&mut m, 40, 10);
    let lines = draw_text(&mut m, 40, 10);
    assert!(
        c31_e2_squash(&lines).contains("Esc, then Enter to send literally"),
        "the literal-send route renders whole at 40 wide: {lines:?}"
    );

    // The streaming refusal is visible the same
    // way: with a request in flight, Enter on
    // /clear draws its refusal, not silence.
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "hello");
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.streaming(), "the send dispatched");
    type_text(&mut m, "/clear");
    press(&mut m, KeyCode::Enter);
    let _ = draw_text(&mut m, 80, 24);
    let drawn = draw_text(&mut m, 80, 24).join("\n");
    assert!(
        drawn.contains("Esc twice to cancel stream"),
        "the streaming refusal renders while command mode is active:\n{drawn}"
    );
    ai_wait_idle(&mut m);
    assert_eq!(lock_unpoisoned(&bodies).len(), 1);
}

// ---- C3.1 E4 corrective round -----
//
// Two blockers remain after E3. (1) The unknown-
// size legacy bypass: `presentation_authorizes`
// returns true when `term_size == (0,0)`, which
// E4 showed is reachable in production through a
// 0x0-winsize pty — arm + confirm dispatched with
// no draw at all. Confirmation must fail closed
// without presentation evidence, and the legacy
// no-draw tests must establish authorization
// instead of the production code keeping an
// exception for them. (2) Wide-character provider
// names can never confirm: ratatui resets the
// cells a wide grapheme covers and a reset cell's
// symbol is a space, so the frame-buffer readback
// spaced the glyphs apart (`模 型 服 务 商 甲`) and
// the essential-disclosure substring never
// matched — successful rendering established no
// authorization.

#[test]
fn c31_e4_unknown_size_never_authorizes_the_connection_test() {
    // Blocker 1, connection test: `term_size` is
    // never seeded ((0,0), the 0x0-winsize case)
    // and NO draw happens between the presses —
    // the second Ctrl+T must dispatch nothing.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    assert_eq!(m.term_size, (0, 0), "the size is wholly unknown");
    press_ctrl(&mut m, KeyCode::Char('t'));
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("can incur a provider charge")),
        "the first Ctrl+T arms with its disclosure notice"
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "at unknown size the second Ctrl+T dispatched with no presentation: {:?}",
        lock_unpoisoned(&requests)
    );
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("cannot test")),
        "the blocked press says why, locally: {:?}",
        ai_notices(&m)
    );
}

#[test]
fn c31_e4_unknown_size_never_authorizes_provider_removal() {
    // Blocker 1, provider deletion: same unknown
    // size, no draw — the second Delete must
    // remove nothing.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m) = a6g_ops_home(
        "c31e4-unknown-remove",
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"b/1\"\n",
    );
    assert_eq!(m.term_size, (0, 0), "the size is wholly unknown");
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down); // Beta's row
    press(&mut m, KeyCode::Delete);
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("press Delete again to remove Beta")),
        "the first Delete arms: {:?}",
        ai_notices(&m)
    );
    press(&mut m, KeyCode::Delete);
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(
        text.contains("\"Beta\""),
        "at unknown size the second Delete removed Beta with no presentation: {text}"
    );
    assert_eq!(m.ai.providers.len(), 2, "both providers stand");
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("cannot remove Beta yet")),
        "the blocked press says why, locally: {:?}",
        ai_notices(&m)
    );
}

#[test]
fn c31_e4_wide_character_names_confirm_after_presentation() {
    // Blocker 2, connection test: ASCII, Chinese
    // (Hana's E4 name) and mixed-character provider
    // names — arm in the dropdown, a real 80x24
    // draw presents the disclosure with the name
    // intact, and the second Ctrl+T dispatches
    // exactly the test's GET+POST.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    for (i, name) in ["Alpha", "模型服务商甲", "模型Mix甲"].iter().enumerate() {
        let (url, requests) = ai_stub_counting();
        let (_home, mut m) = a6g_ops_home(
            &format!("c31e4-wide-test-{i}"),
            &format!(
                "[[providers]]\nname = \"{name}\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"a/1\"\n"
            ),
        );
        press_ctrl(&mut m, KeyCode::Char('p'));
        press_ctrl(&mut m, KeyCode::Char('t'));
        assert!(
            ai_notices(&m)
                .iter()
                .any(|n| n.contains("can incur a provider charge")),
            "the first Ctrl+T arms for {name}"
        );
        let drawn = c31_e3_draw(&mut m, 80, 24);
        assert!(
            c31_e2_squash(&drawn).contains("can incur a provider charge"),
            "at 80x24 the charge disclosure is drawn for {name}:\n{}",
            drawn.join("\n")
        );
        press_ctrl(&mut m, KeyCode::Char('t'));
        c31_e1_pump(&mut m);
        assert_eq!(
            lock_unpoisoned(&requests).as_slice(),
            ["GET /v1/models", "POST /v1/chat/completions"],
            "the presented disclosure authorizes the test for {name}"
        );
    }
}

#[test]
fn c31_e4_wide_character_names_remove_after_presentation() {
    // Blocker 2, provider deletion: the same three
    // names as the removable target — arm, real
    // 80x24 draw presents the removal disclosure,
    // second Delete removes exactly that provider
    // (file rewritten, count drops, Alpha stands).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    for (i, name) in ["Beta", "模型服务商甲", "模型Mix甲"].iter().enumerate() {
        let (home, mut m) = a6g_ops_home(
            &format!("c31e4-wide-remove-{i}"),
            &format!(
                "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n\n[[providers]]\nname = \"{name}\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"b/1\"\n"
            ),
        );
        press_ctrl(&mut m, KeyCode::Char('p'));
        press(&mut m, KeyCode::Down); // the target's row
        press(&mut m, KeyCode::Delete);
        assert!(
            ai_notices(&m)
                .iter()
                .any(|n| n.contains(&format!("press Delete again to remove {name}"))),
            "the first Delete arms for {name}: {:?}",
            ai_notices(&m)
        );
        let drawn = c31_e3_draw(&mut m, 80, 24);
        assert!(
            c31_e2_squash(&drawn).contains("cannot be undone"),
            "at 80x24 the removal disclosure is drawn for {name}:\n{}",
            drawn.join("\n")
        );
        press(&mut m, KeyCode::Delete);
        let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
        assert!(
            !text.contains(&format!("\"{name}\"")),
            "the removal landed for {name}: {text}"
        );
        assert!(text.contains("\"Alpha\""), "the other provider stands: {text}");
        assert_eq!(m.ai.providers.len(), 1);
        assert_eq!(m.ai.providers[0].name, "Alpha");
    }
}

#[test]
fn c31_e4_wide_character_name_still_fails_closed_when_undrawn() {
    // Guard (passes before and after the fix): a
    // wide-character name at a size where the
    // disclosure is NOT drawn still cannot confirm
    // — the readback fix must not widen into
    // authorization without presentation.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    // Connection test, dropdown at 80x10 (real
    // viewport: header row only, arm line undrawn).
    let (url, requests) = ai_stub_counting();
    let (_home, mut m) = a6g_ops_home(
        "c31e4-wide-blocked-test",
        &format!(
            "[[providers]]\nname = \"模型服务商甲\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"a/1\"\n"
        ),
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press_ctrl(&mut m, KeyCode::Char('t'));
    let drawn = c31_e3_draw(&mut m, 80, 10);
    assert!(
        !c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "repro geometry: at 80x10 the charge clause is not drawn:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "the undrawn wide-char test dispatched: {:?}",
        lock_unpoisoned(&requests)
    );
    // Deletion at 40x10 (real viewport: the undo
    // clause is undrawn, as in the E3 ASCII case).
    let (home, mut m) = a6g_ops_home(
        "c31e4-wide-blocked-remove",
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"a/1\"\n\n[[providers]]\nname = \"模型服务商甲\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"\"\nmodel = \"b/1\"\n",
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down); // the wide-char provider's row
    press(&mut m, KeyCode::Delete);
    let drawn = c31_e3_draw(&mut m, 40, 10);
    assert!(
        !c31_e2_squash(&drawn).contains("cannot be undone"),
        "repro geometry: at 40x10 the undo clause is not drawn:\n{}",
        drawn.join("\n")
    );
    press(&mut m, KeyCode::Delete);
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(
        text.contains("\"模型服务商甲\""),
        "the undrawn wide-char removal landed: {text}"
    );
    assert_eq!(m.ai.providers.len(), 2, "both providers stand");
}

#[test]
fn c31_e1_clear_needs_exact_navigation_or_completion_not_auto_highlight() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["one"]), ai_sse(&["two"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "hello");
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(!m.ai.session.history_is_empty());
    // An automatically highlighted partial match is
    // not enough for the destructive command.
    type_text(&mut m, "/c");
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.ai.input, "/c", "the refused partial is kept");
    assert!(
        !m.ai.session.history_is_empty(),
        "auto-highlighted /c must not clear the conversation"
    );
    assert!(
        ai_notices(&m).iter().any(|n| n.contains("destructive")),
        "the refusal names the destructive-command rule: {:?}",
        ai_notices(&m)
    );
    assert_eq!(lock_unpoisoned(&bodies).len(), 1, "no dispatch");
    // Canonical completion with Tab makes the
    // input exact; Enter then executes, with no
    // confirmation dialog.
    press(&mut m, KeyCode::Tab);
    assert_eq!(m.ai.input, "/clear");
    press(&mut m, KeyCode::Enter);
    assert!(
        m.ai.session.history_is_empty(),
        "the completed /clear executed"
    );
    assert_eq!(lock_unpoisoned(&bodies).len(), 1, "still no dispatch");
    // Explicit selection through navigation is
    // also enough: seed again, type a partial,
    // press a navigation key, then Enter.
    type_text(&mut m, "hello again");
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert!(!m.ai.session.history_is_empty());
    type_text(&mut m, "/cl");
    press(&mut m, KeyCode::Up);
    press(&mut m, KeyCode::Enter);
    assert!(
        m.ai.session.history_is_empty(),
        "the navigated /cl executed /clear"
    );
    assert_eq!(
        lock_unpoisoned(&bodies).len(),
        2,
        "only the two control sends went out"
    );
}

// ---- C3.1 E2 corrective round -----
//
// The one remaining E2 blocker: at constrained
// terminal sizes the pinned charge disclosure and
// refusal routes were cut while a second Ctrl+T
// still dispatched (GET+POST) with the charge
// wording never shown. These tests draw with
// `term_size` explicitly initialized to the draw
// size (as the real app has it, seeded from the
// terminal at startup), assert the ACTUAL RENDERED
// TEXT, and count the connection test's requests
// by method+endpoint through the counting stub.

/// Draw at (w, h) with `term_size` explicitly set
/// to the same size, twice: the first draw settles
/// the geometry the second renders with.
fn c31_e2_draw(m: &mut Model, w: u16, h: u16) -> Vec<String> {
    m.term_size = (w, h);
    let _ = draw_text(m, w, h);
    draw_text(m, w, h)
}

/// Arm the connection test in command mode (input
/// `/he`, suggestions visible) at size (w, h) and
/// return the drawn frame.
fn c31_e2_arm_in_command_mode(m: &mut Model, w: u16, h: u16) -> Vec<String> {
    type_text(m, "/he");
    press_ctrl(m, KeyCode::Char('t'));
    assert!(
        ai_notices(m)
            .iter()
            .any(|n| n.contains("can incur a provider charge")),
        "the first Ctrl+T arms with its disclosure notice"
    );
    c31_e2_draw(m, w, h)
}

#[test]
fn c31_e2_disclosure_visible_and_dispatch_permitted_at_sufficient_sizes() {
    // At these sizes the essential disclosure
    // (action + charge clause, front-loaded) fits
    // the suggestion area, so it must be VISIBLE in
    // the drawn frame and the second Ctrl+T must
    // dispatch exactly the test's GET+POST.
    for (w, h) in [(80u16, 24u16), (80, 10), (40, 10), (40, 24), (20, 24)] {
        let (url, requests) = ai_stub_counting();
        let mut m = two_root_model();
        open_ai_view(&mut m, &url);
        let drawn = c31_e2_arm_in_command_mode(&mut m, w, h);
        let squashed = c31_e2_squash(&drawn);
        assert!(
            squashed.contains("can incur a provider charge"),
            "at {w}x{h} the charge disclosure is visible:\n{}",
            drawn.join("\n")
        );
        press_ctrl(&mut m, KeyCode::Char('t'));
        c31_e1_pump(&mut m);
        assert_eq!(
            lock_unpoisoned(&requests).as_slice(),
            ["GET /v1/models", "POST /v1/chat/completions"],
            "at {w}x{h} the permitted second Ctrl+T dispatches the test"
        );
    }
}

#[test]
fn c31_e2_second_ctrl_t_cannot_dispatch_when_the_disclosure_cannot_fit() {
    // At these sizes the essential disclosure
    // cannot fit the suggestion area's rows: the
    // charge wording is not fully shown, and the
    // second Ctrl+T must dispatch NOTHING. The arm
    // survives the blocked press, so enlarging the
    // terminal and pressing Ctrl+T again runs the
    // test (see the resize test).
    for (w, h) in [(16u16, 10u16), (20, 10), (24, 15)] {
        let (url, requests) = ai_stub_counting();
        let mut m = two_root_model();
        open_ai_view(&mut m, &url);
        let _drawn = c31_e2_arm_in_command_mode(&mut m, w, h);
        press_ctrl(&mut m, KeyCode::Char('t'));
        c31_e1_pump(&mut m);
        assert!(
            lock_unpoisoned(&requests).is_empty(),
            "at {w}x{h} the second Ctrl+T dispatched with the disclosure unshown: {:?}",
            lock_unpoisoned(&requests)
        );
        assert!(
            ai_notices(&m)
                .iter()
                .any(|n| n.contains("does not fit")),
            "at {w}x{h} the blocked press says why, locally: {:?}",
            ai_notices(&m)
        );
    }
    // The invariant at 16x24, whichever way the
    // wrap falls: requests went out only if the
    // charge disclosure was fully on screen.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    let drawn = c31_e2_arm_in_command_mode(&mut m, 16, 24);
    let visible = c31_e2_squash(&drawn).contains("can incur a provider charge");
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    let dispatched = !lock_unpoisoned(&requests).is_empty();
    assert_eq!(
        dispatched, visible,
        "at 16x24 dispatch happened exactly when the disclosure was visible \
         (visible={visible}, requests={:?})",
        lock_unpoisoned(&requests)
    );
    if dispatched {
        assert_eq!(
            lock_unpoisoned(&requests).as_slice(),
            ["GET /v1/models", "POST /v1/chat/completions"]
        );
    }
}

#[test]
fn c31_e2_resize_between_presses_is_judged_at_the_second_press() {
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    // Arm large: the disclosure is on screen.
    let drawn = c31_e2_arm_in_command_mode(&mut m, 80, 24);
    assert!(c31_e2_squash(&drawn).contains("can incur a provider charge"));
    // Shrink before confirming: the press is judged
    // at the NEW size — no dispatch.
    let _ = c31_e2_draw(&mut m, 16, 10);
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "shrunk between presses, the second Ctrl+T still dispatched: {:?}",
        lock_unpoisoned(&requests)
    );
    // Grow back: the arm survived, and now the
    // disclosure fits again — the next Ctrl+T runs
    // the test.
    let drawn = c31_e2_draw(&mut m, 80, 24);
    assert!(c31_e2_squash(&drawn).contains("can incur a provider charge"));
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "enlarged again, the kept arm dispatches on the next Ctrl+T"
    );

    // The reverse direction on a fresh panel: arm
    // small (disclosure cannot fit), grow, and the
    // second press dispatches.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    let _ = c31_e2_arm_in_command_mode(&mut m, 16, 10);
    let _ = c31_e2_draw(&mut m, 80, 24);
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "armed small but enlarged before confirming: the test runs"
    );
}

#[test]
fn c31_e2_dropdown_arm_line_is_wrapped_and_gated_the_same_way() {
    // The provider dropdown's arm line: at 80x24 the
    // charge wording must be fully drawn (the old
    // single unwrapped row was cut even there), and
    // the second Ctrl+T dispatches.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(m.ai.dropdown.is_some(), "the provider dropdown is open");
    press_ctrl(&mut m, KeyCode::Char('t'));
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("can incur a provider charge")),
        "the first Ctrl+T arms"
    );
    let drawn = c31_e2_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "the dropdown shows the whole charge disclosure at 80x24:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "the dropdown's second Ctrl+T dispatches when the disclosure fits"
    );

    // At 40x10 the dropdown's pinned rows (header +
    // disclosure) cannot fit: no dispatch.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    press_ctrl(&mut m, KeyCode::Char('p'));
    press_ctrl(&mut m, KeyCode::Char('t'));
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("can incur a provider charge")),
        "the first Ctrl+T arms"
    );
    let _ = c31_e2_draw(&mut m, 40, 10);
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "at 40x10 the dropdown's second Ctrl+T dispatched unseen: {:?}",
        lock_unpoisoned(&requests)
    );
}

#[test]
fn c31_e2_refusal_routes_stay_readable_at_constrained_sizes() {
    // The no-match state (before any Enter): the
    // literal-send route is a body row the area
    // shows at 80x10 and 40x10, not the cut row 3.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/zzz");
    for (w, h) in [(80u16, 10u16), (40, 10)] {
        let drawn = c31_e2_draw(&mut m, w, h);
        assert!(
            c31_e2_squash(&drawn).contains("Esc, then Enter to send literally"),
            "at {w}x{h} the no-match literal-send route is drawn:\n{}",
            drawn.join("\n")
        );
    }

    // Unknown command, refused: the mirror names the
    // literal-send route within the rows a 30x10
    // panel has.
    type_text(&mut m, "");
    m.ai.input = "/zzz".to_string();
    m.ai.input_cursor = 4;
    press(&mut m, KeyCode::Enter);
    let drawn = c31_e2_draw(&mut m, 30, 10);
    assert!(
        c31_e2_squash(&drawn).contains("Esc, then Enter to send literally"),
        "at 30x10 the unknown-command route is drawn:\n{}",
        drawn.join("\n")
    );

    // Destructive refusal at 40x10: the routes
    // (Tab-complete, then Enter) survive in the
    // area's rows.
    let (url, _bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/c");
    press(&mut m, KeyCode::Enter);
    let drawn = c31_e2_draw(&mut m, 40, 10);
    let squashed = c31_e2_squash(&drawn);
    assert!(
        squashed.contains("Tab-complete") && squashed.contains("then Enter"),
        "at 40x10 the destructive refusal's routes are drawn:\n{}",
        drawn.join("\n")
    );

    // Streaming refusal at 30x10: the essential
    // action — Esc twice to cancel the stream
    // (E3 wording) — leads and is drawn whole.
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "hello");
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.streaming(), "the send dispatched");
    type_text(&mut m, "/clear");
    press(&mut m, KeyCode::Enter);
    let drawn = c31_e2_draw(&mut m, 30, 10);
    assert!(
        c31_e2_squash(&drawn).contains("Esc twice to cancel stream"),
        "at 30x10 the streaming refusal's route is drawn:\n{}",
        drawn.join("\n")
    );
    ai_wait_idle(&mut m);
    assert_eq!(lock_unpoisoned(&bodies).len(), 1);

    // Arm + refusal together at 80x10: both pinned
    // texts fit the area's rows — neither pushes
    // the other out.
    let (url, _bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/bogus");
    press(&mut m, KeyCode::Enter);
    press_ctrl(&mut m, KeyCode::Char('t'));
    let drawn = c31_e2_draw(&mut m, 80, 10);
    let squashed = c31_e2_squash(&drawn);
    assert!(
        squashed.contains("can incur a provider charge"),
        "at 80x10 the arm disclosure survives alongside the refusal:\n{}",
        drawn.join("\n")
    );
    assert!(
        squashed.contains("Esc, then Enter to send literally"),
        "at 80x10 the refusal route survives alongside the arm:\n{}",
        drawn.join("\n")
    );
}

#[test]
fn c31_e2_plain_panel_arm_is_gated_by_the_same_disclosure_rule() {
    // No dropdown, no command mode: Ctrl+T arms on
    // the active provider and the disclosure is the
    // transcript notice. At 20x10 that notice cannot
    // fit the transcript window, so the second
    // press must not dispatch; at 80x24 it fits and
    // the test runs.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    press_ctrl(&mut m, KeyCode::Char('t'));
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("can incur a provider charge")),
        "the first Ctrl+T arms"
    );
    let _ = c31_e2_draw(&mut m, 20, 10);
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "at 20x10 the plain panel's second Ctrl+T dispatched unseen: {:?}",
        lock_unpoisoned(&requests)
    );

    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    press_ctrl(&mut m, KeyCode::Char('t'));
    let _ = c31_e2_draw(&mut m, 80, 24);
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "at 80x24 the plain panel's second Ctrl+T dispatches"
    );
}

/// Arm the connection test in command mode (input
/// `/he`) and draw at the real viewport height for
/// terminal (w, h).
fn c31_e3_arm_in_command_mode(m: &mut Model, w: u16, h: u16) -> Vec<String> {
    type_text(m, "/he");
    press_ctrl(m, KeyCode::Char('t'));
    assert!(
        ai_notices(m)
            .iter()
            .any(|n| n.contains("can incur a provider charge")),
        "the first Ctrl+T arms with its disclosure notice"
    );
    c31_e3_draw(m, w, h)
}

#[test]
fn c31_e3_suggestions_no_blind_dispatch_at_real_viewport_heights() {
    // E3 blocker 1, suggestions context: at these
    // terminal heights the real viewport leaves
    // too few transcript rows for the essential
    // disclosure — the second Ctrl+T must dispatch
    // nothing.
    for (w, h) in [(40u16, 10u16), (80, 9), (40, 9)] {
        let (url, requests) = ai_stub_counting();
        let mut m = two_root_model();
        open_ai_view(&mut m, &url);
        let drawn = c31_e3_arm_in_command_mode(&mut m, w, h);
        assert!(
            !c31_e2_squash(&drawn).contains("can incur a provider charge"),
            "repro geometry: at {w}x{h} the charge clause is not fully drawn:\n{}",
            drawn.join("\n")
        );
        press_ctrl(&mut m, KeyCode::Char('t'));
        c31_e1_pump(&mut m);
        assert!(
            lock_unpoisoned(&requests).is_empty(),
            "at {w}x{h} (real viewport) the second Ctrl+T dispatched unseen: {:?}",
            lock_unpoisoned(&requests)
        );
    }
    // Control at an ordinary size: the disclosure
    // IS presented by the real draw, and the
    // second press dispatches exactly the test.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    let drawn = c31_e3_arm_in_command_mode(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "at 80x24 the charge disclosure is presented:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "at 80x24 the presented disclosure authorizes the test"
    );
}

#[test]
fn c31_e3_dropdown_no_blind_dispatch_at_real_viewport_height() {
    // E3 blocker 1, dropdown context: at 80x10 the
    // real viewport draws the header row only —
    // the arm line is below the fold.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(m.ai.dropdown.is_some(), "the provider dropdown is open");
    press_ctrl(&mut m, KeyCode::Char('t'));
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("can incur a provider charge")),
        "the first Ctrl+T arms"
    );
    let drawn = c31_e3_draw(&mut m, 80, 10);
    assert!(
        !c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "repro geometry: at 80x10 (real viewport) the dropdown's charge clause is not drawn:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "at 80x10 (real viewport) the dropdown's second Ctrl+T dispatched unseen: {:?}",
        lock_unpoisoned(&requests)
    );
    // Control: at 80x24 the dropdown presents the
    // disclosure and the second press dispatches.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    press_ctrl(&mut m, KeyCode::Char('p'));
    press_ctrl(&mut m, KeyCode::Char('t'));
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "at 80x24 the dropdown presents the charge disclosure:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "at 80x24 the dropdown's presented disclosure authorizes the test"
    );
}

#[test]
fn c31_e3_plain_panel_no_blind_dispatch_at_real_viewport_height() {
    // E3 blocker 1, plain context: at 80x10 the
    // real viewport shows the arm notice's tail
    // only — the charge clause is above the fold.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    press_ctrl(&mut m, KeyCode::Char('t'));
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("can incur a provider charge")),
        "the first Ctrl+T arms"
    );
    let drawn = c31_e3_draw(&mut m, 80, 10);
    assert!(
        !c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "repro geometry: at 80x10 (real viewport) the plain panel's charge clause is not drawn:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "at 80x10 (real viewport) the plain panel's second Ctrl+T dispatched unseen: {:?}",
        lock_unpoisoned(&requests)
    );
    // Control at 80x24: presented, and the second
    // press dispatches.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    press_ctrl(&mut m, KeyCode::Char('t'));
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "at 80x24 the plain panel presents the charge disclosure:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "at 80x24 the plain panel's presented disclosure authorizes the test"
    );
}

#[test]
fn c31_e3_width_cases_dispatch_exactly_when_the_disclosure_is_drawn() {
    // E3 blocker 1, the width off-by-one: at 20x18
    // the drawn pinned rows ended "…can incur / a
    // provider" (the charge word cut) yet the
    // second Ctrl+T dispatched; the same at 20x24
    // with an arm and a refusal competing. The
    // invariant, whichever way the wrap falls:
    // dispatch happens exactly when the complete
    // essential disclosure was drawn.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    let drawn = c31_e3_arm_in_command_mode(&mut m, 20, 18);
    let visible = c31_e2_squash(&drawn).contains("can incur a provider charge");
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    let dispatched = !lock_unpoisoned(&requests).is_empty();
    assert_eq!(
        dispatched, visible,
        "at 20x18 dispatch happened exactly when the disclosure was drawn \
         (visible={visible}, requests={:?})",
        lock_unpoisoned(&requests)
    );
    if dispatched {
        assert_eq!(
            lock_unpoisoned(&requests).as_slice(),
            ["GET /v1/models", "POST /v1/chat/completions"]
        );
    }

    // Arm + refusal at 20x24.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/bogus");
    press(&mut m, KeyCode::Enter);
    press_ctrl(&mut m, KeyCode::Char('t'));
    let drawn = c31_e3_draw(&mut m, 20, 24);
    let visible = c31_e2_squash(&drawn).contains("can incur a provider charge");
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    let dispatched = !lock_unpoisoned(&requests).is_empty();
    assert_eq!(
        dispatched, visible,
        "at 20x24 (arm + refusal) dispatch happened exactly when the disclosure was drawn \
         (visible={visible}, requests={:?})",
        lock_unpoisoned(&requests)
    );
    if dispatched {
        assert_eq!(
            lock_unpoisoned(&requests).as_slice(),
            ["GET /v1/models", "POST /v1/chat/completions"]
        );
    }
}

#[test]
fn c31_e3_remove_arm_requires_the_presented_disclosure() {
    // E3 blocker 3: the remove arm's second Delete
    // was ungated — at 40x10 it removed a managed
    // provider with "cannot be undone" never drawn.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, _requests) = ai_stub_counting();
    let (home, mut m) = a6g_ops_home(
        "c31e3-remove",
        &format!(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"a/1\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"b/1\"\n"
        ),
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down); // Beta's row
    press(&mut m, KeyCode::Delete);
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("press Delete again to remove Beta")),
        "the first Delete arms: {:?}",
        ai_notices(&m)
    );
    let drawn = c31_e3_draw(&mut m, 40, 10);
    assert!(
        !c31_e2_squash(&drawn).contains("cannot be undone"),
        "repro geometry: at 40x10 (real viewport) the undo clause is not drawn:\n{}",
        drawn.join("\n")
    );
    press(&mut m, KeyCode::Delete);
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(
        text.contains("\"Beta\""),
        "the second Delete removed Beta with the disclosure undrawn: {text}"
    );
    assert_eq!(m.ai.providers.len(), 2, "both providers stand");
    // Enlarge: the arm survived, the draw now
    // presents the whole disclosure, and Delete
    // removes — file and provider count both move.
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("cannot be undone"),
        "at 80x24 the removal disclosure is presented:\n{}",
        drawn.join("\n")
    );
    press(&mut m, KeyCode::Delete);
    let text = std::fs::read_to_string(home.ai_toml_path()).unwrap();
    assert!(!text.contains("\"Beta\""), "the removal landed: {text}");
    assert!(text.contains("\"Alpha\""), "the other provider stands: {text}");
    assert_eq!(m.ai.providers.len(), 1);
    assert_eq!(m.ai.providers[0].name, "Alpha");
}

#[test]
fn c31_e3_resize_then_confirm_before_any_redraw_executes_nothing() {
    // A presentation is recorded at the size whose
    // draw presented it. A resize followed by the
    // confirming press BEFORE any draw at the new
    // size has no presentation to authorize it —
    // in either direction.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    let drawn = c31_e3_arm_in_command_mode(&mut m, 80, 24);
    assert!(c31_e2_squash(&drawn).contains("can incur a provider charge"));
    // Shrink, then confirm with no draw in between.
    m.term_size = (80, 10);
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "resize-then-confirm before a redraw dispatched: {:?}",
        lock_unpoisoned(&requests)
    );
    // A draw at a size with no transcript row at
    // all (80x9, E3 geometry) presents nothing
    // either, so the arm still cannot execute;
    // growing back and drawing re-presents it,
    // and the press runs.
    let _ = c31_e3_draw(&mut m, 80, 9);
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "at 80x9 (real viewport) the arm still dispatched unseen: {:?}",
        lock_unpoisoned(&requests)
    );
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(c31_e2_squash(&drawn).contains("can incur a provider charge"));
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "grown back and re-presented, the kept arm dispatches"
    );

    // The reverse: armed where the disclosure
    // cannot be presented, enlarged WITHOUT a
    // draw, confirm — still nothing (no draw at
    // the new size has presented anything).
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    let _ = c31_e3_arm_in_command_mode(&mut m, 16, 10);
    m.term_size = (80, 24);
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "enlarge-then-confirm before a redraw dispatched: {:?}",
        lock_unpoisoned(&requests)
    );
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(c31_e2_squash(&drawn).contains("can incur a provider charge"));
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "after a presenting draw at the new size, the test runs"
    );
}

#[test]
fn c31_e3_target_change_requires_its_own_presentation() {
    // Authorization names its target: a disclosure
    // presented for Alpha does not authorize
    // testing Beta. Arming Beta (Ctrl+T on Beta's
    // row) starts a fresh arm; until a draw
    // presents BETA's disclosure, the confirming
    // press executes nothing.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (url, requests) = ai_stub_counting();
    let (_home, mut m) = a6g_ops_home(
        "c31e3-target",
        &format!(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"a/1\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"b/1\"\n"
        ),
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    c31_e1_pump(&mut m);
    lock_unpoisoned(&requests).clear(); // drain any open-time discovery
    press_ctrl(&mut m, KeyCode::Char('t')); // arm Alpha (the selected row)
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let squashed = c31_e2_squash(&drawn);
    assert!(
        squashed.contains("test Alpha") && squashed.contains("can incur a provider charge"),
        "Alpha's disclosure is presented:\n{}",
        drawn.join("\n")
    );
    press(&mut m, KeyCode::Down); // Beta's row — navigation keeps the arm
    press_ctrl(&mut m, KeyCode::Char('t')); // arm Beta (first press for Beta)
    assert!(
        ai_notices(&m)
            .iter()
            .any(|n| n.contains("testing Beta sends one minimal chat request")),
        "Ctrl+T on Beta's row arms Beta: {:?}",
        ai_notices(&m)
    );
    press_ctrl(&mut m, KeyCode::Char('t')); // confirm — no draw since the re-arm
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "Beta executed on Alpha's presentation: {:?}",
        lock_unpoisoned(&requests)
    );
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let squashed = c31_e2_squash(&drawn);
    assert!(
        squashed.contains("test Beta") && squashed.contains("can incur a provider charge"),
        "Beta's own disclosure is presented:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "with its own presentation, Beta's test runs"
    );
}

#[test]
fn c31_e3_scrolling_after_presentation_keeps_the_authorization() {
    // The contracted exemption (E2/E3 verified):
    // once the disclosure HAS been displayed,
    // scrolling away to read the transcript does
    // not revoke it — the confirming press still
    // runs the test.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    for i in 0..40 {
        m.ai.entries.push(AiEntry::Notice(format!("filler {i}")));
    }
    press_ctrl(&mut m, KeyCode::Char('t'));
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "the arm notice is presented at the transcript's foot:\n{}",
        drawn.join("\n")
    );
    press(&mut m, KeyCode::PageUp);
    press(&mut m, KeyCode::PageUp);
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        !c31_e2_squash(&drawn).contains("can incur a provider charge"),
        "scrolled away, the disclosure is off screen:\n{}",
        drawn.join("\n")
    );
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert_eq!(
        lock_unpoisoned(&requests).as_slice(),
        ["GET /v1/models", "POST /v1/chat/completions"],
        "scrolling after presentation does not revoke the authorization"
    );
}

#[test]
fn c31_e3_disarm_after_presentation_still_disarms() {
    // Existing disarming events invalidate a
    // presented arm as before (E1/B2): Tab
    // completion after a presenting draw leaves
    // nothing live — the next Ctrl+T only re-arms.
    let (url, requests) = ai_stub_counting();
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    let drawn = c31_e3_arm_in_command_mode(&mut m, 80, 24);
    assert!(c31_e2_squash(&drawn).contains("can incur a provider charge"));
    press(&mut m, KeyCode::Tab);
    assert_eq!(m.ai.input, "/model");
    press_ctrl(&mut m, KeyCode::Char('t'));
    c31_e1_pump(&mut m);
    assert!(
        lock_unpoisoned(&requests).is_empty(),
        "Tab left the presented arm live and Ctrl+T ran the test: {:?}",
        lock_unpoisoned(&requests)
    );
}

#[test]
fn c31_e3_refusal_mirrors_name_the_real_key_sequences() {
    // E3 blocker 2: the compact mirrors must name
    // the sequences that actually work — Esc then
    // Enter sends an unknown command literally;
    // two Esc presses cancel a stream while the
    // suggestions are up (the first only dismisses
    // them).
    let (url, _bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/zzz");
    press(&mut m, KeyCode::Enter);
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("Esc, then Enter to send literally"),
        "the unknown-command mirror names the real sequence:\n{}",
        drawn.join("\n")
    );

    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "hello");
    press(&mut m, KeyCode::Enter);
    assert!(m.ai.streaming(), "the send dispatched");
    type_text(&mut m, "/clear");
    press(&mut m, KeyCode::Enter);
    let drawn = c31_e3_draw(&mut m, 80, 24);
    assert!(
        c31_e2_squash(&drawn).contains("Esc twice to cancel stream"),
        "the streaming mirror names the real sequence:\n{}",
        drawn.join("\n")
    );
    ai_wait_idle(&mut m);
    assert_eq!(lock_unpoisoned(&bodies).len(), 1);
}
