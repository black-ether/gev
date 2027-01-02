//! Embedded-recorder bootstrap tests, split out of the original monolithic shell test file:
//! these are the only tests that call the process-global
//! `bootstrap_embedded_logger`, whose writer must be the process's
//! sole embedded recording and must signal readiness within a
//! fixed budget. In the shared binary, parallel load from dozens of
//! unrelated tests could starve that start (the Windows CI failure
//! this split answers). In this binary the five tests serialise on
//! `EMBEDDED_BOOTSTRAP_TEST_LOCK` as before, with no unrelated load.
//! Harness items are the subset of the `se1_shell_*` helpers these tests
//! use, moved verbatim.


use gev_ai::ailog::{AiLogger, TargetInfo};

use gev_ai::client::{AiConfig, AiProviders, Capabilities, ChatMessage};

use gev_ai::context::{system_content, HostPromptKind};

use gev_ai::exec::mock::MockExecutor;

use gev_ai::exec::{
    resolve_lexical_path, write_execution_end, write_execution_start, CaptureStatus, CleanupStatus,
    ExecControl, ExecDialect, ExecOutcome, ExecResult, ExecScope, ExecutionId, ExecutionSink,
    OutputExcerpt, OutputLimits, OutputSnapshot, PreparedExecRequest,
    ResolvedShell, ShellExecutor,
};

use gev_ai::session::{
    AnswerDisposition, ExecResultSummary, LoggerAttachRefusal, Outcome, Refusal, SendOutcome,
    Session,
};

use std::ffi::OsString;

use std::io::{Read, Write};

use std::net::TcpListener;

use std::path::{Path, PathBuf};

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use std::sync::{Arc, Mutex};

use std::time::{Duration, Instant};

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

static EMBEDDED_BOOTSTRAP_TEST_LOCK: Mutex<()> = Mutex::new(());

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

fn start_stub(script: Vec<String>) -> Stub {
    start_stub_gated(script, None)
}

fn start_stub_gated(
    script: Vec<String>,
    gate: Option<std::sync::mpsc::Receiver<()>>,
) -> Stub {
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
            if serve_request(&mut stream, &seen, &gate, response).is_err() {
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

fn serve_request(
    stream: &mut std::net::TcpStream,
    seen: &Mutex<Vec<Vec<u8>>>,
    gate: &Option<std::sync::mpsc::Receiver<()>>,
    response: String,
) -> std::io::Result<()> {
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
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse().ok())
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
    lock_unpoisoned(seen).push(buf[body_at..body_at + len].to_vec());
    if let Some(gate) = gate {
        let _ = gate.recv();
    }
    stream.write_all(response.as_bytes())?;
    stream.flush()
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

fn usage_chunk(prompt: u64, completion: u64) -> serde_json::Value {
    serde_json::json!({"choices": [], "usage": {"prompt_tokens": prompt, "completion_tokens": completion}})
}

fn reply(parts: &[&str], usage: (u64, u64)) -> String {
    let mut events: Vec<serde_json::Value> = parts.iter().map(|p| content_delta(p)).collect();
    events.push(usage_chunk(usage.0, usage.1));
    sse_response(&events)
}

fn reply_one(text: &str) -> String {
    reply(&[text], (10, 2))
}

struct TempDir(gev_ai::temp::TestDir);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        TempDir(gev_ai::temp::TestDir::new(&format!("gev-se1-{tag}")))
    }
}

fn load_stub_config(dir: &TempDir, base_url: &str) -> AiConfig {
    let path = dir.0.join("ai.toml");
    std::fs::write(
        &path,
        format!("base_url = \"{base_url}\"\nmodel = \"stub/model\"\napi_key_env = \"\"\n"),
    )
    .unwrap();
    let cfg = AiProviders::load_from(&path).resolve(None, None).unwrap();
    assert_eq!(cfg.base_url, base_url);
    cfg
}

fn config(dir: &TempDir, base_url: &str, shell: bool) -> AiConfig {
    let mut cfg = load_stub_config(dir, base_url);
    cfg.capabilities = Capabilities { shell };
    cfg
}

fn shell_file(dir: &TempDir) -> PathBuf {
    let exe = dir.0.join("shellbin");
    if !exe.exists() {
        std::fs::write(&exe, b"dummy-shell-executable-fixture").unwrap();
    }
    exe
}

fn scope(dir: &TempDir, exe: PathBuf) -> ExecScope {
    let env = vec![
        (OsString::from("PATH"), OsString::from("/usr/bin")),
        (OsString::from("KEEP"), OsString::from("kept-value")),
        (OsString::from("BASH_ENV"), OsString::from("/evil.sh")),
        (OsString::from("ENV"), OsString::from("/evil2.sh")),
        (OsString::from("GEV_AI_LOG_DIR"), OsString::from("/logs")),
        (OsString::from("SECRET_TOKEN"), OsString::from("token-value")),
        (
            OsString::from("OPENROUTER_API_KEY"),
            OsString::from("key-value"),
        ),
    ];
    ExecScope::new(
        dir.0.path().to_path_buf(),
        ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: exe,
        },
        env,
    )
    .with_credential_var("SECRET_TOKEN")
    .with_credential_var("OPENROUTER_API_KEY")
}

fn make_logger(tmp: &TempDir) -> Arc<AiLogger> {
    let base = tmp.0.join("logs");
    let logger = AiLogger::create(&base).expect("logger creates");
    logger.session_start(serde_json::json!({"host": "se1-test"}));
    logger
}

fn shell_session(
    cfg: &AiConfig,
    scope: ExecScope,
    logger: Option<Arc<AiLogger>>,
    executor: Option<Arc<dyn ShellExecutor>>,
) -> Session {
    let mut session = Session::new();
    session.set_config(cfg.clone());
    if let Some(logger) = logger {
        session.attach_logger(logger).expect("idle session accepts logger");
    }
    session.attach_exec_scope(scope).expect("idle session accepts scope");
    if let Some(executor) = executor {
        session.attach_executor(executor).expect("idle session accepts executor");
    }
    session
}

fn pending(session: &Session, cfg: &AiConfig, question: &str) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::system(system_content(cfg))];
    messages.extend(session.history().iter().filter_map(|message| message.as_chat_message()));
    messages.push(ChatMessage::user(question.to_string()));
    messages
}

fn document_target() -> TargetInfo {
    TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
    }
}

fn send(
    session: &mut Session,
    cfg: &AiConfig,
    question: &str,
) -> SendOutcome {
    let messages = pending(session, cfg, question);
    session.send(question, messages, &document_target())
}

fn shell_json(command: &str, cwd: Option<&str>, timeout_s: Option<u64>) -> String {
    let mut obj = serde_json::Map::new();
    obj.insert("command".into(), serde_json::Value::String(command.to_string()));
    if let Some(cwd) = cwd {
        obj.insert("cwd".into(), serde_json::Value::String(cwd.to_string()));
    }
    if let Some(t) = timeout_s {
        obj.insert("timeout_s".into(), serde_json::Value::from(t));
    }
    let value = serde_json::Value::Object(obj);
    value.to_string()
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
        usage_chunk(usage.0, usage.1),
    ])
}

fn reply_shell(args: &str) -> String {
    tool_reply(&[native_call(0, "call_fixture", args)], "", (10, 2))
}

fn drive_until(
    session: &mut Session,
    mut stop: impl FnMut(&[Outcome]) -> bool,
) -> Vec<Outcome> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut out = Vec::new();
    loop {
        out.extend(session.poll());
        if stop(&out) {
            return out;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting; outcomes so far: {out:?}"
        );
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn wait_turn_end(session: &mut Session) -> Vec<Outcome> {
    drive_until(session, |o| {
        o.iter().any(|o| matches!(o, Outcome::TurnEnded))
    })
}

fn gate_worker(session: &mut Session) -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    session.gate_next_worker(rx);
    tx
}

fn events(logger: &AiLogger) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(logger.session_dir().join("events.jsonl")).unwrap();
    parse_events(&text)
}

fn parse_events(text: &str) -> Vec<serde_json::Value> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn events_of<'a>(
    events: &'a [serde_json::Value],
    kind: &str,
) -> Vec<&'a serde_json::Value> {
    events.iter().filter(|e| e["kind"] == kind).collect()
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_files(&path, out);
            } else {
                out.push(path);
            }
        }
    }
}

fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Close the embedded recording and require `Complete`, waiting for
/// the drain worker to signal completion first. Production `close()`
/// caps its wait at 100 ms by design; observe completion with a
/// generous deadline, then collect the already-completed receipt.
fn close_complete(
    close: gev_ai::ailog::RecordingClose,
    _logger: &AiLogger,
) {
    close.begin_close();
    assert!(
        close.wait_finished(Instant::now() + Duration::from_secs(20)),
        "recording writer did not signal completion"
    );
    let first_error = close.first_error();
    assert_eq!(
        close.close(Instant::now() + Duration::from_secs(2)),
        gev_ai::ailog::RecordingStatus::Complete,
        "first recording error: {first_error:?}"
    );
}

fn observations(session: &Session) -> Vec<&str> {
    session
        .history()
        .iter()
        .filter_map(|message| match message {
            gev_ai::client::Message::ToolResults(results) => Some(results.as_slice()),
            _ => None,
        }).flatten()
        .map(|result| result.bounded_text.as_str())
        .filter(|text| text.starts_with("[gev executed:"))
        .collect()
}

fn all_logger_text(logger: &AiLogger) -> String {
    let mut files = Vec::new();
    collect_files(logger.session_dir(), &mut files);
    let mut out = String::new();
    for path in files {
        if let Ok(bytes) = std::fs::read(&path) {
            out.push_str(&String::from_utf8_lossy(&bytes));
            out.push('\n');
        }
    }
    out
}

#[path = "support/d2_replay.rs"]
mod d2_replay;

#[test]
fn d2_mixed_turn_links_only_the_inserted_message() {
    let _bootstrap_lock = lock_unpoisoned(&EMBEDDED_BOOTSTRAP_TEST_LOCK);
    use gev_ai::ailog::bootstrap_embedded_logger;
    let tmp = TempDir::new("mixed");
    let proposal = shell_json("echo same", None, None);
    let stub = start_stub(vec![
        reply_shell("bad"),
        reply_shell(&proposal),
        reply_shell(&proposal),
        reply_shell("bad again"),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    for _ in 0..2 {
        mock.script_result_with(
            ExecOutcome::Exited(7),
            OutputExcerpt::empty(),
            CleanupStatus::Complete,
            0,
        );
    }
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(mock));
    #[cfg(windows)]
    let base = tmp.0.join("logs");
    #[cfg(unix)]
    let base = tmp.0.canonicalize().unwrap().join("logs");
    let (logger, close) = bootstrap_embedded_logger(&base, session.id(), || {
        Some((vec![], serde_json::json!({"capabilities":{"shell":true}})))
    })
    .unwrap();
    session.attach_logger(logger.clone()).unwrap();
    for _ in 0..6 {
        session.reserve_turn_id();
        session.abandon_turn_reservation();
    }
    let release = gate_worker(&mut session);
    assert_eq!(send(&mut session, &cfg, "q"), SendOutcome::Dispatched);
    drive_until(&mut session, |batch| {
        batch
            .iter()
            .filter(|o| {
                matches!(
                    o,
                    Outcome::AnswerCompleted {
                        disposition: AnswerDisposition::ToolBatch,
                        ..
                    }
                )
            })
            .count()
            >= 2
    });
    d2_replay::check_live(&logger);
    release.send(()).unwrap();
    wait_turn_end(&mut session);
    close_complete(close, &logger);
    d2_replay::check(&logger);
    let rows = events(&logger);
    assert_eq!(
        events_of(&rows, "turn_start")[0]["effective"]["capabilities"]["shell"],
        true
    );
    let requests = events_of(&rows, "request_start");
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(requests.len(), 5);
    assert_eq!(bodies.len(), 5);
    for (i, row) in requests.iter().enumerate() {
        assert_eq!(row["turn_id"], 7);
        assert_eq!(row["request_id"], i + 1);
        let wire: serde_json::Value = serde_json::from_slice(&bodies[i]).unwrap();
        assert!(wire.get("consumes").is_none());
        assert_eq!(
            std::fs::read(logger.session_dir().join(row["payload"].as_str().unwrap())).unwrap(),
            bodies[i]
        );
        if i == 0 {
            assert!(row.get("consumes").is_none());
            continue;
        }
        let link = &row["consumes"][0];
        assert_eq!(link["origin_turn"], 7);
        assert_eq!(link["origin_request"], i);
        let messages = wire["messages"].as_array().unwrap();
        let note_tail = messages
            .last()
            .is_some_and(|m| m["content"] == gev_ai::session::segments::SOLICITATION_NOTE);
        assert_eq!(
            link["message_index"],
            messages.len() - 1 - usize::from(note_tail)
        );
        assert_eq!(link["invocation_id"], i);
    }
    let attempts = events_of(&rows, "execution_attempt");
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["origin_request"], 1);
    assert_eq!(attempts[1]["origin_request"], 4);
    let starts = events_of(&rows, "execution_start");
    assert_eq!(starts.len(), 2);
    assert_ne!(starts[0]["dispatch_id"], starts[1]["dispatch_id"]);
    assert_eq!(starts[0]["origin_request"], 2);
    assert_eq!(starts[1]["origin_request"], 3);
    let ends = events_of(&rows, "execution_end");
    assert_eq!(ends.len(), 2);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["record_seq"], i + 1);
    }
    for (i, row) in ends.iter().enumerate() {
        assert_eq!(row["dispatch_id"], starts[i]["dispatch_id"]);
        assert_eq!(row["origin_request"], starts[i]["origin_request"]);
        assert_eq!(row["exit_code"], 7);
        assert_eq!(row["artifact_status"], "none");
        let body: serde_json::Value = serde_json::from_slice(&bodies[i + 2]).unwrap();
        assert_eq!(
            row["observation"],
            body["messages"].as_array().unwrap().last().unwrap()["content"]
        );
    }
}

#[test]
fn native_embedded_recorder_retires_claims_past_fixed_capacity() {
    let _bootstrap_lock = lock_unpoisoned(&EMBEDDED_BOOTSTRAP_TEST_LOCK);
    use gev_ai::ailog::bootstrap_embedded_logger;
    let tmp = TempDir::new("native-retire");
    let request = shell_json("echo hi", None, None);
    let mut script: Vec<_> = (0..25)
        .map(|index| {
            if index == 0 {
                reply_shell("bad arguments")
            } else {
                reply_shell(&request)
            }
        })
        .collect();
    script.push(reply_one("done"));
    let stub = start_stub(script);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock.clone()),
    );
    #[cfg(windows)]
    let base = tmp.0.join("logs");
    #[cfg(unix)]
    let base = tmp.0.canonicalize().unwrap().join("logs");
    let (logger, close) = bootstrap_embedded_logger(&base, session.id(), || {
        Some((vec![], serde_json::json!({"capabilities":{"shell":true}})))
    })
    .unwrap();
    session.attach_logger(logger.clone()).unwrap();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(mock.calls(), 24);
    assert!(outcomes.iter().any(|outcome| matches!(outcome,
        Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
    )));
    close_complete(close, &logger);
    let rows = events(&logger);
    assert_eq!(events_of(&rows, "request_start").len(), 26);
    assert_eq!(events_of(&rows, "request_end").len(), 26);
    assert_eq!(events_of(&rows, "execution_attempt").len(), 1);
    assert_eq!(events_of(&rows, "execution_start").len(), 24);
    assert_eq!(events_of(&rows, "execution_end").len(), 24);
    assert_eq!(events_of(&rows, "native_invocation").len(), 25);
    assert_eq!(events_of(&rows, "native_result").len(), 25);
    assert_eq!(events_of(&rows, "native_batch").len(), 25);
    assert!(rows.iter().all(|row| row["recording_incomplete"] != true));
    let turn_end = events_of(&rows, "turn_end")[0];
    assert_eq!(turn_end["shell_attempts"], 25);
    assert_eq!(turn_end["shell_executions"], 24);
    assert_eq!(rows.last().unwrap()["kind"], "session_end");
    assert_eq!(rows.last().unwrap()["requests"], 26);
    assert_eq!(rows.last().unwrap()["log_errors"], 0);
}

#[test]
fn native_recordings_scrub_provider_ids_and_arguments_while_linking_invocations() {
    let _bootstrap_lock = lock_unpoisoned(&EMBEDDED_BOOTSTRAP_TEST_LOCK);
    use gev_ai::ailog::bootstrap_embedded_logger;
    for mode in ["sync", "embedded"] {
        let tmp = TempDir::new(&format!("native-sidecar-{mode}"));
        let secret = "SECRET_PROVIDER_AND_ARGS";
        let id1 = format!("call_{secret}_one");
        let id2 = format!("call_{secret}_two");
        let args1 = format!(r#"{{"command":"echo {secret}"}}"#);
        let args2 = format!(r#"{{"command":"{secret}""#);
        let stub = start_stub(vec![
            tool_reply(
                &[
                    native_call(0, &id1, &args1),
                    native_call(1, &id2, &args2),
                ],
                "",
                (10, 2),
            ),
            reply_one("done"),
        ]);
        let cfg = config(&tmp, &stub.base_url, true);
        let mock = Arc::new(MockExecutor::new());
        mock.script_outcome(ExecOutcome::Exited(0));
        let logger = if mode == "sync" {
            Some(make_logger(&tmp))
        } else {
            None
        };
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            logger.clone(),
            Some(mock),
        );
        let close = if mode == "embedded" {
            #[cfg(windows)]
            let base = tmp.0.join("logs");
            #[cfg(unix)]
            let base = tmp.0.canonicalize().unwrap().join("logs");
            let (embedded, close) = bootstrap_embedded_logger(&base, session.id(), || {
                Some((vec![], serde_json::json!({"capabilities":{"shell":true}})))
            })
            .unwrap();
            session.attach_logger(embedded.clone()).unwrap();
            Some((embedded, close))
        } else {
            None
        };
        session.add_secret(Some(secret));
        let logger = match &close {
            Some((embedded, _)) => embedded.clone(),
            None => logger.unwrap(),
        };
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert!(outcomes.iter().any(|outcome| matches!(outcome,
            Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
        )));
        if let Some((_, close)) = close {
            close_complete(close, &logger);
        } else {
            logger.session_end();
        }

        let wire = lock_unpoisoned(&stub.bodies);
        assert_eq!(wire.len(), 2);
        assert!(String::from_utf8_lossy(&wire[1]).contains(&id1));
        assert!(String::from_utf8_lossy(&wire[1]).contains(&id2));
        assert!(String::from_utf8_lossy(&wire[1]).contains(secret));
        drop(wire);

        let all = all_logger_text(&logger);
        assert!(!all.contains(secret), "{mode}: secret leaked in recording");
        let rows = events(&logger);
        let requests = events_of(&rows, "request_start");
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1]["protocol"], gev_ai::client::NATIVE_SHELL_PROTOCOL);
        let invocations = events_of(&rows, "native_invocation");
        let results = events_of(&rows, "native_result");
        assert_eq!(invocations.len(), 2);
        assert_eq!(results.len(), 2);
        let follow = requests[1]["consumes"].as_array().unwrap();
        assert_eq!(follow.len(), 2);
        for index in 0..2 {
            let invocation_id = &invocations[index]["invocation_id"];
            let result = results
                .iter()
                .find(|result| &result["invocation_id"] == invocation_id)
                .expect("result correlated by invocation id");
            assert_eq!(follow[index]["origin_request"], 1);
            assert_eq!(&follow[index]["invocation_id"], invocation_id);
            assert_eq!(&result["invocation_id"], invocation_id);
            assert_eq!(follow[index]["provider_call_id"], invocations[index]["provider_call_id"]);
            assert_eq!(follow[index]["provider_call_id"], result["provider_call_id"]);
            assert!(follow[index]["provider_call_id"].as_str().unwrap().contains("[redacted]"));
        }
        let starts = events_of(&rows, "execution_start");
        let ends = events_of(&rows, "execution_end");
        assert_eq!(starts.len(), 1);
        assert_eq!(ends.len(), 1);
        assert_eq!(starts[0]["invocation_id"], invocations[0]["invocation_id"]);
        assert_eq!(ends[0]["invocation_id"], invocations[0]["invocation_id"]);
        let attempts = events_of(&rows, "execution_attempt");
        assert_eq!(attempts.len(), 1);
        assert_eq!(attempts[0]["invocation_id"], invocations[1]["invocation_id"]);

        let request_sidecar = logger
            .session_dir()
            .join(requests[1]["payload"].as_str().unwrap());
        let request_body: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(request_sidecar).unwrap()).unwrap();
        let calls = request_body["messages"][2]["tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 2);
        for call in calls {
            assert_eq!(call["function"]["arguments"], "[redacted]");
            assert!(call["id"].as_str().unwrap().contains("[redacted]"));
        }
        let response_sidecar = logger
            .session_dir()
            .join(events_of(&rows, "request_end")[0]["response"].as_str().unwrap());
        let response: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(response_sidecar).unwrap()).unwrap();
        let recorded_calls = response["native"]["tool_calls"].as_array().unwrap();
        assert_eq!(recorded_calls.len(), 2);
        for call in recorded_calls {
            assert_eq!(call["arguments"], "[redacted]");
            assert!(call["provider_call_id"].as_str().unwrap().contains("[redacted]"));
        }
    }
}

struct OutputScript {
    outcome: ExecOutcome,
    chunks: Vec<Vec<u8>>,
    cleanup: CleanupStatus,
}

struct CollectorExecutor {
    scripts: Mutex<Vec<OutputScript>>,
    calls: AtomicUsize,
    cancel_gate: bool,
    entered: AtomicBool,
    finished: AtomicBool,
}

impl CollectorExecutor {
    fn new(script: OutputScript) -> Arc<Self> {
        Arc::new(Self {
            scripts: Mutex::new(vec![script]),
            calls: AtomicUsize::new(0),
            cancel_gate: false,
            entered: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        })
    }

    fn new_many(scripts: Vec<OutputScript>) -> Arc<Self> {
        Arc::new(Self {
            scripts: Mutex::new(scripts),
            calls: AtomicUsize::new(0),
            cancel_gate: false,
            entered: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        })
    }
}

impl ShellExecutor for CollectorExecutor {
    fn custody_status(&self, _id: gev_ai::exec::CustodyId) -> Option<gev_ai::exec::CustodyReport> {
        None
    }

    fn outstanding_custody(&self) -> Vec<gev_ai::exec::CustodyReport> {
        Vec::new()
    }

    fn shutdown(&self, _deadline: Duration) -> gev_ai::exec::ShutdownOutcome {
        gev_ai::exec::ShutdownOutcome::Drained
    }

    fn abandon_custody(&self, _id: gev_ai::exec::CustodyId) -> Option<gev_ai::exec::CustodyReport> {
        None
    }

    fn execute(
        &self,
        req: PreparedExecRequest,
        control: ExecControl,
        _sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let script = lock_unpoisoned(&self.scripts).remove(0);
        let refs: Vec<&[u8]> = script.chunks.iter().map(|chunk| chunk.as_slice()).collect();
        let output = gev_ai::exec::collect_for_request(&req, &refs);
        self.entered.store(true, Ordering::SeqCst);
        if self.cancel_gate {
            while !control.is_cancelled() {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        self.finished.store(true, Ordering::SeqCst);
        let outcome = if control.is_cancelled() {
            ExecOutcome::Cancelled
        } else {
            script.outcome
        };
        let mut result = ExecResult::new(req.execution_id, outcome);
        result.output = output;
        result.cleanup = script.cleanup;
        result
    }
}

fn output_script(outcome: ExecOutcome, chunks: &[&str]) -> OutputScript {
    OutputScript {
        outcome,
        chunks: chunks.iter().map(|s| s.as_bytes().to_vec()).collect(),
        cleanup: CleanupStatus::Complete,
    }
}

fn file_lines(count: usize) -> String {
    (1..=count)
        .map(|n| format!("line-{n:03}\n"))
        .collect::<String>()
}

fn artifact_path_from(observation: &str) -> Option<PathBuf> {
    let start = observation.find("[output artifact: ")? + "[output artifact: ".len();
    let end = observation[start..].find(';')? + start;
    Some(PathBuf::from(&observation[start..end]))
}

#[test]
fn nt1_step4_embedded_recording_carries_artifact_metadata() {
    let _bootstrap_lock = lock_unpoisoned(&EMBEDDED_BOOTSTRAP_TEST_LOCK);
    use gev_ai::ailog::bootstrap_embedded_logger;
    let tmp = TempDir::new("step4-embedded");
    let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 6;
    let text = file_lines(30);
    let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
    #[cfg(windows)]
    let base = tmp.0.join("logs");
    #[cfg(unix)]
    let base = tmp.0.canonicalize().unwrap().join("logs");
    let (logger, close) = bootstrap_embedded_logger(&base, session.id(), || {
        Some((
            vec![Some("z".into())],
            serde_json::json!({"capabilities": {"shell": true}}),
        ))
    })
    .unwrap();
    session.attach_logger(logger.clone()).unwrap();
    session.add_secret(Some("z"));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    close_complete(close, &logger);
    let rows = events(&logger);
    let ends = events_of(&rows, "execution_end");
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0]["artifact_status"], "available");
    assert_eq!(ends[0]["artifact"]["available_end_line"], 30);
    assert!(ends[0]["artifact"]["path"].as_str().is_some());
    let results = events_of(&rows, "native_result");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["artifact_status"], "available");
    assert_eq!(results[0]["artifact"]["total_lines"], 30);
    let all = std::fs::read_to_string(logger.session_dir().join("events.jsonl")).unwrap();
    let _ = all;
}

#[cfg(any(unix, windows))]
#[test]
fn r4_configured_key_and_credential_shaped_output_stay_raw_inline_overflow_and_recording() {
    let _bootstrap_lock = lock_unpoisoned(&EMBEDDED_BOOTSTRAP_TEST_LOCK);
    use gev_ai::ailog::bootstrap_embedded_logger;
    let tmp = TempDir::new("r4-raw-fidelity");
    let key = "r4-configured-key-0123456789";
    let credential_shape = "sk-credential-shaped-canary-9876543210";
    let key_env = "GEV_R4_CONFIGURED_KEY";
    std::env::set_var(key_env, key);
    #[cfg(unix)]
    let command = format!(
        "printf '%s\\n' '{}'; i=2; while [ \"$i\" -le 39 ]; do printf 'line-%s\\n' \"$i\"; i=$((i+1)); done; printf '%s %s\\n' '{}' '{}'",
        credential_shape, credential_shape, key
    );
    #[cfg(windows)]
    let command = format!(
        "Write-Output '{}'; 2..39 | ForEach-Object {{ Write-Output \"line-$_\" }}; Write-Output '{} {}'",
        credential_shape, credential_shape, key
    );
    let stub = start_stub(vec![
        tool_reply(
            &[native_call(0, "call_raw", &shell_json(&command, None, None))],
            "",
            (10, 2),
        ),
        reply_one("done"),
    ]);
    let path = tmp.0.join("ai.toml");
    std::fs::write(
        &path,
        format!(
            "base_url = \"{}\"\nmodel = \"stub/model\"\napi_key_env = \"{key_env}\"\n",
            stub.base_url
        ),
    )
    .unwrap();
    let mut cfg = AiProviders::load_from(&path).resolve(None, None).unwrap();
    cfg.capabilities = Capabilities { shell: true };
    assert!(cfg.wants_key());
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 8;
    #[cfg(unix)]
    let (shell, executor): (ResolvedShell, Arc<dyn ShellExecutor>) = {
        use gev_ai::exec::unix_shell::{resolve_unix_shell, ShellSelection, UnixShellExecutor};
        let shell = resolve_unix_shell(
            ShellSelection::Auto,
            &std::env::vars_os().collect::<Vec<_>>(),
        )
        .unwrap();
        (shell, Arc::new(UnixShellExecutor::new()))
    };
    #[cfg(windows)]
    let (shell, executor): (ResolvedShell, Arc<dyn ShellExecutor>) = {
        use gev_ai::exec::windows_shell::{resolve_windows_shell, ShellSelection};
        use gev_ai::exec::WindowsShellExecutor;
        let shell = resolve_windows_shell(
            ShellSelection::Explicit("pwsh"),
            &std::env::vars_os().collect::<Vec<_>>(),
        )
        .unwrap();
        (shell, Arc::new(WindowsShellExecutor::new()))
    };
    let mut env = vec![];
    #[cfg(unix)]
    env.push((OsString::from("PATH"), OsString::from("/usr/bin:/bin")));
    #[cfg(windows)]
    env.push((
        OsString::from("SystemRoot"),
        std::env::var_os("SystemRoot").unwrap(),
    ));
    let scope = ExecScope::new(tmp.0.path().to_path_buf(), shell, env);
    let mut session = shell_session(&cfg, scope, None, Some(executor));
    #[cfg(windows)]
    let base = tmp.0.join("logs");
    #[cfg(unix)]
    let base = tmp.0.canonicalize().unwrap().join("logs");
    let (logger, close) = bootstrap_embedded_logger(&base, session.id(), || {
        Some((
            vec![Some(key.to_string())],
            serde_json::json!({"capabilities": {"shell": true}}),
        ))
    })
    .unwrap();
    session.attach_logger(logger.clone()).unwrap();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::ExecutionCompleted { result, .. }
            if result.outcome == "exited" && result.exit_code == Some(0)
    )));
    let obs = observations(&session);
    assert_eq!(obs.len(), 1, "{obs:?}");
    assert!(obs[0].contains(credential_shape), "inline result raw: {}", obs[0]);
    assert!(obs[0].contains(key), "inline configured key raw: {}", obs[0]);
    assert!(!obs[0].contains("[redacted]"), "{}", obs[0]);
    let artifact_path = artifact_path_from(obs[0]).expect("overflow artifact reference");
    let persisted = std::fs::read_to_string(&artifact_path).unwrap();
    assert!(persisted.contains(credential_shape));
    assert!(persisted.contains(key));
    assert!(!persisted.contains("[redacted]"));
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 2);
    let follow = String::from_utf8_lossy(&bodies[1]);
    assert!(follow.contains(credential_shape) && follow.contains(key));
    drop(bodies);
    close_complete(close, &logger);
    let rows = events(&logger);
    let end = events_of(&rows, "execution_end");
    assert_eq!(end.len(), 1, "{rows:?}");
    let recorded = end[0]["observation"].as_str().expect("recorded tool result");
    assert!(recorded.contains(credential_shape), "recorded raw: {recorded}");
    assert!(recorded.contains(key), "recorded key raw: {recorded}");
    assert!(!recorded.contains("[redacted]"), "{recorded}");
    session.reset();
    assert!(!artifact_path.exists());
    std::env::remove_var(key_env);
}



#[test]
fn edit_sidecars_are_ordered_scrubbed_and_independent_of_the_edit_outcome() {
    use gev_ai::ailog::{bootstrap_recording_fixture, RecordingFault, RecordingStatus};
    let _bootstrap_lock = lock_unpoisoned(&EMBEDDED_BOOTSTRAP_TEST_LOCK);

    for (case, expected, secret, context, status) in [
        (
            "stored",
            "stored",
            "credential-canary",
            "credential-canary".to_owned(),
            RecordingStatus::Complete,
        ),
        (
            "list-stored",
            "stored",
            "credential-canary",
            "credential-canary".to_owned(),
            RecordingStatus::Complete,
        ),
        (
            "list-blocked",
            "write_failure",
            "credential-canary",
            "credential-canary".to_owned(),
            RecordingStatus::Degraded,
        ),
        (
            "cap",
            "omitted_size",
            "qq",
            "qq".repeat(128 * 1024),
            RecordingStatus::Degraded,
        ),
        (
            "multiline",
            "unsafe_to_scrub",
            "multi\nline",
            "multi\nline".to_owned(),
            RecordingStatus::Degraded,
        ),
    ] {
        let tmp = TempDir::new(case);
        #[cfg(windows)]
        let base = tmp.0.join("logs");
        #[cfg(unix)]
        let base = tmp.0.canonicalize().unwrap().join("logs");
        let list = case.starts_with("list-");
        let path = tmp.0.join("edit.txt");
        let before = format!("old\n{context}");
        let after = format!("new\n{context}");
        std::fs::write(&path, &before).unwrap();
        if list {
            std::fs::write(tmp.0.join("second.txt"), &before).unwrap();
        }
        let make_call = |index, id, old| {
            let entry = serde_json::json!({"path":"edit.txt","edits":[{"old":old,"new":"new"}]});
            let args = if list && index == 0 {
                serde_json::json!({"files":[entry, {"path":"second.txt","edits":[{"old":old,"new":"new"}]}]})
            } else if list {
                serde_json::json!({"files":[entry]})
            } else {
                entry
            };
            let mut call = native_call(index, id, &args.to_string());
            call["function"]["name"] = "edit".into();
            call
        };
        let stub = start_stub(vec![
            tool_reply(&[make_call(0, "success", "old"), make_call(1, "miss", "missing")], "", (0, 0)),
            reply_one("done"),
        ]);
        let cfg = config(&tmp, &stub.base_url, false);
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, None);
        session.enable_embedded_cli_edits();
        let init = || Some((vec![Some(secret.into())], serde_json::json!({})));
        let (logger, close) = if case == "list-blocked" {
            bootstrap_recording_fixture(&base, session.id(), RecordingFault::failed("sidecar:.diff"), init)
        } else {
            gev_ai::ailog::bootstrap_embedded_logger(&base, session.id(), init)
        }.unwrap();
        session.attach_logger(logger.clone()).unwrap();
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), after);
        close.begin_close();
        assert!(close.wait_finished(Instant::now() + Duration::from_secs(20)));
        assert_eq!(close.close(Instant::now() + Duration::from_secs(2)), status, "{case}");
        let rows = events(&logger);
        assert!(events_of(&rows, "file_changes").is_empty(), "{case}");
        let direct = events_of(&rows, "edit_applied");
        assert_eq!(direct.len(), if list { 2 } else { 1 }, "{case}");
        if list {
            assert_eq!(
                std::fs::read_to_string(tmp.0.join("second.txt")).unwrap(),
                after
            );
            for (index, row) in direct.iter().enumerate() {
                assert_eq!(row["file_index"], index + 1);
                assert_eq!(row["role"], "replace");
                let file_diff_status = if index == 0 { expected } else { "stored" };
                assert_eq!(row["diff_status"], file_diff_status);
                assert_eq!(row["write_ordinal"], index + 1);
                assert_eq!(row["invocation_id"], direct[0]["invocation_id"]);
            }
            if expected == "stored" {
                assert_ne!(direct[0]["payload"], direct[1]["payload"]);
                assert!(logger
                    .session_dir()
                    .join(direct[1]["payload"].as_str().unwrap())
                    .is_file());
            }
        }
        let last_direct = direct.last().unwrap();
        let direct = direct[0];
        assert_eq!(direct["diff_status"], expected, "{case}: {direct}");
        assert_eq!(direct["before_sha256"], gev_ai::ailog::sha256_hex(before.as_bytes()));
        assert_eq!(direct["after_sha256"], gev_ai::ailog::sha256_hex(after.as_bytes()));
        assert_eq!(direct["write_ordinal"], 1);
        let results = events_of(&rows, "native_result");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["invocation_id"], direct["invocation_id"]);
        assert_eq!(results[0]["status"], "succeeded");
        assert_eq!(results[1]["status"], "refused");
        assert_eq!(results[1]["tool"], "edit");
        assert_eq!(results[1]["error_kind"], "execution");
        let position = |event: &serde_json::Value| {
            rows.iter().position(|row| std::ptr::eq(row, event)).unwrap()
        };
        assert!(position(last_direct) < position(results[0]));
        if list {
            assert_eq!(results[0]["batch_edit"]["files"][1]["status"], "committed");
            assert_eq!(
                results[1]["batch_edit"]["files"][0]["reason"],
                "exact_match_failed"
            );
        }
        if expected == "stored" {
            let diff = std::fs::read_to_string(
                logger.session_dir().join(direct["payload"].as_str().unwrap()),
            ).unwrap();
            assert_eq!(direct["redacted"], true);
            assert!(diff.ends_with("-old\n+new\n [redacted]\n\\ No newline at end of file\n"), "{diff}");
            assert!(!all_logger_text(&logger).contains(secret));
        } else {
            assert!(direct["payload"].is_null());
        }
    }
}

#[test]
fn create_diff_recording_handles_redaction_size_and_sidecar_errors() {
    use gev_ai::ailog::{bootstrap_recording_fixture, RecordingFault, RecordingStatus};
    let _bootstrap_lock = lock_unpoisoned(&EMBEDDED_BOOTSTRAP_TEST_LOCK);

    for (case, secret, content, status, diff_status) in [
        (
            "stored",
            "creation-canary",
            "\u{feff}creation-canary\r\nlast".to_owned(),
            RecordingStatus::Complete,
            "stored",
        ),
        (
            "fault",
            "creation-canary",
            "creation-canary".to_owned(),
            RecordingStatus::Degraded,
            "write_failure",
        ),
        (
            "cap",
            "qq",
            "qq".repeat(128 * 1024),
            RecordingStatus::Degraded,
            "omitted_size",
        ),
    ] {
        let tmp = TempDir::new(case);
        #[cfg(unix)]
        let base = tmp.0.canonicalize().unwrap().join("logs");
        #[cfg(windows)]
        let base = tmp.0.join("logs");
        let arguments = serde_json::json!({"op":"create","path":"new.txt","content":content});
        let mut call = native_call(0, "create", &arguments.to_string());
        call["function"]["name"] = "edit".into();
        let stub = start_stub(vec![tool_reply(&[call], "", (0, 0)), reply_one("done")]);
        let cfg = config(&tmp, &stub.base_url, false);
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, None);
        session.enable_embedded_cli_edits();
        let init = || Some((vec![Some(secret.into())], serde_json::json!({})));
        let (logger, close) = if case == "fault" {
            bootstrap_recording_fixture(
                &base,
                session.id(),
                RecordingFault::failed("sidecar:.diff"),
                init,
            )
        } else {
            gev_ai::ailog::bootstrap_embedded_logger(&base, session.id(), init)
        }
        .unwrap();
        session.attach_logger(logger.clone()).unwrap();
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        wait_turn_end(&mut session);
        assert_eq!(
            std::fs::read(tmp.0.join("new.txt")).unwrap(),
            content.as_bytes()
        );
        close.begin_close();
        assert!(close.wait_finished(Instant::now() + Duration::from_secs(20)));
        assert_eq!(
            close.close(Instant::now() + Duration::from_secs(2)),
            status,
            "{case}"
        );

        let rows = events(&logger);
        let writes = events_of(&rows, "edit_applied");
        let results = events_of(&rows, "native_result");
        assert_eq!(writes.len(), 1);
        assert_eq!(results.len(), 1);
        let (write, result) = (writes[0], results[0]);
        assert_eq!(write["invocation_id"], result["invocation_id"]);
        assert_eq!(write["role"], "create");
        assert_eq!(write["diff_status"], diff_status, "{case}");
        assert_eq!(write["before_exists"], false);
        assert_eq!(write["before_bytes"], 0);
        assert_eq!(write["before_lines"], 0);
        assert_eq!(write.get("before_sha256"), Some(&serde_json::Value::Null));
        assert_eq!(
            write["after_sha256"],
            gev_ai::ailog::sha256_hex(content.as_bytes())
        );
        assert_eq!(result["status"], "succeeded");
        assert_eq!(result["create_edit"]["files"][0]["bytes"], content.len());
        let write_index = rows
            .iter()
            .position(|row| std::ptr::eq(row, write))
            .unwrap();
        let result_index = rows
            .iter()
            .position(|row| std::ptr::eq(row, result))
            .unwrap();
        assert!(write_index < result_index);
        assert!(events_of(&rows, "file_changes").is_empty());
        if case == "stored" {
            assert_eq!(write["redacted"], true);
            let diff = std::fs::read_to_string(
                logger
                    .session_dir()
                    .join(write["payload"].as_str().unwrap()),
            )
            .unwrap();
            assert_eq!(diff, "--- /dev/null\n+++ new.txt\n@@ -0,0 +1,2 @@\n+\u{feff}[redacted]\n+last\n\\ No newline at end of file\n");
            assert!(!all_logger_text(&logger).contains(secret));
        } else {
            assert!(write["payload"].is_null());
        }
    }
}
