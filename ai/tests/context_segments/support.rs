//! Context-management Part 1: segment cadence, checkpoint files/events,
//! outbound note/strip behavior and recording-off directory resolution.

use gev_ai::ailog::{AiLogger, TargetInfo};
use gev_ai::client::{AiConfig, AiProviders, ChatMessage};
use gev_ai::context::system_content;
use gev_ai::exec::mock::MockExecutor;
use gev_ai::exec::{CaptureStatus, ExecDialect, ExecScope, OutputExcerpt, ResolvedShell};
use gev_ai::session::segments::SOLICITATION_NOTE;
use gev_ai::session::{Outcome, SendOutcome, Session};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) fn scrub_proxy_env() {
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

pub(crate) fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) struct Stub {
    pub(crate) base_url: String,
    pub(crate) bodies: Arc<Mutex<Vec<Vec<u8>>>>,
    pub(crate) dropped: Arc<AtomicUsize>,
}

impl Drop for Stub {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert_eq!(self.dropped.load(Ordering::SeqCst), 0);
        }
    }
}

pub(crate) fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

pub(crate) fn sse_response(events: &[serde_json::Value]) -> String {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

pub(crate) fn reply_one(text: &str) -> String {
    reply_one_usage(text, 10)
}

pub(crate) fn reply_one_usage(text: &str, prompt_tokens: u64) -> String {
    sse_response(&[
        serde_json::json!({"choices": [{"delta": {"content": text}}]}),
        serde_json::json!({"choices": [], "usage": {"prompt_tokens": prompt_tokens, "completion_tokens": 2}}),
    ])
}

pub(crate) fn reply_one_no_usage(text: &str) -> String {
    sse_response(&[serde_json::json!({"choices": [{"delta": {"content": text}}]})])
}

pub(crate) fn error_reply(status: u16, detail: &str) -> String {
    let body = serde_json::json!({"error": {"message": detail}}).to_string();
    format!(
        "HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

pub(crate) fn openai_length_reply() -> String {
    error_reply(
        400,
        "This model's maximum context length is 1000 tokens; context_length_exceeded",
    )
}

pub(crate) fn large_output(text: &str) -> OutputExcerpt {
    let bytes = text.len();
    OutputExcerpt {
        text: text.to_string(),
        raw_bytes_observed: bytes,
        sanitised_bytes_produced: bytes,
        retained_bytes: bytes,
        omitted_bytes: 0,
        sanitised_lines_produced: 1,
        retained_lines: 1,
        omitted_lines: 0,
        capture: CaptureStatus::Complete,
    }
}

pub(crate) fn shell_session(
    tmp: &TempDir,
    cfg: &AiConfig,
    logger: Option<Arc<AiLogger>>,
    mock: Option<Arc<MockExecutor>>,
) -> Session {
    let mut session = Session::new();
    session.set_config(cfg.clone());
    if let Some(logger) = logger {
        session.attach_logger(logger).unwrap();
    }
    let exe = tmp.0.path().join("shellbin");
    if !exe.exists() {
        std::fs::write(&exe, b"dummy-shell-executable-fixture").unwrap();
    }
    let scope = ExecScope::new(
        tmp.0.path().to_path_buf(),
        ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: exe,
        },
        Vec::new(),
    );
    session.attach_exec_scope(scope).unwrap();
    if let Some(mock) = mock {
        session.attach_executor(mock).unwrap();
    }
    session
}

pub(crate) fn native_call(index: usize, id: &str, arguments: &str) -> serde_json::Value {
    serde_json::json!({
        "index": index, "id": id, "type": "function",
        "function": {"name": "shell", "arguments": arguments},
    })
}

pub(crate) fn tool_reply(calls: &[serde_json::Value], commentary: &str, usage: (u64, u64)) -> String {
    sse_response(&[
        serde_json::json!({"choices": [{
            "delta": {"content": commentary, "tool_calls": calls},
            "finish_reason": "tool_calls",
        }]}),
        serde_json::json!({"choices": [], "usage": {"prompt_tokens": usage.0, "completion_tokens": usage.1}}),
    ])
}

pub(crate) fn start_stub(script: Vec<String>) -> Stub {
    scrub_proxy_env();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let dropped = Arc::new(AtomicUsize::new(0));
    let failures = dropped.clone();
    std::thread::spawn(move || {
        for response in script {
            let (mut stream, _) = listener.accept().expect("stub: accepting a connection");
            let serve = (|| -> std::io::Result<()> {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut body_at = None;
                while body_at.is_none() {
                    let n = stream.read(&mut chunk)?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = find(&buf, b"\r\n\r\n") {
                        body_at = Some(pos + 4);
                    }
                }
                let body_at = body_at.ok_or(std::io::ErrorKind::UnexpectedEof)?;
                let head = String::from_utf8_lossy(&buf[..body_at]).to_string();
                let len: usize = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|value| value.trim().parse().ok())
                    })
                    .unwrap_or(0);
                while buf.len() < body_at + len {
                    let n = stream.read(&mut chunk)?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                if buf.len() < body_at + len {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                lock_unpoisoned(&seen).push(buf[body_at..body_at + len].to_vec());
                stream.write_all(response.as_bytes())?;
                stream.flush()
            })();
            if serve.is_err() {
                failures.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    Stub {
        base_url: format!("http://{addr}/v1"),
        bodies,
        dropped,
    }
}

pub(crate) struct TempDir(pub(crate) gev_ai::temp::TestDir);

impl TempDir {
    pub(crate) fn new(tag: &str) -> TempDir {
        TempDir(gev_ai::temp::TestDir::new(&format!("gev-context-{tag}")))
    }
}

pub(crate) fn config(dir: &TempDir, base_url: &str) -> AiConfig {
    let path = dir.0.join("ai.toml");
    std::fs::write(
        &path,
        format!("base_url = \"{base_url}\"\nmodel = \"stub/model\"\napi_key_env = \"\"\n"),
    )
    .unwrap();
    AiProviders::load_from(&path).resolve(None, None).unwrap()
}

pub(crate) fn pending(session: &Session, cfg: &AiConfig, question: &str) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::system(system_content(cfg))];
    messages.extend(session.history().iter().filter_map(|m| m.as_chat_message()));
    messages.push(ChatMessage::user(question.to_string()));
    messages
}

pub(crate) fn target() -> TargetInfo {
    TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
    }
}

pub(crate) fn send(session: &mut Session, cfg: &AiConfig, question: &str) -> SendOutcome {
    let messages = pending(session, cfg, question);
    session.send(question, messages, &target())
}

pub(crate) fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

pub(crate) fn gate_worker(session: &mut Session) -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    session.gate_next_worker(rx);
    tx
}

pub(crate) fn wait_turn_end(session: &mut Session) -> Vec<Outcome> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut all = Vec::new();
    loop {
        let batch = session.poll();
        let ended = batch.iter().any(|o| matches!(o, Outcome::TurnEnded));
        all.extend(batch);
        if ended {
            return all;
        }
        assert!(
            Instant::now() < deadline,
            "turn did not end; outcomes: {all:?}"
        );
        std::thread::sleep(Duration::from_millis(3));
    }
}

pub(crate) fn note_count(request: &serde_json::Value) -> usize {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["content"] == SOLICITATION_NOTE)
        .count()
}

pub(crate) fn trim_note_for(outputs: &[&str]) -> String {
    let mut out = String::from(
        "[system note] Long tool results above — replace ... in each block with a short summary:",
    );
    for (index, text) in outputs.iter().enumerate() {
        let alias = format!("call_{}", index + 1);
        let mut lines: Vec<&str> = text
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .collect();
        if text.ends_with('\n') {
            lines.pop();
        }
        let bytes = text.len();
        let size = if bytes < 1024 {
            format!("{bytes}B")
        } else {
            format!("{}KB", (bytes + 512) / 1024)
        };
        out.push_str(&format!(
            "\n{alias} ({size}, {} lines): <tool_result_sum call=\"{alias}\">...</tool_result_sum>",
            lines.len()
        ));
    }
    out.push_str(
        "\nFor a result needing full output, reply \"keep all\"; if irrelevant, explain why. Then continue.",
    );
    out
}

pub(crate) fn trim_notes_of(body: &[u8]) -> Vec<String> {
    let request: serde_json::Value = serde_json::from_slice(body).unwrap();
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str())
        .filter(|content| content.starts_with("[system note] Long tool results above"))
        .map(str::to_string)
        .collect()
}

pub(crate) fn assert_no_in_result_note(content: &str) {
    assert!(!content.contains("[gev note:"), "in-result note text: {content}");
    assert!(
        !content.contains("[system note]"),
        "solicitation note inside result: {content}"
    );
    assert!(
        !content.contains("The tool result(s) above are long")
            && !content.contains("Long tool results above"),
        "note text inside result: {content}"
    );
    assert!(
        !content.contains("<tool_result_sum"),
        "summary grammar inside result: {content}"
    );
}

pub(crate) fn assert_no_checkpoint_activity(logger: &AiLogger, bodies: &[Vec<u8>], rounds: usize) {
    assert_eq!(bodies.len(), rounds);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(note_count(&request), 0, "request {} carries the note", index + 1);
        let users = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "user")
            .count();
        assert_eq!(
            users,
            index + 1,
            "request {} has no synthetic user messages",
            index + 1
        );
    }
    let rows = events(logger);
    assert!(
        rows.iter().all(|row| row["kind"] != "checkpoint"),
        "unexpected checkpoint event: {rows:?}"
    );
    let segments_dir = logger.session_dir().join("segments");
    assert!(
        !segments_dir.exists(),
        "segments directory must be created lazily on close: {}",
        segments_dir.display()
    );
}

pub(crate) fn checkpoint_of(outcomes: &[Outcome]) -> Option<(u64, u64, Option<String>)> {
    outcomes.iter().find_map(|outcome| match outcome {
        Outcome::Checkpoint {
            first_round,
            last_round,
            text,
        } => Some((*first_round, *last_round, text.clone())),
        _ => None,
    })
}

pub(crate) fn events(logger: &AiLogger) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(logger.session_dir().join("events.jsonl")).unwrap();
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

pub(crate) fn collapses_of(outcomes: &[Outcome]) -> Vec<(u64, u64, PathBuf)> {
    outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::Collapse {
                first_round,
                last_round,
                path,
            } => Some((*first_round, *last_round, path.clone())),
            _ => None,
        })
        .collect()
}

pub(crate) fn notices_of(outcomes: &[Outcome]) -> Vec<String> {
    outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::Notice(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

pub(crate) fn outbound_text(body: &[u8]) -> String {
    let request: serde_json::Value = serde_json::from_slice(body).unwrap();
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn summary_of(outcomes: &[Outcome]) -> Option<gev_ai::session::TurnSummary> {
    outcomes.iter().find_map(|outcome| match outcome {
        Outcome::TurnSummary(summary) => Some(summary.clone()),
        _ => None,
    })
}

pub(crate) static ENV_LOCK: Mutex<()> = Mutex::new(());

pub(crate) struct EnvGuard {
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl EnvGuard {
    pub(crate) fn set(pairs: &[(&'static str, PathBuf)]) -> Self {
        let mut saved = Vec::new();
        for (name, value) in pairs {
            saved.push((*name, std::env::var_os(name)));
            std::env::set_var(name, value);
        }
        Self { saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (name, value) in self.saved.drain(..) {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}
