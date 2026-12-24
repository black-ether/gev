use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use super::config::{AiConfig, AuthMethod};
use super::protocol::{
    decode_shell_arguments, need_line, request_body_bytes, AiEvent, ChatMessage,
    CompletedResponse, NativeCall, ReasoningReplay, Usage, MAX_NATIVE_ARGUMENTS_BYTES,
    MAX_NATIVE_CALLS, MAX_NATIVE_REASONING_BYTES, MAX_NATIVE_TEXT_BYTES, SHELL_TOOL_NAME,
};

/// Native SSE line/frame and non-2xx error-body allocation bounds.
pub const MAX_NATIVE_SSE_LINE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_NATIVE_ERROR_BODY_BYTES: usize = 64 * 1024;

/// Spawn the streaming request on a worker thread.
/// Events arrive on `tx`; setting `cancel` makes the
/// worker exit promptly and terminates the local
/// transport — even if the provider has gone silent
/// mid-stream or the connection is still being
/// established (PG3 G7) — and exit silently (the
/// caller owns the cancelled UI state).
pub fn spawn_request(
    cfg: AiConfig,
    key: Option<String>,
    messages: Vec<ChatMessage>,
    tx: Sender<AiEvent>,
    cancel: Arc<AtomicBool>,
) {
    let body = request_body_bytes(&cfg, &messages);
    spawn_request_traced(cfg, key, body, tx, cancel, None);
}

/// `spawn_request` with the body already built (see
/// `request_body_bytes`) and an optional research-log
/// trace: when present, the worker records the
/// request's end (timings, verbatim usage, the
/// assembled response) before its terminal event is
/// sent, so the log's order matches the panel's.
pub fn spawn_request_traced(
    cfg: AiConfig,
    key: Option<String>,
    body: Vec<u8>,
    tx: Sender<AiEvent>,
    cancel: Arc<AtomicBool>,
    trace: Option<crate::ailog::RequestTrace>,
) -> std::thread::JoinHandle<()> {
    spawn_request_traced_with_facts(cfg, key, body, tx, cancel, trace, None)
}

/// `spawn_request_traced` with a facts cell the
/// worker publishes the observed HTTP status and
/// usage into (see [`RequestFacts`]).
pub fn spawn_request_traced_with_facts(
    cfg: AiConfig,
    key: Option<String>,
    body: Vec<u8>,
    tx: Sender<AiEvent>,
    cancel: Arc<AtomicBool>,
    trace: Option<crate::ailog::RequestTrace>,
    facts: Option<RequestFacts>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        run_request(
            &cfg,
            key.as_deref(),
            &body,
            &tx,
            &cancel,
            trace,
            facts.as_ref(),
        );
    })
}

/// Spawn a structured native request on a worker thread. This is the
/// fixture-access seam before production activation: existing
/// tool-free callers keep using `spawn_request*` and receive `Done`.
pub fn spawn_native_request(
    cfg: AiConfig,
    key: Option<String>,
    body: Vec<u8>,
    tx: Sender<AiEvent>,
    cancel: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let outcome = run_stream(
            &cfg,
            key.as_deref(),
            &body,
            &tx,
            &cancel,
            None,
            StreamMode::Native,
        );
        if outcome.cancelled {
            return;
        }
        if let Some(error) = outcome.error {
            let _ = tx.send(AiEvent::Error(error));
            return;
        }
        match outcome.completed {
            Some(response) => {
                let _ = tx.send(AiEvent::Completed(*response));
            }
            None => {
                let _ = tx.send(AiEvent::Error(
                    "request failed: the native response did not complete".to_string(),
                ));
            }
        }
    })
}

/// How one request ended, as the worker observed it:
/// the facts the terminal `AiEvent` is built from and
/// the research logger records.
struct ReqOutcome {
    /// The HTTP status, when a response arrived.
    status: Option<u16>,
    /// Send → stream end (or error).
    duration_ms: u64,
    /// Send → first delta carrying reasoning or
    /// content, when one arrived.
    ttft_ms: Option<u64>,
    usage: Option<Usage>,
    /// The assembled answer text — or, for a non-2xx
    /// response, the provider's error body.
    content: String,
    /// The assembled reasoning text.
    reasoning: String,
    /// The user-facing error, when the request failed.
    error: Option<String>,
    /// The user cancelled (or the receiver went
    /// away): no terminal event is sent.
    cancelled: bool,
    /// The stream ended early: `content`/`reasoning`
    /// are what arrived before the end.
    partial: bool,
    /// The validated native response, when a native
    /// request completed cleanly.
    completed: Option<Box<CompletedResponse>>,
}

impl ReqOutcome {
    fn failed(
        started: std::time::Instant,
        status: Option<u16>,
        error: String,
        content: String,
    ) -> ReqOutcome {
        ReqOutcome {
            status,
            duration_ms: started.elapsed().as_millis() as u64,
            ttft_ms: None,
            usage: None,
            content,
            reasoning: String::new(),
            error: Some(error),
            cancelled: false,
            partial: false,
            completed: None,
        }
    }

    fn cancelled(started: std::time::Instant, partial: ReqPartial) -> ReqOutcome {
        ReqOutcome {
            status: partial.status,
            duration_ms: started.elapsed().as_millis() as u64,
            ttft_ms: partial.ttft_ms,
            usage: partial.usage,
            content: partial.content,
            reasoning: partial.reasoning,
            error: None,
            cancelled: true,
            partial: true,
            completed: None,
        }
    }
}

/// The stream state a cancellation interrupts.
#[derive(Default)]
struct ReqPartial {
    status: Option<u16>,
    ttft_ms: Option<u64>,
    usage: Option<Usage>,
    content: String,
    reasoning: String,
    native: Option<NativeAssembly>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StreamMode {
    Legacy,
    Native,
}

fn run_request(
    cfg: &AiConfig,
    key: Option<&str>,
    body: &[u8],
    tx: &Sender<AiEvent>,
    cancel: &AtomicBool,
    trace: Option<crate::ailog::RequestTrace>,
    facts: Option<&RequestFacts>,
) {
    let outcome = run_stream(cfg, key, body, tx, cancel, facts, StreamMode::Legacy);
    if let Some(facts) = facts {
        facts.record_timing(outcome.duration_ms, outcome.ttft_ms);
    }
    if let Some(t) = trace {
        // C2 classification: a NEED line is recorded
        // as an executed retrieval request only when
        // the turn's NEED capability was enabled.
        // Disabled, the same text is syntactic NEED
        // text — an ordinary final answer — and no
        // `need` is recorded for it.
        let need_line = if outcome.error.is_none()
            && t.need_enabled
            && (!t.logger.is_embedded() || outcome.content.len() <= 4 * 1024 * 1024)
        {
            need_line(&outcome.content)
        } else {
            None
        };
        t.logger.record_end(crate::ailog::BorrowedEnd {
            host_timing: false,
            turn_id: t.turn_id,
            request_id: t.request_id,
            outcome: if outcome.cancelled {
                "cancelled"
            } else if outcome.error.is_some() {
                "error"
            } else {
                "completed"
            },
            status: outcome.status,
            duration_ms: outcome.duration_ms,
            time_to_first_token_ms: outcome.ttft_ms,
            usage: outcome.usage.as_ref().and_then(|u| u.raw.as_ref()),
            error: outcome.error.as_deref(),
            response: Some((
                &outcome.content,
                &outcome.reasoning,
                need_line,
                outcome.partial,
            )),
        });
    }
    if outcome.cancelled {
        return;
    }
    match outcome.error {
        Some(e) => {
            let _ = tx.send(AiEvent::Error(e));
        }
        None => {
            let _ = tx.send(AiEvent::Done {
                usage: outcome.usage,
            });
        }
    }
}

/// Facts the request worker publishes as it observes
/// them, so a host-side cancellation claim
/// (`Session::cancel`) records the real HTTP status
/// and usage instead of claiming `status: None` for a
/// request whose headers had already arrived (E2
/// B2.4). The worker remains the exact recorder when
/// it claims `request_end` itself; this cell also exposes transport timing before trace I/O.
#[derive(Clone, Default)]
pub struct RequestFacts {
    inner: Arc<std::sync::Mutex<RequestFactsInner>>,
}

#[derive(Default)]
struct RequestFactsInner {
    status: Option<u16>,
    usage: Option<serde_json::Value>,
    timing: Option<(u64, Option<u64>)>,
}

impl RequestFacts {
    pub fn new() -> RequestFacts {
        RequestFacts::default()
    }

    pub fn status(&self) -> Option<u16> {
        self.inner.lock().ok().and_then(|f| f.status)
    }

    pub fn usage(&self) -> Option<serde_json::Value> {
        self.inner.lock().ok().and_then(|f| f.usage.clone())
    }

    pub(crate) fn record_timing(&self, duration_ms: u64, ttft_ms: Option<u64>) {
        if let Ok(mut f) = self.inner.lock() {
            f.timing = Some((duration_ms, ttft_ms));
        }
    }

    pub(crate) fn observation(&self) -> (Option<(u64, Option<u64>)>, Option<Usage>) {
        let f = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (f.timing, f.usage.as_ref().map(Usage::from_provider))
    }

    fn record_status(&self, status: u16) {
        if let Ok(mut f) = self.inner.lock() {
            f.status = Some(status);
        }
    }

    pub(crate) fn record_usage(&self, usage: serde_json::Value) {
        if let Ok(mut f) = self.inner.lock() {
            f.usage = Some(usage);
        }
    }
}

/// How often the async request loop re-checks the
/// cancel flag while an await is pending: the
/// granularity of the cancellation bound (PG3/G7).
/// The documented execution-release bound after
/// cancellation is **2 seconds** — from the cancel
/// taking effect to the worker's return (which, since
/// G7, implies the local transport socket is closed),
/// and in daemon mode to the execution slot's release
/// and the Released event — regardless of provider
/// silence, including during connection establishment.
/// Measured locally against silent-provider fixtures;
/// the bound carries the margin for loaded CI runners.
/// The pre-existing 600 s total request cap still
/// bounds a request nobody cancels.
const CANCEL_POLL: Duration = Duration::from_millis(10);

async fn cancel_wait(cancel: &AtomicBool) {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        tokio::time::sleep(CANCEL_POLL).await;
    }
}

/// Race one await against cancellation. `None` means
/// cancelled: the future is dropped, which drops the
/// in-flight request/response and closes the local
/// transport socket — the genuine termination G7
/// exists for. Partial state lives outside the raced
/// futures, so cancellation never discards the facts
/// already accumulated.
async fn race_cancel<T>(
    cancel: &AtomicBool,
    fut: impl std::future::Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        _ = cancel_wait(cancel) => None,
        value = fut => Some(value),
    }
}

enum SendOutcome {
    Response(reqwest::Response),
    Cancelled,
    Failed(String),
}

/// Send the model request (following redirects only
/// under the non-stored discipline), racing every
/// await against cancellation.
#[allow(clippy::too_many_arguments)]
async fn send_model_request(
    client: &reqwest::Client,
    cfg: &AiConfig,
    key: Option<&str>,
    body: &[u8],
    cancel: &AtomicBool,
    deadline: std::time::Instant,
) -> SendOutcome {
    // Redirect discipline (A6e-E4, preserved under
    // G7): for stored-auth requests redirects are
    // disabled outright — a redirect response surfaces
    // as the error it is and neither the credential
    // nor the request content reaches a second origin.
    // Other auth methods follow up to 10 redirects,
    // but the Authorization header is withheld from
    // every redirected call (ureq's
    // `RedirectAuthHeaders::Never` behaviour, which
    // reqwest's own policy does not reproduce for
    // same-host redirects — hence the manual loop with
    // reqwest's redirect handling disabled), and no
    // Referer is added. 301/302/303 convert to a
    // bodyless GET; 307/308 resend the body without
    // the credential.
    let mut url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let mut method = reqwest::Method::POST;
    let mut send_body = true;
    let mut send_auth = true;
    for hop in 0..=10usize {
        if cancel.load(Ordering::Relaxed) {
            return SendOutcome::Cancelled;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return SendOutcome::Failed(
                "request failed: operation timed out".to_string(),
            );
        }
        let mut req = client
            .request(method.clone(), &url)
            .timeout(remaining)
            .header("HTTP-Referer", "https://github.com/black-ether/gev")
            .header("X-Title", "gev");
        if send_body {
            req = req
                .header("Content-Type", "application/json")
                .body(body.to_vec());
        }
        if send_auth {
            if let Some(key) = key {
                req = req.header("Authorization", format!("Bearer {key}"));
            }
        }
        let resp = match race_cancel(cancel, req.send()).await {
            None => return SendOutcome::Cancelled,
            Some(Err(e)) => return SendOutcome::Failed(friendly_reqwest_error(&e)),
            Some(Ok(resp)) => resp,
        };
        let status = resp.status().as_u16();
        let redirect = matches!(status, 301 | 302 | 303 | 307 | 308)
            && cfg.auth != AuthMethod::Stored
            && resp.headers().contains_key(reqwest::header::LOCATION);
        if !redirect {
            return SendOutcome::Response(resp);
        }
        if hop == 10 {
            return SendOutcome::Failed(
                "request failed: too many redirects".to_string(),
            );
        }
        let location = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let next = match resp.url().join(&location) {
            Ok(next) => next,
            Err(_) => {
                return SendOutcome::Failed(
                    "request failed: invalid redirect location".to_string(),
                )
            }
        };
        drop(resp);
        if matches!(status, 301 | 302 | 303) {
            method = reqwest::Method::GET;
            send_body = false;
        }
        send_auth = false;
        url = next.to_string();
    }
    unreachable!("the redirect loop returns within 11 hops")
}

#[derive(Default)]
struct PartialNativeCall {
    provider_call_id: Option<String>,
    kind: Option<String>,
    name: Option<String>,
    arguments_json: String,
}

#[derive(Default)]
struct NativeAssembly {
    calls: BTreeMap<usize, PartialNativeCall>,
    finish_reason: Option<String>,
    done_seen: bool,
    reasoning_content: String,
    reasoning_details: Vec<serde_json::Value>,
    reasoning_bytes: usize,
    arguments_bytes: usize,
}

impl NativeAssembly {
    fn set_finish_reason(&mut self, reason: String) -> Result<(), String> {
        if let Some(existing) = &self.finish_reason {
            if existing != &reason {
                return Err(format!(
                    "conflicting finish_reason values: '{existing}' and '{reason}'"
                ));
            }
        } else {
            self.finish_reason = Some(reason);
        }
        Ok(())
    }

    fn ingest_tool_call(&mut self, item: &serde_json::Value) -> Result<(), String> {
        let Some(object) = item.as_object() else {
            return Err("malformed tool call delta: expected an object".to_string());
        };
        let index_value = object
            .get("index")
            .ok_or_else(|| "malformed tool call delta: missing index".to_string())?;
        let index_u64 = index_value.as_u64().ok_or_else(|| {
            "malformed tool call delta: index must be a non-negative integer".to_string()
        })?;
        let index = usize::try_from(index_u64)
            .map_err(|_| "malformed tool call delta: index out of range".to_string())?;
        if !self.calls.contains_key(&index) && self.calls.len() >= MAX_NATIVE_CALLS {
            return Err(format!(
                "tool call count exceeds the {} call bound",
                MAX_NATIVE_CALLS
            ));
        }
        let call = self.calls.entry(index).or_default();
        if let Some(kind) = object.get("type").filter(|v| !v.is_null()) {
            let kind = kind
                .as_str()
                .ok_or_else(|| "malformed tool call delta: type must be a string".to_string())?;
            if kind != "function" {
                return Err(format!(
                    "unsupported tool call type '{kind}': only function calls are supported"
                ));
            }
            if let Some(existing) = &call.kind {
                if existing != kind {
                    return Err("ambiguous tool call type on one index".to_string());
                }
            } else {
                call.kind = Some(kind.to_string());
            }
        }
        if let Some(id) = object.get("id").filter(|v| !v.is_null()) {
            let id = id
                .as_str()
                .ok_or_else(|| "malformed tool call delta: id must be a string".to_string())?;
            if id.is_empty() {
                return Err("malformed tool call delta: id must not be empty".to_string());
            }
            if let Some(existing) = &call.provider_call_id {
                if existing != id {
                    return Err(format!(
                        "ambiguous provider call id on index {index}: '{existing}' and '{id}'"
                    ));
                }
            } else {
                call.provider_call_id = Some(id.to_string());
            }
        }
        if let Some(function) = object.get("function").filter(|v| !v.is_null()) {
            let function = function.as_object().ok_or_else(|| {
                "malformed tool call delta: function must be an object".to_string()
            })?;
            if let Some(name) = function.get("name").filter(|v| !v.is_null()) {
                let name = name.as_str().ok_or_else(|| {
                    "malformed tool call delta: function name must be a string".to_string()
                })?;
                if name.is_empty() {
                    return Err(
                        "malformed tool call delta: function name must not be empty".to_string()
                    );
                }
                if let Some(existing) = &call.name {
                    if existing != name {
                        return Err(format!(
                            "ambiguous function name on index {index}: '{existing}' and '{name}'"
                        ));
                    }
                } else {
                    call.name = Some(name.to_string());
                }
            }
            if let Some(arguments) = function.get("arguments").filter(|v| !v.is_null()) {
                let arguments = arguments.as_str().ok_or_else(|| {
                    "malformed tool call delta: arguments must be a string".to_string()
                })?;
                let next = self
                    .arguments_bytes
                    .checked_add(arguments.len())
                    .ok_or_else(|| "tool arguments exceed the allocation bound".to_string())?;
                if next > MAX_NATIVE_ARGUMENTS_BYTES {
                    return Err(format!(
                        "tool arguments exceed the {} byte bound",
                        MAX_NATIVE_ARGUMENTS_BYTES
                    ));
                }
                self.arguments_bytes = next;
                call.arguments_json.push_str(arguments);
            }
        }
        Ok(())
    }

    fn push_reasoning_content(&mut self, text: &str) -> Result<(), String> {
        let next = self
            .reasoning_bytes
            .checked_add(text.len())
            .ok_or_else(|| "reasoning exceeds the allocation bound".to_string())?;
        if next > MAX_NATIVE_REASONING_BYTES {
            return Err(format!(
                "reasoning exceeds the {} byte bound",
                MAX_NATIVE_REASONING_BYTES
            ));
        }
        self.reasoning_bytes = next;
        self.reasoning_content.push_str(text);
        Ok(())
    }

    fn push_reasoning_details(&mut self, details: &serde_json::Value) -> Result<(), String> {
        let Some(items) = details.as_array() else {
            return Err("malformed reasoning_details: expected an array".to_string());
        };
        for item in items {
            let encoded_len = serde_json::to_vec(item)
                .map_err(|e| format!("malformed reasoning_details: {e}"))?
                .len();
            let next = self
                .reasoning_bytes
                .checked_add(encoded_len)
                .ok_or_else(|| "reasoning exceeds the allocation bound".to_string())?;
            if next > MAX_NATIVE_REASONING_BYTES {
                return Err(format!(
                    "reasoning exceeds the {} byte bound",
                    MAX_NATIVE_REASONING_BYTES
                ));
            }
            self.reasoning_bytes = next;
            self.reasoning_details.push(item.clone());
        }
        Ok(())
    }

    fn finish(
        self,
        text: String,
        reasoning: String,
        usage: Option<Usage>,
    ) -> Result<CompletedResponse, String> {
        let has_calls = !self.calls.is_empty();
        if self.finish_reason.as_deref() == Some("function_call") {
            return Err("legacy function_call responses are unsupported".to_string());
        }
        if has_calls {
            if self.finish_reason.as_deref() != Some("tool_calls") {
                return Err(format!(
                    "tool call batch requires finish_reason 'tool_calls', got {}",
                    self.finish_reason
                        .as_deref()
                        .map(|r| format!("'{r}'"))
                        .unwrap_or_else(|| "none".to_string())
                ));
            }
            if !self.done_seen {
                return Err("tool call batch requires the [DONE] terminator".to_string());
            }
        } else {
            match self.finish_reason.as_deref() {
                Some("stop") | None => {}
                Some("tool_calls") => {
                    return Err("finish_reason 'tool_calls' had no calls".to_string());
                }
                Some(other) => {
                    return Err(format!("response ended with finish_reason '{other}'"));
                }
            }
        }
        let mut calls = Vec::new();
        if has_calls {
            let mut seen_ids: HashSet<&str> = HashSet::new();
            for (index, call) in &self.calls {
                let Some(provider_call_id) = call.provider_call_id.as_deref() else {
                    return Err(format!(
                        "malformed tool call at index {index}: missing provider call id"
                    ));
                };
                if provider_call_id.is_empty() {
                    return Err(format!(
                        "malformed tool call at index {index}: empty provider call id"
                    ));
                }
                if !seen_ids.insert(provider_call_id) {
                    return Err(format!(
                        "duplicate provider call id '{provider_call_id}'"
                    ));
                }
                if call.kind.as_deref() != Some("function") {
                    return Err(format!(
                        "malformed tool call at index {index}: missing function type"
                    ));
                }
                let Some(name) = call.name.as_deref() else {
                    return Err(format!(
                        "malformed tool call at index {index}: missing function name"
                    ));
                };
                if name.is_empty() {
                    return Err(format!(
                        "malformed tool call at index {index}: empty function name"
                    ));
                }
                let decoded_arguments = if name == SHELL_TOOL_NAME {
                    decode_shell_arguments(&call.arguments_json)
                } else {
                    Err(format!("unknown tool '{name}'"))
                };
                calls.push(NativeCall {
                    provider_call_id: provider_call_id.to_string(),
                    name: name.to_string(),
                    arguments_json: call.arguments_json.clone(),
                    ordinal: calls.len(),
                    decoded_arguments,
                });
            }
        }
        let reasoning_replay = if !self.reasoning_content.is_empty()
            || !self.reasoning_details.is_empty()
        {
            Some(ReasoningReplay {
                reasoning_content: (!self.reasoning_content.is_empty())
                    .then_some(self.reasoning_content),
                reasoning_details: (!self.reasoning_details.is_empty())
                    .then_some(self.reasoning_details),
            })
        } else {
            None
        };
        Ok(CompletedResponse {
            text,
            reasoning,
            reasoning_replay,
            calls,
            finish_reason: self.finish_reason,
            usage,
        })
    }
}

enum LineFlow {
    Continue,
    Done,
    Cancelled,
    Failed(ReqOutcome),
}

/// Process one SSE line into the partial state,
/// forwarding deltas to the host. Cancellation is
/// re-checked by the caller before each line, so a
/// chunk that landed while the read was pending is
/// not delivered once the user has cancelled.
fn process_sse_line(
    line: &str,
    partial: &mut ReqPartial,
    tx: &Sender<AiEvent>,
    started: std::time::Instant,
    facts: Option<&RequestFacts>,
    mode: StreamMode,
) -> LineFlow {
    let Some(data) = line.strip_prefix("data:") else {
        return LineFlow::Continue; // SSE comments / keepalives
    };
    let data = data.trim();
    if data == "[DONE]" {
        if mode == StreamMode::Native {
            if let Some(native) = partial.native.as_mut() {
                native.done_seen = true;
            }
        }
        return LineFlow::Done;
    }
    if data.is_empty() {
        return LineFlow::Continue;
    }
    if mode == StreamMode::Native {
        if let Err(e) = crate::exec::reject_duplicate_json_fields(data) {
            if e.contains("duplicate field") {
                return LineFlow::Failed(failed_from_partial(
                    started,
                    partial,
                    format!("duplicate JSON field in SSE frame: {e}"),
                ));
            }
        }
    }
    let v = match serde_json::from_str::<serde_json::Value>(data) {
        Ok(v) => v,
        Err(e) => {
            if mode == StreamMode::Native {
                return LineFlow::Failed(failed_from_partial(
                    started,
                    partial,
                    format!("malformed SSE data: {e}"),
                ));
            }
            return LineFlow::Continue; // a malformed chunk must not kill the stream
        }
    };
    if mode == StreamMode::Native && !v.is_object() {
        return LineFlow::Failed(failed_from_partial(
            started,
            partial,
            "malformed SSE data: expected a JSON object".to_string(),
        ));
    }
    if let Some(err) = v.get("error").filter(|err| !err.is_null()) {
        let msg = sse_error_message(partial.status, err);
        return LineFlow::Failed(failed_from_partial(started, partial, msg));
    }
    if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
        if let Some(facts) = facts {
            facts.record_usage(u.clone());
        }
        partial.usage = Some(Usage::from_provider(u));
    }
    if mode == StreamMode::Native {
        return process_native_chunk(&v, partial, tx, started);
    }
    let Some(delta) = v
        .pointer("/choices/0/delta")
        .cloned()
        .filter(|d| !d.is_null())
    else {
        return LineFlow::Continue;
    };
    if let Some(r) = delta
        .get("reasoning")
        .or_else(|| delta.get("reasoning_content"))
        .and_then(|r| r.as_str())
        .filter(|s| !s.is_empty())
    {
        if partial.ttft_ms.is_none() {
            partial.ttft_ms = Some(started.elapsed().as_millis() as u64);
        }
        partial.reasoning.push_str(r);
        if tx.send(AiEvent::Reasoning(r.to_string())).is_err() {
            return LineFlow::Cancelled;
        }
    }
    if let Some(c) = delta
        .get("content")
        .and_then(|c| c.as_str())
        .filter(|s| !s.is_empty())
    {
        if partial.ttft_ms.is_none() {
            partial.ttft_ms = Some(started.elapsed().as_millis() as u64);
        }
        partial.content.push_str(c);
        if tx.send(AiEvent::Token(c.to_string())).is_err() {
            return LineFlow::Cancelled;
        }
    }
    LineFlow::Continue
}

fn process_native_chunk(
    v: &serde_json::Value,
    partial: &mut ReqPartial,
    tx: &Sender<AiEvent>,
    started: std::time::Instant,
) -> LineFlow {
    if v.get("function_call").filter(|v| !v.is_null()).is_some() {
        return LineFlow::Failed(failed_from_partial(
            started,
            partial,
            "legacy function_call responses are unsupported".to_string(),
        ));
    }
    let choices = match v.get("choices") {
        None => return LineFlow::Continue,
        Some(serde_json::Value::Null) => return LineFlow::Continue,
        Some(serde_json::Value::Array(choices)) => choices,
        Some(_) => {
            return LineFlow::Failed(failed_from_partial(
                started,
                partial,
                "malformed SSE data: choices must be an array".to_string(),
            ))
        }
    };
    let Some(choice) = choices.first() else {
        return LineFlow::Continue;
    };
    let Some(choice) = choice.as_object() else {
        return LineFlow::Failed(failed_from_partial(
            started,
            partial,
            "malformed SSE data: choice 0 must be an object".to_string(),
        ));
    };
    match choice.get("index") {
        None => {}
        Some(value) => match value.as_u64() {
            Some(0) => {}
            Some(index) => {
                return LineFlow::Failed(failed_from_partial(
                    started,
                    partial,
                    format!(
                        "unsupported choice index {index}: only choice 0 is consumed"
                    ),
                ))
            }
            None => {
                return LineFlow::Failed(failed_from_partial(
                    started,
                    partial,
                    "malformed SSE data: choice index must be 0".to_string(),
                ))
            }
        },
    }
    let finish_reason = match choice.get("finish_reason").filter(|v| !v.is_null()) {
        None => None,
        Some(value) => match value.as_str() {
            Some(reason) => Some(reason.to_string()),
            None => {
                return LineFlow::Failed(failed_from_partial(
                    started,
                    partial,
                    "malformed SSE data: finish_reason must be a string".to_string(),
                ))
            }
        },
    };
    let had_finish_before = partial
        .native
        .as_ref()
        .is_some_and(|native| native.finish_reason.is_some());
    if let Some(finish_reason) = finish_reason {
        let result = {
            let native = partial.native.as_mut().expect("native assembly state");
            native.set_finish_reason(finish_reason)
        };
        if let Err(error) = result {
            return LineFlow::Failed(failed_from_partial(started, partial, error));
        }
    }
    let delta = match choice.get("delta").filter(|v| !v.is_null()) {
        None => return LineFlow::Continue,
        Some(delta) => match delta.as_object() {
            Some(delta) => delta,
            None => {
                return LineFlow::Failed(failed_from_partial(
                    started,
                    partial,
                    "malformed SSE data: delta must be an object".to_string(),
                ))
            }
        },
    };
    if had_finish_before {
        match validate_delta_after_finish(delta) {
            Ok(false) => {}
            Ok(true) => {
                return LineFlow::Failed(failed_from_partial(
                    started,
                    partial,
                    "non-empty delta arrived after finish_reason".to_string(),
                ))
            }
            Err(error) => {
                return LineFlow::Failed(failed_from_partial(started, partial, error))
            }
        }
    }
    let result = {
        let ReqPartial {
            content,
            reasoning,
            ttft_ms,
            native,
            ..
        } = partial;
        let native = native.as_mut().expect("native assembly state");
        process_native_delta(delta, native, content, reasoning, ttft_ms, started)
    };
    match result {
        Err(error) => LineFlow::Failed(failed_from_partial(started, partial, error)),
        Ok(events) => {
            for event in events {
                if tx.send(event).is_err() {
                    return LineFlow::Cancelled;
                }
            }
            LineFlow::Continue
        }
    }
}

fn validate_delta_after_finish(
    delta: &serde_json::Map<String, serde_json::Value>,
) -> Result<bool, String> {
    if delta
        .get("function_call")
        .filter(|v| !v.is_null())
        .is_some()
    {
        return Ok(true);
    }
    for key in ["content", "reasoning", "reasoning_content"] {
        match delta.get(key) {
            None | Some(serde_json::Value::Null) => {}
            Some(serde_json::Value::String(text)) if text.is_empty() => {}
            Some(serde_json::Value::String(_)) => return Ok(true),
            Some(_) => return Err(format!("malformed SSE data: {key} must be a string")),
        }
    }
    match delta.get("reasoning_details").filter(|v| !v.is_null()) {
        None => {}
        Some(serde_json::Value::Array(items)) if items.is_empty() => {}
        Some(serde_json::Value::Array(_)) => return Ok(true),
        Some(_) => return Err("malformed reasoning_details: expected an array".to_string()),
    }
    match delta.get("tool_calls").filter(|v| !v.is_null()) {
        None => {}
        Some(serde_json::Value::Array(calls)) if calls.is_empty() => {}
        Some(serde_json::Value::Array(_)) => return Ok(true),
        Some(_) => return Err("malformed tool_calls: expected an array".to_string()),
    }
    Ok(false)
}

fn process_native_delta(
    delta: &serde_json::Map<String, serde_json::Value>,
    native: &mut NativeAssembly,
    content: &mut String,
    reasoning: &mut String,
    ttft_ms: &mut Option<u64>,
    started: std::time::Instant,
) -> Result<Vec<AiEvent>, String> {
    if delta.get("function_call").filter(|v| !v.is_null()).is_some() {
        return Err("legacy function_call responses are unsupported".to_string());
    }
    let mut events = Vec::new();
    let reasoning_content = match delta.get("reasoning_content") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(text)) => Some(text.as_str()),
        Some(_) => return Err("malformed SSE data: reasoning_content must be a string".to_string()),
    };
    let reasoning_alias = match delta.get("reasoning") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(text)) => Some(text.as_str()),
        Some(_) => return Err("malformed SSE data: reasoning must be a string".to_string()),
    };
    let chosen_reasoning = reasoning_content
        .filter(|text| !text.is_empty())
        .or_else(|| reasoning_alias.filter(|text| !text.is_empty()));
    if let Some(text) = chosen_reasoning {
        native.push_reasoning_content(text)?;
        let next = reasoning
            .len()
            .checked_add(text.len())
            .ok_or_else(|| "reasoning exceeds the allocation bound".to_string())?;
        if next > MAX_NATIVE_REASONING_BYTES {
            return Err(format!(
                "reasoning exceeds the {} byte bound",
                MAX_NATIVE_REASONING_BYTES
            ));
        }
        if ttft_ms.is_none() {
            *ttft_ms = Some(started.elapsed().as_millis() as u64);
        }
        reasoning.push_str(text);
        events.push(AiEvent::Reasoning(text.to_string()));
    }
    if let Some(details) = delta.get("reasoning_details").filter(|v| !v.is_null()) {
        native.push_reasoning_details(details)?;
    }
    if let Some(content_value) = delta.get("content").filter(|v| !v.is_null()) {
        let text = content_value
            .as_str()
            .ok_or_else(|| "malformed SSE data: content must be a string".to_string())?;
        if !text.is_empty() {
            let next = content
                .len()
                .checked_add(text.len())
                .ok_or_else(|| "response text exceeds the allocation bound".to_string())?;
            if next > MAX_NATIVE_TEXT_BYTES {
                return Err(format!(
                    "response text exceeds the {} byte bound",
                    MAX_NATIVE_TEXT_BYTES
                ));
            }
            if ttft_ms.is_none() {
                *ttft_ms = Some(started.elapsed().as_millis() as u64);
            }
            content.push_str(text);
            events.push(AiEvent::Token(text.to_string()));
        }
    }
    if let Some(tool_calls) = delta.get("tool_calls").filter(|v| !v.is_null()) {
        let tool_calls = tool_calls
            .as_array()
            .ok_or_else(|| "malformed tool_calls: expected an array".to_string())?;
        for tool_call in tool_calls {
            native.ingest_tool_call(tool_call)?;
        }
    }
    Ok(events)
}

fn run_stream(
    cfg: &AiConfig,
    key: Option<&str>,
    body: &[u8],
    tx: &Sender<AiEvent>,
    cancel: &AtomicBool,
    facts: Option<&RequestFacts>,
    mode: StreamMode,
) -> ReqOutcome {
    let started = std::time::Instant::now();
    // Preset cancellation dispatches nothing (E1:
    // the pump sent anyway).
    if cancel.load(Ordering::Relaxed) {
        return ReqOutcome::cancelled(started, ReqPartial::default());
    }
    // The async transport (G7): a current-thread
    // Tokio runtime scoped to this existing worker
    // thread. Dropping the in-flight future on cancel
    // drops the request/response and closes the local
    // socket in every phase — connection
    // establishment, before headers, silent streaming,
    // partial output, [DONE] held open — so worker
    // return implies transport termination. No
    // receive/inactivity timeout is introduced: a
    // slow-but-live stream is waited on until it
    // completes, the user cancels, or the pre-existing
    // 600 s total cap fires.
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            return ReqOutcome::failed(
                started,
                None,
                format!("request failed: could not start the request runtime ({e})"),
                String::new(),
            )
        }
    };
    runtime.block_on(run_stream_async(
        cfg, key, body, tx, cancel, facts, mode, started,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn run_stream_async(
    cfg: &AiConfig,
    key: Option<&str>,
    body: &[u8],
    tx: &Sender<AiEvent>,
    cancel: &AtomicBool,
    facts: Option<&RequestFacts>,
    mode: StreamMode,
    started: std::time::Instant,
) -> ReqOutcome {
    // Client per request, pooling disabled: no idle
    // socket outlives the request, so resource
    // baselines never depend on pool state (E2 B2.1).
    // http1_only pins the wire protocol ureq spoke
    // (no ALPN HTTP/2); rustls with webpki roots as
    // before; gzip + system-proxy features preserve
    // accept-encoding/decompression and env-proxy
    // handling; redirects are handled manually in
    // send_model_request. The User-Agent value is the
    // one the ureq transport sent, pinned explicitly
    // for request equivalence.
    let client = match reqwest::Client::builder()
        .http1_only()
        .pool_max_idle_per_host(0)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .user_agent("ureq/3.1.4")
        .build()
    {
        Ok(client) => client,
        Err(e) => {
            return ReqOutcome::failed(
                started,
                None,
                friendly_reqwest_error(&e),
                String::new(),
            )
        }
    };
    let deadline = started + Duration::from_secs(600);
    let mut resp = match send_model_request(&client, cfg, key, body, cancel, deadline).await {
        SendOutcome::Cancelled => {
            return ReqOutcome::cancelled(started, ReqPartial::default())
        }
        SendOutcome::Failed(message) => {
            return ReqOutcome::failed(started, None, message, String::new())
        }
        SendOutcome::Response(resp) => resp,
    };
    let status = resp.status().as_u16();
    if let Some(facts) = facts {
        facts.record_status(status);
    }
    let mut partial = ReqPartial {
        status: Some(status),
        ttft_ms: None,
        usage: None,
        content: String::new(),
        reasoning: String::new(),
        native: (mode == StreamMode::Native).then(NativeAssembly::default),
    };
    if !(200..300).contains(&status) {
        let text = if mode == StreamMode::Native {
            let too_large = resp
                .content_length()
                .map(|len| len > MAX_NATIVE_ERROR_BODY_BYTES as u64)
                .unwrap_or(false);
            if too_large {
                "the provider error body exceeds the response bound".to_string()
            } else {
                match read_native_error_body(cancel, &mut resp).await {
                    None => return ReqOutcome::cancelled(started, partial),
                    Some(text) => text,
                }
            }
        } else {
            // The error body is read whole, as before
            // (unbounded accumulation accepted as the
            // pre-existing shape, E2 B2.6), raced against
            // cancellation like every other await.
            match race_cancel(cancel, resp.text()).await {
                None => return ReqOutcome::cancelled(started, partial),
                Some(Ok(text)) => text,
                Some(Err(_)) => String::new(),
            }
        };
        drop(client);
        return ReqOutcome::failed(
            started,
            Some(status),
            http_error_message(status, &text),
            text,
        );
    }
    // Incremental chunk consumption restores the TCP
    // backpressure the unbounded pump channel removed.
    // The legacy path preserves its single newline-free
    // accumulation behavior (E2 B2.6); the native path
    // bounds each frame before accepting the response.
    let mut buffer: Vec<u8> = Vec::new();
    let mut first_native_line = mode == StreamMode::Native;
    let outcome = 'stream: loop {
        if cancel.load(Ordering::Relaxed) {
            break ReqOutcome::cancelled(started, partial);
        }
        let chunk = match race_cancel(cancel, resp.chunk()).await {
            None => break ReqOutcome::cancelled(started, partial),
            Some(Ok(Some(chunk))) => chunk,
            Some(Ok(None)) => {
                // End of stream: a final unterminated
                // line is processed as the exhausted
                // line iterator processed it before, except
                // on the native path where it is truncation.
                if !buffer.is_empty() {
                    if mode == StreamMode::Native {
                        break failed_from_partial(
                            started,
                            &mut partial,
                            "stream broke: truncated SSE frame".to_string(),
                        );
                    }
                    let line = match String::from_utf8(std::mem::take(&mut buffer)) {
                        Ok(line) => line,
                        Err(e) => {
                            break stream_broke(started, &mut partial, &e.to_string())
                        }
                    };
                    match process_sse_line(
                        line.trim_end_matches('\r'),
                        &mut partial,
                        tx,
                        started,
                        facts,
                        mode,
                    ) {
                        LineFlow::Continue | LineFlow::Done => {}
                        LineFlow::Cancelled => {
                            break ReqOutcome::cancelled(started, partial)
                        }
                        LineFlow::Failed(out) => break out,
                    }
                }
                if cancel.load(Ordering::Relaxed) {
                    break ReqOutcome::cancelled(started, partial);
                }
                break finalize_stream(started, partial, mode);
            }
            Some(Err(e)) => {
                break stream_broke(started, &mut partial, &reqwest_error_cause(&e))
            }
        };
        let mut rest: &[u8] = &chunk;
        while let Some(pos) = rest.iter().position(|b| *b == b'\n') {
            let part = &rest[..=pos];
            rest = &rest[pos + 1..];
            let next_len = buffer.len().saturating_add(part.len());
            if mode == StreamMode::Native && next_len > MAX_NATIVE_SSE_LINE_BYTES {
                break 'stream failed_from_partial(
                    started,
                    &mut partial,
                    format!(
                        "SSE frame exceeds the {} byte bound",
                        MAX_NATIVE_SSE_LINE_BYTES
                    ),
                );
            }
            let mut raw = if buffer.is_empty() {
                part.to_vec()
            } else {
                buffer.extend_from_slice(part);
                std::mem::take(&mut buffer)
            };
            if first_native_line {
                first_native_line = false;
                if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
                    raw.drain(..3);
                }
            }
            if cancel.load(Ordering::Relaxed) {
                break 'stream ReqOutcome::cancelled(started, partial);
            }
            let line = match String::from_utf8(raw) {
                Ok(line) => line,
                Err(e) => break 'stream stream_broke(started, &mut partial, &e.to_string()),
            };
            match process_sse_line(
                line.trim_end_matches(['\n', '\r']),
                &mut partial,
                tx,
                started,
                facts,
                mode,
            ) {
                LineFlow::Continue => {}
                // [DONE]: the response and client drop
                // below, closing a held-open connection
                // in the same step (E1's pump leaked it).
                LineFlow::Done => {
                    if cancel.load(Ordering::Relaxed) {
                        break 'stream ReqOutcome::cancelled(started, partial);
                    }
                    break 'stream finalize_stream(started, partial, mode)
                }
                LineFlow::Cancelled => {
                    break 'stream ReqOutcome::cancelled(started, partial)
                }
                LineFlow::Failed(out) => break 'stream out,
            }
        }
        if !rest.is_empty() {
            let next_len = buffer.len().saturating_add(rest.len());
            if mode == StreamMode::Native && next_len > MAX_NATIVE_SSE_LINE_BYTES {
                break failed_from_partial(
                    started,
                    &mut partial,
                    format!(
                        "SSE frame exceeds the {} byte bound",
                        MAX_NATIVE_SSE_LINE_BYTES
                    ),
                );
            }
            buffer.extend_from_slice(rest);
        }
    };
    drop(resp);
    drop(client);
    outcome
}

async fn read_native_error_body(
    cancel: &AtomicBool,
    resp: &mut reqwest::Response,
) -> Option<String> {
    let mut bytes = Vec::new();
    loop {
        match race_cancel(cancel, resp.chunk()).await {
            None => return None,
            Some(Ok(Some(chunk))) => {
                let remaining = MAX_NATIVE_ERROR_BODY_BYTES.saturating_sub(bytes.len());
                if chunk.len() > remaining {
                    bytes.extend_from_slice(&chunk[..remaining]);
                    break;
                }
                bytes.extend_from_slice(&chunk);
                if bytes.len() >= MAX_NATIVE_ERROR_BODY_BYTES {
                    break;
                }
            }
            Some(Ok(None)) => break,
            Some(Err(_)) => break,
        }
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn finalize_stream(
    started: std::time::Instant,
    partial: ReqPartial,
    mode: StreamMode,
) -> ReqOutcome {
    match mode {
        StreamMode::Legacy => completed_outcome(started, partial),
        StreamMode::Native => native_completed_outcome(started, partial),
    }
}

fn completed_outcome(started: std::time::Instant, partial: ReqPartial) -> ReqOutcome {
    ReqOutcome {
        status: partial.status,
        duration_ms: started.elapsed().as_millis() as u64,
        ttft_ms: partial.ttft_ms,
        usage: partial.usage,
        content: partial.content,
        reasoning: partial.reasoning,
        error: None,
        cancelled: false,
        partial: false,
        completed: None,
    }
}

fn native_completed_outcome(
    started: std::time::Instant,
    mut partial: ReqPartial,
) -> ReqOutcome {
    let assembly = partial.native.take().unwrap_or_default();
    match assembly.finish(
        partial.content.clone(),
        partial.reasoning.clone(),
        partial.usage.clone(),
    ) {
        Ok(response) => ReqOutcome {
            status: partial.status,
            duration_ms: started.elapsed().as_millis() as u64,
            ttft_ms: partial.ttft_ms,
            usage: partial.usage,
            content: partial.content,
            reasoning: partial.reasoning,
            error: None,
            cancelled: false,
            partial: false,
            completed: Some(Box::new(response)),
        },
        Err(message) => failed_from_partial(started, &mut partial, message),
    }
}

fn failed_from_partial(
    started: std::time::Instant,
    partial: &mut ReqPartial,
    message: String,
) -> ReqOutcome {
    let mut out = ReqOutcome::failed(
        started,
        partial.status,
        message,
        std::mem::take(&mut partial.content),
    );
    out.reasoning = std::mem::take(&mut partial.reasoning);
    out.ttft_ms = partial.ttft_ms;
    out.usage = partial.usage.take();
    out.partial = true;
    out
}

fn stream_broke(
    started: std::time::Instant,
    partial: &mut ReqPartial,
    cause: &str,
) -> ReqOutcome {
    failed_from_partial(started, partial, format!("stream broke: {cause}"))
}

/// The specific cause inside a reqwest error, via
/// its source chain: reqwest's top-level Display is
/// generic and embeds the request URL ("error
/// sending request for url (…)") for refused, DNS
/// and TLS failures alike. The deepest specific
/// cause preserves the diagnostics ureq's Display
/// gave, without the URL or any credential (E2
/// B2.5).
fn reqwest_error_cause(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "operation timed out".to_string();
    }
    let mut messages: Vec<String> = Vec::new();
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(error) = current {
        messages.push(error.to_string());
        current = error.source();
    }
    messages
        .iter()
        .rev()
        .find(|m| {
            !m.contains("error sending request")
                && !m.contains("error decoding response body")
                && !m.starts_with("http://")
                && !m.starts_with("https://")
        })
        .cloned()
        .unwrap_or_else(|| "transport error".to_string())
}

/// The user-facing text for a model-transport
/// failure. Never includes the request URL, headers,
/// or the key.
fn friendly_reqwest_error(e: &reqwest::Error) -> String {
    format!("request failed: {}", reqwest_error_cause(e))
}

/// Bounded, single-line provider detail for a user-facing error.
fn bounded_error_detail(text: &str) -> String {
    const LIMIT: usize = 512;
    let collapsed = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let normalized = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= LIMIT {
        return normalized;
    }
    let mut out: String = normalized.chars().take(LIMIT - 1).collect();
    out.push('…');
    out
}

fn json_error_detail(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
        serde_json::Value::Object(map) => {
            for key in ["message", "detail", "reason"] {
                if let Some(text) = map.get(key).and_then(|v| v.as_str()) {
                    if !text.trim().is_empty() {
                        return Some(text.to_string());
                    }
                }
            }
            for key in ["error", "detail", "reason"] {
                if let Some(detail) = map.get(key).and_then(json_error_detail) {
                    return Some(detail);
                }
            }
            None
        }
        _ => None,
    }
}

fn error_detail_from_body(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let detail = match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(value) => {
            let detail = value
                .get("error")
                .and_then(json_error_detail)
                .or_else(|| json_error_detail(&value))?;
            detail
        }
        Err(_) => trimmed.to_string(),
    };
    let detail = bounded_error_detail(&detail);
    (!detail.is_empty()).then_some(detail)
}

fn sse_error_message(status: Option<u16>, error: &serde_json::Value) -> String {
    let detail = json_error_detail(error).or_else(|| {
        let compact = serde_json::to_string(error).unwrap_or_default();
        (!compact.is_empty() && compact != "null").then_some(compact)
    });
    let detail = detail
        .map(|detail| bounded_error_detail(&detail))
        .filter(|detail| !detail.is_empty())
        .unwrap_or_else(|| "provider error".to_string());
    match status {
        Some(status) => format!("HTTP {status}: {detail}"),
        None => detail,
    }
}

/// The user-facing text for a non-2xx response: the
/// provider's own error message when the body carries
/// one, behind the status code. Never includes request
/// material.
pub(super) fn http_error_message(status: u16, body: &str) -> String {
    if let Some(detail) = error_detail_from_body(body) {
        return format!("HTTP {status}: {detail}");
    }
    let hint = match status {
        401 => " — the API key was rejected; check the environment variable",
        429 => " — rate limited (free-tier models have their own limits); try again later",
        _ => "",
    };
    format!("HTTP {status}{hint}")
}

/// The user-facing text for a transport failure. ureq's
/// Display never includes headers, so the key cannot
/// leak through it.
pub(super) fn friendly_transport_error(e: &ureq::Error) -> String {
    format!("request failed: {e}")
}
