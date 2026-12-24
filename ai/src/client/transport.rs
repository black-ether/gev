use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use super::config::{AiConfig, AuthMethod};
use super::protocol::{need_line, request_body_bytes, AiEvent, ChatMessage, Usage};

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
    let outcome = run_stream(cfg, key, body, tx, cancel, facts);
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
) -> LineFlow {
    let Some(data) = line.strip_prefix("data:") else {
        return LineFlow::Continue; // SSE comments / keepalives
    };
    let data = data.trim();
    if data == "[DONE]" {
        return LineFlow::Done;
    }
    if data.is_empty() {
        return LineFlow::Continue;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
        return LineFlow::Continue; // a malformed chunk must not kill the stream
    };
    if let Some(err) = v.get("error").filter(|err| !err.is_null()) {
        let msg = sse_error_message(partial.status, err);
        let mut out = ReqOutcome::failed(
            started,
            partial.status,
            msg,
            std::mem::take(&mut partial.content),
        );
        out.reasoning = std::mem::take(&mut partial.reasoning);
        out.ttft_ms = partial.ttft_ms;
        out.usage = partial.usage.take();
        out.partial = true;
        return LineFlow::Failed(out);
    }
    if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
        if let Some(facts) = facts {
            facts.record_usage(u.clone());
        }
        partial.usage = Some(Usage::from_provider(u));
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

fn run_stream(
    cfg: &AiConfig,
    key: Option<&str>,
    body: &[u8],
    tx: &Sender<AiEvent>,
    cancel: &AtomicBool,
    facts: Option<&RequestFacts>,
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
    runtime.block_on(run_stream_async(cfg, key, body, tx, cancel, facts, started))
}

async fn run_stream_async(
    cfg: &AiConfig,
    key: Option<&str>,
    body: &[u8],
    tx: &Sender<AiEvent>,
    cancel: &AtomicBool,
    facts: Option<&RequestFacts>,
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
    };
    if !(200..300).contains(&status) {
        // The error body is read whole, as before
        // (unbounded accumulation accepted as the
        // pre-existing shape, E2 B2.6), raced against
        // cancellation like every other await.
        let text = match race_cancel(cancel, resp.text()).await {
            None => return ReqOutcome::cancelled(started, partial),
            Some(Ok(text)) => text,
            Some(Err(_)) => String::new(),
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
    // A single newline-free line remains an unbounded
    // accumulation, as before (E2 B2.6).
    let mut buffer: Vec<u8> = Vec::new();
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
                // line iterator processed it before.
                if !buffer.is_empty() {
                    let line = match String::from_utf8(std::mem::take(&mut buffer)) {
                        Ok(line) => line,
                        Err(e) => {
                            break stream_broke(started, &mut partial, &e.to_string())
                        }
                    };
                    match process_sse_line(line.trim_end_matches('\r'), &mut partial, tx, started, facts) {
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
                        break completed_outcome(started, partial);
            }
            Some(Err(e)) => {
                break stream_broke(started, &mut partial, &reqwest_error_cause(&e))
            }
        };
        buffer.extend_from_slice(&chunk);
        while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
            let raw: Vec<u8> = buffer.drain(..=pos).collect();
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
            ) {
                LineFlow::Continue => {}
                // [DONE]: the response and client drop
                // below, closing a held-open connection
                // in the same step (E1's pump leaked it).
                LineFlow::Done => {
                    if cancel.load(Ordering::Relaxed) {
                        break 'stream ReqOutcome::cancelled(started, partial);
                    }
                    break 'stream completed_outcome(started, partial)
                }
                LineFlow::Cancelled => {
                    break 'stream ReqOutcome::cancelled(started, partial)
                }
                LineFlow::Failed(out) => break 'stream out,
            }
        }
    };
    drop(resp);
    drop(client);
    outcome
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
    }
}

fn stream_broke(
    started: std::time::Instant,
    partial: &mut ReqPartial,
    cause: &str,
) -> ReqOutcome {
    let mut out = ReqOutcome::failed(
        started,
        partial.status,
        format!("stream broke: {cause}"),
        std::mem::take(&mut partial.content),
    );
    out.reasoning = std::mem::take(&mut partial.reasoning);
    out.ttft_ms = partial.ttft_ms;
    out.usage = partial.usage.take();
    out.partial = true;
    out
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
