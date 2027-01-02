//! NT1 Step 1 native wire foundation fixtures. All HTTP
//! fixtures use blocking sockets and count dropped
//! connections; production tool-free behavior is pinned
//! separately in the existing suites.

use gev_ai::client as ai;
use gev_ai::client::{
    build_native_request_body, build_request_body, decode_shell_arguments,
    native_request_body_bytes, request_body_bytes, shell_tool_declaration, spawn_native_request,
    AiConfig, AiEvent, CallArgumentError, ChatMessage, CompletedResponse, Message, NativeArguments,
    NativeCall, ReasoningReplay, ToolResult, MAX_NATIVE_ARGUMENTS_BYTES, MAX_NATIVE_CALLS,
    MAX_NATIVE_ERROR_BODY_BYTES, MAX_NATIVE_REASONING_BYTES, MAX_NATIVE_SSE_LINE_BYTES,
    MAX_NATIVE_TEXT_BYTES, SHELL_TOOL_NAME,
};
use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

fn decoded_shell(call: &NativeCall) -> &ai::ShellToolArguments {
    match call.decoded_arguments.as_ref().unwrap() {
        ai::NativeArguments::Shell(args) => args,
        other => panic!("expected shell arguments, got {other:?}"),
    }
}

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

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn cfg(base_url: &str) -> AiConfig {
    AiConfig {
        provider_name: "stub".to_string(),
        base_url: base_url.to_string(),
        model: "stub/model".to_string(),
        api_key_env: "GEV_TEST_KEY_THAT_IS_UNSET".to_string(),
        auth: ai::AuthMethod::Env,
        credential: String::new(),
        system_prompt_extra: String::new(),
        context_policy: ai::ContextPolicy::Full,
        context_window: None,
        temperature: None,
        shell_timeout_seconds: 300,
        turn_timeout_s: 0,
        recording: true,
        schedule_tool: gev_ai::schedule::DEFAULT_SCHEDULE_TOOL,
        edit_tool: true,
        edit_diff: Default::default(),
        markdown: true,
        quiet: false,
        agents_md: true,
        config_path: None,
        max_inline_output_bytes: ai::DEFAULT_MAX_INLINE_OUTPUT_BYTES,
        max_inline_output_lines: ai::DEFAULT_MAX_INLINE_OUTPUT_LINES,
        max_parallel_shell_calls: ai::DEFAULT_MAX_PARALLEL_SHELL_CALLS,
        checkpoint_activation_percent: ai::DEFAULT_CHECKPOINT_ACTIVATION_PERCENT,
        checkpoint_interval_rounds: ai::DEFAULT_CHECKPOINT_INTERVAL_ROUNDS,
        collapse_trigger_percent: ai::DEFAULT_COLLAPSE_TRIGGER_PERCENT,
        collapse_target_percent: ai::DEFAULT_COLLAPSE_TARGET_PERCENT,
        collapse_protect_recent_segments: ai::DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS,
        context_management: ai::DEFAULT_CONTEXT_MANAGEMENT,
        intelligent_tool_result_trim: ai::DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM,
        intelligent_tool_result_trim_threshold_bytes:
            ai::DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES,
        intelligent_tool_result_trim_bypass_extensions: Vec::new(),
        intelligent_tool_result_trim_bypass_paths: Vec::new(),
        segment_retention: ai::SegmentRetention::Keep,
        reasoning_lines: 0,
        reasoning_keep: false,
        turn_summary: true,
        textual_tool_calls_execute: false,
        sfx: false,
        log_dir: None,
        shell_env_allow: Vec::new(),
        profile_name: "default".to_string(),
        capabilities: ai::Capabilities::default(),
    }
}

struct RecordedRequest {
    #[allow(dead_code)]
    head: String,
    body: Vec<u8>,
}

struct StubScript {
    parts: Vec<Vec<u8>>,
    gap: Duration,
    hold: bool,
}

impl StubScript {
    fn close(response: Vec<u8>) -> Self {
        Self {
            parts: vec![response],
            gap: Duration::ZERO,
            hold: false,
        }
    }

    fn close_parts(parts: Vec<Vec<u8>>, gap: Duration) -> Self {
        Self {
            parts,
            gap,
            hold: false,
        }
    }

    fn hold(parts: Vec<Vec<u8>>) -> Self {
        Self {
            parts,
            gap: Duration::ZERO,
            hold: true,
        }
    }
}

struct Stub {
    base_url: String,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    dropped: Arc<AtomicUsize>,
    socket_closed: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Stub {
    fn requests(&self) -> std::sync::MutexGuard<'_, Vec<RecordedRequest>> {
        lock_unpoisoned(&self.requests)
    }

    fn socket_closed(&self) -> bool {
        self.socket_closed.load(Ordering::SeqCst)
    }

    fn finish(mut self) {
        let join = self.join.take().expect("stub join handle");
        join.join().expect("stub thread");
        assert_eq!(
            self.dropped.load(Ordering::SeqCst),
            0,
            "blocking fixture dropped a connection"
        );
    }
}

fn start_stub(script: StubScript) -> Stub {
    scrub_proxy_env();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let dropped = Arc::new(AtomicUsize::new(0));
    let socket_closed = Arc::new(AtomicBool::new(false));
    let recorded = requests.clone();
    let dropped_stub = dropped.clone();
    let closed_stub = socket_closed.clone();
    let join = std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        if !read_request(&mut stream, &recorded, &dropped_stub) {
            return;
        }
        for part in &script.parts {
            if stream.write_all(part).is_err() || stream.flush().is_err() {
                dropped_stub.fetch_add(1, Ordering::SeqCst);
                return;
            }
            if !script.gap.is_zero() {
                std::thread::sleep(script.gap);
            }
        }
        if script.hold {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut byte = [0u8; 1];
            loop {
                match stream.read(&mut byte) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            closed_stub.store(true, Ordering::SeqCst);
        }
    });
    Stub {
        base_url: format!("http://{addr}/v1"),
        requests,
        dropped,
        socket_closed,
        join: Some(join),
    }
}

fn read_request(
    stream: &mut TcpStream,
    recorded: &Arc<Mutex<Vec<RecordedRequest>>>,
    dropped: &Arc<AtomicUsize>,
) -> bool {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut body_at = None;
    while body_at.is_none() {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => {
                dropped.fetch_add(1, Ordering::SeqCst);
                return false;
            }
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find(&buf, b"\r\n\r\n") {
                    body_at = Some(pos + 4);
                }
            }
        }
    }
    let body_at = body_at.unwrap();
    let head = String::from_utf8_lossy(&buf[..body_at]).to_string();
    let len: usize = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse().ok())
        })
        .unwrap_or(0);
    while buf.len() < body_at + len {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => {
                dropped.fetch_add(1, Ordering::SeqCst);
                return false;
            }
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let body = buf[body_at..body_at + len].to_vec();
    lock_unpoisoned(recorded).push(RecordedRequest { head, body });
    true
}

fn event(value: Value) -> String {
    serde_json::to_string(&value).unwrap()
}

fn choice_event(delta: Value, finish_reason: Option<&str>) -> String {
    let mut choice = Map::new();
    choice.insert("delta".into(), delta);
    if let Some(reason) = finish_reason {
        choice.insert("finish_reason".into(), json!(reason));
    }
    event(json!({"choices": [Value::Object(choice)]}))
}

fn call_delta(
    index: u64,
    id: Option<&str>,
    kind: Option<&str>,
    name: Option<&str>,
    arguments: Option<&str>,
) -> Value {
    let mut call = Map::new();
    call.insert("index".into(), json!(index));
    if let Some(id) = id {
        call.insert("id".into(), json!(id));
    }
    if let Some(kind) = kind {
        call.insert("type".into(), json!(kind));
    }
    if name.is_some() || arguments.is_some() {
        let mut function = Map::new();
        if let Some(name) = name {
            function.insert("name".into(), json!(name));
        }
        if let Some(arguments) = arguments {
            function.insert("arguments".into(), json!(arguments));
        }
        call.insert("function".into(), Value::Object(function));
    }
    json!({"tool_calls": [Value::Object(call)]})
}

fn sse_payloads(payloads: &[String], done: bool) -> Vec<u8> {
    let mut body = String::new();
    for payload in payloads {
        body.push_str("data: ");
        body.push_str(payload);
        body.push_str("\n\n");
    }
    if done {
        body.push_str("data: [DONE]\n\n");
    }
    body.into_bytes()
}

fn http_response(
    status: u16,
    reason: &str,
    content_type: &str,
    declared_len: usize,
    body: &[u8],
) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: {content_type}\r\ncontent-length: {declared_len}\r\nconnection: close\r\n\r\n"
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

fn sse_response(payloads: &[String], done: bool) -> Vec<u8> {
    let body = sse_payloads(payloads, done);
    http_response(200, "OK", "text/event-stream", body.len(), &body)
}

fn split_at(response: Vec<u8>, mut cuts: Vec<usize>) -> Vec<Vec<u8>> {
    cuts.sort_unstable();
    let mut parts = Vec::new();
    let mut start = 0;
    for cut in cuts {
        assert!(cut > start && cut < response.len(), "bad split cut {cut}");
        parts.push(response[start..cut].to_vec());
        start = cut;
    }
    parts.push(response[start..].to_vec());
    parts
}

fn collect_events(rx: &mpsc::Receiver<AiEvent>, timeout: Duration) -> Vec<AiEvent> {
    let deadline = Instant::now() + timeout;
    let mut events = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok(event) => {
                let terminal = matches!(
                    event,
                    AiEvent::Completed(_) | AiEvent::Error(_) | AiEvent::Done { .. }
                );
                events.push(event);
                if terminal {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    events
}

fn run_native_with(stub: &Stub, messages: &[Message], shell: Option<(&str, &str)>) -> Vec<AiEvent> {
    let cfg = cfg(&stub.base_url);
    let body = native_request_body_bytes(&cfg, messages, shell);
    let (tx, rx) = mpsc::channel();
    let handle = spawn_native_request(cfg, None, body, tx, Arc::new(AtomicBool::new(false)), shell.is_some(), None, None);
    let events = collect_events(&rx, Duration::from_secs(15));
    handle.join().unwrap();
    events
}

fn run_native(stub: &Stub) -> Vec<AiEvent> {
    run_native_with(
        stub,
        &[Message::user("run it")],
        Some(("bash", "/pinned/work")),
    )
}

fn run_response(response: Vec<u8>) -> (Vec<AiEvent>, Stub) {
    let stub = start_stub(StubScript::close(response));
    let events = run_native(&stub);
    (events, stub)
}

fn recorded_response(events: &[String], advertised: bool, embedded: bool, secret: Option<&str>) -> Value {
    use gev_ai::ailog::{bootstrap_embedded_logger, AiLogger, RequestTrace, TargetInfo};

    static EMBEDDED_RECORDER: Mutex<()> = Mutex::new(());
    let _embedded_guard = embedded.then(|| lock_unpoisoned(&EMBEDDED_RECORDER));
    let stub = start_stub(StubScript::close(sse_response(events, true)));
    let temp = gev_ai::temp::TestDir::new("ordered-response");
    let (logger, close) = if embedded {
        #[cfg(unix)]
        let base = temp.path().canonicalize().unwrap();
        #[cfg(windows)]
        let base = temp.path();
        let (logger, close) = bootstrap_embedded_logger(base.as_ref(), &gev_ai::ailog::new_session_id(), || {
            Some((Vec::new(), json!({"host":"test"})))
        }).unwrap();
        (logger, Some(close))
    } else {
        (AiLogger::create(temp.path()).unwrap(), None)
    };
    logger.add_secret(secret);
    let cfg = cfg(&stub.base_url);
    // RequestTrace's public compatibility recorder accepts small canonical
    // request bodies. The stub needs only a minimal tool declaration.
    let mut request = json!({"model":cfg.model,"stream":true,"messages":[{"role":"user","content":"test"}]});
    if advertised {
        request["tools"] = json!([{"type":"function","function":{"name":"shell"}}]);
    }
    let body = serde_json::to_vec(&request).unwrap();
    let target = TargetInfo { kind: "document", ranges: Vec::new(), breadcrumb: String::new() };
    logger.turn_start(1, "test", &target, Value::Null);
    logger.request_start(1, 1, &body, "stub", &cfg.model, &cfg.base_url);
    let (tx, rx) = mpsc::channel();
    let trace = RequestTrace { logger: logger.clone(), turn_id: 1, request_id: 1 };
    let worker = spawn_native_request(
        cfg, None, body, tx, Arc::new(AtomicBool::new(false)), advertised, Some(trace), None,
    );
    let received = collect_events(&rx, Duration::from_secs(10));
    assert!(matches!(received.last(), Some(AiEvent::Done { .. } | AiEvent::Completed(_))), "{received:?}");
    worker.join().unwrap();
    logger.turn_end(1, "answered");
    if let Some(close) = close {
        close.begin_close();
        assert!(close.wait_finished(Instant::now() + Duration::from_secs(10)));
        let (status, error) = close.wait_detailed(Duration::from_millis(100));
        assert_eq!(status, gev_ai::ailog::RecordingStatus::Complete, "{error:?}");
    }
    stub.finish();
    let text = std::fs::read_to_string(logger.session_dir().join("payloads/t1-r1-response.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn recorder_distinguishes_stream_order_with_identical_assembled_text() {
    let reason = choice_event(json!({"reasoning_content":"think\n"}), None);
    let visible = choice_event(json!({"content":"progress\n\nnext paragraph"}), None);
    for (advertised, embedded) in [(false, false), (true, false), (false, true), (true, true)] {
        let end = if advertised {
            choice_event(call_delta(0, Some("call"), Some("function"), Some("shell"), Some("{}")), Some("tool_calls"))
        } else {
            choice_event(json!({}), Some("stop"))
        };
        let first = recorded_response(&[reason.clone(), visible.clone(), end.clone()], advertised, embedded, None);
        let second = recorded_response(&[visible.clone(), reason.clone(), end.clone()], advertised, embedded, None);
        assert_eq!(first["content"], "progress\n\nnext paragraph");
        assert_eq!(first["reasoning"], "think\n");
        assert_eq!(first["content"], second["content"]);
        assert_eq!(first["reasoning"], second["reasoning"]);
        let role = if advertised { "commentary" } else { "assistant" };
        let thinking = |frame| json!({"frame":frame,"role":"thinking","source":"reasoning","bytes":[0,6]});
        let text = |frame| json!({"frame":frame,"role":role,"source":"content","bytes":[0,24]});
        let expected = |mut segments: Vec<Value>| {
            if advertised {
                segments.push(json!({"frame":2,"role":"tool_batch"}));
            }
            json!({"version":1,"segments":segments})
        };
        assert_eq!(first["narration"], expected(vec![thinking(0), text(1)]));
        assert_eq!(second["narration"], expected(vec![text(0), thinking(1)]));
    }
}

#[test]
fn recorder_preserves_coframed_output_and_one_boundary_for_parallel_calls() {
    let encrypted = json!({"type":"reasoning.encrypted","data":"opaque-not-for-the-log","index":0});
    let summary = json!({"type":"reasoning.summary","summary":"résumé\n\n","index":1});
    let events = [
        choice_event(json!({"reasoning_details":[encrypted],"content":"A\n"}), None),
        choice_event(json!({"reasoning_details":[encrypted,summary]}), None),
        choice_event(call_delta(1, Some("second"), Some("function"), Some("shell"), Some("{}")), None),
        choice_event(json!({"reasoning":"tail","content":"\nB","reasoning_details":[encrypted,summary]}), None),
        choice_event(call_delta(0, Some("first"), Some("function"), Some("shell"), Some("{}")), Some("tool_calls")),
    ];
    let response = recorded_response(&events, true, false, None);
    assert_eq!(response["content"], "A\n\nB");
    assert_eq!(response["reasoning"], "tail");
    assert_eq!(response["reasoning_detail_text"], "résumé\n\n");
    assert_eq!(response["native"]["tool_calls"][0]["provider_call_id"], "first");
    assert_eq!(response["native"]["tool_calls"][1]["provider_call_id"], "second");
    assert_eq!(response["narration"]["segments"], json!([
        {"frame":0,"role":"thinking","fidelity":"encrypted"},
        {"frame":0,"role":"commentary","source":"content","bytes":[0,2]},
        {"frame":1,"role":"thinking","source":"reasoning_detail_text","bytes":[0,10]},
        {"frame":2,"role":"tool_batch"},
        {"frame":3,"role":"thinking","source":"reasoning","bytes":[0,4]},
        {"frame":3,"role":"commentary","source":"content","bytes":[2,4]},
    ]));
    assert!(!response.to_string().contains("opaque-not-for-the-log"));
}

#[test]
fn recorder_withholds_spans_into_redacted_text_across_stream_boundaries() {
    let events = [
        choice_event(json!({"content":"prefix test-"}), None),
        choice_event(json!({"reasoning":"thinking"}), None),
        choice_event(json!({"content":"canary suffix"}), Some("stop")),
    ];
    for embedded in [false, true] {
        let response = recorded_response(&events, false, embedded, Some("test-canary"));
        assert_eq!(response["content"], "prefix [redacted] suffix");
        assert_eq!(response["narration"]["segments"], json!([
            {"frame":0,"role":"assistant","fidelity":"redacted"},
            {"frame":1,"role":"thinking","source":"reasoning","bytes":[0,8]},
            {"frame":2,"role":"assistant","fidelity":"redacted"},
        ]));
    }
}

fn completed(events: &[AiEvent]) -> &CompletedResponse {
    events
        .iter()
        .find_map(|event| match event {
            AiEvent::Completed(response) => Some(response),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected Completed event, got {events:?}"))
}

fn error_text(events: &[AiEvent]) -> &str {
    events
        .iter()
        .find_map(|event| match event {
            AiEvent::Error(message) => Some(message.as_str()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected Error event, got {events:?}"))
}

fn assert_batch_error(events: &[AiEvent], needle: &str) {
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, AiEvent::Completed(_))),
        "a failed batch must admit zero calls: {events:?}"
    );
    let message = error_text(events);
    assert!(
        message.contains(needle),
        "error should contain {needle:?}: {message}"
    );
}

fn assert_failure_response(response: Vec<u8>, needle: &str) {
    let (events, stub) = run_response(response);
    assert_batch_error(&events, needle);
    stub.finish();
}

#[test]
fn shell_declaration_and_structured_message_encoding_preserve_tool_free_shape() {
    let cfg = cfg("http://127.0.0.1:1/v1");
    let declaration = shell_tool_declaration("bash", "/pinned/work");
    assert_eq!(declaration["type"], "function");
    assert_eq!(declaration["function"]["name"], SHELL_TOOL_NAME);
    let description = declaration["function"]["description"].as_str().unwrap();
    assert!(description.contains("bash"));
    assert!(description.contains("/pinned/work"));
    assert!(description.contains("cwd defaults to the pinned invocation directory"));
    assert!(description.contains("timeout_s defaults to 300"));
    assert!(description.contains("honoured as given"));
    assert!(description.contains(
        "Calls in one response run in parallel. Only group independent commands; run dependent ones in later responses."
    ));
    assert!(!description.contains("clamped to 600"));
    assert!(!description.contains("defaults to 120"));
    assert!(!description.contains("executable"));
    assert!(!description.contains("environment"));
    let schema = &declaration["function"]["parameters"];
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["required"], json!(["command"]));
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["properties"]["command"]["type"], "string");
    assert_eq!(schema["properties"]["cwd"]["type"], "string");
    assert_eq!(schema["properties"]["timeout_s"]["type"], "integer");
    assert_eq!(schema["properties"]["timeout_s"]["minimum"], 1);
    assert_eq!(
        schema["properties"].as_object().unwrap().len(),
        3,
        "no extra shell overrides are advertised"
    );

    let old = build_request_body(&cfg, &[ChatMessage::user("hello".to_string())]);
    let native_free = build_native_request_body(&cfg, &[Message::user("hello")], None);
    assert_eq!(old, native_free);
    assert!(native_free.get("tools").is_none());
    assert_eq!(native_free["stream"], true);
    assert_eq!(native_free["stream_options"]["include_usage"], true);
    assert!(native_free.get("usage").is_none());
    assert_eq!(
        request_body_bytes(&cfg, &[ChatMessage::user("hello".to_string())]),
        native_request_body_bytes(&cfg, &[Message::user("hello")], None)
    );

    let with_shell = build_native_request_body(
        &cfg,
        &[Message::user("hello")],
        Some(("bash", "/pinned/work")),
    );
    assert_eq!(with_shell["tools"], json!([declaration]));
    assert_eq!(with_shell["tools"].as_array().unwrap().len(), 1);

    let call_a = NativeCall {
        provider_call_id: "call_a".into(),
        name: "shell".into(),
        arguments_json: r#"{"command":"echo alpha"}"#.into(),
        ordinal: 0,
        provider_index: 4,
        extras: Default::default(),
        function_extras: Default::default(),
        decoded_arguments: decode_shell_arguments(r#"{"command":"echo alpha"}"#)
            .map(ai::NativeArguments::Shell)
            .map_err(gev_ai::client::CallArgumentError::InvalidArguments),
    };
    let call_b = NativeCall {
        provider_call_id: "call_b".into(),
        name: "shell".into(),
        arguments_json: r#"{"command":"echo beta"}"#.into(),
        ordinal: 1,
        provider_index: 9,
        extras: Default::default(),
        function_extras: Default::default(),
        decoded_arguments: decode_shell_arguments(r#"{"command":"echo beta"}"#)
            .map(ai::NativeArguments::Shell)
            .map_err(gev_ai::client::CallArgumentError::InvalidArguments),
    };
    let replay = ReasoningReplay {
        reasoning_content: Some("think".into()),
        reasoning_details: Some(vec![
            json!({"type":"reasoning.text","text":"think","index":0}),
        ]),
        ..Default::default()
    };
    let messages = vec![
        Message::system("sys"),
        Message::user("q"),
        Message::assistant(
            Some("commentary".into()),
            Some(replay),
            vec![call_b, call_a],
        ),
        Message::tool_results(vec![
            ToolResult {
                provider_call_id: "call_a".into(),
                invocation_id: gev_ai::client::InvocationId(1),
                status: gev_ai::client::ToolStatus::Succeeded,
                error: None,
                bounded_text: "[gev executed: exit 0]\nalpha".into(),
                artifact: None,
            },
            ToolResult {
                provider_call_id: "call_b".into(),
                invocation_id: gev_ai::client::InvocationId(2),
                status: gev_ai::client::ToolStatus::Succeeded,
                error: None,
                bounded_text: "[gev executed: exit 0]\nbeta".into(),
                artifact: None,
            },
        ]),
        Message::assistant(None, None, vec![]),
    ];
    let body = build_native_request_body(&cfg, &messages, Some(("sh", "/work")));
    let wire = body["messages"].as_array().unwrap();
    assert_eq!(wire.len(), 6);
    assert_eq!(wire[0]["role"], "system");
    assert_eq!(wire[1]["role"], "user");
    assert_eq!(wire[2]["role"], "assistant");
    assert_eq!(wire[2]["content"], "commentary");
    assert_eq!(wire[2]["reasoning_content"], "think");
    assert_eq!(wire[2]["reasoning_details"][0]["text"], "think");
    assert_eq!(wire[2]["tool_calls"][0]["id"], "call_a");
    assert_eq!(wire[2]["tool_calls"][1]["id"], "call_b");
    assert_eq!(wire[2]["tool_calls"][0]["type"], "function");
    assert_eq!(wire[2]["tool_calls"][0]["function"]["name"], "shell");
    assert_eq!(
        wire[2]["tool_calls"][0]["function"]["arguments"],
        r#"{"command":"echo alpha"}"#
    );
    assert_eq!(wire[3]["role"], "tool");
    assert_eq!(wire[3]["tool_call_id"], "call_a");
    assert_eq!(wire[3]["content"], "[gev executed: exit 0]\nalpha");
    assert!(wire[3].get("name").is_none());
    assert_eq!(wire[4]["tool_call_id"], "call_b");
    assert_eq!(wire[5]["role"], "assistant");
    assert_eq!(wire[5]["content"], "");
    assert!(wire[5].get("tool_calls").is_none());
    assert!(wire[5].get("reasoning_content").is_none());
}

#[test]
fn shell_argument_decoding_is_strict() {
    let valid =
        decode_shell_arguments(r#"{"command":"  echo hi  ","cwd":"/tmp/work","timeout_s":5}"#)
            .unwrap();
    assert_eq!(valid.command, "  echo hi  ");
    assert_eq!(valid.cwd.as_deref(), Some("/tmp/work"));
    assert_eq!(valid.timeout_s, Some(5));
    let empty = decode_shell_arguments(r#"{"command":""}"#).unwrap();
    assert_eq!(empty.command, "");
    assert_eq!(empty.cwd, None);
    assert_eq!(empty.timeout_s, None);
    let empty_cwd = decode_shell_arguments(r#"{"command":"x","cwd":""}"#).unwrap();
    assert_eq!(empty_cwd.cwd.as_deref(), Some(""));

    for bad in [
        "not json",
        "[]",
        "{}",
        r#"{"command":1}"#,
        r#"{"command":null}"#,
        r#"{"command":"x","cwd":1}"#,
        r#"{"command":"x","cwd":null}"#,
        r#"{"command":"x","timeout_s":0}"#,
        r#"{"command":"x","timeout_s":-1}"#,
        r#"{"command":"x","timeout_s":1.5}"#,
        r#"{"command":"x","timeout_s":"1"}"#,
        r#"{"command":"x","timeout_s":null}"#,
        r#"{"command":"x","unknown":true}"#,
        r#"{"command":"a","command":"b"}"#,
    ] {
        assert!(
            decode_shell_arguments(bad).is_err(),
            "arguments should be rejected: {bad}"
        );
    }
    // Command size and embedded NUL are not argument-decoding checks.
    let huge = json!({"command": "x".repeat(200 * 1024)}).to_string();
    assert!(decode_shell_arguments(&huge).is_ok());
    assert!(decode_shell_arguments(r#"{"command":"a\u0000b","cwd":"c\u0000d"}"#).is_ok());
    let duplicate = decode_shell_arguments(r#"{"command":"a","command":"b"}"#).unwrap_err();
    assert!(duplicate.contains("duplicate JSON field"));
}

#[test]
fn split_frames_assemble_a_complete_batch_and_check_request_wire() {
    let arguments = json!({"command": "echo alpha", "cwd": "/tmp/work"}).to_string();
    let payloads = [
        choice_event(json!({"reasoning_content": "Let\n"}), None),
        choice_event(json!({"reasoning_content": "me\n"}), None),
        choice_event(json!({"reasoning_content": "think.\n\nNext\n"}), None),
        choice_event(json!({"reasoning_content": "paragraph"}), None),
        choice_event(json!({"content": "Working."}), None),
        choice_event(
            call_delta(
                0,
                Some("call_a"),
                Some("function"),
                Some("shell"),
                Some(&arguments),
            ),
            None,
        ),
        choice_event(json!({}), Some("tool_calls")),
        event(
            json!({"choices": [], "usage": {"prompt_tokens": 12, "completion_tokens": 4, "cost": 0.001}}),
        ),
    ];
    let response = sse_response(&payloads, true);
    let echo_cut = find(&response, b"echo alpha").unwrap() + 5;
    let done_cut = find(&response, b"[DONE]").unwrap() + 3;
    let parts = split_at(response, vec![12, echo_cut, done_cut]);
    let stub = start_stub(StubScript::close_parts(parts, Duration::from_millis(10)));
    let events = run_native(&stub);
    let response = completed(&events);
    assert_eq!(response.text, "Working.");
    assert_eq!(response.reasoning, "Let\nme\nthink.\n\nNext\nparagraph");
    assert_eq!(response.calls.len(), 1);
    let call = &response.calls[0];
    assert_eq!(call.provider_call_id, "call_a");
    assert_eq!(call.name, "shell");
    assert_eq!(call.arguments_json, arguments);
    assert_eq!(call.ordinal, 0);
    let decoded = decoded_shell(call);
    assert_eq!(decoded.command, "echo alpha");
    assert_eq!(decoded.cwd.as_deref(), Some("/tmp/work"));
    assert_eq!(
        response
            .reasoning_replay
            .as_ref()
            .unwrap()
            .reasoning_content
            .as_deref(),
        Some("Let\nme\nthink.\n\nNext\nparagraph")
    );
    assert_eq!(response.finish_reason.as_deref(), Some("tool_calls"));
    let usage = response.usage.as_ref().unwrap();
    assert_eq!(usage.prompt_tokens, Some(12));
    assert_eq!(usage.completion_tokens, Some(4));
    assert_eq!(usage.cost, Some(0.001));
    assert!(!events.iter().any(|e| matches!(e, AiEvent::Done { .. })));

    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(body["model"], "stub/model");
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"]["include_usage"], true);
    assert!(body.get("usage").is_none());
    assert_eq!(body["tools"].as_array().unwrap().len(), 1);
    assert_eq!(body["tools"][0]["function"]["name"], "shell");
    assert_eq!(
        body["tools"][0]["function"]["parameters"]["additionalProperties"],
        false
    );
    drop(requests);
    stub.finish();
}

#[test]
fn native_edit_fragments_are_typed_and_malformed_slots_keep_their_ids_and_errors() {
    let arguments = r#"{"path":"fixture.txt","edits":[{"old":"original","new":"changed λ"}]}"#;
    let fragment = arguments.find("changed").unwrap();
    let mut frames = vec![
        choice_event(
            call_delta(
                0,
                Some("edit-provider-id"),
                Some("function"),
                Some("edit"),
                Some(&arguments[..fragment]),
            ),
            None,
        ),
        choice_event(
            call_delta(0, None, None, None, Some(&arguments[fragment..])),
            None,
        ),
    ];
    let too_many = json!({"path":"a","edits":vec![json!({"old":"a", "new":"b"}); 33]}).to_string();
    let invalid = [
        (r#"["a",[]]"#, "expected an object"),
        (r#"{"path":42,"edits":[]}"#, "expected a string"),
        (r#"{"path":"a","old":"a","new":"b"}"#, "Wrap the pair"),
        (
            r#"{"path":"a","edits":{"old":"a","new":"b"}}"#,
            "must be an array",
        ),
        (r#"{"path":"a","edits":[["a","b"]]}"#, "expected an object"),
        (
            r#"{"path":"a","edits":[{"oldText":"a","new":"b"}]}"#,
            "Use \"old\" and \"new\"",
        ),
        (
            r#"{"path":"a","edits":[{"old_string":"a","new":"b"}]}"#,
            "Use \"old\" and \"new\"",
        ),
        (
            r#"{"path":"a","edits":[{"old":"a","new":null}]}"#,
            "expected a string",
        ),
        (
            r#"{"path":"a","edits":[{"old":"a","old":"b","new":"c"}]}"#,
            "duplicate field `old`",
        ),
        (
            r#"{"path":"a","edits":[],"edits":[]}"#,
            "duplicate field `edits`",
        ),
        (
            r#"{"path":"a","edits":[{"old":"a","new":"b","extra":true}]}"#,
            "unknown field `extra`",
        ),
        (
            r#"{"path":"a","edits":[{"old":"a"}]}"#,
            "missing \"new\"",
        ),
        (r#"{"path":"a","edits":[]}"#, "1–32 pairs"),
        (too_many.as_str(), "1–32 pairs"),
    ];
    for (index, (bad, _)) in invalid.iter().enumerate() {
        let id = format!("invalid-edit-{index}");
        frames.push(choice_event(
            call_delta(
                index as u64 + 1,
                Some(&id),
                Some("function"),
                Some("edit"),
                Some(bad),
            ),
            None,
        ));
    }
    frames.push(choice_event(json!({}), Some("tool_calls")));
    let response = sse_response(&frames, true);
    let utf8_cut = find(&response, "λ".as_bytes()).unwrap() + 1;
    let stub = start_stub(StubScript::close_parts(
        split_at(response, vec![utf8_cut]),
        Duration::from_millis(10),
    ));
    let events = run_native(&stub);
    let calls = &completed(&events).calls;
    assert_eq!(calls.len(), invalid.len() + 1);
    assert_eq!(calls[0].provider_call_id, "edit-provider-id");
    assert_eq!(calls[0].arguments_json, arguments);
    assert!(matches!(
        &calls[0].decoded_arguments,
        Ok(NativeArguments::Edit(_))
    ));
    for (index, (call, (bad, expected))) in calls[1..].iter().zip(invalid).enumerate() {
        assert_eq!(call.provider_call_id, format!("invalid-edit-{index}"));
        assert_eq!(call.arguments_json, bad);
        assert!(
            matches!(&call.decoded_arguments, Err(CallArgumentError::InvalidArguments(reason)) if reason.contains(expected)),
            "{:?}",
            call.decoded_arguments
        );
    }
    stub.finish();
}

#[test]
fn native_edit_files_bounds_and_strict_nested_arguments() {
    use gev_ai::client::EditArguments;

    let entry = json!({"path":"file.txt","edits":[{"old":"one","new":"two"}]});
    let valid = [
        json!({"files":[entry.clone()]}),
        json!({"files":[entry.clone()],"op":"replace"}),
        json!({"files":vec![entry.clone();8]}),
    ];
    let invalid = [
        (r#"{"files":[]}"#.into(), "Supply 1–8 entries"),
        (
            json!({"files":vec![entry.clone();9]}).to_string(),
            "Supply 1–8 entries",
        ),
        (
            json!({"files":[entry.clone()],"path":"file.txt"}).to_string(),
            "Use either top-level path and edits",
        ),
        (
            json!({"files":[entry.clone()],"edits":entry["edits"]}).to_string(),
            "Use either top-level path and edits",
        ),
        (
            json!({"files":[entry.clone()],"op":"inspect"}).to_string(),
            "Field \x60files\x60 is not allowed",
        ),
        (r#"{"files":null}"#.into(), "files array"),
        (r#"{"files":[null]}"#.into(), "files[1]"),
        (r#"{"files":"DO-NOT-ECHO"}"#.into(), "files array"),
        (r#"{"files":["DO-NOT-ECHO"]}"#.into(), "files[1]"),
        (r#"{"files":[["a",[]]]}"#.into(), "files[1]"),
        (r#"{"files":[{"path":null,"edits":[]}]}"#.into(), "files[1]"),
        (
            r#"{"files":[{"path":"a","edits":null}]}"#.into(),
            "files[1]",
        ),
        (
            r#"{"files":[{"path":"a","edits":[]}]}"#.into(),
            "1–32 replacement pairs",
        ),
        (
            json!({"files":[{"path":"file.txt","edits":vec![entry["edits"][0].clone();33]}]})
                .to_string(),
            "1–32 pairs",
        ),
        (
            r#"{"files":[{"path":"a","path":"b","edits":[]}]}"#.into(),
            "Keep exactly one value for path",
        ),
        (
            r#"{"files":[{"path":"a","edits":[{"old":"a","old":"b","new":"c"}]}]}"#.into(),
            "duplicate field \x60old\x60",
        ),
        (
            r#"{"files":[{"path":"a","unknown":"DO-NOT-ECHO","edits":[]}]}"#.into(),
            "Remove unexpected field",
        ),
        (
            r#"{"files":[{"path":"a","edits":[{"old":"a","new":"b"}]}],"files":[]}"#.into(),
            "duplicate field \x60files\x60",
        ),
    ];
    let calls: Vec<_> = valid
        .iter()
        .map(Value::to_string)
        .chain(invalid.iter().map(|(bad, _)| bad.clone()))
        .enumerate()
        .map(|(index, args)| {
            choice_event(
                call_delta(
                    index as u64,
                    Some(&format!("edit-{index}")),
                    Some("function"),
                    Some("edit"),
                    Some(&args),
                ),
                None,
            )
        })
        .chain([choice_event(json!({}), Some("tool_calls"))])
        .collect();
    let (events, stub) = run_response(sse_response(&calls, true));
    let calls = &completed(&events).calls;
    assert_eq!(calls.len(), valid.len() + invalid.len());
    for (call, count) in calls.iter().zip([1, 1, 8]) {
        assert!(
            matches!(&call.decoded_arguments, Ok(NativeArguments::Edit(EditArguments::Files(files))) if files.len() == count)
        );
    }
    for (call, (_, expected)) in calls[valid.len()..].iter().zip(&invalid) {
        assert!(
            matches!(&call.decoded_arguments, Err(CallArgumentError::InvalidArguments(reason)) if reason.contains(expected) && !reason.contains("DO-NOT-ECHO")),
            "{:?}",
            call.decoded_arguments
        );
    }
    stub.finish();
}

#[test]
fn native_create_arguments_keep_exact_content_and_refuse_mixed_forms() {
    use gev_ai::client::EditArguments;
    let valid = [
        json!({"op":"create","path":"new.txt","content":""}).to_string(),
        json!({"content":"\u{feff}λ\r\nend","path":"new.txt","op":"create"}).to_string(),
    ];
    let invalid = [
        (r#"{"path":"a","content":"CANARY"}"#, "set op to create"),
        (
            r#"{"op":"replace","path":"a","content":"CANARY"}"#,
            "remove content",
        ),
        (r#"{"op":"create","content":""}"#, "Create requires a path"),
        (
            r#"{"op":"create","path":"a"}"#,
            "Create requires string content",
        ),
        (
            r#"{"op":"create","path":"a","content":null}"#,
            "expected a string",
        ),
        (
            r#"{"op":"create","path":"a","content":{"CANARY":1}}"#,
            "expected a string",
        ),
        (
            r#"{"op":"create","path":"a","content":"","edits":[{"old":"x","new":"y"}]}"#,
            "Create accepts only op, path and content",
        ),
        (
            r#"{"op":"create","path":"a","content":"","files":[{"path":"a","edits":[{"old":"x","new":"y"}]}]}"#,
            "Create accepts only op, path and content",
        ),
        (
            r#"{"op":"create","path":"a","content":"","source":{"path":"a","start":1,"end":1}}"#,
            "Create accepts only op, path and content",
        ),
        (
            r#"{"op":"create","path":"a","content":"","new":"CANARY"}"#,
            "Create accepts only op, path and content",
        ),
        (
            r#"{"op":"inspect","content":"CANARY","source":{"path":"a","start":1,"end":1,"first":"x","last":"x"}}"#,
            "is not allowed for inspect",
        ),
        (
            r#"{"op":"create","path":"a","content":"","content":"CANARY"}"#,
            "duplicate field",
        ),
        (
            r#"{"op":"create","path":"a","content":"","extra":"CANARY"}"#,
            "unknown edit field",
        ),
    ];
    let frames: Vec<_> = valid
        .iter()
        .map(String::as_str)
        .chain(invalid.iter().map(|(args, _)| *args))
        .enumerate()
        .map(|(index, args)| {
            choice_event(
                call_delta(
                    index as u64,
                    Some(&format!("new-{index}")),
                    Some("function"),
                    Some("edit"),
                    Some(args),
                ),
                None,
            )
        })
        .chain([choice_event(json!({}), Some("tool_calls"))])
        .collect();
    let (events, stub) = run_response(sse_response(&frames, true));
    let calls = &completed(&events).calls;
    assert_eq!(calls.len(), valid.len() + invalid.len());
    for (call, args) in calls.iter().zip(&valid) {
        assert_eq!(&call.arguments_json, args);
        assert!(matches!(
            call.decoded_arguments,
            Ok(NativeArguments::Edit(EditArguments::Create(_)))
        ));
    }
    for (call, (_, expected)) in calls[valid.len()..].iter().zip(invalid) {
        assert!(
            matches!(&call.decoded_arguments, Err(CallArgumentError::InvalidArguments(reason))
            if reason.contains(expected) && !reason.contains("CANARY")),
            "{:?}",
            call.decoded_arguments
        );
    }
    stub.finish();
}

#[test]
fn interleaved_multi_call_response_orders_by_index_and_repeats_identity_aliases() {
    let payloads = [
        choice_event(json!({"content": "Working."}), None),
        choice_event(
            call_delta(
                1,
                Some("call_b"),
                Some("function"),
                Some("shell"),
                Some(r#"{"command":"echo "#),
            ),
            None,
        ),
        choice_event(
            call_delta(
                0,
                Some("call_a"),
                Some("function"),
                Some("shell"),
                Some(r#"{"command":"echo "#),
            ),
            None,
        ),
        choice_event(
            call_delta(
                1,
                Some("call_b"),
                Some("function"),
                Some("shell"),
                Some(r#"beta"}"#),
            ),
            None,
        ),
        choice_event(
            call_delta(
                0,
                Some("call_a"),
                Some("function"),
                Some("shell"),
                Some(r#"alpha"}"#),
            ),
            None,
        ),
        choice_event(json!({}), Some("tool_calls")),
        event(
            json!({"choices": [], "usage": {"prompt_tokens": 20, "completion_tokens": 7, "cost": 0.002}}),
        ),
    ];
    let (events, stub) = run_response(sse_response(&payloads, true));
    let response = completed(&events);
    assert_eq!(response.text, "Working.");
    assert_eq!(response.calls.len(), 2);
    assert_eq!(response.calls[0].provider_call_id, "call_a");
    assert_eq!(response.calls[0].ordinal, 0);
    assert_eq!(
        decoded_shell(&response.calls[0]).command,
        "echo alpha"
    );
    assert_eq!(response.calls[1].provider_call_id, "call_b");
    assert_eq!(response.calls[1].ordinal, 1);
    assert_eq!(
        decoded_shell(&response.calls[1]).command,
        "echo beta"
    );
    let usage = response.usage.as_ref().unwrap();
    assert_eq!(usage.prompt_tokens, Some(20));
    assert_eq!(usage.completion_tokens, Some(7));
    assert_eq!(usage.cost, Some(0.002));
    stub.finish();
}

#[test]
fn reasoning_aliases_do_not_duplicate_displayed_text_and_usage_trailer_is_collected() {
    let details_one = json!([{"type": "reasoning.text", "text": "plan", "index": 0}]);
    let details_two = json!([{"type": "reasoning.summary", "summary": "more", "index": 0}]);
    let payloads = [
        choice_event(
            json!({
                "reasoning": "plan",
                "reasoning_content": "plan",
                "reasoning_details": details_one
            }),
            None,
        ),
        choice_event(
            json!({
                "reasoning": " more",
                "reasoning_content": " more",
                "reasoning_details": details_two
            }),
            None,
        ),
        choice_event(json!({"content": "hello"}), None),
        choice_event(json!({}), Some("stop")),
        event(
            json!({"choices": [], "usage": {"prompt_tokens": 3, "completion_tokens": 2, "cost": 0.0001}}),
        ),
    ];
    let (events, stub) = run_response(sse_response(&payloads, true));
    let completed_reasoning = events
        .iter()
        .filter_map(|event| match event {
            AiEvent::Reasoning(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert_eq!(completed_reasoning, "plan more");
    let response = completed(&events);
    assert_eq!(response.text, "hello");
    assert_eq!(response.reasoning, "plan more");
    assert_eq!(response.calls.len(), 0);
    let replay = response.reasoning_replay.as_ref().unwrap();
    assert_eq!(replay.reasoning_content.as_deref(), Some("plan more"));
    assert_eq!(
        replay.reasoning_details.as_ref().unwrap(),
        &vec![
            json!({"type": "reasoning.text", "text": "plan", "index": 0}),
            json!({"type": "reasoning.summary", "summary": "more", "index": 0}),
        ]
    );
    let usage = response.usage.as_ref().unwrap();
    assert_eq!(usage.prompt_tokens, Some(3));
    assert_eq!(usage.completion_tokens, Some(2));
    assert_eq!(usage.cost, Some(0.0001));
    stub.finish();
}

#[test]
fn schedule_schema_and_argument_decoding_are_strict() {
    let declaration = ai::schedule_tool_declaration();
    let function = &declaration["function"];
    assert_eq!(function["name"], "schedule");
    let description = function["description"].as_str().unwrap();
    for guidance in [
        "Use this tool for delayed execution, recurring tasks, periodic monitoring, and work that must continue after the current session or terminal closes.",
        "Do not implement these tasks using sleep loops, background processes, or external schedulers.",
        "For immediate work, use shell directly.",
        "run a shell command for deterministic work, or run an agent prompt when a later turn needs judgment.",
        "If the requested feedback channel is unavailable, use gev notify and tell the user; do not silently substitute.",
        "Jobs run detached in the submitting directory without a terminal.",
        "Agent prompts must be self-contained.",
        "Agent turns using stored provider keys require an interval with max_runs. Set max_runs to 1 to run once.",
    ] {
        assert!(description.contains(guidance), "missing {guidance:?} in {description}");
    }
    assert_eq!(
        function["parameters"]["properties"]["delay"],
        json!({
            "type": "integer", "minimum": 1, "maximum": 86400
        })
    );
    assert_eq!(
        function["parameters"]["properties"]["action"]["enum"],
        json!(["tada"])
    );
    assert_eq!(function["parameters"]["properties"]["interval"]["maximum"], 86400);
    assert_eq!(function["parameters"]["properties"]["command"]["maxLength"], 8192);
    assert_eq!(function["parameters"]["properties"]["prompt"]["maxLength"], 32768);
    assert_eq!(function["parameters"]["additionalProperties"], false);

    let inputs = [
        r#"{"delay":1,"action":"tada"}"#,
        r#"{"delay":86400,"action":"tada"}"#,
        r#"{"interval":3,"max_runs":2,"command":"echo ready"}"#,
        r#"{"delay":1,"prompt":"Review the CI result"}"#,
        r#"{"delay":0,"action":"tada"}"#,
        r#"{"delay":86401,"action":"tada"}"#,
        r#"{"delay":-1,"action":"tada"}"#,
        r#"{"delay":1.0,"action":"tada"}"#,
        r#"{"delay":"1","action":"tada"}"#,
        r#"{"delay":1,"action":"Tada"}"#,
        r#"{"delay":1,"action":{"tada":null}}"#,
        r#"{"delay":1,"action":"tada","extra":0}"#,
        r#"{"delay":1,"delay":2,"action":"tada"}"#,
        r#"{"delay":1,"action":"tada","action":"tada"}"#,
        r#"{"delay":1}"#,
        r#"{"action":"tada"}"#,
        r#"{"delay":1,"interval":1,"command":"echo ready"}"#,
        r#"{"delay":1,"max_runs":1,"command":"echo ready"}"#,
        r#"{"delay":1,"action":"tada","command":"echo ready"}"#,
        r#"{"interval":1,"max_runs":1001,"command":"echo ready"}"#,
        r#"{"interval":1,"max_runs":0,"command":"echo ready"}"#,
        r#"{"interval":1,"max_runs":null,"command":"echo ready"}"#,
        r#"{"delay":1,"command":"  "}"#,
        r#"{"delay":1,"prompt":"  "}"#,
        r#"{"delay":1,"prompt":null}"#,
        r#"{"delay":1,"command":"echo hello","prompt":"Review CI"}"#,
        r#"{"delay":1,"action":"tada","prompt":"Review CI"}"#,
    ];
    let mut payloads: Vec<_> = inputs
        .iter()
        .enumerate()
        .map(|(index, args)| {
            choice_event(
                call_delta(
                    index as u64,
                    Some(&format!("job{index}")),
                    Some("function"),
                    Some("schedule"),
                    Some(args),
                ),
                None,
            )
        })
        .collect();
    payloads.push(choice_event(json!({}), Some("tool_calls")));
    let (events, stub) = run_response(sse_response(&payloads, true));
    let calls = &completed(&events).calls;
    assert_eq!(calls.len(), inputs.len());
    for (call, seconds) in calls.iter().zip([1, 86400]) {
        let ai::NativeArguments::Schedule(args) = call.decoded_arguments.as_ref().unwrap() else {
            panic!("expected schedule arguments");
        };
        assert_eq!(args.delay_seconds(), seconds);
    }
    let ai::NativeArguments::Schedule(args) = calls[2].decoded_arguments.as_ref().unwrap() else {
        panic!("expected repeat schedule arguments");
    };
    assert_eq!(args.clone().into_parts(), (
        gev_ai::schedule::ScheduleTrigger::Every { interval: 3, max_runs: Some(2) },
        gev_ai::schedule::ScheduleAction::Command("echo ready".into()),
    ));
    let ai::NativeArguments::Schedule(args) = calls[3].decoded_arguments.as_ref().unwrap() else {
        panic!("expected a scheduled agent turn");
    };
    assert_eq!(args.clone().into_parts(), (
        gev_ai::schedule::ScheduleTrigger::Once { delay: 1 },
        gev_ai::schedule::ScheduleAction::Prompt("Review the CI result".into()),
    ));
    let mut prompt = "é".repeat(16_384);
    assert!(gev_ai::schedule::validate_prompt(&prompt).is_ok());
    prompt.push('x');
    assert!(gev_ai::schedule::validate_prompt(&prompt).is_err());
    for call in &calls[4..] {
        assert!(
            matches!(
                call.decoded_arguments,
                Err(ai::CallArgumentError::InvalidArguments(_))
            ),
            "{call:?}"
        );
    }
    stub.finish();
}

#[test]
fn malformed_arguments_and_unknown_calls_are_correlated_slot_errors() {
    let payloads = [
        choice_event(
            call_delta(
                0,
                Some("call_good"),
                Some("function"),
                Some("shell"),
                Some(r#"{"command":"echo ok"}"#),
            ),
            None,
        ),
        choice_event(
            call_delta(
                1,
                Some("call_bad_json"),
                Some("function"),
                Some("shell"),
                Some(r#"{"command":"#),
            ),
            None,
        ),
        choice_event(
            call_delta(
                2,
                Some("call_unknown"),
                Some("function"),
                Some("other"),
                Some(r#"{"command":"x"}"#),
            ),
            None,
        ),
        choice_event(
            call_delta(
                3,
                Some("call_bad_schema"),
                Some("function"),
                Some("shell"),
                Some(r#"{"command":"x","unknown":1}"#),
            ),
            None,
        ),
        choice_event(
            call_delta(
                4,
                Some("call_dup_json"),
                Some("function"),
                Some("shell"),
                Some(r#"{"command":"a","command":"b"}"#),
            ),
            None,
        ),
        choice_event(json!({}), Some("tool_calls")),
    ];
    let (events, stub) = run_response(sse_response(&payloads, true));
    let response = completed(&events);
    assert_eq!(response.calls.len(), 5);
    assert_eq!(
        decoded_shell(&response.calls[0]).command,
        "echo ok"
    );
    assert!(response.calls[1]
        .decoded_arguments
        .as_ref()
        .unwrap_err().to_string()
        .contains("invalid JSON"));
    assert_eq!(response.calls[1].arguments_json, r#"{"command":"#);
    assert!(response.calls[2]
        .decoded_arguments
        .as_ref()
        .unwrap_err().to_string()
        .contains("unknown tool 'other'"));
    assert!(response.calls[3]
        .decoded_arguments
        .as_ref()
        .unwrap_err().to_string()
        .contains("unknown field 'unknown'"));
    assert!(response.calls[4]
        .decoded_arguments
        .as_ref()
        .unwrap_err().to_string()
        .contains("duplicate JSON field"));
    stub.finish();
}

#[test]
fn duplicate_and_ambiguous_call_identities_block_the_batch() {
    let duplicate_ids = [
        choice_event(
            call_delta(
                0,
                Some("call_dup"),
                Some("function"),
                Some("shell"),
                Some(r#"{"command":"a"}"#),
            ),
            None,
        ),
        choice_event(
            call_delta(
                1,
                Some("call_dup"),
                Some("function"),
                Some("shell"),
                Some(r#"{"command":"b"}"#),
            ),
            None,
        ),
        choice_event(json!({}), Some("tool_calls")),
    ];
    assert_failure_response(
        sse_response(&duplicate_ids, true),
        "duplicate provider call id",
    );

    let changed_id = [
        choice_event(
            call_delta(
                0,
                Some("call_a"),
                Some("function"),
                Some("shell"),
                Some("{"),
            ),
            None,
        ),
        choice_event(call_delta(0, Some("call_b"), None, None, Some("}")), None),
        choice_event(json!({}), Some("tool_calls")),
    ];
    assert_failure_response(
        sse_response(&changed_id, true),
        "ambiguous provider call id",
    );

    let changed_name = [
        choice_event(
            call_delta(
                0,
                Some("call_a"),
                Some("function"),
                Some("shell"),
                Some("{"),
            ),
            None,
        ),
        choice_event(call_delta(0, None, None, Some("other"), Some("}")), None),
        choice_event(json!({}), Some("tool_calls")),
    ];
    assert_failure_response(sse_response(&changed_name, true), "ambiguous function name");
}

#[test]
fn malformed_wire_calls_and_sse_data_block_the_batch() {
    let missing_index = event(json!({
        "choices": [{"delta": {"tool_calls": [{
            "id": "call_a",
            "type": "function",
            "function": {"name": "shell", "arguments": "{\"command\":\"x\"}"}
        }]}}]
    }));
    assert_failure_response(sse_response(&[missing_index], true), "missing index");

    let wrong_arguments_type = event(json!({
        "choices": [{"delta": {"tool_calls": [{
            "index": 0,
            "id": "call_a",
            "type": "function",
            "function": {"name": "shell", "arguments": 5}
        }]}}]
    }));
    assert_failure_response(
        sse_response(&[wrong_arguments_type], true),
        "arguments must be a string",
    );

    let unsupported_type = event(json!({
        "choices": [{"delta": {"tool_calls": [{
            "index": 0,
            "id": "call_a",
            "type": "custom",
            "function": {"name": "shell", "arguments": "{\"command\":\"x\"}"}
        }]}}]
    }));
    assert_failure_response(
        sse_response(&[unsupported_type], true),
        "unsupported tool call type",
    );

    let valid_call = choice_event(
        call_delta(
            0,
            Some("call_a"),
            Some("function"),
            Some("shell"),
            Some(r#"{"command":"x"}"#),
        ),
        None,
    );
    assert_failure_response(
        sse_response(&[valid_call.clone(), "not-json".to_string()], true),
        "malformed SSE data",
    );

    let legacy_delta = choice_event(
        json!({"function_call": {"name": "shell", "arguments": "{}"}}),
        None,
    );
    assert_failure_response(sse_response(&[legacy_delta], true), "legacy function_call");

    let missing_identity = [
        choice_event(
            call_delta(0, None, Some("function"), Some("shell"), Some("{}")),
            None,
        ),
        choice_event(json!({}), Some("tool_calls")),
    ];
    assert_failure_response(
        sse_response(&missing_identity, true),
        "missing provider call id",
    );

    let missing_type = [
        choice_event(
            call_delta(0, Some("call_a"), None, Some("shell"), Some("{}")),
            None,
        ),
        choice_event(json!({}), Some("tool_calls")),
    ];
    assert_failure_response(sse_response(&missing_type, true), "missing function type");
}

#[test]
fn partial_batch_admits_zero_calls() {
    let complete_call_without_done = [
        choice_event(
            call_delta(
                0,
                Some("call_a"),
                Some("function"),
                Some("shell"),
                Some(r#"{"command":"echo alpha"}"#),
            ),
            None,
        ),
        choice_event(json!({}), Some("tool_calls")),
    ];
    assert_failure_response(sse_response(&complete_call_without_done, false), "[DONE]");

    let partial_call_clean_eof = [choice_event(
        call_delta(
            0,
            Some("call_a"),
            Some("function"),
            Some("shell"),
            Some(r#"{"command":"echo"#),
        ),
        None,
    )];
    assert_failure_response(
        sse_response(&partial_call_clean_eof, false),
        "finish_reason",
    );

    let valid_call = choice_event(
        call_delta(
            0,
            Some("call_a"),
            Some("function"),
            Some("shell"),
            Some(r#"{"command":"ok"}"#),
        ),
        None,
    );
    let malformed_second = choice_event(
        call_delta(1, Some("call_b"), Some("function"), None, Some("{}")),
        None,
    );
    let mixed = [
        valid_call,
        malformed_second,
        choice_event(json!({}), Some("tool_calls")),
    ];
    assert_failure_response(sse_response(&mixed, true), "missing function name");
}

#[test]
fn clean_eof_text_answer_completes_and_broken_eof_blocks_completion() {
    let clean_payloads = [
        choice_event(json!({"content": "final answer"}), None),
        choice_event(json!({}), Some("stop")),
    ];
    let (events, stub) = run_response(sse_response(&clean_payloads, false));
    let response = completed(&events);
    assert_eq!(response.text, "final answer");
    assert!(response.calls.is_empty());
    assert_eq!(response.finish_reason.as_deref(), Some("stop"));
    stub.finish();

    let mut broken_body = b"data: {\"choices\":[{\"delta\":{\"content\":\"par".to_vec();
    let declared = broken_body.len();
    broken_body.extend_from_slice(b"");
    let response = http_response(200, "OK", "text/event-stream", declared, &broken_body);
    assert_failure_response(response, "truncated SSE frame");

    let mut body = sse_payloads(&clean_payloads, false);
    body.extend_from_slice(b"data: {\"choices\":[{\"delta\":{\"content\":\"tail");
    let response = http_response(200, "OK", "text/event-stream", body.len() + 50, &body);
    let (events, stub) = run_response(response);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, AiEvent::Completed(_))),
        "broken EOF must not admit completion: {events:?}"
    );
    let message = error_text(&events);
    assert!(
        message.contains("stream broke") || message.contains("truncated SSE frame"),
        "broken EOF should surface as a stream/frame error: {message}"
    );
    stub.finish();
}

#[test]
fn truncation_and_terminal_failures_block_partial_tool_batches() {
    let tool_call = choice_event(
        call_delta(
            0,
            Some("call_a"),
            Some("function"),
            Some("shell"),
            Some(r#"{"command":"echo alpha"}"#),
        ),
        None,
    );
    let truncated = [tool_call.clone(), choice_event(json!({}), Some("length"))];
    assert_failure_response(
        sse_response(&truncated, true),
        "tool call batch requires finish_reason 'tool_calls'",
    );

    let filtered = [
        choice_event(json!({"content": "partial"}), None),
        choice_event(json!({}), Some("content_filter")),
    ];
    assert_failure_response(
        sse_response(&filtered, true),
        "response ended with finish_reason 'content_filter'",
    );

    let stop_with_call = [tool_call.clone(), choice_event(json!({}), Some("stop"))];
    assert_failure_response(
        sse_response(&stop_with_call, true),
        "tool call batch requires finish_reason 'tool_calls'",
    );

    let legacy = [choice_event(json!({}), Some("function_call"))];
    assert_failure_response(sse_response(&legacy, true), "legacy function_call");
}

#[test]
fn cancellation_returns_without_completed_event_and_closes_the_socket() {
    let payloads = [
        choice_event(json!({"content": "partial"}), None),
        choice_event(
            call_delta(
                0,
                Some("call_a"),
                Some("function"),
                Some("shell"),
                Some(r#"{"command":"echo"#),
            ),
            None,
        ),
    ];
    let body = sse_payloads(&payloads, false);
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len() + 100
    )
    .into_bytes();
    let stub = start_stub(StubScript::hold(vec![head, body]));
    let cfg = cfg(&stub.base_url);
    let body = native_request_body_bytes(
        &cfg,
        &[Message::user("run it")],
        Some(("bash", "/pinned/work")),
    );
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = spawn_native_request(cfg, None, body, tx, cancel.clone(), true, None, None);
    let first = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("provisional event arrives");
    assert!(
        matches!(first, AiEvent::Token(ref text) if text == "partial"),
        "got {first:?}"
    );
    let cancelled_at = Instant::now();
    cancel.store(true, Ordering::Relaxed);
    while !handle.is_finished() {
        assert!(
            cancelled_at.elapsed() < Duration::from_secs(2),
            "native request worker must cancel within the bound"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    handle.join().unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !stub.socket_closed() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        stub.socket_closed(),
        "the provider observes the socket close at cancellation"
    );
    let mut trailing = Vec::new();
    while let Ok(event) = rx.try_recv() {
        trailing.push(event);
    }
    assert!(
        trailing.is_empty(),
        "cancellation sends no terminal event or admitted batch: {trailing:?}"
    );
    stub.finish();
}

#[test]
fn bounded_allocations_reject_oversized_wire_data_without_admitting_calls() {
    // Oversized SSE frame (just over the line bound, terminated at EOF).
    let prefix = "data: {\"choices\":[{\"delta\":{\"content\":\"";
    let suffix = "\"}}]}\n";
    let fill = MAX_NATIVE_SSE_LINE_BYTES + 100 - prefix.len() - suffix.len();
    let frame_body = format!("{prefix}{}{suffix}", "x".repeat(fill)).into_bytes();
    assert!(frame_body.len() > MAX_NATIVE_SSE_LINE_BYTES);
    let response = http_response(
        200,
        "OK",
        "text/event-stream",
        frame_body.len(),
        &frame_body,
    );
    assert_failure_response(response, "SSE frame exceeds");

    // Oversized tool arguments in one frame below the SSE line bound.
    let arguments = json!({
        "command": "x".repeat(MAX_NATIVE_ARGUMENTS_BYTES + 100)
    })
    .to_string();
    let arguments_event = event(json!({
        "choices": [{"delta": {"tool_calls": [{
            "index": 0,
            "id": "call_a",
            "type": "function",
            "function": {"name": "shell", "arguments": arguments}
        }]}}]
    }));
    let arguments_body = format!("data: {arguments_event}\n").into_bytes();
    assert!(arguments_body.len() < MAX_NATIVE_SSE_LINE_BYTES);
    let response = http_response(
        200,
        "OK",
        "text/event-stream",
        arguments_body.len(),
        &arguments_body,
    );
    assert_failure_response(response, "tool arguments exceed");

    // Too many calls in one batch.
    let calls: Vec<Value> = (0..=MAX_NATIVE_CALLS)
        .map(|index| {
            call_delta(
                index as u64,
                Some(&format!("call_{index}")),
                Some("function"),
                Some("shell"),
                Some("{}"),
            )["tool_calls"][0]
                .clone()
        })
        .collect();
    let calls_event = event(json!({
        "choices": [{"delta": {"tool_calls": calls}}]
    }));
    let calls_body = format!("data: {calls_event}\n").into_bytes();
    let response = http_response(
        200,
        "OK",
        "text/event-stream",
        calls_body.len(),
        &calls_body,
    );
    assert_failure_response(response, "call bound");

    // Oversized reasoning accumulation.
    let reasoning_event = event(json!({
        "choices": [{"delta": {
            "reasoning_content": "r".repeat(MAX_NATIVE_REASONING_BYTES + 100)
        }}]
    }));
    let reasoning_body = format!("data: {reasoning_event}\n").into_bytes();
    assert!(reasoning_body.len() < MAX_NATIVE_SSE_LINE_BYTES);
    let response = http_response(
        200,
        "OK",
        "text/event-stream",
        reasoning_body.len(),
        &reasoning_body,
    );
    assert_failure_response(response, "reasoning exceeds");

    // Oversized response text accumulation.
    let text_event = event(json!({
        "choices": [{"delta": {
            "content": "t".repeat(MAX_NATIVE_TEXT_BYTES + 100)
        }}]
    }));
    let text_body = format!("data: {text_event}\n").into_bytes();
    assert!(text_body.len() < MAX_NATIVE_SSE_LINE_BYTES);
    let response = http_response(200, "OK", "text/event-stream", text_body.len(), &text_body);
    assert_failure_response(response, "response text exceeds");

    // Oversized declared provider error body is rejected before reading.
    let head = format!(
        "HTTP/1.1 500 Internal Server Error\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        MAX_NATIVE_ERROR_BODY_BYTES + 1
    )
    .into_bytes();
    let (events, stub) = run_response(head);
    let message = error_text(&events);
    assert!(message.contains("HTTP 500"), "{message}");
    assert!(message.contains("exceeds the response bound"), "{message}");
    assert!(!events.iter().any(|e| matches!(e, AiEvent::Completed(_))));
    stub.finish();
}

#[test]
fn deltas_after_finish_reason_block_the_batch_while_same_chunk_finish_is_accepted() {
    let complete_call = choice_event(
        call_delta(
            0,
            Some("call_a"),
            Some("function"),
            Some("shell"),
            Some(r#"{"command":"echo alpha"}"#),
        ),
        None,
    );
    let finish_tool_calls = choice_event(json!({}), Some("tool_calls"));
    let late_call = choice_event(
        call_delta(
            1,
            Some("call_b"),
            Some("function"),
            Some("shell"),
            Some(r#"{"command":"echo late"}"#),
        ),
        None,
    );
    assert_failure_response(
        sse_response(&[complete_call.clone(), finish_tool_calls, late_call], true),
        "non-empty delta arrived after finish_reason",
    );

    let late_content = [
        choice_event(json!({"content": "hi"}), None),
        choice_event(json!({}), Some("stop")),
        choice_event(json!({"content": " late"}), None),
    ];
    assert_failure_response(
        sse_response(&late_content, true),
        "non-empty delta arrived after finish_reason",
    );

    let late_reasoning = [
        choice_event(json!({"content": "hi"}), None),
        choice_event(json!({}), Some("stop")),
        choice_event(json!({"reasoning_content": "late thought"}), None),
    ];
    assert_failure_response(
        sse_response(&late_reasoning, true),
        "non-empty delta arrived after finish_reason",
    );

    let same_chunk = [choice_event(
        call_delta(
            0,
            Some("call_a"),
            Some("function"),
            Some("shell"),
            Some(r#"{"command":"echo same"}"#),
        ),
        Some("tool_calls"),
    )];
    let (events, stub) = run_response(sse_response(&same_chunk, true));
    let response = completed(&events);
    assert_eq!(response.calls.len(), 1);
    assert_eq!(
        decoded_shell(&response.calls[0]).command,
        "echo same"
    );
    stub.finish();

    let legal_trailers = [
        same_chunk[0].clone(),
        choice_event(json!({}), Some("tool_calls")),
        choice_event(json!({}), None),
        event(json!({"choices": [], "usage": {"prompt_tokens": 2, "completion_tokens": 1}})),
    ];
    let (events, stub) = run_response(sse_response(&legal_trailers, true));
    let response = completed(&events);
    assert_eq!(response.calls.len(), 1);
    assert_eq!(response.usage.as_ref().unwrap().prompt_tokens, Some(2));
    stub.finish();
}

#[test]
fn duplicate_json_keys_in_native_sse_frames_block_the_batch() {
    let duplicate_id = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_first","id":"call_second","type":"function","function":{"name":"shell","arguments":"{\"command\":\"x\"}"}}]}}]}"#.to_string();
    assert_failure_response(
        sse_response(
            &[duplicate_id, choice_event(json!({}), Some("tool_calls"))],
            true,
        ),
        "duplicate JSON field",
    );

    let duplicate_finish_reason =
        r#"{"choices":[{"delta":{},"finish_reason":"stop","finish_reason":"tool_calls"}]}"#
            .to_string();
    assert_failure_response(
        sse_response(&[duplicate_finish_reason], true),
        "duplicate JSON field",
    );
}

#[test]
fn leading_utf8_bom_is_stripped_on_the_native_path() {
    let payloads = [choice_event(json!({"content": "hello"}), Some("stop"))];
    let mut body = vec![0xEF, 0xBB, 0xBF];
    body.extend(sse_payloads(&payloads, true));
    let response = http_response(200, "OK", "text/event-stream", body.len(), &body);
    let (events, stub) = run_response(response);
    let response = completed(&events);
    assert_eq!(response.text, "hello");
    assert_eq!(response.finish_reason.as_deref(), Some("stop"));
    stub.finish();

    let call_payloads = [choice_event(
        call_delta(
            0,
            Some("call_a"),
            Some("function"),
            Some("shell"),
            Some(r#"{"command":"echo ok"}"#),
        ),
        Some("tool_calls"),
    )];
    let mut body = vec![0xEF, 0xBB, 0xBF];
    body.extend(sse_payloads(&call_payloads, true));
    let response = http_response(200, "OK", "text/event-stream", body.len(), &body);
    let body_start = find(&response, b"\r\n\r\n").unwrap() + 4;
    let parts = split_at(response, vec![body_start + 1, body_start + 2]);
    let stub = start_stub(StubScript::close_parts(parts, Duration::from_millis(5)));
    let events = run_native(&stub);
    let response = completed(&events);
    assert_eq!(response.calls.len(), 1);
    assert_eq!(response.calls[0].provider_call_id, "call_a");
    stub.finish();
}

#[test]
fn nonzero_choice_index_blocks_the_batch_and_zero_index_is_accepted() {
    let nonzero = event(json!({
        "choices": [{"index": 1, "delta": {"content": "wrong"}}]
    }));
    assert_failure_response(sse_response(&[nonzero], true), "unsupported choice index 1");

    let non_integer = event(json!({
        "choices": [{"index": "0", "delta": {"content": "wrong"}}]
    }));
    assert_failure_response(sse_response(&[non_integer], true), "choice index must be 0");

    let zero_payloads = [
        event(json!({
            "choices": [{"index": 0, "delta": {"content": "ok"}}]
        })),
        event(json!({
            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]
        })),
    ];
    let (events, stub) = run_response(sse_response(&zero_payloads, true));
    let response = completed(&events);
    assert_eq!(response.text, "ok");
    assert_eq!(response.finish_reason.as_deref(), Some("stop"));
    stub.finish();
}

#[test]
fn production_wire_rejects_empty_and_non_sse_tool_turns_and_unsolicited_calls() {
    for body in [
        "",
        "<html>upstream unavailable</html>",
        r#"{"choices":[{"message":{"content":"not streamed"},"finish_reason":"stop"}]}"#,
        "data: [DONE]\n\n",
    ] {
        let response = http_response(200, "OK", "text/plain", body.len(), body.as_bytes());
        let (events, stub) = run_response(response);
        assert!(events.iter().any(|event| matches!(event, AiEvent::Error(_))));
        assert!(!events.iter().any(|event| matches!(event, AiEvent::Completed(_))));
        stub.finish();
    }
    let response = sse_response(
        &[choice_event(
            call_delta(0, Some("id"), Some("function"), Some("shell"), Some("{}")),
            Some("tool_calls"),
        )],
        true,
    );
    let stub = start_stub(StubScript::close(response));
    let events = run_native_with(&stub, &[Message::user("tool-free")], None);
    assert_batch_error(&events, "unsolicited tool call");
    stub.finish();

    let response = sse_response(&[choice_event(json!({}), Some("stop"))], true);
    let (events, stub) = run_response(response);
    assert!(completed(&events).text.is_empty());
    assert_eq!(completed(&events).finish_reason.as_deref(), Some("stop"));
    stub.finish();
}

#[test]
fn production_wire_preserves_aliases_cumulative_details_and_provider_fields() {
    let detail = json!({"type": "reasoning.encrypted", "data": "opaque", "index": 0});
    let second = json!({"type": "reasoning.text", "text": "tail", "index": 1});
    let payloads = [
        choice_event(json!({
            "reasoning": "alias only",
            "channel": "analysis",
            "reasoning_details": [detail],
            "provider_specific_fields": {"thought_signature": "assistant signature"},
        }), None),
        choice_event(json!({
            "reasoning": " alias tail", "reasoning_content": "different canonical carrier",
            "reasoning_details": [detail, second],
            "tool_calls": [{
                "index": 7, "id": "call_signed", "type": "function",
                "extra_content": {"google": {"thought_signature": "call signature"}},
                "function": {"name": "shell", "arguments": "{\"command\":\"echo ok\"}"},
            }],
        }), Some("tool_calls")),
        event(json!({"choices": [], "usage": {
            "prompt_tokens": 17,
            "padding": "x".repeat(gev_ai::client::MAX_USAGE_RAW_BYTES),
        }})),
    ];
    let (events, stub) = run_response(sse_response(&payloads, true));
    let response = completed(&events);
    assert_eq!(response.reasoning, "alias onlydifferent canonical carrier");
    assert_eq!(response.calls[0].provider_index, 7);
    assert_eq!(response.usage.as_ref().unwrap().prompt_tokens, Some(17));
    assert!(response.usage.as_ref().unwrap().raw.is_none());
    let wire = build_native_request_body(&cfg(&stub.base_url), &[Message::assistant(
        Some(response.text.clone()), response.reasoning_replay.clone(), response.calls.clone()
    )], Some(("sh", "/tmp")));
    let assistant = &wire["messages"][0];
    assert_eq!(assistant["reasoning"], "alias only alias tail");
    assert_eq!(assistant["reasoning_content"], "different canonical carrier");
    assert_eq!(assistant["reasoning_details"], json!([detail, second]));
    assert_eq!(assistant["channel"], "analysis");
    assert_eq!(assistant["provider_specific_fields"]["thought_signature"], "assistant signature");
    assert_eq!(assistant["tool_calls"][0]["extra_content"]["google"]["thought_signature"], "call signature");
    stub.finish();
}

#[test]
fn groq_replay_drops_response_only_channel_and_keeps_other_provider_fields() {
    let replay = ReasoningReplay {
        reasoning: Some("plan".into()),
        extras: [
            ("channel".to_string(), json!("analysis")),
            ("provider_specific_fields".to_string(), json!({"thought_signature": "keep"})),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    let messages = [Message::assistant(Some(String::new()), Some(replay), Vec::new())];

    let groq = cfg("https://api.groq.com/openai/v1");
    let wire = build_native_request_body(&groq, &messages, Some(("bash", "/work")));
    let assistant = &wire["messages"][0];
    assert!(assistant.get("channel").is_none());
    assert_eq!(assistant["reasoning"], "plan");
    assert_eq!(assistant["provider_specific_fields"]["thought_signature"], "keep");

    let other = cfg("https://api.example.test/v1");
    let wire = build_native_request_body(&other, &messages, Some(("bash", "/work")));
    let assistant = &wire["messages"][0];
    assert_eq!(assistant["channel"], "analysis");
    assert_eq!(assistant["provider_specific_fields"]["thought_signature"], "keep");
}

#[test]
fn production_wire_bounds_chunked_error_bodies_and_cross_fragment_allocations() {
    let part = "x".repeat(MAX_NATIVE_ERROR_BODY_BYTES / 2);
    let chunk = format!("{:x}\r\n{part}\r\n", part.len());
    let mut wire = b"HTTP/1.1 500 Internal Server Error\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
    for _ in 0..3 {
        wire.extend_from_slice(chunk.as_bytes());
    }
    wire.extend_from_slice(b"0\r\n\r\n");
    assert_failure_response(wire, "error body exceeds");

    let fragment = "x".repeat(MAX_NATIVE_ARGUMENTS_BYTES / 2 + 1);
    let payloads = [
        choice_event(call_delta(0, Some("id"), Some("function"), Some("shell"), Some(&fragment)), None),
        choice_event(call_delta(0, None, None, None, Some(&fragment)), Some("tool_calls")),
    ];
    assert_failure_response(sse_response(&payloads, true), "tool arguments exceed");

    for (id, name, message) in [
        ("i".repeat(gev_ai::client::MAX_NATIVE_ID_BYTES + 1), "shell".into(), "id is empty or exceeds"),
        ("id".into(), "n".repeat(gev_ai::client::MAX_NATIVE_NAME_BYTES + 1), "function name is empty or exceeds"),
    ] {
        let response = sse_response(&[choice_event(
            call_delta(0, Some(&id), Some("function"), Some(&name), Some("{}")),
            Some("tool_calls"),
        )], true);
        assert_failure_response(response, message);
    }
}
