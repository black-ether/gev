// Shared helpers and fixtures for the split `se1_shell_*` integration tests.
// Included verbatim by each test binary; assertions live in the test files.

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

// ---- Stub server (same pattern as ai_session.rs) ----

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

/// The embedded writer's process-wide BUSY permit allows one file-backed
/// logger at a time; serialize tests that bootstrap one.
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

/// Same stub server, optionally holding each response until one token
/// arrives on the gate channel (deterministic in-flight fixtures).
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

fn checkpoint_setup_replies() -> Vec<String> {
    (1..=5)
        .map(|round| {
            let text = if round == 5 {
                "setup done\ncheckpoint\nSetup done. Next.".to_string()
            } else {
                format!("setup answer {round}")
            };
            let usage = if round == 4 { (70, 2) } else { (10, 2) };
            reply(&[&text], usage)
        })
        .collect()
}

fn drive_checkpoint_setup(session: &mut Session, cfg: &AiConfig) {
    for round in 1..=5 {
        assert_eq!(
            send(session, cfg, &format!("setup question {round}")),
            SendOutcome::Dispatched
        );
        let _ = wait_turn_end(session);
    }
}

// ---- Temp dirs / config / scope ----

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

fn legacy_shell_text(body: &str) -> String {
    format!("<:SHELL_Start:>\n{body}\n<:SHELL_End:>")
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

fn edit_call(index: usize, id: &str, path: &str, old: &str, new: &str) -> serde_json::Value {
    let arguments = serde_json::json!({"path": path, "edits": [{"old": old, "new": new}]});
    edit_call_with(index, id, &arguments)
}

fn edit_call_with(index: usize, id: &str, arguments: &serde_json::Value) -> serde_json::Value {
    let mut call = native_call(index, id, &arguments.to_string());
    call["function"]["name"] = "edit".into();
    call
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

fn drive_until_within(
    session: &mut Session,
    mut stop: impl FnMut(&[Outcome]) -> bool,
    timeout: Duration,
) -> Vec<Outcome> {
    let deadline = Instant::now() + timeout;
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

fn drive_until(
    session: &mut Session,
    stop: impl FnMut(&[Outcome]) -> bool,
) -> Vec<Outcome> {
    drive_until_within(session, stop, Duration::from_secs(20))
}

fn wait_turn_end_within(session: &mut Session, timeout: Duration) -> Vec<Outcome> {
    drive_until_within(
        session,
        |o| o.iter().any(|o| matches!(o, Outcome::TurnEnded)),
        timeout,
    )
}

fn wait_turn_end(session: &mut Session) -> Vec<Outcome> {
    wait_turn_end_within(session, Duration::from_secs(20))
}

fn wait_dispatch(
    session: &mut Session,
) -> (
    Vec<Outcome>,
    ExecutionId,
    gev_ai::session::DispatchDescription,
) {
    let outcomes = drive_until(session, |batch| {
        batch.iter().any(|o| {
            matches!(
                o,
                Outcome::AnswerCompleted {
                    disposition: AnswerDisposition::ToolBatch,
                    ..
                } | Outcome::TurnEnded
            )
        })
    });
    let view = session
        .live_dispatch()
        .expect("worker installed at discard");
    assert_eq!(view.origin, session.last_request().unwrap().origin);
    assert!(session.current_request().is_none());
    assert!(!outcomes
        .iter()
        .any(|o| matches!(o, Outcome::ExecutionRefused { .. })));
    (outcomes, view.execution_id, view)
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

struct FlagExecutor {
    entered: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    control: Arc<Mutex<Option<ExecControl>>>,
}

impl ShellExecutor for FlagExecutor {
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
        *lock_unpoisoned(&self.control) = Some(control.clone());
        self.entered.store(true, Ordering::SeqCst);
        while !control.is_cancelled() {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.finished.store(true, Ordering::SeqCst);
        let mut result = ExecResult::new(req.execution_id, ExecOutcome::Cancelled);
        result.duration = Duration::from_millis(1);
        result
    }
}

fn big_excerpt() -> OutputExcerpt {
    let text = "x".repeat(50 * 1024);
    let len = text.len();
    OutputExcerpt {
        text,
        raw_bytes_observed: len,
        sanitised_bytes_produced: len,
        retained_bytes: len,
        omitted_bytes: 0,
        sanitised_lines_produced: 1,
        retained_lines: 1,
        omitted_lines: 0,
        capture: CaptureStatus::Complete,
    }
}

struct RecordingSink {
    snapshots: Arc<Mutex<Vec<String>>>,
}

impl ExecutionSink for RecordingSink {
    fn progress(&self, snapshot: &OutputSnapshot) {
        lock_unpoisoned(&self.snapshots).push(snapshot.text.clone());
    }
}

fn text_result(id: ExecutionId, outcome: ExecOutcome, text: &str) -> ExecResult {
    let n = text.len();
    let mut result = ExecResult::new(id, outcome);
    result.output = OutputExcerpt {
        text: text.to_string(),
        raw_bytes_observed: n,
        sanitised_bytes_produced: n,
        retained_bytes: n,
        omitted_bytes: 0,
        sanitised_lines_produced: 1,
        retained_lines: 1,
        omitted_lines: 0,
        capture: CaptureStatus::Complete,
    };
    result
}

#[derive(Clone, Copy, PartialEq)]
enum CustodyMode {
    IgnoreCancelGate,
    SlowCleanup,
    BadCleanup,
}

struct CustodyExecutor {
    mode: CustodyMode,
    marker: String,
    entered: AtomicBool,
    release: AtomicBool,
    calls: AtomicUsize,
    active: AtomicUsize,
    max_active: AtomicUsize,
    controls: Mutex<Vec<ExecControl>>,
}

impl CustodyExecutor {
    fn new(mode: CustodyMode, marker: &str) -> Arc<CustodyExecutor> {
        Arc::new(CustodyExecutor {
            mode,
            marker: marker.to_string(),
            entered: AtomicBool::new(false),
            release: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
            controls: Mutex::new(Vec::new()),
        })
    }
}

impl ShellExecutor for CustodyExecutor {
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
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let now_active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(now_active, Ordering::SeqCst);
        lock_unpoisoned(&self.controls).push(control.clone());
        self.entered.store(true, Ordering::SeqCst);
        let result = match self.mode {
            CustodyMode::IgnoreCancelGate if n == 1 => {
                while !self.release.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                text_result(
                    req.execution_id,
                    ExecOutcome::Cancelled,
                    &format!("{}-OLD-{n}", self.marker),
                )
            }
            CustodyMode::SlowCleanup if n == 1 => {
                while !control.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                std::thread::sleep(Duration::from_millis(150));
                text_result(
                    req.execution_id,
                    ExecOutcome::Cancelled,
                    &format!("{}-OLD-{n}", self.marker),
                )
            }
            CustodyMode::BadCleanup if n == 1 => {
                while !control.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let mut r = ExecResult::new(req.execution_id, ExecOutcome::Cancelled);
                r.cleanup = CleanupStatus::Failed(gev_ai::exec::CleanupFailure::new("reader stuck"));
                r
            }
            _ => text_result(
                req.execution_id,
                ExecOutcome::Exited(0),
                &format!("{}-NEW-{n}", self.marker),
            ),
        };
        self.active.fetch_sub(1, Ordering::SeqCst);
        result
    }
}

fn attested_snap(text: &str, truncated: bool, _boundary_safe_redaction: bool) -> OutputSnapshot {
    OutputSnapshot {
        text: text.to_string(),
        observed_bytes: text.len(),
        observed_lines: 1,
        truncated,
    }
}

fn truncated_excerpt(text: &str, _boundary_safe_redaction: bool) -> OutputExcerpt {
    let bytes = text.len();
    OutputExcerpt {
        text: text.to_string(),
        raw_bytes_observed: bytes * 4,
        sanitised_bytes_produced: bytes,
        retained_bytes: bytes,
        omitted_bytes: 0,
        sanitised_lines_produced: 1,
        retained_lines: 1,
        omitted_lines: 0,
        capture: CaptureStatus::Truncated,
    }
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

struct ProbeExecutor {
    calls: AtomicUsize,
    active: AtomicUsize,
    max_active: AtomicUsize,
    requests: Mutex<Vec<PreparedExecRequest>>,
    behavior: Box<
        dyn Fn(&PreparedExecRequest, &ExecControl) -> ExecResult + Send + Sync,
    >,
}

impl ProbeExecutor {
    fn new(
        behavior: impl Fn(&PreparedExecRequest, &ExecControl) -> ExecResult + Send + Sync + 'static,
    ) -> Arc<ProbeExecutor> {
        Arc::new(ProbeExecutor {
            calls: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
            behavior: Box::new(behavior),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn max_active(&self) -> usize {
        self.max_active.load(Ordering::SeqCst)
    }

}

impl ShellExecutor for ProbeExecutor {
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
        lock_unpoisoned(&self.requests).push(req.clone());
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        let result = (self.behavior)(&req, &control);
        self.active.fetch_sub(1, Ordering::SeqCst);
        result
    }
}

fn batch_reply(commands: &[String]) -> String {
    let calls: Vec<_> = commands
        .iter()
        .enumerate()
        .map(|(index, command)| {
            native_call(
                index,
                &format!("call_{index}"),
                &shell_json(command, None, None),
            )
        })
        .collect();
    tool_reply(&calls, "", (10, 2))
}

fn wait_hold_cleared(session: &mut Session) {
    wait_until("execution holds clear", Duration::from_secs(10), || {
        session.execution_hold().is_none()
    });
}

fn turn_summaries(outcomes: &[Outcome]) -> Vec<gev_ai::session::TurnSummary> {
    outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::TurnSummary(summary) => Some(summary.clone()),
            _ => None,
        })
        .collect()
}
