//! A5e — the second-host proof: `ai_engine::session::
//! Session` driven end-to-end with NO panel, no Model,
//! no viewer code. A hand-rolled `HostDocument` and a
//! minimal host (config loaded through the engine's own
//! `ai.toml` path, a host-created research logger, the
//! pending-message assembly the panel does, and a
//! poll loop) are all a standalone interface — the
//! future `gev "question"` CLI — needs from the engine.
//!
//! Four proofs:
//! 1. A document-backed NEED conversation: all three
//!    NEED forms resolve against the test's own
//!    document; the follow-up request body, the
//!    outcome sequence, the history shape and the
//!    research log are pinned.
//! 2. A document-free conversation: an ordinary
//!    question answered against an empty document
//!    that is never even consulted — the Session
//!    requires no structural context.
//! 3. Multi-turn conversation: follow-up questions
//!    assembled from the Session's own history, the
//!    accumulated history visible in the request
//!    bodies.
//! 4. Cap exhaustion: the A5a machine (four fetches,
//!    the retained fifth NEED reply, the must-answer
//!    redispatch, the sixth reply final) driven
//!    without the panel.
//! 5. The selection block (A6d follow-up): a host
//!    resolving a rejected explicit selection through
//!    the engine gets a blocked config, and
//!    `Session::send` refuses — the transmission
//!    block lives in the engine, not in any host's
//!    UI. Explicitly resolving another provider
//!    lifts it.
//!
//! In every proof the host renders ONLY committed
//! final answers to its "stdout" (the clean-output
//! property): provisional deltas are consumed but
//! committed only on a `Final` disposition, so no
//! NEED protocol text can leak into clean output.

use gev_ai::client::{AiProviders, ChatMessage};
use gev_ai::retrieval::{HostDocument, SectionEntry};
use gev_ai::session::{AnswerDisposition, Outcome, Refusal, SendOutcome, Session};
use gev_ai::ailog::{AiLogger, TargetInfo};
use std::cell::Cell;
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

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gev-a5e-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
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
    let cfg = AiProviders::load_from(&path).resolve(None, None);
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
    messages.extend(session.history().iter().cloned());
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
fn drive(session: &mut Session, doc: &dyn HostDocument) -> Vec<Outcome> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut out = Vec::new();
    loop {
        out.extend(session.poll(doc));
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
/// the discipline that keeps NEED protocol text out of
/// a standalone interface's stdout.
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
            Outcome::Fetched { label, line_count } => {
                format!("fetched:{label}:{line_count}")
            }
            Outcome::Notice(_) => "notice".to_string(),
            Outcome::Disconnected => "disconnected".to_string(),
            Outcome::TurnEnded => "turn-ended".to_string(),
            Outcome::ApprovalRequested { .. } => "approval-requested".to_string(),
            Outcome::ExecutionDenied { .. } => "execution-denied".to_string(),
            Outcome::ExecutionRefused { .. } => "execution-refused".to_string(),
            Outcome::ExecutionCompleted { .. } => "execution-completed".to_string(),
        })
        .collect()
}

fn history_pairs(session: &Session) -> Vec<(&'static str, &str)> {
    session
        .history()
        .iter()
        .map(|m| (m.role, m.content.as_str()))
        .collect()
}

// ---- Documents --------------------------------------

/// The fixture document: two tiny functions, `needle`
/// set in both.
struct FixtureDoc {
    lines: Vec<String>,
    sections: Vec<SectionEntry>,
}

fn fixture_doc() -> FixtureDoc {
    FixtureDoc {
        lines: [
            "fn alpha() {",
            "    let needle = 1;",
            "}",
            "fn beta() {",
            "    let needle = 2;",
            "}",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
        sections: vec![
            SectionEntry {
                path: "alpha".to_string(),
                start_line: 1,
                end_line: 3,
            },
            SectionEntry {
                path: "beta".to_string(),
                start_line: 4,
                end_line: 6,
            },
        ],
    }
}

impl HostDocument for FixtureDoc {
    fn source_lines(&self) -> &[String] {
        &self.lines
    }

    fn section_entries(&self) -> Vec<SectionEntry> {
        self.sections.clone()
    }

    fn find_match_lines(&self, term: &str) -> Vec<usize> {
        let mut out = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            for _ in 0..line.matches(term).count() {
                out.push(i);
            }
        }
        out
    }
}

/// A host with no document at all — and a counter
/// proving whether the Session ever consulted it.
struct EmptyDoc {
    consulted: Cell<usize>,
}

impl EmptyDoc {
    fn new() -> EmptyDoc {
        EmptyDoc {
            consulted: Cell::new(0),
        }
    }
}

impl HostDocument for EmptyDoc {
    fn source_lines(&self) -> &[String] {
        self.consulted.set(self.consulted.get() + 1);
        &[]
    }

    fn section_entries(&self) -> Vec<SectionEntry> {
        self.consulted.set(self.consulted.get() + 1);
        Vec::new()
    }

    fn find_match_lines(&self, _term: &str) -> Vec<usize> {
        self.consulted.set(self.consulted.get() + 1);
        Vec::new()
    }
}

// ---- The fetched chunks, as literals ----------------

const CHUNK_LINES_1_2: &str = "[gev fetched: lines 1–2]\n1: fn alpha() {\n2:     let needle = 1;";
const CHUNK_LINES_3_4: &str = "[gev fetched: lines 3–4]\n3: }\n4: fn beta() {";
const CHUNK_SECTION_ALPHA: &str = "[gev fetched: section \"alpha\" (lines 1–3)]\n1: fn alpha() {\n2:     let needle = 1;\n3: }";
const CHUNK_SECTION_BETA: &str = "[gev fetched: section \"beta\" (lines 4–6)]\n4: fn beta() {\n5:     let needle = 2;\n6: }";
const CHUNK_FIND_NEEDLE: &str =
    "[gev fetched: find \"needle\"]\n2:     let needle = 1;\n5:     let needle = 2;";
const MUST_ANSWER: &str = "You have used all your fetches for this question. Answer with what you have, and say what you could not verify.";

// ---- Proof 1: document-backed retrieval -------------

#[test]
fn session_drives_a_need_conversation_without_a_panel() {
    let tmp = TempDir::new("need");
    let stub = start_stub(vec![
        reply(&["NEED: lines 1-2"], (11, 3)),
        reply(&["NEED: section \"alpha\""], (20, 4)),
        reply(&["NEED: find \"needle\""], (31, 4)),
        reply(&["Alpha builds ", "the widget."], (50, 7)),
    ]);
    let cfg = load_stub_config(&tmp, &stub.base_url);

    let mut session = Session::new();
    session.set_config(cfg.clone());
    // The host creates the research logger and hands
    // it over (decision 3): directory resolution and
    // the session_start record are host duties; every
    // later log call is the session's or the worker's.
    let log_base = tmp.0.join("logs");
    let logger = AiLogger::create(&log_base).expect("the log session creates");
    logger.add_secret(gev_ai::client::resolve_key(&cfg).as_deref());
    logger.session_start(serde_json::json!({
        "host": "a5e-test",
        "provider": cfg.provider_name,
        "base_url": cfg.base_url,
        "model": cfg.model,
        "api_key_env": cfg.api_key_env,
        "key_present": false,
    }));
    let session_dir = logger.session_dir().to_path_buf();
    session.attach_logger(logger).expect("idle session accepts logger");

    let doc = fixture_doc();
    let question = "What does alpha do, and where is needle set?";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);

    let outcomes = drive(&mut session, &doc);
    let mut host = CleanHost::default();
    host.apply(&outcomes);

    // The outcome sequence: three discarded NEED
    // replies, each followed by its fetch, then the
    // committed final answer and the turn's end.
    assert_eq!(
        tags(&outcomes),
        [
            "answer",
            "completed:DiscardedNeed",
            "fetched:lines 1–2:2",
            "answer",
            "completed:DiscardedNeed",
            "fetched:section \"alpha\":3",
            "answer",
            "completed:DiscardedNeed",
            "fetched:find \"needle\":2",
            "answer",
            "answer",
            "completed:Final",
            "turn-ended",
        ]
    );
    // The final completion is self-contained: the
    // usage travels with it.
    let final_usage = outcomes.iter().find_map(|o| match o {
        Outcome::AnswerCompleted {
            usage,
            disposition: AnswerDisposition::Final,
        } => usage.clone(),
        _ => None,
    });
    let final_usage = final_usage.expect("the final completion carries usage");
    assert_eq!(final_usage.prompt_tokens, Some(50));
    assert_eq!(final_usage.completion_tokens, Some(7));

    // Clean output: the final answer only — no NEED
    // text, no fetched internals.
    assert_eq!(host.stdout, "Alpha builds the widget.");
    assert!(!host.stdout.contains("NEED"), "no protocol text in clean output");
    assert!(!host.stdout.contains("fetched"), "no fetch internals in clean output");

    // History: the wire record of the whole exchange.
    assert_eq!(
        history_pairs(&session),
        [
            ("user", question),
            ("assistant", "NEED: lines 1-2"),
            ("user", CHUNK_LINES_1_2),
            ("assistant", "NEED: section \"alpha\""),
            ("user", CHUNK_SECTION_ALPHA),
            ("assistant", "NEED: find \"needle\""),
            ("user", CHUNK_FIND_NEEDLE),
            ("assistant", "Alpha builds the widget."),
        ]
    );

    // The wire: four requests; the follow-up body is
    // pinned — the stable system prefix, the first
    // message, the NEED reply itself, and the fetched
    // chunk as a user message, nothing else.
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 4);
    let first: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    let second: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
    assert_eq!(
        first["messages"],
        serde_json::json!([
            first["messages"][0].clone(),
            {"role": "user", "content": question},
        ])
    );
    assert_eq!(
        second["messages"],
        serde_json::json!([
            first["messages"][0],
            {"role": "user", "content": question},
            {"role": "assistant", "content": "NEED: lines 1-2"},
            {"role": "user", "content": CHUNK_LINES_1_2},
        ])
    );
    drop(bodies);

    // The research log, written entirely by the
    // session and its workers under a host-created
    // logger: one turn, four requests, three
    // retrievals, no errors.
    let log = session.logger().expect("the logger is attached");
    assert_eq!(log.log_errors(), 0);
    let text = std::fs::read_to_string(session_dir.join("events.jsonl")).unwrap();
    let kinds: Vec<String> = text
        .lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            v["kind"].as_str().unwrap().to_string()
        })
        .collect();
    let count = |k: &str| kinds.iter().filter(|x| *x == k).count();
    assert_eq!(kinds.first().map(String::as_str), Some("session_start"));
    assert_eq!(count("turn_start"), 1);
    assert_eq!(count("request_start"), 4);
    assert_eq!(count("retrieval"), 3);
    assert_eq!(count("request_end"), 4);
    assert_eq!(count("turn_end"), 1);
    let turn_end_at = kinds.iter().rposition(|k| k == "turn_end").unwrap();
    let last_request_end = kinds.iter().rposition(|k| k == "request_end").unwrap();
    assert!(last_request_end < turn_end_at, "the turn closes last: {kinds:?}");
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

    let doc = EmptyDoc::new();
    let question = "What is the capital of France?";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);

    let outcomes = drive(&mut session, &doc);
    let mut host = CleanHost::default();
    host.apply(&outcomes);

    assert_eq!(
        tags(&outcomes),
        ["reasoning", "answer", "answer", "completed:Final", "turn-ended"]
    );
    assert_eq!(host.stdout, "Paris.");
    assert_eq!(
        history_pairs(&session),
        [("user", question), ("assistant", "Paris.")]
    );
    // No NEED arrived, so the document was never
    // consulted: no retrieval was attempted and no
    // structural context was required or fabricated.
    assert_eq!(doc.consulted.get(), 0, "the document is never consulted");
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1, "exactly one request");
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
    let doc = EmptyDoc::new();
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
        let outcomes = drive(&mut session, &doc);
        host.apply(&outcomes);
        assert_eq!(
            tags(&outcomes),
            ["answer", "completed:Final", "turn-ended"],
            "turn for {q:?}"
        );
        let last = session.history().last().expect("the answer is recorded");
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

// ---- Proof 4: cap exhaustion, clean output ----------

#[test]
fn session_cap_exhaustion_keeps_the_retained_need_out_of_clean_output() {
    let tmp = TempDir::new("cap");
    let stub = start_stub(vec![
        reply(&["NEED: lines 1-2"], (11, 3)),
        reply(&["NEED: lines 3-4"], (21, 3)),
        reply(&["NEED: section \"beta\""], (32, 4)),
        reply(&["NEED: find \"needle\""], (43, 4)),
        reply(&["NEED: lines 5-6"], (55, 5)),
        reply(&["With what I have: both functions set needle."], (60, 9)),
    ]);
    let cfg = load_stub_config(&tmp, &stub.base_url);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    let doc = fixture_doc();

    let question = "Tell me everything about this file.";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    let outcomes = drive(&mut session, &doc);
    let mut host = CleanHost::default();
    host.apply(&outcomes);

    // The A5a machine, at the outcome level: four
    // fetched NEED replies (discarded), the fifth
    // NEED reply retained (no fetch follows it), and
    // the sixth reply final.
    assert_eq!(
        tags(&outcomes),
        [
            "answer",
            "completed:DiscardedNeed",
            "fetched:lines 1–2:2",
            "answer",
            "completed:DiscardedNeed",
            "fetched:lines 3–4:2",
            "answer",
            "completed:DiscardedNeed",
            "fetched:section \"beta\":3",
            "answer",
            "completed:DiscardedNeed",
            "fetched:find \"needle\":2",
            "answer",
            "completed:RetainedNeed",
            "answer",
            "completed:Final",
            "turn-ended",
        ]
    );
    // Usage is per-request and travels with its own
    // completion: the retained reply carries the
    // fifth request's usage, the final the sixth's —
    // nothing leaks across the redispatch boundary.
    let usages: Vec<(u64, u64)> = outcomes
        .iter()
        .filter_map(|o| match o {
            Outcome::AnswerCompleted {
                usage: Some(u),
                disposition,
            } if matches!(
                disposition,
                AnswerDisposition::RetainedNeed | AnswerDisposition::Final
            ) => Some((
                u.prompt_tokens.unwrap_or(0),
                u.completion_tokens.unwrap_or(0),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(usages, [(55, 5), (60, 9)]);

    // Clean output under cap exhaustion: the final
    // answer only. The retained NEED reply — though
    // committed to history below — is protocol
    // output, not an answer, and a clean host never
    // renders it.
    assert_eq!(host.stdout, "With what I have: both functions set needle.");
    for need in [
        "NEED: lines 1-2",
        "NEED: lines 3-4",
        "NEED: section \"beta\"",
        "NEED: find \"needle\"",
        "NEED: lines 5-6",
    ] {
        assert!(
            !host.stdout.contains(need),
            "no protocol leakage in clean output: {need}"
        );
    }
    assert!(!host.stdout.contains("NEED"), "no NEED text at all");

    // History: the retained fifth NEED reply stands
    // as an assistant message, followed by the
    // must-answer injection and the final answer —
    // twelve messages, as characterized in A5a.
    assert_eq!(
        history_pairs(&session),
        [
            ("user", question),
            ("assistant", "NEED: lines 1-2"),
            ("user", CHUNK_LINES_1_2),
            ("assistant", "NEED: lines 3-4"),
            ("user", CHUNK_LINES_3_4),
            ("assistant", "NEED: section \"beta\""),
            ("user", CHUNK_SECTION_BETA),
            ("assistant", "NEED: find \"needle\""),
            ("user", CHUNK_FIND_NEEDLE),
            ("assistant", "NEED: lines 5-6"),
            ("user", MUST_ANSWER),
            ("assistant", "With what I have: both functions set needle."),
        ]
    );

    // Six requests went out; the sixth carries the
    // retained NEED reply and the injection as its
    // last two messages.
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 6);
    let sixth: serde_json::Value = serde_json::from_slice(&bodies[5]).unwrap();
    let messages = sixth["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 12, "system + the eleven history messages");
    assert_eq!(
        messages[10],
        serde_json::json!({"role": "assistant", "content": "NEED: lines 5-6"})
    );
    assert_eq!(
        messages[11],
        serde_json::json!({"role": "user", "content": MUST_ANSWER})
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

    // The blocked resolution: the config names the
    // rejected provider and carries the block.
    let blocked = providers.resolve(Some("Broken"), None);
    assert_eq!(blocked.provider_name, "Broken");
    assert_eq!(blocked.base_url, "", "the blocked config has no endpoint");
    let block = blocked
        .selection_block
        .clone()
        .expect("the block is carried");
    assert_eq!(block.provider_name, "Broken");

    let mut session = Session::new();
    session.set_config(blocked.clone());
    let doc = EmptyDoc::new();
    let question = "What does the widget do?";
    let outcome = session.send(
        question,
        pending(&session, &blocked, question),
        &document_target(),
    );
    assert_eq!(
        outcome,
        SendOutcome::Refused(Refusal::SelectedProviderRejected),
        "the engine refuses the send — no panel involved"
    );
    assert!(session.history_is_empty(), "a refused send records no turn");
    assert!(
        session.poll(&doc).is_empty(),
        "nothing is in flight after the refusal"
    );
    assert_eq!(
        lock_unpoisoned(&stub.bodies).len(),
        0,
        "no request reached either provider's endpoint"
    );

    // The lift: the host explicitly resolves another
    // (valid) provider — the selection moved, so
    // the block is gone — and the send goes out to
    // that provider only.
    let chosen = providers.resolve(Some("Local"), None);
    assert!(chosen.selection_block.is_none());
    session.set_config(chosen.clone());
    let outcome = session.send(
        question,
        pending(&session, &chosen, question),
        &document_target(),
    );
    assert_eq!(outcome, SendOutcome::Dispatched);
    let outcomes = drive(&mut session, &doc);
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
    let cfg = AiProviders::load_from(&path).resolve(None, None);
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
    let doc = fixture_doc();
    // The canary rides the question itself, as a
    // pasted key would: the payload and the
    // turn_start event both record the question, so
    // both must come out scrubbed.
    let question = format!("My key is {A8G_CANARY_KEY} — what does alpha do?");
    let outcome = session.send(&question, pending(&session, &cfg, &question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    let outcomes = drive(&mut session, &doc);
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
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3}}\n\n",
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
    let doc = EmptyDoc::new();
    let question = "What does alpha do?";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    // Poll until the partial answer has been consumed
    // (headers, chunk and usage have all arrived),
    // then cancel mid-silence.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let outcomes = session.poll(&doc);
        if outcomes
            .iter()
            .any(|o| matches!(o, Outcome::AnswerDelta(t) if t == "partial"))
        {
            break;
        }
        assert!(Instant::now() < deadline, "the partial chunk arrives");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Give the worker a beat to publish the usage fact
    // that followed the content chunk.
    std::thread::sleep(Duration::from_millis(200));
    let _ = session.poll(&doc);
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
    let doc = fixture_doc();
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
    let _ = drive(&mut session, &doc);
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
    let _ = drive(&mut session, &doc);
    assert_eq!(session.next_turn_id(), "reserve-session/5");
}

#[test]
fn c1_composition_matrix_at_the_wire() {
    // §9.4's matrix, at the wire: the system message of
    // the first request, per host kind and regime. The
    // config carries a layer-1 extra in EVERY cell —
    // what differs is whether the regime and host kind
    // let it onto the wire.
    let cells: [(&str, &str, Option<(&str, gev_ai::context::HostPromptKind)>, &str); 4] = [
        // CLI ask, default profile: the legacy pin —
        // the host prompt ("") replaces, the extra is
        // ignored exactly as before C1.
        ("default", "legacy layer", Some(("", gev_ai::context::HostPromptKind::Cli)), ""),
        // CLI ask, named profile: the profile's layer 1
        // IS the system message.
        (
            "research",
            "profile layer",
            Some(("", gev_ai::context::HostPromptKind::Cli)),
            "profile layer",
        ),
        // Command generation: no layer 1 in either
        // regime (D6).
        (
            "research",
            "profile layer",
            Some(("CMD PROMPT", gev_ai::context::HostPromptKind::CliCommand)),
            "CMD PROMPT",
        ),
        (
            "default",
            "legacy layer",
            Some(("CMD PROMPT", gev_ai::context::HostPromptKind::CliCommand)),
            "CMD PROMPT",
        ),
    ];
    for (i, (profile, extra, host, expected)) in cells.iter().enumerate() {
        let tmp = TempDir::new(&format!("c1-comp-{i}"));
        let stub = start_stub(vec![reply(&["Done."], (9, 2))]);
        let mut cfg = load_stub_config(&tmp, &stub.base_url);
        cfg.profile_name = profile.to_string();
        cfg.system_prompt_extra = extra.to_string();
        let mut session = Session::new();
        session.set_config(cfg.clone());
        if let Some((text, kind)) = host {
            session.set_host_prompt(text.to_string(), *kind);
        }
        let doc = fixture_doc();
        let question = "What does alpha do?";
        let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
        assert_eq!(outcome, SendOutcome::Dispatched, "cell {i}");
        let _ = drive(&mut session, &doc);
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(bodies.len(), 1, "cell {i}: one request");
        let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
        assert_eq!(
            body["messages"][0]["content"],
            serde_json::json!(expected),
            "cell {i} ({profile}, {host:?}): the wire system message"
        );

    }
}

// ---- C2: profile-controlled NEED capability --------

fn c2_cfg(dir: &TempDir, base_url: &str, need: bool) -> gev_ai::client::AiConfig {
    let mut cfg = load_stub_config(dir, base_url);
    cfg.capabilities.need = need;
    cfg
}

/// C2.6 (2): with NEED disabled, every NEED form is
/// ordinary response text: exactly one request, zero
/// retrievals (the document is never consulted), no
/// discarded disposition, and the exact reply stands
/// in history as the final answer.
#[test]
fn c2_disabled_need_forms_are_ordinary_final_answers() {
    for (i, need_text) in [
        "NEED: lines 1-2",
        "NEED: section \"alpha\"",
        "NEED: find \"needle\"",
    ]
    .iter()
    .enumerate()
    {
        let tmp = TempDir::new(&format!("c2-disabled-{i}"));
        let stub = start_stub(vec![reply(&[need_text], (10, 3))]);
        let cfg = c2_cfg(&tmp, &stub.base_url, false);
        let mut session = Session::new();
        session.set_config(cfg.clone());
        let doc = EmptyDoc::new();
        let question = "What does alpha do?";
        let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
        assert_eq!(outcome, SendOutcome::Dispatched);
        let outcomes = drive(&mut session, &doc);
        assert_eq!(
            tags(&outcomes),
            ["answer", "completed:Final", "turn-ended"],
            "form {need_text}: one ordinary completion"
        );
        assert_eq!(
            history_pairs(&session),
            [("user", question), ("assistant", *need_text)],
            "form {need_text}: the actual response stands in history"
        );
        assert_eq!(doc.consulted.get(), 0, "form {need_text}: no retrieval ran");
        assert_eq!(
            lock_unpoisoned(&stub.bodies).len(),
            1,
            "form {need_text}: exactly one model request, no redispatch"
        );
    }
}

/// C2.6 (4): both capability states across all three
/// context policies. The system message on the wire
/// carries the NEED protocol exactly when enabled;
/// the initial context assembly (the first user
/// message) is identical either way.
#[test]
fn c2_both_capability_states_across_all_context_policies() {
    for policy in [
        gev_ai::client::ContextPolicy::Full,
        gev_ai::client::ContextPolicy::Folded,
        gev_ai::client::ContextPolicy::View,
    ] {
        for need in [true, false] {
            let tmp = TempDir::new(&format!("c2-policy-{policy:?}-{need}"));
            let stub = if need {
                start_stub(vec![
                    reply(&["NEED: lines 1-2"], (10, 3)),
                    reply(&["The answer."], (20, 2)),
                ])
            } else {
                start_stub(vec![reply(&["NEED: lines 1-2"], (10, 3))])
            };
            let mut cfg = c2_cfg(&tmp, &stub.base_url, need);
            cfg.context_policy = policy;
            let mut session = Session::new();
            session.set_config(cfg.clone());
            let doc = fixture_doc();
            let question = "What does alpha do?";
            let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
            assert_eq!(outcome, SendOutcome::Dispatched);
            let outcomes = drive(&mut session, &doc);
            let bodies = lock_unpoisoned(&stub.bodies);
            let first: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
            let system = first["messages"][0]["content"].as_str().unwrap();
            if need {
                assert_eq!(bodies.len(), 2, "{policy:?} enabled: the fetch redispatches");
                assert!(system.contains("NEED: lines <start>-<end>"), "{policy:?}: {system}");
                assert!(tags(&outcomes).iter().any(|t| t.starts_with("fetched:")), "{policy:?}");
            } else {
                assert_eq!(bodies.len(), 1, "{policy:?} disabled: one request only");
                assert!(!system.contains("NEED"), "{policy:?} disabled system: {system}");
                assert!(!system.contains("fetch"), "{policy:?} disabled system: {system}");
            }
            // The first user message (initial context
            // assembly) does not depend on the
            // capability.
            assert_eq!(
                first["messages"][1],
                serde_json::json!({"role": "user", "content": question}),
                "{policy:?} need={need}"
            );
        }
    }
}

/// C2.6 (3): the research log of a disabled turn
/// records the effective capability, classifies the
/// NEED-shaped reply as syntactic text (no `need` on
/// the response record, no retrieval event, zero
/// need rounds), and keeps the full reply as the
/// final answer's content.
#[test]
fn c2_disabled_turn_log_classifies_need_text_as_syntactic() {
    let tmp = TempDir::new("c2-log");
    let stub = start_stub(vec![reply(&["NEED: lines 1-2"], (10, 3))]);
    let cfg = c2_cfg(&tmp, &stub.base_url, false);
    let log_base = tmp.0.join("logs");
    let logger = AiLogger::create(&log_base).expect("the log session creates");
    logger.session_start(serde_json::json!({"host": "c2-test"}));
    let session_dir = logger.session_dir().to_path_buf();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger).expect("idle session accepts logger");
    let doc = fixture_doc();
    let question = "What does alpha do?";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    let _ = drive(&mut session, &doc);
    drop(session);

    let text = std::fs::read_to_string(session_dir.join("events.jsonl")).unwrap();
    let records: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let turn_start = records.iter().find(|r| r["kind"] == "turn_start").unwrap();
    assert_eq!(
        turn_start["effective"]["capabilities"]["need"], false,
        "the per-turn record carries the effective capability: {turn_start}"
    );
    assert_eq!(
        records.iter().filter(|r| r["kind"] == "retrieval").count(),
        0,
        "no retrieval was recorded"
    );
    assert_eq!(records.iter().filter(|r| r["kind"] == "request_start").count(), 1);
    let turn_end = records.iter().find(|r| r["kind"] == "turn_end").unwrap();
    assert_eq!(turn_end["need_rounds"], 0);
    assert_eq!(turn_end["requests"], 1);
    assert_eq!(turn_end["outcome"], "answered");
    // The response sidecar: full text as content,
    // `need` null — syntactic NEED text, not an
    // executed or discarded retrieval request.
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
    assert_eq!(response["need"], serde_json::Value::Null, "{response}");
}

/// C2.6 (6)+(7): capability edits apply at the next
/// turn boundary with history preserved, and an
/// active turn's snapshot is stable against a
/// mid-turn configuration change in either direction.
#[test]
fn c2_turn_boundary_adoption_and_mid_turn_stability() {
    // Between turns: turn 1 disabled (NEED text is
    // the final answer), turn 2 enabled (the same
    // text fetches and redispatches), history intact.
    let tmp = TempDir::new("c2-boundary");
    let stub = start_stub(vec![
        reply(&["NEED: lines 1-2"], (10, 3)),
        reply(&["NEED: lines 1-2"], (20, 3)),
        reply(&["The answer."], (30, 2)),
    ]);
    let disabled = c2_cfg(&tmp, &stub.base_url, false);
    let enabled = c2_cfg(&tmp, &stub.base_url, true);
    let mut session = Session::new();
    let doc = fixture_doc();
    session.set_config(disabled.clone());
    let q1 = "first question";
    assert_eq!(
        session.send(q1, pending(&session, &disabled, q1), &document_target()),
        SendOutcome::Dispatched
    );
    let _ = drive(&mut session, &doc);
    session.set_config(enabled.clone());
    let q2 = "second question";
    assert_eq!(
        session.send(q2, pending(&session, &enabled, q2), &document_target()),
        SendOutcome::Dispatched
    );
    let outcomes = drive(&mut session, &doc);
    assert!(tags(&outcomes).iter().any(|t| t.starts_with("fetched:")), "turn 2 fetches under the adopted capability");
    assert_eq!(
        history_pairs(&session),
        [
            ("user", q1),
            ("assistant", "NEED: lines 1-2"),
            ("user", q2),
            ("assistant", "NEED: lines 1-2"),
            ("user", CHUNK_LINES_1_2),
            ("assistant", "The answer."),
        ],
        "history is preserved across the capability change"
    );
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 3);

    // Mid-turn, enabled → disabled installed: the
    // active turn's snapshot still fetches.
    let tmp = TempDir::new("c2-midturn-on");
    let stub = start_stub(vec![
        reply(&["NEED: lines 1-2"], (10, 3)),
        reply(&["The answer."], (20, 2)),
    ]);
    let enabled = c2_cfg(&tmp, &stub.base_url, true);
    let disabled = c2_cfg(&tmp, &stub.base_url, false);
    let mut session = Session::new();
    session.set_config(enabled.clone());
    let q = "question";
    assert_eq!(
        session.send(q, pending(&session, &enabled, q), &document_target()),
        SendOutcome::Dispatched
    );
    session.set_config(disabled);
    let outcomes = drive(&mut session, &doc);
    assert!(tags(&outcomes).iter().any(|t| t.starts_with("fetched:")), "the active turn keeps its snapshot");
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);

    // Mid-turn, disabled → enabled installed: the
    // active turn still treats NEED text as an
    // ordinary final answer.
    let tmp = TempDir::new("c2-midturn-off");
    let stub = start_stub(vec![reply(&["NEED: lines 1-2"], (10, 3))]);
    let disabled = c2_cfg(&tmp, &stub.base_url, false);
    let enabled = c2_cfg(&tmp, &stub.base_url, true);
    let mut session = Session::new();
    session.set_config(disabled.clone());
    assert_eq!(
        session.send(q, pending(&session, &disabled, q), &document_target()),
        SendOutcome::Dispatched
    );
    session.set_config(enabled);
    let outcomes = drive(&mut session, &doc);
    assert_eq!(tags(&outcomes), ["answer", "completed:Final", "turn-ended"]);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1, "no redispatch under the snapshot");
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

    let doc = fixture_doc();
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
    let _ = drive(&mut session, &doc);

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
    let _ = drive(&mut session, &doc);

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
    let _ = drive(&mut session, &doc);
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
    let doc = EmptyDoc::new();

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
    let _ = drive(&mut session, &doc);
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
    let doc = fixture_doc();
    let q1 = "Question before logging starts";
    assert_eq!(
        session.send(q1, pending(&session, &cfg, q1), &document_target()),
        SendOutcome::Dispatched
    );
    let _ = drive(&mut session, &doc);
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
    let _ = drive(&mut session, &doc);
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
