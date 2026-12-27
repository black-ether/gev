//! Context-management Part 1: segment cadence, checkpoint files/events,
//! outbound note/strip behavior and recording-off directory resolution.

use gev_ai::ailog::{AiLogger, TargetInfo};
use gev_ai::client::{
    AiConfig, AiProviders, Capabilities, ChatMessage, ContextManagement, SegmentRetention,
};
use gev_ai::context::system_content;
use gev_ai::exec::mock::MockExecutor;
use gev_ai::exec::{
    CaptureStatus, CleanupStatus, ExecDialect, ExecOutcome, ExecScope, OutputExcerpt,
    ResolvedShell,
};
use gev_ai::session::segments::SOLICITATION_NOTE;
use gev_ai::session::{AnswerDisposition, Outcome, SendOutcome, Session};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Stub {
    base_url: String,
    bodies: Arc<Mutex<Vec<Vec<u8>>>>,
    dropped: Arc<AtomicUsize>,
}

impl Drop for Stub {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert_eq!(self.dropped.load(Ordering::SeqCst), 0);
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn sse_response(events: &[serde_json::Value]) -> String {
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

fn reply_one(text: &str) -> String {
    reply_one_usage(text, 10)
}

fn reply_one_usage(text: &str, prompt_tokens: u64) -> String {
    sse_response(&[
        serde_json::json!({"choices": [{"delta": {"content": text}}]}),
        serde_json::json!({"choices": [], "usage": {"prompt_tokens": prompt_tokens, "completion_tokens": 2}}),
    ])
}

fn reply_one_no_usage(text: &str) -> String {
    sse_response(&[serde_json::json!({"choices": [{"delta": {"content": text}}]})])
}

fn error_reply(status: u16, detail: &str) -> String {
    let body = serde_json::json!({"error": {"message": detail}}).to_string();
    format!(
        "HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn openai_length_reply() -> String {
    error_reply(
        400,
        "This model's maximum context length is 1000 tokens; context_length_exceeded",
    )
}

fn large_output(text: &str) -> OutputExcerpt {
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

fn shell_session(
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

fn native_call(index: usize, id: &str, arguments: &str) -> serde_json::Value {
    serde_json::json!({
        "index": index, "id": id, "type": "function",
        "function": {"name": "shell", "arguments": arguments},
    })
}

fn tool_reply(calls: &[serde_json::Value], commentary: &str, usage: (u64, u64)) -> String {
    sse_response(&[
        serde_json::json!({"choices": [{
            "delta": {"content": commentary, "tool_calls": calls},
            "finish_reason": "tool_calls",
        }]}),
        serde_json::json!({"choices": [], "usage": {"prompt_tokens": usage.0, "completion_tokens": usage.1}}),
    ])
}

fn start_stub(script: Vec<String>) -> Stub {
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

struct TempDir(gev_ai::temp::TestDir);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        TempDir(gev_ai::temp::TestDir::new(&format!("gev-context-{tag}")))
    }
}

fn config(dir: &TempDir, base_url: &str) -> AiConfig {
    let path = dir.0.join("ai.toml");
    std::fs::write(
        &path,
        format!("base_url = \"{base_url}\"\nmodel = \"stub/model\"\napi_key_env = \"\"\n"),
    )
    .unwrap();
    AiProviders::load_from(&path).resolve(None, None).unwrap()
}

fn pending(session: &Session, cfg: &AiConfig, question: &str) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::system(system_content(cfg))];
    messages.extend(session.history().iter().filter_map(|m| m.as_chat_message()));
    messages.push(ChatMessage::user(question.to_string()));
    messages
}

fn target() -> TargetInfo {
    TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
    }
}

fn send(session: &mut Session, cfg: &AiConfig, question: &str) -> SendOutcome {
    let messages = pending(session, cfg, question);
    session.send(question, messages, &target())
}

fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn gate_worker(session: &mut Session) -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    session.gate_next_worker(rx);
    tx
}

fn wait_turn_end(session: &mut Session) -> Vec<Outcome> {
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

fn note_count(request: &serde_json::Value) -> usize {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["content"] == SOLICITATION_NOTE)
        .count()
}

fn trim_note_for(ids: &[&str]) -> String {
    let first = ids.first().copied().unwrap_or("");
    format!(
        "[system note] The tool result(s) above are long: {}. For each, first add a summary in this format:\n<tool_result_sum call=\"{first}\">short summary</tool_result_sum>\nOptionally add keep=\"line ranges\" to keep exact lines. Or reply \"keep all\" for a result. If a result is irrelevant, say why. Then continue your task.",
        ids.join(", ")
    )
}

fn trim_notes_of(body: &[u8]) -> Vec<String> {
    let request: serde_json::Value = serde_json::from_slice(body).unwrap();
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str())
        .filter(|content| content.starts_with("[system note] The tool result(s) above are long:"))
        .map(str::to_string)
        .collect()
}

fn assert_no_in_result_note(content: &str) {
    assert!(!content.contains("[gev note:"), "in-result note text: {content}");
    assert!(
        !content.contains("[system note]"),
        "solicitation note inside result: {content}"
    );
    assert!(
        !content.contains("The tool result(s) above are long"),
        "note text inside result: {content}"
    );
    assert!(
        !content.contains("<tool_result_sum"),
        "summary grammar inside result: {content}"
    );
}

fn assert_no_checkpoint_activity(logger: &AiLogger, bodies: &[Vec<u8>], rounds: usize) {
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

fn checkpoint_of(outcomes: &[Outcome]) -> Option<(u64, u64, Option<String>)> {
    outcomes.iter().find_map(|outcome| match outcome {
        Outcome::Checkpoint {
            first_round,
            last_round,
            text,
        } => Some((*first_round, *last_round, text.clone())),
        _ => None,
    })
}

fn events(logger: &AiLogger) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(logger.session_dir().join("events.jsonl")).unwrap();
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn collapses_of(outcomes: &[Outcome]) -> Vec<(u64, u64, PathBuf)> {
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

fn notices_of(outcomes: &[Outcome]) -> Vec<String> {
    outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::Notice(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn outbound_text(body: &[u8]) -> String {
    let request: serde_json::Value = serde_json::from_slice(body).unwrap();
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn summary_of(outcomes: &[Outcome]) -> Option<gev_ai::session::TurnSummary> {
    outcomes.iter().find_map(|outcome| match outcome {
        Outcome::TurnSummary(summary) => Some(summary.clone()),
        _ => None,
    })
}

#[test]
fn two_boundaries_arm_only_selected_requests_write_files_and_strip_later_messages() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("two-boundaries");
    let mut script = Vec::new();
    for round in 1..=11 {
        let reply = match round {
            1 => "plain one\ncheckpoint\nordinary prose checkpoint".to_string(),
            5 => "boundary one\ncheckpoint\nFinished segment one. Next step two.".to_string(),
            10 => "boundary two\ncheckpoint\nFinished segment two. Next step three.".to_string(),
            _ => format!("answer {round}"),
        };
        // Round 4 crosses 7% of the declared window, arming round 5.
        script.push(reply_one_usage(&reply, if round == 4 { 70 } else { 10 }));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=11 {
        let question = format!("question {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        match round {
            5 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    1,
                    5,
                    Some("Finished segment one. Next step two.".to_string())
                ))
            ),
            10 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    6,
                    10,
                    Some("Finished segment two. Next step three.".to_string())
                ))
            ),
            _ => assert_eq!(checkpoint_of(&outcomes), None),
        }
    }

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 11);
    let requests: Vec<serde_json::Value> = bodies
        .iter()
        .map(|body| serde_json::from_slice(body).unwrap())
        .collect();
    for (index, request) in requests.iter().enumerate() {
        let armed = index == 4 || index == 9;
        let messages = request["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if armed {
            assert_eq!(last["role"], "user");
            assert_eq!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        } else {
            assert_ne!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        }
        let note_count = messages
            .iter()
            .filter(|message| message["content"] == SOLICITATION_NOTE)
            .count();
        assert_eq!(
            note_count,
            usize::from(armed),
            "note appears exactly in armed request {}",
            index + 1
        );
    }
    // Request 6 re-sends boundary assistant message from round 5, stripped;
    // the non-armed round-1 checkpoint prose stays untouched.
    let sixth = requests[5]["messages"].as_array().unwrap();
    assert_eq!(sixth[2]["content"], "plain one\ncheckpoint\nordinary prose checkpoint");
    assert_eq!(sixth[10]["content"], "boundary one");
    assert!(!sixth[10]["content"].as_str().unwrap().contains("checkpoint"));
    // Request 11 re-sends boundary assistant message from round 10, stripped.
    let eleventh = requests[10]["messages"].as_array().unwrap();
    assert_eq!(eleventh[2]["content"], "plain one\ncheckpoint\nordinary prose checkpoint");
    assert_eq!(eleventh[10]["content"], "boundary one");
    assert_eq!(eleventh[20]["content"], "boundary two");
    drop(bodies);

    let segments_dir = logger.session_dir().join("segments");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    assert_eq!(files.len(), 2, "{files:?}");
    let first_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("Finished-segment-one"))
        .expect("first segment file");
    let second_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("Finished-segment-two"))
        .expect("second segment file");
    let first_text = std::fs::read_to_string(first_file).unwrap();
    let second_text = std::fs::read_to_string(second_file).unwrap();
    assert!(first_text.starts_with(&format!(
        "[rounds 1–5 · saved at {}]\nFinished segment one. Next step two.\n",
        first_file.display()
    )));
    assert!(first_text.contains("## Conversation"));
    assert!(first_text.contains("## Executions"));
    assert!(first_text.contains("question 1"));
    assert!(first_text.contains("plain one\ncheckpoint\nordinary prose checkpoint"));
    assert!(first_text.contains("boundary one\ncheckpoint\nFinished segment one. Next step two."));
    assert!(second_text.starts_with(&format!(
        "[rounds 6–10 · saved at {}]\nFinished segment two. Next step three.\n",
        second_file.display()
    )));
    assert!(second_text.contains("question 6"));
    assert!(second_text.contains("boundary two\ncheckpoint\nFinished segment two. Next step three."));

    let rows = events(&logger);
    let checkpoints: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "checkpoint")
        .collect();
    assert_eq!(checkpoints.len(), 2, "{rows:?}");
    assert_eq!(checkpoints[0]["segment"], 1);
    assert_eq!(checkpoints[0]["first_round"], 1);
    assert_eq!(checkpoints[0]["last_round"], 5);
    assert_eq!(
        checkpoints[0]["text"],
        "Finished segment one. Next step two."
    );
    assert_eq!(
        checkpoints[0]["path"],
        first_file.display().to_string()
    );
    assert!(checkpoints[0]["error"].is_null());
    assert_eq!(
        checkpoints[0]["bytes"].as_u64().unwrap() as usize,
        first_text.len()
    );
    assert_eq!(checkpoints[1]["segment"], 2);
    assert_eq!(checkpoints[1]["first_round"], 6);
    assert_eq!(checkpoints[1]["last_round"], 10);
    assert_eq!(
        checkpoints[1]["text"],
        "Finished segment two. Next step three."
    );
    assert_eq!(
        checkpoints[1]["path"],
        second_file.display().to_string()
    );
    assert_eq!(
        checkpoints[1]["bytes"].as_u64().unwrap() as usize,
        second_text.len()
    );
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl EnvGuard {
    fn set(pairs: &[(&'static str, PathBuf)]) -> Self {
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

#[test]
fn recording_off_uses_the_same_session_directory_stamp_scheme() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("recording-off");
    let home = tmp.0.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _env = EnvGuard::set(&[("HOME", home.clone()), ("USERPROFILE", home.clone())]);
    let mut script = Vec::new();
    for round in 1..=5 {
        let reply = if round == 5 {
            "checkpoint off\ncheckpoint\nOff session done. Next.".to_string()
        } else {
            format!("off answer {round}")
        };
        script.push(reply_one_usage(&reply, if round == 4 { 70 } else { 10 }));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let id = "rec-off-seg-id";
    let mut session = Session::with_id(id.to_string());
    session.set_config(cfg.clone());
    for round in 1..=5 {
        let question = format!("off q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if round == 5 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    1,
                    5,
                    Some("Off session done. Next.".to_string())
                ))
            );
        }
    }
    let sessions = home.join(".gev").join("sessions");
    let dirs: Vec<PathBuf> = std::fs::read_dir(&sessions)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    let name = dirs[0].file_name().unwrap().to_string_lossy().to_string();
    assert!(name.ends_with(&format!("-{id}")), "{name}");
    let stamp = &name[..name.len() - id.len() - 1];
    assert_eq!(stamp.len(), 15, "{stamp}");
    assert_eq!(stamp.as_bytes()[8], b'-', "{stamp}");
    assert!(stamp[..8].bytes().all(|b| b.is_ascii_digit()), "{stamp}");
    assert!(stamp[9..].bytes().all(|b| b.is_ascii_digit()), "{stamp}");
    let segments = dirs[0].join("segments");
    let files: Vec<_> = std::fs::read_dir(&segments)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0]
        .file_name()
        .unwrap()
        .to_string_lossy()
        .contains("_Off-session-done.md"));
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.starts_with("[rounds 1–5 · saved at "));
}

#[test]
fn cancelled_armed_batch_restores_arm_and_later_round_closes() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("cancelled-armed");
    let mut script: Vec<String> = (1..=4)
        .map(|round| {
            reply_one_usage(
                &format!("answer {round}"),
                if round == 4 { 70 } else { 10 },
            )
        })
        .collect();
    script.push(tool_reply(
        &[native_call(0, "cancel_me", r#"{"command":"echo pending"}"#)],
        "discarded boundary\ncheckpoint\nDiscarded boundary. Next.",
        (10, 2),
    ));
    script.push(reply_one("after cancel no marker"));
    script.push(reply_one(
        "recovered\ncheckpoint\nRecovered after cancel. Next step.",
    ));
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.capabilities = Capabilities { shell: true };
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let exe = tmp.0.path().join("shellbin");
    std::fs::write(&exe, b"dummy-shell-executable-fixture").unwrap();
    let scope = ExecScope::new(
        tmp.0.path().to_path_buf(),
        ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: exe,
        },
        Vec::new(),
    );
    let mock = Arc::new(MockExecutor::new());
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    session.attach_exec_scope(scope).unwrap();
    session.attach_executor(mock.clone()).unwrap();

    for round in 1..=4 {
        let question = format!("question {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None);
    }

    let release = gate_worker(&mut session);
    assert_eq!(send(&mut session, &cfg, "question 5"), SendOutcome::Dispatched);
    let mut initial = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let batch = session.poll();
        let dispatched = batch.iter().any(|outcome| {
            matches!(
                outcome,
                Outcome::AnswerCompleted {
                    disposition: AnswerDisposition::ToolBatch,
                    ..
                }
            )
        });
        initial.extend(batch);
        if dispatched {
            break;
        }
        assert!(Instant::now() < deadline, "armed batch did not arrive: {initial:?}");
        std::thread::sleep(Duration::from_millis(3));
    }
    assert_eq!(
        checkpoint_of(&initial),
        None,
        "close is not finalized before the batch commits"
    );
    assert!(!session.cancel().answer_had_text);
    release.send(()).unwrap();
    wait_until("custody settlement", Duration::from_secs(5), || {
        session.execution_hold().is_none()
    });

    assert_eq!(send(&mut session, &cfg, "question 6"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        None,
        "restored first arm misses once and arms the re-ask"
    );

    assert_eq!(send(&mut session, &cfg, "question 7"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((
            1,
            7,
            Some("Recovered after cancel. Next step.".to_string())
        ))
    );

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 7);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        let messages = request["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if index >= 4 {
            assert_eq!(last["role"], "user", "request {}", index + 1);
            assert_eq!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        } else {
            assert_ne!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        }
    }
    drop(bodies);

    let segments_dir = logger.session_dir().join("segments");
    let files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.starts_with(&format!(
        "[rounds 1–7 · saved at {}]\nRecovered after cancel. Next step.\n",
        files[0].display()
    )));
    assert!(text.contains("question 6"));
    assert!(text.contains("Recovered after cancel. Next step."));
    assert!(!text.contains("Discarded boundary"));

    let rows = events(&logger);
    let checkpoints: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "checkpoint")
        .collect();
    assert_eq!(checkpoints.len(), 1, "{rows:?}");
    assert_eq!(checkpoints[0]["segment"], 1);
    assert_eq!(checkpoints[0]["first_round"], 1);
    assert_eq!(checkpoints[0]["last_round"], 7);
    assert_eq!(checkpoints[0]["text"], "Recovered after cancel. Next step.");
}

#[test]
fn failed_segment_write_keeps_close_and_records_error_event() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("write-failure");
    let mut script = Vec::new();
    for round in 1..=5 {
        let reply = if round == 5 {
            "still closes\ncheckpoint\nWrite fails but close stays. Next.".to_string()
        } else {
            format!("answer {round}")
        };
        script.push(reply_one_usage(&reply, if round == 4 { 70 } else { 10 }));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    // Make the lazy segments directory creation fail.
    std::fs::write(logger.session_dir().join("segments"), b"not a directory").unwrap();
    let mut last = Vec::new();
    for round in 1..=5 {
        let question = format!("failure q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        last = wait_turn_end(&mut session);
    }
    assert_eq!(
        checkpoint_of(&last),
        Some((
            1,
            5,
            Some("Write fails but close stays. Next.".to_string())
        ))
    );
    let rows = events(&logger);
    let checkpoint = rows
        .iter()
        .find(|row| row["kind"] == "checkpoint")
        .expect("checkpoint event");
    assert_eq!(checkpoint["segment"], 1);
    assert!(checkpoint["path"].is_null());
    assert!(checkpoint["error"].as_str().is_some());
    assert_eq!(checkpoint["bytes"], 0);
    assert_eq!(
        checkpoint["text"],
        "Write fails but close stays. Next."
    );
}

#[test]
fn light_session_with_window_never_activates_or_checkpoints() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("light");
    let script: Vec<String> = (1..=12)
        .map(|round| reply_one_usage(&format!("answer {round}"), 60))
        .collect();
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=12 {
        let question = format!("light q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_no_checkpoint_activity(&logger, bodies.as_slice(), 12);
}

#[test]
fn no_window_session_never_activates_or_checkpoints() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("no-window");
    let script: Vec<String> = (1..=12)
        .map(|round| reply_one_usage(&format!("answer {round}"), 100_000))
        .collect();
    let stub = start_stub(script);
    let cfg = config(&tmp, &stub.base_url);
    assert_eq!(cfg.context_window, None);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=12 {
        let question = format!("no-window q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_no_checkpoint_activity(&logger, bodies.as_slice(), 12);
}

#[test]
fn late_crossing_at_round_twelve_arms_thirteen_then_next_segment_closes_five_later() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("late-crossing");
    let mut script = Vec::new();
    for round in 1..=18 {
        let usage = if round == 12 { 70 } else { 60 };
        let reply = match round {
            13 => "late boundary one\ncheckpoint\nLate boundary one. Next.".to_string(),
            18 => "late boundary two\ncheckpoint\nLate boundary two. Next.".to_string(),
            _ => format!("answer {round}"),
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=18 {
        let question = format!("late q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        match round {
            13 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    1,
                    13,
                    Some("Late boundary one. Next.".to_string())
                ))
            ),
            18 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    14,
                    18,
                    Some("Late boundary two. Next.".to_string())
                ))
            ),
            _ => assert_eq!(checkpoint_of(&outcomes), None, "round {round}"),
        }
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 18);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        let armed = index == 12 || index == 17;
        assert_eq!(
            note_count(&request),
            usize::from(armed),
            "request {}",
            index + 1
        );
        let messages = request["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if armed {
            assert_eq!(last["role"], "user", "request {}", index + 1);
            assert_eq!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        } else {
            assert_ne!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        }
    }
    drop(bodies);

    let segments_dir = logger.session_dir().join("segments");
    let files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(files.len(), 2, "{files:?}");
    let first_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("Late-boundary-one"))
        .expect("first late segment file");
    let second_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("Late-boundary-two"))
        .expect("second late segment file");
    let first_text = std::fs::read_to_string(first_file).unwrap();
    let second_text = std::fs::read_to_string(second_file).unwrap();
    assert!(first_text.starts_with(&format!(
        "[rounds 1–13 · saved at {}]\nLate boundary one. Next.\n",
        first_file.display()
    )));
    assert!(second_text.starts_with(&format!(
        "[rounds 14–18 · saved at {}]\nLate boundary two. Next.\n",
        second_file.display()
    )));

    let rows = events(&logger);
    let checkpoints: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "checkpoint")
        .collect();
    assert_eq!(checkpoints.len(), 2, "{rows:?}");
    assert_eq!(checkpoints[0]["segment"], 1);
    assert_eq!(checkpoints[0]["first_round"], 1);
    assert_eq!(checkpoints[0]["last_round"], 13);
    assert_eq!(checkpoints[0]["text"], "Late boundary one. Next.");
    assert_eq!(checkpoints[1]["segment"], 2);
    assert_eq!(checkpoints[1]["first_round"], 14);
    assert_eq!(checkpoints[1]["last_round"], 18);
    assert_eq!(checkpoints[1]["text"], "Late boundary two. Next.");
}

#[test]
fn early_crossing_at_round_two_arms_round_three_and_closes_promptly() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("early-crossing");
    let stub = start_stub(vec![
        reply_one_usage("answer 1", 60),
        reply_one_usage("answer 2", 70),
        reply_one_usage(
            "early boundary\ncheckpoint\nEarly boundary. Next.",
            10,
        ),
    ]);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=3 {
        let question = format!("early q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if round == 3 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    1,
                    3,
                    Some("Early boundary. Next.".to_string())
                ))
            );
        } else {
            assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
        }
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 3);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        let armed = index == 2;
        assert_eq!(
            note_count(&request),
            usize::from(armed),
            "request {}",
            index + 1
        );
        let messages = request["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if armed {
            assert_eq!(last["role"], "user", "request {}", index + 1);
            assert_eq!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        } else {
            assert_ne!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        }
    }
    drop(bodies);

    let segments_dir = logger.session_dir().join("segments");
    let files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.starts_with(&format!(
        "[rounds 1–3 · saved at {}]\nEarly boundary. Next.\n",
        files[0].display()
    )));
    let rows = events(&logger);
    let checkpoints: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "checkpoint")
        .collect();
    assert_eq!(checkpoints.len(), 1, "{rows:?}");
    assert_eq!(checkpoints[0]["segment"], 1);
    assert_eq!(checkpoints[0]["first_round"], 1);
    assert_eq!(checkpoints[0]["last_round"], 3);
    assert_eq!(checkpoints[0]["text"], "Early boundary. Next.");
}

#[test]
fn proactive_collapse_lands_at_target_oldest_first_and_is_monotonic() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("proactive-collapse");
    let mut script = Vec::new();
    for round in 1..=13 {
        let reply = match round {
            5 => format!(
                "segment-one-body-UNIQUE {} boundary one\ncheckpoint\nFinished segment one. Next.",
                "a".repeat(700)
            ),
            10 => format!(
                "segment-two-body-UNIQUE {} boundary two\ncheckpoint\nFinished segment two. Next.",
                "b".repeat(700)
            ),
            11 => format!("current-segment-UNIQUE {}", "c".repeat(700)),
            _ => format!("answer-{round}-{}", "d".repeat(300)),
        };
        let usage = match round {
            4 => 70,
            11 => 800,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    // This fixture pins oldest-first target landing across both closed segments; tail protection has its own tests.
    cfg.collapse_protect_recent_segments = 0;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    let mut round12_collapses = Vec::new();
    let mut round12_outcomes = Vec::new();
    for round in 1..=13 {
        let question = format!("collapse question {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if round == 12 {
            round12_collapses = collapses_of(&outcomes);
            round12_outcomes = outcomes.clone();
            assert!(
                !round12_collapses.is_empty(),
                "proactive collapse engaged: {outcomes:?}"
            );
            for pair in round12_collapses.windows(2) {
                assert!(
                    pair[0].1 < pair[1].0,
                    "collapses are oldest-first and non-overlapping: {round12_collapses:?}"
                );
            }
        } else if round == 13 {
            assert!(
                collapses_of(&outcomes).is_empty(),
                "low usage adds no new collapse: {outcomes:?}"
            );
        }
    }
    assert_eq!(round12_collapses[0].0, 1, "oldest segment collapses first");

    let collapsed_events: Vec<serde_json::Value> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert_eq!(
        collapsed_events.len(),
        round12_collapses.len(),
        "{collapsed_events:?}"
    );
    let mut removed_total = 0u64;
    for (event, collapse) in collapsed_events.iter().zip(round12_collapses.iter()) {
        assert!(event["segment"].as_u64().unwrap() > 0);
        assert_eq!(event["first_round"].as_u64(), Some(collapse.0));
        assert_eq!(event["last_round"].as_u64(), Some(collapse.1));
        assert_eq!(
            event["path"].as_str(),
            Some(collapse.2.to_string_lossy().as_ref())
        );
        let removed = event["removed_bytes"].as_u64().unwrap();
        assert!(removed > 0, "collapse records projected bytes removed");
        removed_total = removed_total.saturating_add(removed);
    }
    assert_eq!(
        removed_total as usize,
        round12_collapses
            .iter()
            .zip(collapsed_events.iter())
            .map(|(_, event)| event["removed_bytes"].as_u64().unwrap())
            .sum::<u64>() as usize
    );
    let summary = summary_of(&round12_outcomes).expect("turn summary");
    assert_eq!(summary.trim_segments, round12_collapses.len() as u64);
    assert_eq!(summary.trim_count, 0, "no byte-ladder trim needed");
    assert_eq!(summary.trim_bytes, removed_total);

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 13);
    let body11_len = bodies[10].len() as u128;
    let remaining = body11_len.saturating_sub(u128::from(removed_total));
    let target_hit = 800u128 * remaining * 100 <= 1000u128 * 40 * body11_len;
    assert!(
        target_hit || collapsed_events.len() == 2,
        "estimate must hit target or exhaust collapsible segments: target_hit={target_hit}, collapsed={}",
        collapsed_events.len()
    );

    let request12_text = outbound_text(&bodies[11]);
    for collapse in &round12_collapses {
        let file_text = std::fs::read_to_string(&collapse.2).unwrap();
        let header = file_text.lines().next().unwrap();
        assert!(
            request12_text.contains(header),
            "collapsed segment index entry appears in outbound projection: {header}"
        );
    }
    assert!(
        !request12_text.contains("segment-one-body-UNIQUE"),
        "collapsed oldest assistant text is omitted"
    );
    assert!(
        request12_text.contains("current-segment-UNIQUE"),
        "the current unclosed segment is untouched"
    );
    for round in 1..=12 {
        assert!(
            request12_text.contains(&format!("collapse question {round}")),
            "user message {round} survives collapse"
        );
    }

    // The collapsed projection is monotonic: a later low-usage request still
    // carries the same collapsed index entries and omits the collapsed bodies.
    let request13_text = outbound_text(&bodies[12]);
    let first_file_text = std::fs::read_to_string(&round12_collapses[0].2).unwrap();
    let first_header = first_file_text.lines().next().unwrap();
    assert!(request13_text.contains(first_header));
    assert!(!request13_text.contains("segment-one-body-UNIQUE"));

    // Canonical history and segment files stay complete.
    assert_eq!(session.history().len(), 26);
    let history_text = session
        .history()
        .iter()
        .map(|message| message.content().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(history_text.contains("segment-one-body-UNIQUE"));
    assert!(history_text.contains("segment-two-body-UNIQUE"));
    let first_file = std::fs::read_to_string(&round12_collapses[0].2).unwrap();
    assert!(first_file.contains("Finished segment one. Next."));
}

fn tail_protection_two_segment_script() -> Vec<String> {
    let mut script = Vec::new();
    for round in 1..=12 {
        let reply = match round {
            5 => format!(
                "tail-seg-one-UNIQUE {} boundary one\ncheckpoint\nFirst tail segment. Next.",
                "a".repeat(1200)
            ),
            10 => format!(
                "tail-seg-two-UNIQUE {} boundary two\ncheckpoint\nSecond tail segment. Next.",
                "b".repeat(1200)
            ),
            _ => format!("tail answer {round} {}", "d".repeat(200)),
        };
        let usage = match round {
            4 => 70,
            11 => 800,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    script
}

#[test]
fn proactive_collapse_protects_newest_closed_segment_by_default() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-tail-default");
    let stub = start_stub(tail_protection_two_segment_script());
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    let mut round12 = Vec::new();
    for round in 1..=12 {
        assert_eq!(
            send(&mut session, &cfg, &format!("tail question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 12 {
            round12 = outcomes;
        }
    }
    let collapses = collapses_of(&round12);
    assert_eq!(
        collapses
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(1, 5)],
        "only the oldest closed segment is eligible; newest stays protected"
    );
    let summary = summary_of(&round12).expect("turn summary");
    assert_eq!(summary.trim_segments, 1);
    let collapsed_events: Vec<serde_json::Value> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert_eq!(collapsed_events.len(), 1, "{collapsed_events:?}");
    assert_eq!(collapsed_events[0]["segment"], 1);
    let removed = collapsed_events[0]["removed_bytes"].as_u64().unwrap() as u128;

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 12);
    let request12 = outbound_text(&bodies[11]);
    let first_file_text = std::fs::read_to_string(&collapses[0].2).unwrap();
    let header = first_file_text.lines().next().unwrap();
    assert!(request12.contains(header));
    assert!(!request12.contains("tail-seg-one-UNIQUE"));
    assert!(
        request12.contains("tail-seg-two-UNIQUE"),
        "newest closed segment remains in full"
    );
    assert!(!request12.contains("[rounds 6–10 · saved at"));
    let anchor_bytes = bodies[10].len() as u128;
    assert!(
        800u128 * anchor_bytes.saturating_sub(removed) * 100
            > 1000u128 * 40 * anchor_bytes,
        "collapsing the oldest alone leaves the target unmet: removed={removed}, anchor={anchor_bytes}"
    );
    assert!(notices_of(&round12)
        .iter()
        .all(|notice| !notice.contains("could not be written")));
}

#[test]
fn proactive_collapse_releases_protected_segment_once_newer_closes() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-tail-release");
    let mut script = Vec::new();
    for round in 1..=21 {
        let reply = match round {
            5 => format!(
                "three-seg-one-UNIQUE {} boundary one\ncheckpoint\nFirst of three. Next.",
                "a".repeat(1000)
            ),
            10 => format!(
                "three-seg-two-UNIQUE {} boundary two\ncheckpoint\nSecond of three. Next.",
                "b".repeat(1000)
            ),
            15 => format!(
                "three-seg-three-UNIQUE {} boundary three\ncheckpoint\nThird of three. Next.",
                "c".repeat(1000)
            ),
            20 => format!(
                "three-seg-four-UNIQUE {} boundary four\ncheckpoint\nFourth of three. Next.",
                "d".repeat(1000)
            ),
            _ => format!("three answer {round} {}", "e".repeat(200)),
        };
        let usage = match round {
            4 => 70,
            15..=20 => 800,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    let mut round16 = Vec::new();
    let mut round21 = Vec::new();
    for round in 1..=21 {
        assert_eq!(
            send(&mut session, &cfg, &format!("three question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        match round {
            16 => round16 = outcomes,
            17..=20 => assert!(
                collapses_of(&outcomes).is_empty(),
                "no newly eligible segment before another closes: {round} {outcomes:?}"
            ),
            21 => round21 = outcomes,
            _ => {}
        }
    }
    let collapses16 = collapses_of(&round16);
    assert_eq!(
        collapses16
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(1, 5), (6, 10)],
        "oldest two collapse; newest is exempt"
    );
    let collapses21 = collapses_of(&round21);
    assert_eq!(
        collapses21
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(11, 15)],
        "previously protected segment becomes eligible once a newer segment closes"
    );

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 21);
    let request16 = outbound_text(&bodies[15]);
    assert!(!request16.contains("three-seg-one-UNIQUE"));
    assert!(!request16.contains("three-seg-two-UNIQUE"));
    assert!(request16.contains("three-seg-three-UNIQUE"));
    let second_header = std::fs::read_to_string(&collapses16[1].2)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_string();
    assert!(request16.contains(&second_header));

    let request21 = outbound_text(&bodies[20]);
    assert!(!request21.contains("three-seg-three-UNIQUE"));
    assert!(request21.contains("three-seg-four-UNIQUE"));
    let third_header = std::fs::read_to_string(&collapses21[0].2)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_string();
    assert!(request21.contains(&third_header));
}

#[test]
fn proactive_collapse_with_zero_protection_collapses_newest_segment() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-tail-zero");
    let stub = start_stub(tail_protection_two_segment_script());
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.collapse_protect_recent_segments = 0;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    let mut round12 = Vec::new();
    for round in 1..=12 {
        assert_eq!(
            send(&mut session, &cfg, &format!("zero tail question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 12 {
            round12 = outcomes;
        }
    }
    let collapses = collapses_of(&round12);
    assert_eq!(
        collapses
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(1, 5), (6, 10)],
        "protection off restores proactive collapse through the newest segment"
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 12);
    let request12 = outbound_text(&bodies[11]);
    assert!(!request12.contains("tail-seg-one-UNIQUE"));
    assert!(!request12.contains("tail-seg-two-UNIQUE"));
    for collapse in &collapses {
        let header = std::fs::read_to_string(&collapse.2)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .to_string();
        assert!(request12.contains(&header));
    }
}

#[test]
fn proactive_collapse_with_two_protection_skips_when_two_closed() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-tail-two");
    let stub = start_stub(tail_protection_two_segment_script());
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.collapse_protect_recent_segments = 2;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=12 {
        assert_eq!(
            send(&mut session, &cfg, &format!("two tail question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        assert!(
            collapses_of(&outcomes).is_empty(),
            "both closed segments protected at round {round}: {outcomes:?}"
        );
    }
    let collapsed_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert!(collapsed_events.is_empty(), "{collapsed_events:?}");
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 12);
    let request12 = outbound_text(&bodies[11]);
    assert!(request12.contains("tail-seg-one-UNIQUE"));
    assert!(request12.contains("tail-seg-two-UNIQUE"));
    assert!(!request12.contains("[rounds "));
}

#[test]
fn protected_fileless_segment_warns_only_once_eligible() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-tail-fileless");
    let mut script = Vec::new();
    for round in 1..=17 {
        let reply = match round {
            5 => format!(
                "fileless-protected-UNIQUE {} boundary one\ncheckpoint\nFirst fileless protected. Next.",
                "e".repeat(800)
            ),
            10 => format!(
                "fileless-second-UNIQUE {} boundary two\ncheckpoint\nSecond fileless protected. Next.",
                "f".repeat(800)
            ),
            15 => format!(
                "fileless-third-UNIQUE {} boundary three\ncheckpoint\nThird fileless protected. Next.",
                "g".repeat(800)
            ),
            _ => format!("fileless tail answer {round} {}", "h".repeat(200)),
        };
        let usage = match round {
            4 => 70,
            10 => 800,
            15 => 800,
            16 => 800,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.collapse_protect_recent_segments = 2;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=4 {
        assert_eq!(
            send(&mut session, &cfg, &format!("fileless tail q{round}")),
            SendOutcome::Dispatched
        );
        let _ = wait_turn_end(&mut session);
    }
    let segments_path = logger.session_dir().join("segments");
    std::fs::write(&segments_path, b"block segment directory").unwrap();
    assert_eq!(
        send(&mut session, &cfg, "fileless tail q5"),
        SendOutcome::Dispatched
    );
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((1, 5, Some("First fileless protected. Next.".to_string())))
    );
    assert!(segments_path.is_file(), "first segment write failed");
    std::fs::remove_file(&segments_path).unwrap();

    let fileless_warnings = |outcomes: &[Outcome]| -> Vec<String> {
        notices_of(outcomes)
            .into_iter()
            .filter(|notice| notice.contains("could not be written"))
            .collect()
    };
    let mut all_warnings = Vec::new();
    for round in 6..=17 {
        assert_eq!(
            send(&mut session, &cfg, &format!("fileless tail q{round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        let warnings = fileless_warnings(&outcomes);
        assert!(
            collapses_of(&outcomes).is_empty(),
            "fileless segment never collapses at round {round}: {outcomes:?}"
        );
        match round {
            10 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((6, 10, Some("Second fileless protected. Next.".to_string())))
            ),
            11 => assert!(
                warnings.is_empty(),
                "protected fileless segment emits no warning at round 11: {warnings:?}"
            ),
            15 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((11, 15, Some("Third fileless protected. Next.".to_string())))
            ),
            16 => {
                assert_eq!(warnings.len(), 1, "{warnings:?}");
                assert!(
                    warnings[0].contains("rounds 1–5")
                        && warnings[0].contains("kept in full")
                        && warnings[0].contains("could not be written"),
                    "{warnings:?}"
                );
            }
            17 => assert!(
                warnings.is_empty(),
                "warning fires only once after eligibility: {warnings:?}"
            ),
            _ => {}
        }
        all_warnings.extend(warnings);
    }
    assert_eq!(all_warnings.len(), 1, "{all_warnings:?}");
    let collapsed_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert!(collapsed_events.is_empty(), "{collapsed_events:?}");
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 17);
    let request17 = outbound_text(&bodies[16]);
    assert!(request17.contains("fileless-protected-UNIQUE"));
    assert!(request17.contains("fileless-second-UNIQUE"));
    assert!(request17.contains("fileless-third-UNIQUE"));
    assert!(!request17.contains("[rounds "));
}

#[test]
fn fileless_segment_is_never_collapsed_and_warns_once_before_newer_collapses() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("fileless-collapse");
    let mut script = Vec::new();
    for round in 1..=13 {
        let reply = match round {
            5 => format!(
                "fileless-body-UNIQUE {} boundary one\ncheckpoint\nFileless boundary. Next.",
                "e".repeat(500)
            ),
            10 => format!(
                "second-body-UNIQUE {} boundary two\ncheckpoint\nSecond boundary. Next.",
                "f".repeat(500)
            ),
            11 => format!("current-body-UNIQUE {}", "g".repeat(500)),
            _ => format!("answer-{round}-{}", "h".repeat(200)),
        };
        let usage = match round {
            4 => 70,
            11 => 900,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    // This fixture pins the fileless warning and the newer segment collapsing; tail protection has its own tests.
    cfg.collapse_protect_recent_segments = 0;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=4 {
        assert_eq!(
            send(&mut session, &cfg, &format!("fileless question {round}")),
            SendOutcome::Dispatched
        );
        let _ = wait_turn_end(&mut session);
    }
    let segments_path = logger.session_dir().join("segments");
    std::fs::write(&segments_path, b"block segment directory").unwrap();
    assert_eq!(
        send(&mut session, &cfg, "fileless question 5"),
        SendOutcome::Dispatched
    );
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((1, 5, Some("Fileless boundary. Next.".to_string())))
    );
    assert!(segments_path.is_file(), "first segment write failed");
    std::fs::remove_file(&segments_path).unwrap();

    for round in 6..=11 {
        assert_eq!(
            send(&mut session, &cfg, &format!("fileless question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 10 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((6, 10, Some("Second boundary. Next.".to_string())))
            );
        }
    }
    assert!(segments_path.is_dir(), "second segment file landed");

    let mut all_warnings = Vec::new();
    for round in 12..=13 {
        assert_eq!(
            send(&mut session, &cfg, &format!("fileless question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 12 {
            let collapses = collapses_of(&outcomes);
            assert_eq!(
                collapses.iter().map(|(first, last, _)| (*first, *last)).collect::<Vec<_>>(),
                vec![(6, 10)],
                "fileless segment 1 is skipped; segment 2 collapses"
            );
        }
        for notice in notices_of(&outcomes) {
            if notice.contains("could not be written") {
                all_warnings.push(notice);
            }
        }
    }
    assert_eq!(all_warnings.len(), 1, "{all_warnings:?}");
    assert!(
        all_warnings[0].contains("rounds 1–5")
            && all_warnings[0].contains("kept in full")
            && all_warnings[0].contains("could not be written"),
        "{all_warnings:?}"
    );

    let bodies = lock_unpoisoned(&stub.bodies);
    let request12 = String::from_utf8_lossy(&bodies[11]);
    assert!(
        request12.contains("fileless-body-UNIQUE"),
        "file-less segment remains in full"
    );
    assert!(
        !request12.contains("[rounds 1–5 · saved at"),
        "file-less segment has no collapsed index entry"
    );
    assert!(
        request12.contains("[rounds 6–10 · saved at"),
        "newer file-backed segment collapses"
    );
    let request13 = String::from_utf8_lossy(&bodies[12]);
    assert!(request13.contains("fileless-body-UNIQUE"));
    assert!(request13.contains("[rounds 6–10 · saved at"));
    drop(bodies);

    let collapsed_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert_eq!(collapsed_events.len(), 1, "{collapsed_events:?}");
    assert_eq!(collapsed_events[0]["segment"], 2);
    assert_eq!(collapsed_events[0]["first_round"], 6);
    assert_eq!(collapsed_events[0]["last_round"], 10);
}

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

fn large_reply_usage(prefix: &str, prompt_tokens: u64) -> String {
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

fn send_maybe_cap(session: &mut Session, cfg: &AiConfig, question: &str) {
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


#[cfg(unix)]
fn set_directory_modified(path: &std::path::Path, time: SystemTime) {
    let file = std::fs::File::open(path).unwrap();
    file.set_modified(time).unwrap();
}

#[cfg(windows)]
fn set_directory_modified(path: &std::path::Path, time: SystemTime) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, SetFileTime, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, OPEN_EXISTING,
    };
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_WRITE_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(handle, INVALID_HANDLE_VALUE, "open directory for mtime");
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let ticks = seconds.saturating_add(11_644_473_600).saturating_mul(10_000_000);
    let filetime = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let ok = unsafe { SetFileTime(handle, std::ptr::null(), std::ptr::null(), &filetime) };
    assert_ne!(ok, 0, "SetFileTime failed");
    unsafe {
        CloseHandle(handle);
    }
}

#[test]
fn profile_settings_change_activation_percent_and_interval_cadence() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    // Lower activation percent: 6% (60/1000) activates at 5% but not at
    // the default 7%; round 2 is therefore armed and closes rounds 1-2.
    let tmp = TempDir::new("knob-activation");
    let stub = start_stub(vec![
        reply_one_usage("answer one", 60),
        reply_one_usage("early checkpoint\ncheckpoint\nEarlier activation. Next.", 10),
    ]);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.checkpoint_activation_percent = 5;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    assert_eq!(send(&mut session, &cfg, "q1"), SendOutcome::Dispatched);
    assert_eq!(checkpoint_of(&wait_turn_end(&mut session)), None);
    assert_eq!(send(&mut session, &cfg, "q2"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((1, 2, Some("Earlier activation. Next.".to_string())))
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 2);
    let first: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    let second: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
    assert_eq!(note_count(&first), 0);
    assert_eq!(note_count(&second), 1);
    drop(bodies);

    // Different interval: with interval 2, segment 2 closes after rounds 3-4
    // instead of waiting for the fifth round after the first close.
    let tmp = TempDir::new("knob-interval");
    let stub = start_stub(vec![
        reply_one_usage("answer one", 70),
        reply_one_usage("first\ncheckpoint\nFirst interval segment. Next.", 10),
        reply_one_usage("answer three", 10),
        reply_one_usage("second\ncheckpoint\nSecond interval segment. Next.", 10),
    ]);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.checkpoint_interval_rounds = 2;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    let mut checkpoints = Vec::new();
    for round in 1..=4 {
        assert_eq!(send(&mut session, &cfg, &format!("interval q{round}")), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if let Some(cp) = checkpoint_of(&outcomes) {
            checkpoints.push(cp);
        }
    }
    assert_eq!(
        checkpoints,
        vec![
            (1, 2, Some("First interval segment. Next.".to_string())),
            (3, 4, Some("Second interval segment. Next.".to_string())),
        ]
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 4);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(
            note_count(&request),
            usize::from(index == 1 || index == 3),
            "request {}",
            index + 1
        );
    }
}

#[test]
fn profile_settings_move_collapse_trigger_and_target_stop() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("knob-collapse");
    let mut script = Vec::new();
    for round in 1..=11 {
        let reply = match round {
            5 => format!(
                "segment-one-KNOB {} boundary one\ncheckpoint\nKnob segment one. Next.",
                "a".repeat(1200)
            ),
            10 => format!(
                "segment-two-KNOB {} boundary two\ncheckpoint\nKnob segment two. Next.",
                "b".repeat(1200)
            ),
            11 => format!("current-KNOB {}", "c".repeat(1200)),
            _ => format!("answer-{round}-{}", "d".repeat(1200)),
        };
        let usage = match round {
            4 => 70,
            10 => 300,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.collapse_trigger_percent = 20;
    cfg.collapse_target_percent = 10;
    // This fixture pins custom trigger/target across both closed segments.
    cfg.collapse_protect_recent_segments = 0;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    let mut round11_collapses = Vec::new();
    for round in 1..=11 {
        assert_eq!(
            send(&mut session, &cfg, &format!("knob collapse q{round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 11 {
            round11_collapses = collapses_of(&outcomes);
        }
    }
    // 300/1000 is 30%: below the default 50% trigger but at/above the
    // configured 20% trigger; at target 10% both closed segments collapse.
    assert_eq!(
        round11_collapses
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(1, 5), (6, 10)]
    );
    let collapsed_events: Vec<serde_json::Value> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert_eq!(collapsed_events.len(), 2, "{collapsed_events:?}");
    let bodies = lock_unpoisoned(&stub.bodies);
    let body10_len = bodies[9].len() as u128;
    let first_removed = collapsed_events[0]["removed_bytes"].as_u64().unwrap() as u128;
    let after_first = body10_len.saturating_sub(first_removed);
    // After collapsing one segment the estimate is still above the
    // configured 10% target, while it would already be below default 40%.
    assert!(300u128 * after_first * 100 > 1000u128 * 10 * body10_len);
    assert!(300u128 * after_first * 100 <= 1000u128 * 40 * body10_len);
}

#[test]
fn segment_retention_days_sweeps_old_segments_keeps_logs_recent_and_live() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("retention-days");
    let root = tmp.0.join("sessions");
    std::fs::create_dir_all(&root).unwrap();
    let old_dir = root.join("20260101-010101-oldoldoldoldoldold");
    let recent_dir = root.join("20260101-020202-recentrecentrecent");
    let live_id = "0123456789abcdef";
    let live_dir = root.join(format!("20260101-030303-{live_id}"));
    for (dir, file) in [
        (&old_dir, "old.md"),
        (&recent_dir, "recent.md"),
        (&live_dir, "live.md"),
    ] {
        std::fs::create_dir_all(dir.join("segments")).unwrap();
        std::fs::write(dir.join("segments").join(file), b"segment body").unwrap();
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
    assert!(!old_dir.join("segments").join("old.md").exists());
    assert!(old_dir.join("events.jsonl").exists());
    assert!(old_dir.join("payloads").join("payload.bin").exists());
    assert!(recent_dir.join("segments").join("recent.md").exists());
    assert!(live_dir.join("segments").join("live.md").exists());

    // keep: an old session directory is left untouched.
    let keep_dir = root.join("20260101-040404-keepkeepkeepkeep");
    std::fs::create_dir_all(keep_dir.join("segments")).unwrap();
    std::fs::write(keep_dir.join("segments").join("keep.md"), b"keep").unwrap();
    std::fs::write(keep_dir.join("events.jsonl"), b"{}\n").unwrap();
    set_directory_modified(&keep_dir, old_time);
    let mut keep_cfg = cfg.clone();
    keep_cfg.segment_retention = SegmentRetention::Keep;
    let mut keep_session = Session::new();
    keep_session.set_config(keep_cfg);
    drop(keep_session);
    assert!(keep_dir.join("segments").join("keep.md").exists());
}

fn live_session_for_set_config(mut session: Session, cfg: &AiConfig) {
    session.set_config(cfg.clone());
}

#[test]
fn segment_retention_with_session_deletes_only_after_drop_and_keep_never_deletes() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("retention-with-session");
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut cfg = config(&tmp, "http://127.0.0.1:1/v1");
    cfg.segment_retention = SegmentRetention::WithSession;
    let mut session = Session::new();
    session.set_config(cfg);
    session.attach_logger(logger.clone()).unwrap();
    let segments = logger.session_dir().join("segments");
    std::fs::create_dir_all(&segments).unwrap();
    let segment_file = segments.join("live.md");
    std::fs::write(&segment_file, b"segment").unwrap();
    assert!(segment_file.exists(), "live session keeps its segment files");
    drop(session);
    assert!(!segment_file.exists(), "with-session removes after session end");
    assert!(logger.session_dir().join("events.jsonl").exists());

    let tmp = TempDir::new("retention-keep-drop");
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let cfg = config(&tmp, "http://127.0.0.1:1/v1");
    let mut session = Session::new();
    session.set_config(cfg);
    session.attach_logger(logger.clone()).unwrap();
    let segments = logger.session_dir().join("segments");
    std::fs::create_dir_all(&segments).unwrap();
    let segment_file = segments.join("kept.md");
    std::fs::write(&segment_file, b"segment").unwrap();
    drop(session);
    assert!(segment_file.exists(), "keep never removes segment files");
}

#[test]
fn changed_config_mid_session_governs_the_next_turn_cadence() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("knob-switch");
    let mut script = Vec::new();
    for round in 1..=7 {
        let reply = match round {
            5 => "first profile\ncheckpoint\nFirst profile segment. Next.".to_string(),
            7 => "second profile\ncheckpoint\nSecond profile segment. Next.".to_string(),
            _ => format!("answer {round}"),
        };
        script.push(reply_one_usage(&reply, if round == 4 { 70 } else { 10 }));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.checkpoint_interval_rounds = 5;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=5 {
        assert_eq!(send(&mut session, &cfg, &format!("switch q{round}")), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if round == 5 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((1, 5, Some("First profile segment. Next.".to_string())))
            );
        }
    }
    // A mid-session profile switch installs a new resolved config; the
    // next turn uses its interval (2) instead of the previous 5.
    let mut switched = cfg.clone();
    switched.checkpoint_interval_rounds = 2;
    switched.profile_name = "switched".to_string();
    session.set_config(switched.clone());
    assert_eq!(send(&mut session, &switched, "switch q6"), SendOutcome::Dispatched);
    assert_eq!(checkpoint_of(&wait_turn_end(&mut session)), None);
    assert_eq!(send(&mut session, &switched, "switch q7"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((6, 7, Some("Second profile segment. Next.".to_string())))
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 7);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(
            note_count(&request),
            usize::from(index == 4 || index == 6),
            "request {}",
            index + 1
        );
    }
}

#[test]
fn context_management_off_is_silent_across_activation_and_collapse_pressure() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("mode-off-silent");
    let mut script = Vec::new();
    for round in 1..=14 {
        let reply = match round {
            5 => "off boundary one\ncheckpoint\nThis marker must be ignored. Next.".to_string(),
            10 => "off boundary two\ncheckpoint\nThis marker must be ignored too.".to_string(),
            _ => format!("off answer {round}"),
        };
        let usage = match round {
            4 => 70,
            11 => 900,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.context_management = ContextManagement::Off;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=14 {
        assert_eq!(
            send(&mut session, &cfg, &format!("off question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
        assert!(collapses_of(&outcomes).is_empty(), "round {round}");
        assert!(!outcomes.iter().any(|outcome| matches!(
            outcome,
            Outcome::Checkpoint { .. } | Outcome::Collapse { .. }
        )));
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_no_checkpoint_activity(&logger, &bodies, 14);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(note_count(&request), 0, "request {}", index + 1);
    }
    let final_text = outbound_text(&bodies[13]);
    assert!(final_text.contains("off question 1"));
    assert!(final_text.contains("off question 14"));
    assert!(!final_text.contains("[rounds "));
    drop(bodies);
    let rows = events(&logger);
    assert!(
        rows.iter().all(|row| !matches!(
            row["kind"].as_str(),
            Some("checkpoint" | "collapsed" | "context_recovery")
        )),
        "{rows:?}"
    );
    assert_eq!(session.history().len(), 28);
}

#[test]
fn context_management_off_length_rejection_has_no_retry_and_later_ask_works() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("mode-off-recovery");
    let stub = start_stub(vec![
        openai_length_reply(),
        reply_one_usage("later answer after off error", 10),
    ]);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.context_management = ContextManagement::Off;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    assert_eq!(send(&mut session, &cfg, "off long question"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(!outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted { .. }
    )));
    let notices = notices_of(&outcomes);
    assert!(
        notices
            .iter()
            .any(|text| text.contains("error —") && text.contains("context_length_exceeded")),
        "{notices:?}"
    );
    assert!(
        notices
            .iter()
            .all(|text| !text.contains("rejected the request as too long")
                && !text.contains("compacted")
                && !text.contains("retried")),
        "{notices:?}"
    );
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1, "no retry while off");
    assert!(collapses_of(&outcomes).is_empty());
    assert_eq!(checkpoint_of(&outcomes), None);
    let rows = events(&logger);
    assert!(
        rows.iter().all(|row| !matches!(
            row["kind"].as_str(),
            Some("context_recovery" | "collapsed" | "checkpoint")
        )),
        "{rows:?}"
    );
    assert!(!logger.session_dir().join("segments").exists());

    assert_eq!(send(&mut session, &cfg, "later off question"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )), "{outcomes:?}");
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
}

#[test]
fn context_management_off_emergency_ladder_trims_overbound_request_keeping_users() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("mode-off-overflow");
    let script = vec![
        large_reply_usage("OFF-BIG-ASSISTANT-1:", 10),
        large_reply_usage("OFF-BIG-ASSISTANT-2:", 10),
        reply_one_usage("off overflow answer three", 10),
    ];
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.context_management = ContextManagement::Off;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    let huge = format!("Q-OFF-BIG-MARKER{}", "q".repeat(7 * 1024 * 1024 + 512 * 1024));
    let mut all_notices = Vec::new();
    for round in 1..=3 {
        let question = if round == 1 {
            huge.clone()
        } else {
            format!("off overflow q{round}")
        };
        send_maybe_cap(&mut session, &cfg, &question);
        let outcomes = wait_turn_end(&mut session);
        assert!(
            outcomes.iter().any(|outcome| matches!(
                outcome,
                Outcome::AnswerCompleted {
                    disposition: AnswerDisposition::Final,
                    ..
                }
            )),
            "round {round} answered: {outcomes:?}"
        );
        assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
        assert!(collapses_of(&outcomes).is_empty(), "round {round}");
        all_notices.extend(notices_of(&outcomes));
    }
    assert!(
        all_notices
            .iter()
            .any(|text| text.contains("context trimmed") && text.contains("dropped ")),
        "emergency ladder trimmed the overbound request: {all_notices:?}"
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_no_checkpoint_activity(&logger, &bodies, 3);
    for (index, body) in bodies.iter().enumerate() {
        assert!(
            body.len() <= 8 * 1024 * 1024,
            "request {} exceeds the 8 MiB bound: {}",
            index + 1,
            body.len()
        );
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(note_count(&request), 0, "request {}", index + 1);
    }
    let final_text = outbound_text(&bodies[2]);
    assert!(final_text.contains("Q-OFF-BIG-MARKER"));
    for round in 2..=3 {
        assert!(final_text.contains(&format!("off overflow q{round}")));
    }
    drop(bodies);
    assert_eq!(session.history().len(), 6);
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
fn context_management_flip_on_off_on_preserves_state_and_resumes_collapse_and_checkpoints() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("mode-flip");
    let mut script = Vec::new();
    for round in 1..=5 {
        let reply = if round == 5 {
            "on-boundary-UNIQUE\ncheckpoint\nFirst on segment. Next.".to_string()
        } else {
            format!("on answer {round}")
        };
        let usage = if round == 4 { 70 } else { 10 };
        script.push(reply_one_usage(&reply, usage));
    }
    for round in 6..=8 {
        script.push(reply_one_usage(
            &format!("off-answer-{round}-UNIQUE\ncheckpoint\nOff ignored. Next."),
            900,
        ));
    }
    for resume in 1..=5 {
        let reply = if resume == 5 {
            "resumed-boundary-UNIQUE\ncheckpoint\nSecond on segment. Next.".to_string()
        } else {
            format!("resumed answer {resume}")
        };
        script.push(reply_one_usage(&reply, 10));
    }
    let stub = start_stub(script);
    let mut on_cfg = config(&tmp, &stub.base_url);
    on_cfg.context_window = Some(1000);
    // This fixture pins state resume with the single closed segment collapsing.
    on_cfg.collapse_protect_recent_segments = 0;
    on_cfg.context_management = ContextManagement::Checkpoint;
    let mut off_cfg = on_cfg.clone();
    off_cfg.context_management = ContextManagement::Off;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(on_cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=5 {
        assert_eq!(
            send(&mut session, &on_cfg, &format!("on question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 5 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((1, 5, Some("First on segment. Next.".to_string())))
            );
        } else {
            assert_eq!(checkpoint_of(&outcomes), None, "on round {round}");
        }
    }
    let segments_dir = logger.session_dir().join("segments");
    let first_files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(first_files.len(), 1, "{first_files:?}");
    let first_path = first_files[0].clone();
    let first_header = std::fs::read_to_string(&first_path)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_string();
    let count_kinds = |logger: &AiLogger| {
        let rows = events(logger);
        let count = |kind: &str| rows.iter().filter(|row| row["kind"] == kind).count();
        (count("checkpoint"), count("collapsed"), count("context_recovery"))
    };
    assert_eq!(count_kinds(&logger), (1, 0, 0));

    // Flip off: pressure crosses activation/collapse thresholds but the mode
    // is silent, does not collapse the earlier segment, and preserves state.
    session.set_config(off_cfg.clone());
    for off_round in 1..=3 {
        assert_eq!(
            send(&mut session, &off_cfg, &format!("off question {off_round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None, "off round {off_round}");
        assert!(collapses_of(&outcomes).is_empty(), "off round {off_round}");
        assert!(!outcomes.iter().any(|outcome| matches!(
            outcome,
            Outcome::Checkpoint { .. } | Outcome::Collapse { .. }
        )));
    }
    let off_files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(off_files, first_files, "off writes no new segment files");
    assert_eq!(count_kinds(&logger), (1, 0, 0), "off records no CM events");
    {
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(bodies.len(), 8);
        for (offset, body) in bodies[5..8].iter().enumerate() {
            let request: serde_json::Value = serde_json::from_slice(body).unwrap();
            assert_eq!(note_count(&request), 0, "off request {}", offset + 1);
            let text = outbound_text(body);
            assert!(text.contains("on-boundary-UNIQUE"), "closed segment stays intact");
            assert!(!text.contains(&first_header), "off does not collapse segment one");
            assert!(!text.contains("[rounds "));
        }
    }

    // Flip back on: the first resumed request collapses the still-eligible
    // earlier segment and the cadence resumes for rounds 6-10.
    session.set_config(on_cfg.clone());
    let mut resumed_collapses = None;
    for resume in 1..=5 {
        assert_eq!(
            send(&mut session, &on_cfg, &format!("resume question {resume}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if resume == 1 {
            let collapses = collapses_of(&outcomes);
            assert_eq!(
                collapses
                    .iter()
                    .map(|(first, last, path)| (*first, *last, path.clone()))
                    .collect::<Vec<_>>(),
                vec![(1, 5, first_path.clone())],
                "earlier segment remains collapsible after off"
            );
            resumed_collapses = Some(collapses);
        } else {
            assert!(collapses_of(&outcomes).is_empty(), "resume round {resume}");
        }
        if resume == 5 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((6, 10, Some("Second on segment. Next.".to_string())))
            );
        } else {
            assert_eq!(checkpoint_of(&outcomes), None, "resume round {resume}");
        }
    }
    assert!(resumed_collapses.is_some());
    assert_eq!(count_kinds(&logger), (2, 1, 0));
    let final_files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(final_files.len(), 2, "{final_files:?}");

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 13);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        let expected_note = index == 4 || index == 12;
        assert_eq!(
            note_count(&request),
            usize::from(expected_note),
            "request {} note",
            index + 1
        );
    }
    let resume_one_text = outbound_text(&bodies[8]);
    assert!(resume_one_text.contains(&first_header));
    assert!(!resume_one_text.contains("on-boundary-UNIQUE"));
    let final_text = outbound_text(&bodies[12]);
    assert!(final_text.contains(&first_header));
    assert!(!final_text.contains("on-boundary-UNIQUE"));
    assert_eq!(session.history().len(), 26);
}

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
            "<tool_result_sum call=\"call_3\">One parser test failed.</tool_result_sum>\nDone.",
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
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_3"])]);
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
    assert!(raw_assistant.contains("<tool_result_sum call=\"call_3\">One parser test failed.</tool_result_sum>"));
    let raw_payload = std::fs::read_to_string(
        logger.session_dir().join("payloads").join("t1-r2-response.json"),
    )
    .unwrap();
    assert!(
        raw_payload.contains("<tool_result_sum call=\\\"call_3\\\">One parser test failed.</tool_result_sum>"),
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
        assert_eq!(previous["content"], trim_note_for(&["call_both"]));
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
fn tool_result_trim_ranges_keep_exact_numbered_lines_and_omit_rest() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-ranges");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_r", r#"{"command":"echo ranged"}"#)],
            "",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"call_r\" keep=\"2-4\">Summary lines.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, _logger, _mock, mut session) =
        start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
    assert_eq!(send(&mut session, &cfg, "run ranged"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let trims = trim_outcomes_of(&outcomes);
    assert_eq!(trims.len(), 1, "{outcomes:?}");
    let saved = trims[0].1.clone();
    let canonical = canonical_tool_output(&session);
    let lines: Vec<&str> = canonical.lines().collect();
    assert_eq!(lines.len(), 101);
    let width = lines.len().to_string().len();
    assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    let tool = &tool_messages(&bodies[2])[0];
    let expected = format!(
        "[tool result: call_r]\nSummary lines.\n{:>width$}| {}\n{:>width$}| {}\n{:>width$}| {}\nOther lines omitted. Full output: {}",
        2, lines[1], 3, lines[2], 4, lines[3], saved.display(), width = width
    );
    assert_eq!(tool, &expected);
    assert!(!tool.contains("line 010 exact payload"));
    assert!(saved.is_file());
}

#[test]
fn tool_result_trim_ranges_covering_every_line_omit_other_lines_omitted() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("trim-ranges-all");
    let output = numbered_trim_output(100);
    let script = vec![
        tool_reply(
            &[native_call(0, "call_all", r#"{"command":"echo all lines"}"#)],
            "",
            (10, 2),
        ),
        reply_one_usage(
            "<tool_result_sum call=\"call_all\" keep=\"1-101\">All lines kept.</tool_result_sum>\nDone.",
            10,
        ),
        reply_one_usage("later answer", 10),
    ];
    let (cfg, stub, _logger, _mock, mut session) =
        start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
    assert_eq!(send(&mut session, &cfg, "run all lines"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let trims = trim_outcomes_of(&outcomes);
    assert_eq!(trims.len(), 1, "{outcomes:?}");
    let saved = trims[0].1.clone();
    assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let bodies = lock_unpoisoned(&stub.bodies);
    let tool = &tool_messages(&bodies[2])[0];
    assert!(tool.starts_with("[tool result: call_all]\nAll lines kept.\n  1| "), "{tool}");
    assert!(tool.contains("\n101| line 100 exact payload"));
    assert!(!tool.contains("Other lines omitted."), "{tool}");
    assert!(tool.ends_with(&format!("Full output: {}", saved.display())), "{tool}");
}

#[test]
fn tool_result_trim_keep_all_tagged_and_standalone_project_unmodified_never_renoted() {
    for (tag, response) in [
        (
            "tagged",
            "<tool_result_sum call=\"call_k\" keep=\"all\">All lines needed.</tool_result_sum>\nDone.",
        ),
        ("standalone", "  KEEP ALL  \nDone."),
    ] {
        let _guard = lock_unpoisoned(&ENV_LOCK);
        let tmp = TempDir::new(&format!("trim-keepall-{tag}"));
        let output = numbered_trim_output(100);
        let script = vec![
            tool_reply(
                &[native_call(0, "call_k", r#"{"command":"echo keep"}"#)],
                "",
                (10, 2),
            ),
            reply_one_usage(response, 10),
            reply_one_usage("later answer", 10),
            reply_one_usage("again answer", 10),
        ];
        let (cfg, stub, logger, _mock, mut session) =
            start_trim_session(&tmp, script, std::slice::from_ref(&output), |_| {});
        assert_eq!(send(&mut session, &cfg, "run keep all"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert!(trim_outcomes_of(&outcomes).is_empty(), "{tag}: {outcomes:?}");
        assert!(
            !logger.session_dir().join("trimmed-results").exists(),
            "{tag}: keep-all writes no saved file"
        );
        let canonical = canonical_tool_output(&session);
        assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        assert_eq!(send(&mut session, &cfg, "again"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(bodies.len(), 4);
        let first_presentation = &tool_messages(&bodies[1])[0];
        assert!(first_presentation.starts_with("[tool result: call_k]\n"), "{tag}");
        assert_no_in_result_note(first_presentation);
        assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_k"])], "{tag}");
        assert!(trim_notes_of(&bodies[2]).is_empty(), "{tag}");
        assert!(trim_notes_of(&bodies[3]).is_empty(), "{tag}");
        for index in [2usize, 3] {
            let tool = &tool_messages(&bodies[index])[0];
            assert_eq!(tool, &canonical, "{tag} request {} unmodified", index + 1);
            assert!(!tool.contains("[tool result:"), "{tag}");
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
            "{tag}: {assistant_contents:?}"
        );
    }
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
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_m"])]);
    assert!(trim_notes_of(&bodies[2]).is_empty());
    let tool = &tool_messages(&bodies[2])[0];
    assert_eq!(tool, &canonical);
    assert!(!tool.contains("[tool result:"));
    assert_no_in_result_note(tool);
    assert!(!logger.session_dir().join("trimmed-results").exists());
}

#[test]
fn tool_result_trim_invalid_ranges_decline_only_that_call_and_sibling_resolves() {
    for invalid_keep in ["999", "4-2", "2-4,3-5"] {
        let _guard = lock_unpoisoned(&ENV_LOCK);
        let tmp = TempDir::new("trim-invalid-sibling");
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
                &format!(
                    "<tool_result_sum call=\"call_bad\" keep=\"{invalid_keep}\">Bad summary.</tool_result_sum>\n<tool_result_sum call=\"call_good\" keep=\"2-3\">Good summary.</tool_result_sum>\nDone."
                ),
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
        let trims = trim_outcomes_of(&outcomes);
        assert_eq!(trims.len(), 1, "{invalid_keep}: {outcomes:?}");
        assert_eq!(trims[0].0, "call_good");
        assert_eq!(send(&mut session, &cfg, "continue"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(
            trim_notes_of(&bodies[1]),
            vec![trim_note_for(&["call_bad", "call_good"])],
            "{invalid_keep}"
        );
        assert!(trim_notes_of(&bodies[2]).is_empty(), "{invalid_keep}");
        let first_presentations = tool_messages(&bodies[1]);
        assert_eq!(first_presentations.len(), 2);
        for tool in &first_presentations {
            assert!(tool.starts_with("[tool result: "), "{invalid_keep}: {tool}");
            assert_no_in_result_note(tool);
        }
        let tools = tool_messages(&bodies[2]);
        assert_eq!(tools.len(), 2);
        assert!(tools[0].contains("line 001 exact payload"), "{invalid_keep}: {}", tools[0]);
        assert!(!tools[0].contains("[tool result: call_bad]"), "{invalid_keep}");
        assert!(tools[1].starts_with("[tool result: call_good]\nGood summary."), "{invalid_keep}: {}", tools[1]);
        let files: Vec<_> = std::fs::read_dir(logger.session_dir().join("trimmed-results"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(files.len(), 1, "{invalid_keep}");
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
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_f"])]);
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
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_fg"])]);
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
        assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_pt"])]);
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
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_ca"])]);
    assert_eq!(trim_notes_of(&bodies[2]), vec![trim_note_for(&["call_ca"])]);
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
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_lr"])]);
    assert_eq!(trim_notes_of(&bodies[2]), vec![trim_note_for(&["call_lr"])]);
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
    assert_eq!(trim_notes_of(&bodies[2]), vec![trim_note_for(&["call_st"])]);
    let renoted = &tool_messages(&bodies[3])[0];
    assert!(renoted.starts_with("[tool result: call_st]\n"), "{renoted}");
    assert!(renoted.contains("line 100 exact payload"), "{renoted}");
    assert_no_in_result_note(renoted);
    assert_eq!(trim_notes_of(&bodies[3]), vec![trim_note_for(&["call_st"])]);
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
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_cm"])]);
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
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_th"])]);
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
    assert_eq!(trim_notes_of(&bodies[1]), vec![trim_note_for(&["call_sibling"])]);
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
            vec![trim_note_for(&["call_n"])],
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

#[test]
fn with_session_retention_keeps_files_when_state_was_saved_and_cleans_unsaved() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("state-retention-with-session");
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut cfg = config(&tmp, "http://127.0.0.1:1/v1");
    cfg.segment_retention = SegmentRetention::WithSession;
    let mut session = Session::new();
    session.set_config(cfg);
    session.attach_logger(logger.clone()).unwrap();
    session.enable_state_persistence();
    let base = logger.session_dir().to_path_buf();
    let files = [
        base.join("segments").join("kept.md"),
        base.join("trimmed-results").join("kept.txt"),
        base.join("artifacts").join("kept.txt"),
    ];
    for file in &files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"retained").unwrap();
    }
    session.save_state().unwrap();
    assert!(base.join("state.json").is_file());
    assert!(base.join("meta.json").is_file());
    drop(session);
    for file in &files {
        assert!(file.is_file(), "saved session retains {}", file.display());
    }
    assert!(base.join("state.json").is_file());
    assert!(base.join("events.jsonl").is_file());

    let tmp2 = TempDir::new("state-retention-unsaved");
    let logger2 = AiLogger::create(&tmp2.0.join("logs")).unwrap();
    let mut cfg2 = config(&tmp2, "http://127.0.0.1:1/v1");
    cfg2.segment_retention = SegmentRetention::WithSession;
    let mut unsaved = Session::new();
    unsaved.set_config(cfg2);
    unsaved.attach_logger(logger2.clone()).unwrap();
    let base2 = logger2.session_dir().to_path_buf();
    let unsaved_files = [
        base2.join("segments").join("drop.md"),
        base2.join("trimmed-results").join("drop.txt"),
        base2.join("artifacts").join("drop.txt"),
    ];
    for file in &unsaved_files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"cleanup").unwrap();
    }
    drop(unsaved);
    for file in &unsaved_files {
        assert!(!file.exists(), "unsaved session cleans {}", file.display());
    }
    assert!(base2.join("events.jsonl").is_file());
}

#[test]
fn session_retention_days_skips_state_dirs_and_sweeps_artifacts_otherwise() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("state-retention-days");
    let root = tmp.0.join("sessions");
    std::fs::create_dir_all(&root).unwrap();
    let resumable = root.join("20260101-010101-resumable0000000");
    let stale = root.join("20260101-020202-stale0000000000");
    for (dir, names) in [
        (&resumable, ["segments/keep.md", "trimmed-results/keep.txt", "artifacts/keep.txt"]),
        (&stale, ["segments/gone.md", "trimmed-results/gone.txt", "artifacts/gone.txt"]),
    ] {
        for name in names {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"content").unwrap();
        }
        std::fs::write(dir.join("events.jsonl"), b"{}\n").unwrap();
    }
    std::fs::write(resumable.join("state.json"), b"{\"schema_version\":1}\n").unwrap();
    let old = SystemTime::now() - Duration::from_secs(10 * 24 * 60 * 60);
    set_directory_modified(&resumable, old);
    set_directory_modified(&stale, old);

    let mut cfg = config(&tmp, "http://127.0.0.1:1/v1");
    cfg.log_dir = Some(root.display().to_string());
    cfg.segment_retention = SegmentRetention::Days(7);
    let mut session = Session::new();
    session.set_config(cfg);
    drop(session);

    for name in ["segments/keep.md", "trimmed-results/keep.txt", "artifacts/keep.txt", "state.json"] {
        assert!(resumable.join(name).is_file(), "resumable keeps {name}");
    }
    for name in ["segments/gone.md", "trimmed-results/gone.txt", "artifacts/gone.txt"] {
        assert!(!stale.join(name).exists(), "stale without state sweeps {name}");
    }
    assert!(stale.join("events.jsonl").is_file());
    assert!(stale.is_dir(), "days sweep never removes whole session directories");
}

#[test]
fn resumed_session_continues_rounds_cadence_collapse_and_same_state_dir() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("resume-continuation");
    let script = vec![
        reply_one_usage("a1", 10),
        reply_one_usage("a2", 70),
        reply_one_usage("a3\ncheckpoint\nseg one", 10),
        reply_one_usage("a4", 10),
        reply_one_usage("a5\ncheckpoint\nseg two", 10),
        reply_one_usage("a6", 600),
        reply_one_usage("a7\ncheckpoint\nseg three", 10),
        reply_one_usage("a8", 10),
        reply_one_usage("a9\ncheckpoint\nseg four", 10),
    ];
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.checkpoint_interval_rounds = 2;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    session.enable_state_persistence();
    let dir = logger.session_dir().to_path_buf();

    for round in 1..=7 {
        assert_eq!(
            send(&mut session, &cfg, &format!("question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 7 {
            let collapses = collapses_of(&outcomes);
            assert_eq!(collapses.len(), 1, "round 7 collapses segment 1: {outcomes:?}");
            assert_eq!((collapses[0].0, collapses[0].1), (1, 3));
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((6, 7, Some("seg three".to_string())))
            );
        }
    }
    let created = gev_ai::session::state::read_state(&dir).unwrap().created;
    let state_before = gev_ai::session::state::read_state(&dir).unwrap();
    assert_eq!(state_before.turns, 7);
    assert_eq!(state_before.rounds, 7);
    assert_eq!(state_before.segment_tracker.next_round, 8);
    assert_eq!(state_before.segment_tracker.segment_start_round, 8);
    assert!(state_before.segment_tracker.collapsed.contains(&1));
    assert_eq!(state_before.segment_tracker.closed.len(), 3);
    drop(session);
    let state_before = gev_ai::session::state::read_state(&dir).unwrap();
    assert_eq!(state_before.created, created);
    let segment_files_before = std::fs::read_dir(dir.join("segments")).unwrap().count();

    let mut resumed = Session::resume(&dir).unwrap();
    assert!(resumed.logger().is_none());
    assert!(resumed.config().is_none());
    assert!(resumed.state_persistence_enabled());
    assert_eq!(resumed.id(), state_before.session_id);
    resumed.set_config(cfg.clone());

    assert_eq!(
        send(&mut resumed, &cfg, "question 8"),
        SendOutcome::Dispatched
    );
    let outcomes8 = wait_turn_end(&mut resumed);
    assert_eq!(checkpoint_of(&outcomes8), None);
    assert_eq!(
        send(&mut resumed, &cfg, "question 9"),
        SendOutcome::Dispatched
    );
    let outcomes9 = wait_turn_end(&mut resumed);
    assert_eq!(
        checkpoint_of(&outcomes9),
        Some((8, 9, Some("seg four".to_string())))
    );

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 9);
    let body8 = outbound_text(&bodies[7]);
    let body9 = outbound_text(&bodies[8]);
    assert!(
        body8.contains("[rounds 1–3") && body8.contains("seg one"),
        "collapsed segment 1 index entry persists after resume: {body8}"
    );
    assert!(
        !body8.contains(SOLICITATION_NOTE),
        "no re-activation checkpoint note on resumed round 8: {body8}"
    );
    assert!(
        body9.contains(SOLICITATION_NOTE),
        "checkpoint cadence continues on resumed round 9: {body9}"
    );

    let after = gev_ai::session::state::read_state(&dir).unwrap();
    assert_eq!(after.created, created);
    assert_eq!(after.turns, 9);
    assert_eq!(after.rounds, 9);
    assert_eq!(after.segment_tracker.next_round, 10);
    assert_eq!(after.segment_tracker.closed.len(), 4);
    assert_eq!(after.segment_tracker.closed[3].first_round, 8);
    assert_eq!(after.segment_tracker.closed[3].last_round, 9);
    assert!(after.segment_tracker.collapsed.contains(&1));
    assert_eq!(after.last_answer.as_deref(), Some("a9\ncheckpoint\nseg four"));
    let meta = gev_ai::session::state::read_meta(&dir).unwrap();
    assert_eq!(meta.created, created);
    assert_eq!(meta.turns, 9);
    assert_eq!(meta.rounds, 9);
    let segment_files_after = std::fs::read_dir(dir.join("segments")).unwrap().count();
    assert_eq!(segment_files_after, segment_files_before + 1);
}

#[test]
fn failed_turn_preserves_previous_display_data_in_saved_state() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("resume-failed-turn");
    let stub = start_stub(vec![
        reply_one_usage("completed answer", 10),
        error_reply(500, "provider exploded"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.segment_retention = SegmentRetention::Keep;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    session.enable_state_persistence();
    let dir = logger.session_dir().to_path_buf();

    assert_eq!(
        send(&mut session, &cfg, "first question"),
        SendOutcome::Dispatched
    );
    let _ = wait_turn_end(&mut session);
    let first = gev_ai::session::state::read_state(&dir).unwrap();
    assert_eq!(first.last_answer.as_deref(), Some("completed answer"));
    let summary = first
        .last_turn_summary
        .clone()
        .expect("first completed turn summary saved");
    assert_eq!(summary.requests, 1);
    assert_eq!(first.turns, 1);

    assert_eq!(
        send(&mut session, &cfg, "second question"),
        SendOutcome::Dispatched
    );
    let outcomes = wait_turn_end(&mut session);
    assert!(
        outcomes
            .iter()
            .any(|outcome| matches!(outcome, Outcome::Notice(text) if text.contains("error —"))),
        "failed turn surfaces an error notice: {outcomes:?}"
    );
    let after = gev_ai::session::state::read_state(&dir).unwrap();
    assert_eq!(after.turns, 2);
    assert_eq!(after.history.len(), 3);
    assert_eq!(after.last_answer.as_deref(), Some("completed answer"));
    assert_eq!(after.last_turn_summary, Some(summary));
}
