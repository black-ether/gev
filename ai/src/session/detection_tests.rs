//! Lazy context-window detection lifecycle tests (Session-level).
use super::*;
use crate::client::{AuthMethod, ChatMessage};
use crate::exec::{mock::MockExecutor, ExecOutcome, ExecScope, ResolvedShell, ShellExecutor};
use crate::session::segments::SOLICITATION_NOTE;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

struct Stub {
    base_url: String,
    heads: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Stub {
    fn start(
        models: Arc<dyn Fn(usize) -> (u16, String) + Send + Sync>,
        chats: Vec<String>,
    ) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let heads = Arc::new(Mutex::new(Vec::new()));
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (h, b, s) = (heads.clone(), bodies.clone(), stop.clone());
        let chats = Arc::new(Mutex::new(VecDeque::from(chats)));
        let models_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let handle = std::thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else { break };
                if s.load(Ordering::SeqCst) {
                    break;
                }
                let (heads, bodies, chats, models, models_count) = (
                    h.clone(),
                    b.clone(),
                    chats.clone(),
                    models.clone(),
                    models_count.clone(),
                );
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let head_end = loop {
                        let Ok(n) = stream.read(&mut buf) else { return };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    let mut body = raw[head_end..].to_vec();
                    while body.len() < len {
                        let Ok(n) = stream.read(&mut buf) else { return };
                        if n == 0 {
                            break;
                        }
                        body.extend_from_slice(&buf[..n]);
                    }
                    heads.lock().unwrap().push(head.clone());
                    bodies
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&body).into_owned());
                    let response = if head.contains("/models") {
                        let idx = models_count.fetch_add(1, Ordering::SeqCst);
                        let (status, body) = models(idx);
                        json_response(status, &body)
                    } else {
                        let reply = chats
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or_else(|| sse_text("answer", None));
                        reply
                    };
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                });
            }
        });
        Stub {
            base_url: format!("http://{addr}/v1"),
            heads,
            bodies,
            stop,
            handle: Some(handle),
        }
    }

    fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap().clone()
    }
    fn chat_bodies(&self) -> Vec<String> {
        let heads = self.heads();
        let bodies = self.bodies.lock().unwrap().clone();
        heads
            .into_iter()
            .zip(bodies)
            .filter(|(head, _)| head.contains("/chat/completions"))
            .map(|(_, body)| body)
            .collect()
    }
    fn models_requests(&self) -> usize {
        self.heads()
            .iter()
            .filter(|head| head.contains("/models"))
            .count()
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.base_url.trim_start_matches("http://").trim_end_matches("/v1"));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn json_response(status: u16, body: &str) -> String {
    let reason = if status == 200 { "OK" } else { "Error" };
    format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn sse_text(text: &str, prompt_tokens: Option<u64>) -> String {
    let usage = prompt_tokens
        .map(|n| format!("data: {{\"choices\":[],\"usage\":{{\"prompt_tokens\":{n},\"completion_tokens\":1}}}}\n\n"))
        .unwrap_or_default();
    let body = format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{text}\"}},\"finish_reason\":\"stop\"}}]}}\n\n{usage}data: [DONE]\n\n"
    );
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn sse_shell_call(command: &str, prompt_tokens: Option<u64>) -> String {
    let event = serde_json::json!({"choices": [{"delta": {"tool_calls": [{
        "index": 0, "id": "call_fixture", "type": "function",
        "function": {"name": "shell", "arguments": serde_json::json!({"command": command}).to_string()},
    }]}, "finish_reason": "tool_calls"}]});
    let usage = prompt_tokens
        .map(|n| format!("data: {{\"choices\":[],\"usage\":{{\"prompt_tokens\":{n},\"completion_tokens\":1}}}}\n\n"))
        .unwrap_or_default();
    let body = format!("data: {event}\n\n{usage}data: [DONE]\n\n");
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn stubbed_config(stub: &Stub, ai_path: &std::path::Path) -> AiConfig {
    std::fs::write(
        ai_path,
        format!(
            "# keep comment\n[[providers]]\nname = \"Fixture\"\nbase_url = {:?}\nmodel = \"m\"\nauth = \"none\"\n",
            stub.base_url
        ),
    )
    .unwrap();
    let mut cfg = AiConfig::default();
    cfg.provider_name = "Fixture".into();
    cfg.base_url = stub.base_url.clone();
    cfg.model = "m".into();
    cfg.auth = AuthMethod::None;
    cfg.api_key_env.clear();
    cfg.capabilities.shell = true;
    cfg.config_path = Some(ai_path.to_path_buf());
    cfg
}

fn target() -> TargetInfo {
    TargetInfo {
        kind: "document",
        ranges: vec![],
        breadcrumb: String::new(),
    }
}

fn drive_turn(session: &mut Session, question: &str) -> Vec<Outcome> {
    let outcome = session.send(question, vec![ChatMessage::user(question.into())], &target());
    assert!(matches!(outcome, SendOutcome::Dispatched), "{outcome:?}");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut all = Vec::new();
    loop {
        let batch = session.poll();
        let ended = batch
            .iter()
            .any(|outcome| matches!(outcome, Outcome::TurnEnded));
        all.extend(batch);
        if ended {
            break;
        }
        assert!(Instant::now() < deadline, "turn did not finish: {all:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    all
}

fn attach_mock(session: &mut Session) {
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let executor: Arc<dyn ShellExecutor> = mock;
    session.attach_executor(executor).unwrap();
    session
        .attach_exec_scope(ExecScope::new(
            std::env::current_dir().unwrap(),
            ResolvedShell {
                dialect: crate::exec::ExecDialect::Bash,
                executable: std::env::current_exe().unwrap(),
            },
            vec![],
        ))
        .unwrap();
}

#[test]
fn detected_window_arms_from_round_two_and_caches_with_detected_comment() {
    let dir = crate::temp::TestDir::new("gev-detect-arms");
    let ai_path = dir.join("ai.toml");
    let stub = Stub::start(
        Arc::new(|_| {
            (
                200,
                r#"{"data":[{"id":"m","context_length":1000}]}"#.to_string(),
            )
        }),
        vec![
            sse_shell_call("echo hi", Some(100)),
            sse_text("done", Some(100)),
        ],
    );
    let cfg = stubbed_config(&stub, &ai_path);
    let mut session = Session::new();
    attach_mock(&mut session);
    session.set_config(cfg);
    let outcomes = drive_turn(&mut session, "run it");
    assert!(
        outcomes
            .iter()
            .any(|o| matches!(o, Outcome::TurnEnded)),
        "{outcomes:?}"
    );
    let bodies = stub.chat_bodies();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(!bodies[0].contains("checkpoint"), "round 1 is not armed: {}", bodies[0]);
    assert!(
        bodies[1].contains(SOLICITATION_NOTE) || bodies[1].contains("checkpoint"),
        "round 2 is armed from the detected window: {}",
        bodies[1]
    );
    let summary = session.last_turn_summary().cloned().expect("summary");
    assert!(summary.context_note.is_none(), "{:?}", summary.context_note);
    let text = std::fs::read_to_string(&ai_path).unwrap();
    assert!(text.contains("# keep comment"), "{text}");
    assert!(text.contains("context_window = 1000 # detected "), "{text}");
    let store = crate::settings::SettingsStore::from_ai_path(&ai_path);
    let providers = crate::client::AiProviders::from_toml_str_checked(&text).unwrap();
    assert_eq!(providers.context_window_for("Fixture", "m"), Some(1000));
    assert!(providers.context_window_detected("Fixture", "m"));
    let _ = store;
}

#[test]
fn detection_failure_notes_once_in_stats_line_and_does_not_fail_ask() {
    let dir = crate::temp::TestDir::new("gev-detect-fail");
    let ai_path = dir.join("ai.toml");
    let stub = Stub::start(
        Arc::new(|_| (500, r#"{"error":"no models"}"#.to_string())),
        vec![sse_text("first", None), sse_text("second", None)],
    );
    let cfg = stubbed_config(&stub, &ai_path);
    let mut session = Session::new();
    session.set_config(cfg);
    let outcomes = drive_turn(&mut session, "one");
    assert!(outcomes.iter().any(|o| matches!(o, Outcome::TurnEnded)));
    let first = session.last_turn_summary().cloned().expect("first summary");
    let note = first.context_note.expect("failure note in first stats line");
    assert!(note.contains("context window not detected"), "{note}");
    assert_eq!(session.last_answer(), Some("first"));

    let _ = drive_turn(&mut session, "two");
    let second = session.last_turn_summary().cloned().expect("second summary");
    assert!(second.context_note.is_none(), "note only once: {:?}", second.context_note);
    assert_eq!(session.last_answer(), Some("second"));
    assert_eq!(stub.models_requests(), 1, "one attempt per Session");
    let text = std::fs::read_to_string(&ai_path).unwrap();
    assert!(!text.contains("[[models]]"), "failure caches nothing: {text}");
    let providers = crate::client::AiProviders::from_toml_str_checked(&text).unwrap();
    assert_eq!(providers.context_window_for("Fixture", "m"), None);
}

#[test]
fn detection_never_blocks_the_first_answer() {
    let dir = crate::temp::TestDir::new("gev-detect-nonblock");
    let ai_path = dir.join("ai.toml");
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let gate_for_models = gate.clone();
    let stub = Stub::start(
        Arc::new(move |_| {
            let (lock, cv) = &*gate_for_models;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = cv.wait(released).unwrap();
            }
            (
                200,
                r#"{"data":[{"id":"m","context_length":2048}]}"#.to_string(),
            )
        }),
        vec![sse_text("fast answer", None)],
    );
    let cfg = stubbed_config(&stub, &ai_path);
    let mut session = Session::new();
    session.set_config(cfg);
    let outcomes = drive_turn(&mut session, "hello");
    assert!(outcomes.iter().any(|o| matches!(o, Outcome::TurnEnded)));
    assert_eq!(session.last_answer(), Some("fast answer"));
    // Release the detection response; it finishes and caches without
    // disturbing the already-completed answer.
    {
        let (lock, cv) = &*gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while !std::fs::read_to_string(&ai_path)
        .unwrap_or_default()
        .contains("# detected ")
    {
        assert!(Instant::now() < deadline, "detection did not finish after release");
        std::thread::sleep(Duration::from_millis(5));
    }
}


#[test]
fn detected_window_is_tagged_and_ignored_after_model_switch() {
    let dir = crate::temp::TestDir::new("gev-detect-switch-tag");
    let ai_path = dir.join("ai.toml");
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let gate_for_models = gate.clone();
    let stub = Stub::start(
        Arc::new(move |idx| {
            if idx == 0 {
                let (lock, cv) = &*gate_for_models;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = cv.wait(released).unwrap();
                }
                (
                    200,
                    r#"{"data":[{"id":"m","context_length":1000}]}"#.to_string(),
                )
            } else {
                (
                    200,
                    r#"{"data":[{"id":"n","context_length":2000}]}"#.to_string(),
                )
            }
        }),
        vec![sse_text("first", None), sse_text("second", None)],
    );
    let cfg = stubbed_config(&stub, &ai_path);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    let outcomes = drive_turn(&mut session, "one");
    assert!(outcomes.iter().any(|o| matches!(o, Outcome::TurnEnded)));
    assert_eq!(session.last_answer(), Some("first"));

    // Switch models while the old detection worker is still in flight.
    let mut next = cfg.clone();
    next.model = "n".into();
    session.set_config(next);
    {
        let (lock, cv) = &*gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(&ai_path)
        .unwrap_or_default()
        .contains("context_window = 1000 # detected ")
    {
        assert!(Instant::now() < deadline, "old detection did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Let the worker's result reach the session and be absorbed; it must
    // not land on the new model.
    for _ in 0..20 {
        let _ = session.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        session.config().and_then(|c| c.context_window),
        None,
        "stale result for m must not apply to n"
    );

    // The new model gets its own detection attempt.
    let outcomes = drive_turn(&mut session, "two");
    assert!(outcomes.iter().any(|o| matches!(o, Outcome::TurnEnded)));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let _ = session.poll();
        if session.config().and_then(|c| c.context_window) == Some(2000) {
            break;
        }
        assert!(Instant::now() < deadline, "new model detection did not apply");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(stub.models_requests(), 2, "one attempt per config identity");
    let text = std::fs::read_to_string(&ai_path).unwrap();
    assert!(text.contains("context_window = 2000 # detected "), "{text}");
}

#[test]
fn failed_detection_retries_after_config_identity_change() {
    let dir = crate::temp::TestDir::new("gev-detect-switch-fail");
    let ai_path = dir.join("ai.toml");
    let stub = Stub::start(
        Arc::new(|idx| {
            if idx == 0 {
                (500, r#"{"error":"no models"}"#.to_string())
            } else {
                (
                    200,
                    r#"{"data":[{"id":"n","context_length":3000}]}"#.to_string(),
                )
            }
        }),
        vec![sse_text("first", None), sse_text("second", None)],
    );
    let cfg = stubbed_config(&stub, &ai_path);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    let outcomes = drive_turn(&mut session, "one");
    assert!(outcomes.iter().any(|o| matches!(o, Outcome::TurnEnded)));
    let first = session.last_turn_summary().cloned().expect("first summary");
    assert!(
        first
            .context_note
            .as_deref()
            .is_some_and(|note| note.contains("context window not detected")),
        "{:?}",
        first.context_note
    );

    let mut next = cfg.clone();
    next.model = "n".into();
    session.set_config(next);
    let outcomes = drive_turn(&mut session, "two");
    assert!(outcomes.iter().any(|o| matches!(o, Outcome::TurnEnded)));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let _ = session.poll();
        if session.config().and_then(|c| c.context_window) == Some(3000) {
            break;
        }
        assert!(Instant::now() < deadline, "new model detection did not apply");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(stub.models_requests(), 2, "new identity retries detection");
    let text = std::fs::read_to_string(&ai_path).unwrap();
    assert!(text.contains("context_window = 3000 # detected "), "{text}");
}

#[test]
fn no_cache_target_skips_detection_entirely() {
    let dir = crate::temp::TestDir::new("gev-detect-no-target");
    let ai_path = dir.join("ai.toml");
    let stub = Stub::start(
        Arc::new(|_| {
            (
                200,
                r#"{"data":[{"id":"m","context_length":4096}]}"#.to_string(),
            )
        }),
        vec![sse_text("answer", None)],
    );
    let mut cfg = stubbed_config(&stub, &ai_path);
    cfg.config_path = None;
    let mut session = Session::new();
    session.set_config(cfg);
    let outcomes = drive_turn(&mut session, "hello");
    assert!(outcomes.iter().any(|o| matches!(o, Outcome::TurnEnded)));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(stub.models_requests(), 0, "no cache target, no /models fetch");
    assert_eq!(session.config().and_then(|c| c.context_window), None);
}
