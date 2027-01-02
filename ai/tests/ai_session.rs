//! A5e — the second-host proof: `ai_engine::session::
//! Session` driven end-to-end with NO panel, no Model,
//! no viewer code. A minimal host (config loaded through
//! the engine's own `ai.toml` path, a host-created
//! research logger, the pending-message assembly the
//! panel does, and a poll loop) is all a standalone
//! interface — the future `gev "question"` CLI — needs
//! from the engine.
//!
//! Proofs:
//! 1. A document-free conversation: an ordinary question
//!    answered without structural context.
//! 2. Multi-turn conversation: follow-up questions
//!    assembled from the Session's own history, the
//!    accumulated history visible in the request bodies.
//! 3. The selection block (A6d follow-up): a host
//!    resolving a rejected explicit selection through
//!    the engine gets a blocked config, and
//!    `Session::send` refuses — the transmission block
//!    lives in the engine, not in any host's UI.
//!    Explicitly resolving another provider lifts it.
//!
//! In every proof the host renders ONLY committed final
//! answers to its "stdout" (the clean-output property):
//! provisional deltas are consumed but committed only on
//! a `Final` disposition.

use gev_ai::client::{AiProviders, ChatMessage};
use gev_ai::session::{AnswerDisposition, Outcome, Refusal, SendOutcome, Session};
use gev_ai::ailog::{AiLogger, TargetInfo};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---- Stub server (the ai_client.rs pattern, -------
// ---- recording full request bodies) ----------------

/// Scrub the ambient proxy variables once per test
/// process: the client resolves proxies from the
/// environment (ureq's default), which would route
/// localhost stub requests through whatever proxy the
/// machine happens to configure. Production proxy
/// support is untouched.
fn scrub_proxy_env() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for var in [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "NO_PROXY",
            "no_proxy",
        ] {
            std::env::remove_var(var);
        }
    });
}

/// Lock a test mutex, recovering the guard when a
/// previous holder panicked.
fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Stub {
    base_url: String,
    bodies: Arc<Mutex<Vec<Vec<u8>>>>,
}

/// One scripted response per accepted connection;
/// every request body is recorded verbatim.
fn start_stub(script: Vec<String>) -> Stub {
    scrub_proxy_env();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    std::thread::spawn(move || {
        for response in script {
            let (mut stream, _) = listener.accept().expect("stub: accepting a connection");
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut body_at = None;
            while body_at.is_none() {
                let n = stream.read(&mut chunk).expect("stub: reading the request head");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find(&buf, b"\r\n\r\n") {
                    body_at = Some(pos + 4);
                }
            }
            let Some(body_at) = body_at else { continue };
            let head = String::from_utf8_lossy(&buf[..body_at]).to_string();
            let len: usize = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse().ok())
                })
                .unwrap_or(0);
            while buf.len() < body_at + len {
                let n = stream.read(&mut chunk).expect("stub: reading the request body");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            lock_unpoisoned(&seen).push(buf[body_at..body_at + len].to_vec());
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
        }
    });
    Stub {
        base_url: format!("http://{addr}/v1"),
        bodies,
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn sse_response(events: &[serde_json::Value]) -> String {
    let mut body = String::new();
    for e in events {
        body.push_str("data: ");
        body.push_str(&e.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn content_delta(text: &str) -> serde_json::Value {
    serde_json::json!({"choices": [{"delta": {"content": text}}]})
}

fn reasoning_delta(text: &str) -> serde_json::Value {
    serde_json::json!({"choices": [{"delta": {"reasoning": text}}]})
}

fn usage_chunk(prompt: u64, completion: u64) -> serde_json::Value {
    serde_json::json!({"choices": [], "usage": {"prompt_tokens": prompt, "completion_tokens": completion}})
}

/// A scripted reply: the given content deltas, then a
/// usage chunk.
fn reply(parts: &[&str], usage: (u64, u64)) -> String {
    let mut events: Vec<serde_json::Value> = parts.iter().map(|p| content_delta(p)).collect();
    events.push(usage_chunk(usage.0, usage.1));
    sse_response(&events)
}

// ---- Temp dirs --------------------------------------

struct TempDir(gev_ai::temp::TestDir);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        TempDir(gev_ai::temp::TestDir::new(&format!("gev-a5e-{tag}")))
    }
}

// ---- The test host ----------------------------------

/// Load the config through the engine's own loading
/// path: a temp `ai.toml` pointing at the stub,
/// keyless, resolved by `AiProviders`.
fn load_stub_config(dir: &TempDir, base_url: &str) -> gev_ai::client::AiConfig {
    let path = dir.0.join("ai.toml");
    std::fs::write(
        &path,
        format!("base_url = \"{base_url}\"\nmodel = \"stub/model\"\napi_key_env = \"\"\n"),
    )
    .unwrap();
    let cfg = AiProviders::load_from(&path).resolve(None, None).unwrap();
    assert_eq!(cfg.base_url, base_url, "the temp ai.toml resolved");
    assert_eq!(cfg.model, "stub/model");
    assert!(!cfg.wants_key(), "the stub provider is keyless");
    cfg
}

/// The pending-message assembly, the same shape the
/// panel builds: the system content, the Session's
/// own history, and the new user message (which is
/// the one `send` commits to history).
fn pending(session: &Session, cfg: &gev_ai::client::AiConfig, question: &str) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::system(gev_ai::context::system_content(cfg))];
    messages.extend(session.history().iter().filter_map(|message| message.as_chat_message()));
    messages.push(ChatMessage::user(question.to_string()));
    messages
}

/// The no-target `TargetInfo` (the view policy's
/// document shape): the question concerns the
/// document as a whole.
fn document_target() -> TargetInfo {
    TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
    }
}

/// Drive the session's poll loop (the host owns the
/// cadence; the session has no loop of its own) until
/// the turn ends.
fn drive(session: &mut Session) -> Vec<Outcome> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut out = Vec::new();
    loop {
        out.extend(session.poll());
        if out.iter().any(|o| matches!(o, Outcome::TurnEnded)) {
            return out;
        }
        assert!(
            Instant::now() < deadline,
            "the turn did not end; outcomes so far: {out:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The minimal clean host: it consumes every outcome
/// but renders ONLY committed final answers. Provisional
/// deltas accumulate into a pending buffer that is
/// flushed to "stdout" exactly on a `Final`
/// disposition and dropped on every other completion —
/// the clean-output discipline for a standalone
/// interface's stdout.
#[derive(Default)]
struct CleanHost {
    stdout: String,
    pending: String,
}

impl CleanHost {
    fn apply(&mut self, outcomes: &[Outcome]) {
        for o in outcomes {
            match o {
                Outcome::AnswerDelta(s) => self.pending.push_str(s),
                Outcome::AnswerCompleted { disposition, .. } => {
                    if *disposition == AnswerDisposition::Final {
                        self.stdout.push_str(&self.pending);
                    }
                    self.pending.clear();
                }
                _ => {}
            }
        }
    }
}

/// One tag per outcome, for exact sequence assertions.
fn tags(outcomes: &[Outcome]) -> Vec<String> {
    outcomes
        .iter()
        .map(|o| match o {
            Outcome::ReasoningDelta(_) => "reasoning".to_string(),
            Outcome::AnswerDelta(_) => "answer".to_string(),
            Outcome::AnswerCompleted { disposition, .. } => {
                format!("completed:{disposition:?}")
            }
            Outcome::Notice(_) => "notice".to_string(),
            Outcome::Disconnected => "disconnected".to_string(),
            Outcome::TurnEnded => "turn-ended".to_string(),
            Outcome::ExecutionStarted { .. } => "execution-started".to_string(),
            Outcome::FileChanges { .. } => "file-changes".to_string(),
            Outcome::Checkpoint { .. } => "checkpoint".to_string(),
            Outcome::Collapse { .. } => "collapse".to_string(),
            Outcome::ToolResultTrim { .. } => "tool-result-trim".to_string(),
            Outcome::TurnSummary(_) => "turn-summary".to_string(),
            Outcome::RoundStatus(_) => "round-status".to_string(),
            Outcome::ExecutionRefused { .. } => "execution-refused".to_string(),
            Outcome::ExecutionCompleted { .. } => "execution-completed".to_string(),
            Outcome::ExecutionOutput { .. } => "execution-output".to_string(),
            Outcome::NativeToolSettled { .. } => "tool-settled".to_string(),
            Outcome::ScheduleAccepted(_) => "schedule-accepted".to_string(),
        })
        .collect()
}

fn history_pairs(session: &Session) -> Vec<(&'static str, &str)> {
    session
        .history()
        .iter()
        .filter_map(|m| match m {
            gev_ai::client::Message::User(text) => Some(("user", text.as_str())),
            gev_ai::client::Message::Assistant { text: Some(text), .. } => Some(("assistant", text.as_str())),
            _ => None,
        })
        .collect()
}

// ---- Proof 2: document-free conversation ------------

#[test]
fn session_answers_a_general_question_with_an_empty_document() {
    let tmp = TempDir::new("free");
    let stub = start_stub(vec![sse_response(&[
        reasoning_delta("thinking"),
        content_delta("Par"),
        content_delta("is."),
        usage_chunk(30, 2),
    ])]);
    let cfg = load_stub_config(&tmp, &stub.base_url);
    let mut session = Session::new();
    session.set_config(cfg.clone());

    let question = "What is the capital of France?";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);

    let outcomes = drive(&mut session);
    let mut host = CleanHost::default();
    host.apply(&outcomes);

    assert_eq!(
        tags(&outcomes),
        ["reasoning", "answer", "answer", "completed:Final", "turn-summary", "turn-ended"]
    );
    assert_eq!(host.stdout, "Paris.");
    assert_eq!(
        history_pairs(&session),
        [("user", question), ("assistant", "Paris.")]
    );
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1, "exactly one request");
}

#[test]
fn recorded_reasoning_preserves_provider_newlines_verbatim() {
    let tmp = TempDir::new("reasoning-reflow-recorded");
    let raw = "Let\nme\nthink.\n\nNext\nparagraph";
    let events: Vec<serde_json::Value> = [
        "Let\n",
        "me\n",
        "think.\n",
        "\n",
        "Next\n",
        "paragraph",
    ]
    .iter()
    .map(|token| reasoning_delta(token))
    .chain([content_delta("Done.\n"), content_delta("\nNext paragraph."), usage_chunk(12, 4)])
    .collect();
    let stub = start_stub(vec![sse_response(&events), reply(&["Follow-up answer."], (20, 5))]);
    let cfg = load_stub_config(&tmp, &stub.base_url);
    let log_base = tmp.0.join("logs");
    let logger = AiLogger::create(&log_base).expect("the log session creates");
    logger.session_start(serde_json::json!({"host": "reasoning-reflow-test"}));
    let session_dir = logger.session_dir().to_path_buf();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger).expect("idle session accepts logger");
    let question = "Explain alpha.";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    let _ = drive(&mut session);
    let first_sidecar = session_dir.join("payloads/t1-r1-response.json");
    let first_bytes = std::fs::read(&first_sidecar).unwrap();
    let next = "Follow up.";
    assert_eq!(session.send(next, pending(&session, &cfg, next), &document_target()), SendOutcome::Dispatched);
    let _ = drive(&mut session);
    drop(session);

    assert_eq!(std::fs::read(first_sidecar).unwrap(), first_bytes);
    let response: serde_json::Value = serde_json::from_slice(&first_bytes).unwrap();
    assert_eq!(response["reasoning"], raw);
    assert_eq!(response["content"], "Done.\n\nNext paragraph.");
    assert_eq!(response["narration"]["segments"], serde_json::json!([
        {"frame":0,"role":"thinking","source":"reasoning","bytes":[0,raw.len()]},
        {"frame":1,"role":"assistant","source":"content","bytes":[0,22]},
    ]));

    let event_log = std::fs::read_to_string(session_dir.join("events.jsonl")).unwrap();
    let events = event_log
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    let request_end = events.iter().find(|row| row["kind"] == "request_end")
        .expect("request_end recorded");
    assert_eq!(request_end["response"], "payloads/t1-r1-response.json");
    for turn_id in [1, 2] {
        let end = events.iter().find(|row| row["kind"] == "turn_end" && row["turn_id"] == turn_id).unwrap();
        assert_eq!(end["outcome"], "answered");
        assert_eq!(end["answer_request_id"], 1);
    }
}

// ---- Proof 3: multi-turn conversation ---------------

#[test]
fn session_follow_up_turns_build_on_its_own_history() {
    let tmp = TempDir::new("turns");
    let stub = start_stub(vec![
        reply(&["Four."], (10, 1)),
        reply(&["Six."], (20, 1)),
        reply(&["Ten."], (30, 1)),
    ]);
    let cfg = load_stub_config(&tmp, &stub.base_url);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    let mut host = CleanHost::default();

    // Three turns, each assembled by the host from
    // the Session's own history — the only state a
    // follow-up needs, and it all lives in the
    // Session.
    for (q, a) in [
        ("What is two plus two?", "Four."),
        ("And three plus three?", "Six."),
        ("And five plus five?", "Ten."),
    ] {
        let outcome = session.send(q, pending(&session, &cfg, q), &document_target());
        assert_eq!(outcome, SendOutcome::Dispatched);
        let outcomes = drive(&mut session);
        host.apply(&outcomes);
        assert_eq!(
            tags(&outcomes),
            ["answer", "completed:Final", "turn-summary", "turn-ended"],
            "turn for {q:?}"
        );
        let last = session.history().last().and_then(|m| m.as_chat_message()).expect("the answer is recorded");
        assert_eq!((last.role, last.content.as_str()), ("assistant", a));
    }
    assert_eq!(host.stdout, "Four.Six.Ten.");
    assert_eq!(
        history_pairs(&session),
        [
            ("user", "What is two plus two?"),
            ("assistant", "Four."),
            ("user", "And three plus three?"),
            ("assistant", "Six."),
            ("user", "And five plus five?"),
            ("assistant", "Ten."),
        ]
    );

    // The follow-up bodies carry the accumulated
    // history: turn 2 sends the whole first exchange
    // before its question; turn 3 sends both.
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 3);
    let parsed: Vec<serde_json::Value> = bodies
        .iter()
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    let system = parsed[0]["messages"][0].clone();
    assert_eq!(
        parsed[1]["messages"],
        serde_json::json!([
            system.clone(),
            {"role": "user", "content": "What is two plus two?"},
            {"role": "assistant", "content": "Four."},
            {"role": "user", "content": "And three plus three?"},
        ])
    );
    assert_eq!(
        parsed[2]["messages"],
        serde_json::json!([
            system,
            {"role": "user", "content": "What is two plus two?"},
            {"role": "assistant", "content": "Four."},
            {"role": "user", "content": "And three plus three?"},
            {"role": "assistant", "content": "Six."},
            {"role": "user", "content": "And five plus five?"},
        ])
    );
}

// ---- Proof 5: the selection block (A6d follow-up) --

#[test]
fn session_send_refuses_a_rejected_selection_and_never_transmits() {
    // The second-host proof of the A6d follow-up
    // correction: a host with NO panel resolves
    // through the engine — and gets the block. The
    // explicitly selected provider was rejected for
    // an invalid authentication definition; the
    // resolved config carries the SelectionBlock,
    // `Session::send` refuses with the typed
    // refusal, and the stub — which hosts BOTH
    // providers' endpoints, so a transmission to
    // either would be recorded — receives nothing.
    // Explicitly resolving another provider lifts
    // the block, and the send then goes to that
    // provider only.
    let tmp = TempDir::new("blocked");
    let stub = start_stub(vec![reply(&["Local answer."], (40, 3))]);
    let path = tmp.0.join("ai.toml");
    std::fs::write(
        &path,
        format!(
            "[[providers]]\nname = \"Broken\"\nbase_url = \"{}\"\nauth = \"bogus\"\napi_key_env = \"\"\nmodel = \"stub/broken\"\n\
             [[providers]]\nname = \"Local\"\nbase_url = \"{}\"\napi_key_env = \"\"\nmodel = \"stub/local\"\n",
            stub.base_url, stub.base_url
        ),
    )
    .unwrap();
    let providers = AiProviders::load_from(&path);
    assert_eq!(providers.auth_rejections.len(), 1);

    // The rejected selection is an ordinary configuration
    // error; no config is produced and no request can be sent.
    let error = providers
        .resolve(Some("Broken"), None)
        .expect_err("rejected selection is a configuration error");
    assert!(error.contains("Broken") && error.contains("bogus"), "{error}");
    assert_eq!(
        lock_unpoisoned(&stub.bodies).len(),
        0,
        "no request reached either provider's endpoint"
    );

    // The lift: the host explicitly resolves another
    // (valid) provider — the selection moved, so
    // the block is gone — and the send goes out to
    // that provider only.
    let question = "What does the widget do?";
    let chosen = providers.resolve(Some("Local"), None).unwrap();
    let mut session = Session::new();
    session.set_config(chosen.clone());
    let outcome = session.send(
        question,
        pending(&session, &chosen, question),
        &document_target(),
    );
    assert_eq!(outcome, SendOutcome::Dispatched);
    let outcomes = drive(&mut session);
    let mut host = CleanHost::default();
    host.apply(&outcomes);
    assert_eq!(host.stdout, "Local answer.");
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 1, "exactly one request left the machine");
    let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(
        body["model"], "stub/local",
        "the explicitly chosen provider's model was used"
    );
}

// ---- A8g: research-log redaction, editor shape ------
//
// The editor's logging shape driven without a panel
// (the A5e host pattern): the host creates the
// logger, registers the resolved key for scrubbing,
// assembles session_start, and the Session records
// the turn. A8g's redaction verification: the key —
// the real credential value, also embedded in the
// question text as a user might paste it — must
// appear NOWHERE in the produced log tree (events
// or payloads), while the scrub visibly acted
// ([redacted] markers present). The CLI's wiring of
// the same logger is verified at binary level in
// cli/tests/cli_ask.rs; the event-kind set asserted
// there is the set asserted here — one Session, one
// logger, both hosts.

const A8G_CANARY_KEY: &str = "sk-a8g-canary-5b1e7d3a9c2f4806";
const A8G_KEY_ENV: &str = "GEV_A8G_TEST_KEY";

fn walk_log_files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a8g_logger_redacts_the_key_from_events_and_payloads() {
    scrub_proxy_env();
    let tmp = TempDir::new("a8g-redact");
    let stub = start_stub(vec![reply(&["Redaction answer."], (17, 4))]);
    std::env::set_var(A8G_KEY_ENV, A8G_CANARY_KEY);
    let path = tmp.0.join("ai.toml");
    std::fs::write(
        &path,
        format!(
            "base_url = \"{}\"\nmodel = \"stub/model\"\napi_key_env = \"{A8G_KEY_ENV}\"\n",
            stub.base_url
        ),
    )
    .unwrap();
    let cfg = AiProviders::load_from(&path).resolve(None, None).unwrap();
    assert!(cfg.wants_key(), "the stub provider carries a key");
    assert_eq!(
        gev_ai::client::resolve_key(&cfg).as_deref(),
        Some(A8G_CANARY_KEY),
        "the canary is the resolved credential"
    );

    let log_base = tmp.0.join("logs");
    let logger = AiLogger::create(&log_base).expect("the log session creates");
    logger.add_secret(gev_ai::client::resolve_key(&cfg).as_deref());
    logger.session_start(serde_json::json!({
        "host": "a8g-editor-shape",
        "provider": cfg.provider_name,
        "base_url": cfg.base_url,
        "model": cfg.model,
        "api_key_env": cfg.api_key_env,
        "key_present": true,
    }));
    let session_dir = logger.session_dir().to_path_buf();

    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger).expect("idle session accepts logger");
    // The canary rides the question itself, as a
    // pasted key would: the payload and the
    // turn_start event both record the question, so
    // both must come out scrubbed.
    let question = format!("My key is {A8G_CANARY_KEY} — what does alpha do?");
    let outcome = session.send(&question, pending(&session, &cfg, &question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    let outcomes = drive(&mut session);
    let mut host = CleanHost::default();
    host.apply(&outcomes);
    assert_eq!(host.stdout, "Redaction answer.");
    drop(session);

    // The whole log tree, byte-searched: the canary
    // appears nowhere; the scrub's marker does.
    let files = walk_log_files(&log_base);
    assert!(
        files.iter().any(|p| p.ends_with("events.jsonl")),
        "the session produced an events file: {files:?}"
    );
    assert!(
        files.iter().any(|p| p.components().any(|c| c.as_os_str() == "payloads")),
        "the session produced payload files: {files:?}"
    );
    let mut saw_redaction = false;
    for file in &files {
        let bytes = std::fs::read(file).unwrap();
        assert!(
            !bytes
                .windows(A8G_CANARY_KEY.len())
                .any(|w| w == A8G_CANARY_KEY.as_bytes()),
            "the credential value appears in {}",
            file.display()
        );
        if bytes.windows(10).any(|w| w == b"[redacted]") {
            saw_redaction = true;
        }
    }
    assert!(saw_redaction, "the scrub visibly acted somewhere in the log tree");

    // The event-kind set: the shared Session shape
    // (the CLI binary test asserts the same set over
    // its own sessions).
    let events = std::fs::read_to_string(session_dir.join("events.jsonl")).unwrap();
    let kinds: Vec<String> = events
        .lines()
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            assert!(v.get("ts").is_some(), "every event is timestamped: {line}");
            assert!(v.get("session_id").is_some(), "every event names its session: {line}");
            v["kind"].as_str().unwrap().to_string()
        })
        .collect();
    for kind in ["session_start", "turn_start", "request_start", "request_end", "turn_end"] {
        assert!(kinds.iter().any(|k| k == kind), "the log records {kind}: {kinds:?}");
    }
    assert_eq!(
        lock_unpoisoned(&stub.bodies).len(),
        1,
        "exactly one request reached the provider"
    );
}

/// G7 (E2 B2.4): cancelling after headers and a
/// usage chunk have arrived claims `request_end`
/// with the real HTTP status and usage, not
/// `status: None`. The provider goes silent after
/// the partial output; the session cancel claim
/// reads the worker-published facts.
#[test]
fn cancel_after_headers_claims_real_status_and_usage() {
    scrub_proxy_env();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut buf = [0u8; 8192];
        let _ = stream.read(&mut buf);
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"reasoning\":\"think\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\" tail\"}}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3}}\n\n",
        );
        let _ = stream.flush();
        // Silent until the client closes at cancel.
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut byte = [0u8; 1];
        let _ = stream.read(&mut byte);
    });
    let tmp = TempDir::new("cancel-claim");
    let cfg = load_stub_config(&tmp, &format!("http://{addr}/v1"));
    let mut session = Session::new();
    session.set_config(cfg.clone());
    let log_base = tmp.0.join("logs");
    let logger = AiLogger::create(&log_base).expect("the log session creates");
    logger.session_start(serde_json::json!({"host": "g7-test"}));
    let session_dir = logger.session_dir().to_path_buf();
    session.attach_logger(logger).expect("idle session accepts logger");
    let question = "What does alpha do?";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    // Poll until the partial answer has been consumed
    // (headers, chunk and usage have all arrived),
    // then cancel mid-silence.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let outcomes = session.poll();
        if outcomes
            .iter()
            .any(|o| matches!(o, Outcome::AnswerDelta(t) if t == " tail"))
        {
            break;
        }
        assert!(Instant::now() < deadline, "the partial chunk arrives");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Give the worker a beat to publish the usage fact
    // that followed the content chunk.
    std::thread::sleep(Duration::from_millis(200));
    let _ = session.poll();
    session.cancel();
    session.wait_for_request_worker();
    let text = std::fs::read_to_string(session_dir.join("events.jsonl")).unwrap();
    let records: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let request_end = records
        .iter()
        .find(|r| r["kind"] == "request_end")
        .expect("request_end is claimed");
    assert_eq!(request_end["outcome"], "cancelled");
    assert_eq!(
        request_end["status"], 200,
        "the claim carries the real status: {request_end}"
    );
    assert_eq!(
        request_end["usage"]["prompt_tokens"], 7,
        "the claim carries the received usage: {request_end}"
    );
    let turn_end = records.iter().find(|r| r["kind"] == "turn_end").unwrap();
    assert_eq!(turn_end["outcome"], "cancelled");
    assert!(turn_end.get("answer_request_id").is_none());
    let response: serde_json::Value = serde_json::from_slice(
        &std::fs::read(session_dir.join(request_end["response"].as_str().unwrap())).unwrap(),
    ).unwrap();
    assert_eq!(response["partial"], true);
    assert_eq!(response["narration"]["segments"], serde_json::json!([
        {"frame":0,"role":"assistant","source":"content","bytes":[0,7]},
        {"frame":1,"role":"thinking","source":"reasoning","bytes":[0,5]},
        {"frame":2,"role":"assistant","source":"content","bytes":[7,12]},
    ]));
}

/// PG5 amendment D1′: turn-identity reservation. A
/// reserved number is burned whether or not the turn
/// commits; a committing turn carries its reserved
/// number; an abandoned reservation is never
/// inherited by a later turn and never reissued.
#[test]
fn reserved_turn_numbers_are_never_reissued() {
    let tmp = TempDir::new("reserve");
    let stub = start_stub(vec![
        reply(&["one"], (10, 1)),
        reply(&["two"], (10, 1)),
        reply(&["three"], (10, 1)),
    ]);
    let cfg = load_stub_config(&tmp, &stub.base_url);
    let mut session = Session::with_id("reserve-session".to_string());
    session.set_config(cfg.clone());
    assert_eq!(session.next_turn_id(), "reserve-session/1");

    // Reserve /1 and abandon it (the reserving turn
    // ended pre-commit): the number stays burned.
    assert_eq!(session.reserve_turn_id(), "reserve-session/1");
    assert_eq!(session.next_turn_id(), "reserve-session/2");
    session.abandon_turn_reservation();
    assert_eq!(session.next_turn_id(), "reserve-session/2");
    assert_eq!(session.turn_seq(), 0, "nothing committed yet");

    // Reserve /2 and commit under it: the turn carries
    // the reserved number, and the sequence reflects
    // the commit (not a count of commits).
    assert_eq!(session.reserve_turn_id(), "reserve-session/2");
    let question = "first committed";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    assert_eq!(session.turn_id().as_deref(), Some("reserve-session/2"));
    let _ = drive(&mut session);
    assert_eq!(session.turn_seq(), 2);
    assert_eq!(session.next_turn_id(), "reserve-session/3");

    // A pre-commit refusal does not consume a
    // reservation by itself; after the host abandons
    // it, the next commit takes the following number.
    assert_eq!(session.reserve_turn_id(), "reserve-session/3");
    let mut no_model = cfg.clone();
    no_model.model = String::new();
    session.set_config(no_model);
    let question = "refused";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert!(matches!(outcome, SendOutcome::Refused(Refusal::NoModel)));
    assert_eq!(session.turn_seq(), 2, "the refusal committed nothing");
    session.abandon_turn_reservation();
    session.set_config(cfg.clone());
    let question = "second committed";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    assert_eq!(session.turn_id().as_deref(), Some("reserve-session/4"));
    let _ = drive(&mut session);
    assert_eq!(session.next_turn_id(), "reserve-session/5");
}

#[test]
fn c1_composition_matrix_at_the_wire() {
    // §9.4's matrix, at the wire: the system message of
    // the first request, per host kind and regime. The
    // config carries a layer-1 extra in EVERY cell —
    // what differs is whether the regime and host kind
    // let it onto the wire.
    let cells: [(&str, &str, Option<(&str, gev_ai::context::HostPromptKind)>, &str, bool); 8] = [
        // CLI ask, default profile: layer 1 is the system
        // prompt when the host prompt is empty, and composes
        // before a non-empty host prompt.
        (
            "default",
            "legacy layer",
            Some(("", gev_ai::context::HostPromptKind::Cli)),
            "legacy layer",
            true,
        ),
        (
            "default",
            "legacy layer",
            Some(("HOST", gev_ai::context::HostPromptKind::Cli)),
            "legacy layer\n\nHOST",
            true,
        ),
        // CLI ask, named profile: unchanged composition.
        (
            "research",
            "profile layer",
            Some(("", gev_ai::context::HostPromptKind::Cli)),
            "profile layer",
            true,
        ),
        (
            "research",
            "profile layer",
            Some(("HOST", gev_ai::context::HostPromptKind::Cli)),
            "profile layer\n\nHOST",
            true,
        ),
        // Empty extra stays empty in both regimes.
        (
            "default",
            "",
            Some(("", gev_ai::context::HostPromptKind::Cli)),
            "",
            true,
        ),
        (
            "research",
            "",
            Some(("", gev_ai::context::HostPromptKind::Cli)),
            "",
            true,
        ),
        // Command generation: no layer 1 in either
        // regime (D6).
        (
            "research",
            "profile layer",
            Some(("CMD PROMPT", gev_ai::context::HostPromptKind::CliCommand)),
            "CMD PROMPT",
            false,
        ),
        (
            "default",
            "legacy layer",
            Some(("CMD PROMPT", gev_ai::context::HostPromptKind::CliCommand)),
            "CMD PROMPT",
            false,
        ),
    ];
    for (i, (profile, extra, host, expected, expected_applied)) in cells.iter().enumerate() {
        let tmp = TempDir::new(&format!("c1-comp-{i}"));
        let stub = start_stub(vec![reply(&["Done."], (9, 2))]);
        let mut cfg = load_stub_config(&tmp, &stub.base_url);
        cfg.profile_name = profile.to_string();
        cfg.system_prompt_extra = extra.to_string();
        let log_base = tmp.0.join("logs");
        let logger = AiLogger::create(&log_base).expect("the log session creates");
        logger.session_start(serde_json::json!({"host": "c1-composition-test"}));
        let session_dir = logger.session_dir().to_path_buf();
        let mut session = Session::new();
        session.set_config(cfg.clone());
        session.attach_logger(logger).expect("idle session accepts logger");
        if let Some((text, kind)) = host {
            session.set_host_prompt(text.to_string(), *kind);
        }
        let question = "What does alpha do?";
        let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
        assert_eq!(outcome, SendOutcome::Dispatched, "cell {i}");
        let _ = drive(&mut session);
        drop(session);
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(bodies.len(), 1, "cell {i}: one request");
        let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
        assert_eq!(
            body["messages"][0]["content"],
            serde_json::json!(expected),
            "cell {i} ({profile}, {host:?}): the wire system message"
        );
        let log = std::fs::read_to_string(session_dir.join("events.jsonl")).unwrap();
        let turn_start = log
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .find(|row| row["kind"] == "turn_start")
            .expect("turn_start recorded");
        assert_eq!(
            turn_start["effective"]["user_prompt_applied"],
            serde_json::json!(expected_applied),
            "cell {i} ({profile}, {host:?}): recorded user_prompt_applied"
        );
    }
}

// ---- Retired NEED protocol boundary -----------------

/// Retired NEED syntax is ordinary answer content and
/// the prompt advertises no fetch promise across all
/// context policies; the log carries no live NEED
/// output, no active `need` capability, and no response
/// `need` field, while historical aggregate fields stay
/// serialized at zero.
#[test]
fn retired_need_syntax_is_inert_and_logged_without_live_need_data() {
    for policy in [
        gev_ai::client::ContextPolicy::Full,
        gev_ai::client::ContextPolicy::Folded,
        gev_ai::client::ContextPolicy::View,
    ] {
        let tmp = TempDir::new(&format!("retired-need-{policy:?}"));
        let stub = start_stub(vec![reply(&["NEED: lines 1-2"], (10, 3))]);
        let mut cfg = load_stub_config(&tmp, &stub.base_url);
        cfg.context_policy = policy;
        let log_base = tmp.0.join("logs");
        let logger = AiLogger::create(&log_base).expect("the log session creates");
        logger.session_start(serde_json::json!({"host": "retired-need-test"}));
        let session_dir = logger.session_dir().to_path_buf();
        let mut session = Session::new();
        session.set_config(cfg.clone());
        session.attach_logger(logger).expect("idle session accepts logger");
        let question = "What does alpha do?";
        let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
        assert_eq!(outcome, SendOutcome::Dispatched);
        let outcomes = drive(&mut session);
        assert_eq!(tags(&outcomes), ["answer", "completed:Final", "turn-summary", "turn-ended"]);
        assert_eq!(
            history_pairs(&session),
            [("user", question), ("assistant", "NEED: lines 1-2")]
        );
        assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1, "no redispatch");
        let bodies = lock_unpoisoned(&stub.bodies);
        let first: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
        let system = first["messages"][0]["content"].as_str().unwrap();
        assert!(!system.contains("NEED"), "{policy:?}: {system}");
        assert!(!system.contains("fetch"), "{policy:?}: {system}");
        drop(bodies);
        drop(session);

        let text = std::fs::read_to_string(session_dir.join("events.jsonl")).unwrap();
        let records: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let turn_start = records.iter().find(|r| r["kind"] == "turn_start").unwrap();
        assert!(
            turn_start["effective"]["capabilities"].get("need").is_none(),
            "no active need capability is serialized: {turn_start}"
        );
        assert_eq!(
            turn_start["effective"]["capabilities"]["shell"], false,
            "{turn_start}"
        );
        assert_eq!(
            records.iter().filter(|r| r["kind"] == "retrieval").count(),
            0,
            "no live retrieval event is recorded"
        );
        let turn_end = records.iter().find(|r| r["kind"] == "turn_end").unwrap();
        assert_eq!(turn_end["need_rounds"], 0);
        assert_eq!(turn_end["fetched_lines"], 0);
        assert_eq!(turn_end["fetched_bytes"], 0);
        let payloads = session_dir.join("payloads");
        let response_file = std::fs::read_dir(&payloads)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.file_name().unwrap().to_string_lossy().contains("response"))
            .expect("a response sidecar exists");
        let response: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&response_file).unwrap()).unwrap();
        assert_eq!(response["content"], "NEED: lines 1-2");
        assert!(response.get("need").is_none(), "no live need field: {response}");
    }
}

// ---- L4.3b.1: session identity and title metadata ----

/// Every event of a session log, parsed.
fn read_title_events(dir: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(dir.join("events.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn event_kinds(events: &[serde_json::Value]) -> Vec<&str> {
    events.iter().map(|e| e["kind"].as_str().unwrap()).collect()
}

#[test]
fn session_title_is_derived_once_logged_in_order_and_preserved_across_reset() {
    let tmp = TempDir::new("title-lifecycle");
    let stub = start_stub(vec![
        reply(&["First answer."], (10, 2)),
        reply(&["Second answer."], (11, 2)),
        reply(&["Third answer."], (12, 2)),
    ]);
    let cfg = load_stub_config(&tmp, &stub.base_url);
    let native_id = "native-session-title-0001".to_string();
    let mut session = Session::with_id(native_id.clone());
    session.set_config(cfg.clone());
    let log_base = tmp.0.join("logs");
    let logger = AiLogger::create_with_id(&log_base, session.id()).expect("logger creates");
    logger.session_start(serde_json::json!({
        "host": "title-test",
        "title": session.title(),
    }));
    let session_dir = logger.session_dir().to_path_buf();
    session.attach_logger(logger).expect("idle session accepts logger");
    assert_eq!(session.title(), None, "no title before the first accepted question");
    assert_eq!(session.id(), native_id, "native identity intact");

    let q1 = "\n   \n  What does alpha do?  \nSecond line is not the title";
    assert_eq!(
        session.send(q1, pending(&session, &cfg, q1), &document_target()),
        SendOutcome::Dispatched
    );
    assert_eq!(
        session.title(),
        Some("What does alpha do?"),
        "title is the first meaningful non-empty line, trimmed"
    );
    assert_eq!(session.id(), native_id);
    let _ = drive(&mut session);

    // A subsequent ordinary turn, plus a configuration change,
    // neither replaces the title nor emits a redundant update.
    let mut changed = cfg.clone();
    changed.model = "stub/model-2".to_string();
    session.set_config(changed.clone());
    let q2 = "A follow-up question";
    assert_eq!(
        session.send(q2, pending(&session, &changed, q2), &document_target()),
        SendOutcome::Dispatched
    );
    assert_eq!(session.title(), Some("What does alpha do?"));
    assert_eq!(session.id(), native_id);
    let _ = drive(&mut session);

    // Reset clears the title but preserves the native id; the next
    // meaningful question establishes the new title.
    session.reset();
    assert_eq!(session.title(), None, "reset clears the title");
    assert_eq!(session.id(), native_id, "reset preserves the native session id");
    let q3 = "Third conversation title\nmore detail";
    assert_eq!(
        session.send(q3, pending(&session, &changed, q3), &document_target()),
        SendOutcome::Dispatched
    );
    assert_eq!(session.title(), Some("Third conversation title"));
    assert_eq!(session.id(), native_id, "regeneration preserves the native id");
    let _ = drive(&mut session);
    drop(session);

    let events = read_title_events(&session_dir);
    let kinds = event_kinds(&events);
    assert_eq!(
        kinds,
        [
            "session_start",
            "metadata_update",
            "turn_start",
            "request_start",
            "request_end",
            "turn_end",
            "turn_start",
            "request_start",
            "request_end",
            "turn_end",
            "metadata_update",
            "metadata_update",
            "turn_start",
            "request_start",
            "request_end",
            "turn_end",
            "session_end",
        ],
        "ordered title metadata: establish, no duplicate on turn 2, clear on reset, regenerate"
    );
    for event in &events {
        assert_eq!(event["session_id"], native_id, "every event carries the native id: {event}");
    }
    assert_eq!(events[0]["kind"], "session_start");
    assert!(events[0]["title"].is_null(), "no title at log start: {}", events[0]);
    let updates: Vec<&serde_json::Value> = events
        .iter()
        .filter(|e| e["kind"] == "metadata_update")
        .collect();
    assert_eq!(updates.len(), 3, "only real title changes are recorded: {updates:?}");
    assert_eq!(updates[0]["title"], "What does alpha do?");
    assert!(updates[1].get("title").is_some());
    assert!(updates[1]["title"].is_null(), "clearing is explicit null: {}", updates[1]);
    assert_eq!(updates[2]["title"], "Third conversation title");
    // A sequential consumer reconstructs the exact current title.
    let mut current: Option<serde_json::Value> = events[0].get("title").cloned();
    assert!(current.as_ref().is_some_and(|v| v.is_null()));
    let mut seen = Vec::new();
    for event in &events {
        if event["kind"] == "metadata_update" {
            current = event.get("title").cloned();
            seen.push(current.clone().unwrap_or(serde_json::Value::Null));
        }
    }
    assert_eq!(
        seen,
        [
            serde_json::json!("What does alpha do?"),
            serde_json::Value::Null,
            serde_json::json!("Third conversation title"),
        ]
    );
}

#[test]
fn rejected_and_cap_warned_submissions_do_not_establish_a_title() {
    let tmp = TempDir::new("title-rejected");
    let stub = start_stub(vec![reply(&["Capped answer."], (10, 2))]);
    let cfg = load_stub_config(&tmp, &stub.base_url);
    let mut session = Session::new();
    let log_base = tmp.0.join("logs");
    let logger = AiLogger::create_with_id(&log_base, session.id()).expect("logger creates");
    logger.session_start(serde_json::json!({"host": "title-rejected", "title": null}));
    let session_dir = logger.session_dir().to_path_buf();
    session.attach_logger(logger).expect("idle session accepts logger");

    // A refused submission (no model) never commits and never titles.
    let mut no_model = cfg.clone();
    no_model.model.clear();
    session.set_config(no_model.clone());
    let rejected = "Rejected question?";
    assert!(matches!(
        session.send(rejected, pending(&session, &no_model, rejected), &document_target()),
        SendOutcome::Refused(Refusal::NoModel)
    ));
    assert_eq!(session.title(), None, "a refused submission establishes no title");
    assert!(session.history_is_empty());

    // A first Enter over the soft cap warns (nothing committed);
    // only the second, accepted send establishes the title.
    session.set_config(cfg.clone());
    let huge = format!(
        "Capped question title\n{}",
        "filler ".repeat(20_000)
    );
    let messages = pending(&session, &cfg, &huge);
    assert!(matches!(
        session.send(&huge, messages.clone(), &document_target()),
        SendOutcome::CapWarning { .. }
    ));
    assert_eq!(session.title(), None, "a cap-warned submission establishes no title");
    assert!(session.history_is_empty());
    let events_mid = read_title_events(&session_dir);
    assert!(
        events_mid.iter().all(|e| e["kind"] != "metadata_update"),
        "no title event before a committed turn: {:?}",
        event_kinds(&events_mid)
    );

    assert_eq!(
        session.send(&huge, messages, &document_target()),
        SendOutcome::Dispatched
    );
    assert_eq!(session.title(), Some("Capped question title"));
    let _ = drive(&mut session);
    drop(session);
    let events = read_title_events(&session_dir);
    assert_eq!(
        event_kinds(&events),
        [
            "session_start",
            "metadata_update",
            "turn_start",
            "request_start",
            "request_end",
            "turn_end",
            "session_end",
        ]
    );
    assert_eq!(events[1]["title"], "Capped question title");
}

#[test]
fn late_recording_includes_the_current_title_without_redundant_updates() {
    let tmp = TempDir::new("title-late-log");
    let stub = start_stub(vec![
        reply(&["Unlogged answer."], (10, 2)),
        reply(&["Logged answer."], (11, 2)),
    ]);
    let cfg = load_stub_config(&tmp, &stub.base_url);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    let q1 = "Question before logging starts";
    assert_eq!(
        session.send(q1, pending(&session, &cfg, q1), &document_target()),
        SendOutcome::Dispatched
    );
    let _ = drive(&mut session);
    assert_eq!(session.title(), Some("Question before logging starts"));
    assert!(session.logger().is_none());

    // Logging begins after title establishment: session_start carries
    // the current title, and attaching the logger duplicates nothing.
    let log_base = tmp.0.join("logs");
    let logger = AiLogger::create_with_id(&log_base, session.id()).expect("logger creates");
    logger.session_start(serde_json::json!({
        "host": "late-log-test",
        "title": session.title(),
    }));
    let session_dir = logger.session_dir().to_path_buf();
    session.attach_logger(logger).expect("idle session accepts logger");
    let q2 = "Question after logging starts";
    assert_eq!(
        session.send(q2, pending(&session, &cfg, q2), &document_target()),
        SendOutcome::Dispatched
    );
    let _ = drive(&mut session);
    drop(session);

    let events = read_title_events(&session_dir);
    assert_eq!(events[0]["kind"], "session_start");
    assert_eq!(events[0]["title"], "Question before logging starts");
    assert_eq!(
        events.iter().filter(|e| e["kind"] == "metadata_update").count(),
        0,
        "title unchanged after log start → no redundant metadata_update: {:?}",
        event_kinds(&events)
    );
    assert_eq!(
        event_kinds(&events),
        [
            "session_start",
            "turn_start",
            "request_start",
            "request_end",
            "turn_end",
            "session_end",
        ]
    );
}
