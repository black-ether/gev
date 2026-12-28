use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use super::config::{config_for, AuthMethod, ContextPolicy, Provider};
use super::protocol::{AiEvent, ChatMessage};
use super::transport::{friendly_transport_error, http_error_message, spawn_request};

/// One entry of a provider's `GET /models` list, as the
/// panel's switcher shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    /// The model's context length, when the provider
    /// reports one (OpenRouter's `context_length`, or
    /// Groq's `context_window` — see [`parse_models`]).
    pub context_length: Option<u64>,
    /// Vision input, when the provider reports modality
    /// information (OpenRouter's
    /// `architecture.input_modalities`): `Some(true)`
    /// when `image` is among the inputs, `Some(false)`
    /// when modalities are reported without it, `None`
    /// when the provider reports nothing. Never
    /// inferred from the model id.
    pub vision: Option<bool>,
    /// Tool use, when the provider reports
    /// `supported_parameters` (OpenRouter):
    /// `Some(true)` when `tools` is listed,
    /// `Some(false)` when parameters are reported
    /// without it, `None` when unreported.
    pub tools: Option<bool>,
    /// Zero-priced, or a `:free` slug: shown with a
    /// FREE tag in the switcher.
    pub free: bool,
}

/// A context length as both hosts' model lists show
/// it: `262k ctx`, `1M ctx`, `128 ctx`. One shared
/// rule (it lived in the editor's switcher first) so
/// the CLI picker and the editor can never drift
/// into different formats: exact millions collapse
/// to `M`, anything at least a thousand collapses
/// to whole `k` (integer division — 262144 is
/// `262k ctx`), smaller values print raw.
pub fn format_context_length(n: u64) -> String {
    if n >= 1_000_000 && n % 1_000_000 == 0 {
        format!("{}M ctx", n / 1_000_000)
    } else if n >= 1_000 {
        format!("{}k ctx", n / 1_000)
    } else {
        format!("{n} ctx")
    }
}

impl ModelInfo {
    /// The capability annotation both hosts append to
    /// a model row — `128k ctx · vision · tools` —
    /// built from what the provider REPORTED, or
    /// `None` when nothing displayable was reported
    /// (the row then renders exactly as it did before
    /// capabilities existed). Only positive reports
    /// render: a `Some(false)` vision/tools is a known
    /// absence, shown by omitting the word, exactly
    /// like an unreported one.
    pub fn capability_annotation(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if let Some(ctx) = self.context_length {
            parts.push(format_context_length(ctx));
        }
        if self.vision == Some(true) {
            parts.push("vision".to_string());
        }
        if self.tools == Some(true) {
            parts.push("tools".to_string());
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        }
    }
}

/// Parse an OpenAI-shaped `GET /models` response body.
/// Per-entry tolerant: entries without a usable id are
/// skipped; a body without a `data` array is an error.
/// Capability fields are read per-field tolerantly the
/// same way (see [`ModelInfo`]): the bare OpenAI shape
/// reports none of them, OpenRouter reports all three,
/// Groq reports context only — anything unrecognised
/// stays `None`, never guessed.
pub fn parse_models(body: &str) -> Result<Vec<ModelInfo>, String> {
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| format!("the model list was not valid JSON ({e})"))?;
    let data = value
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| "the model list had no data array".to_string())?;
    let mut out = Vec::new();
    for entry in data {
        let Some(id) = entry
            .get("id")
            .and_then(|i| i.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let zero_priced = |key: &str| {
            entry
                .pointer(&format!("/pricing/{key}"))
                .and_then(|p| p.as_str())
                .and_then(|s| s.parse::<f64>().ok())
                .is_some_and(|v| v == 0.0)
        };
        // Capabilities, each read tolerantly: a field
        // of an unexpected shape yields None for THAT
        // field and never costs the model its row.
        // Context: the first USABLE number wins in the
        // pinned order — OpenRouter's `context_length`,
        // `max_model_len`, `top_provider.context_length`,
        // then Groq's legacy `context_window`.
        let context_length = entry
            .get("context_length")
            .and_then(|c| c.as_u64())
            .or_else(|| entry.get("max_model_len").and_then(|c| c.as_u64()))
            .or_else(|| {
                entry
                    .pointer("/top_provider/context_length")
                    .and_then(|c| c.as_u64())
            })
            .or_else(|| entry.get("context_window").and_then(|c| c.as_u64()));
        // A reported list answers the question either
        // way (Some(true/false)); an absent or
        // misshapen one leaves it unreported (None).
        let listed = |pointer: &str, needle: &str| -> Option<bool> {
            entry
                .pointer(pointer)
                .and_then(|v| v.as_array())
                .map(|items| items.iter().any(|i| i.as_str() == Some(needle)))
        };
        out.push(ModelInfo {
            id: id.to_string(),
            context_length,
            vision: listed("/architecture/input_modalities", "image"),
            tools: listed("/supported_parameters", "tools"),
            free: id.ends_with(":free") || (zero_priced("prompt") && zero_priced("completion")),
        });
    }
    Ok(out)
}

/// Fetch a provider's model list on a worker thread
/// (`GET {base_url}/models`, OpenAI-shaped); the result
/// arrives on `tx`. The viewer never blocks on it.
pub fn spawn_models(
    base_url: String,
    key: Option<String>,
    tx: Sender<Result<Vec<ModelInfo>, String>>,
) {
    std::thread::spawn(move || {
        let _ = tx.send(list_models(&base_url, key.as_deref()));
    });
}

/// `spawn_models` for a stored-auth provider
/// (A6e-E4): the fetch runs under the stored-auth
/// transport discipline (redirects not followed —
/// see [`list_models_stored`]).
pub fn spawn_models_stored(
    base_url: String,
    key: Option<String>,
    tx: Sender<Result<Vec<ModelInfo>, String>>,
) {
    std::thread::spawn(move || {
        let _ = tx.send(list_models_stored(&base_url, key.as_deref()));
    });
}

/// Fetch a provider's model list, blocking
/// (`GET {base_url}/models`, OpenAI-shaped). The
/// blocking model-discovery entry point (A6b):
/// interactive hosts use `spawn_models` — this same
/// fetch on a worker thread — while a batch host
/// (the future standalone CLI) calls this directly.
pub fn list_models(base_url: &str, key: Option<&str>) -> Result<Vec<ModelInfo>, String> {
    list_models_impl(base_url, key, false)
}

/// Fetch a stored-auth provider's model list
/// (A6e-E4): the discovery path carries the
/// credential too, so it runs under the same
/// redirect discipline as chat completion —
/// redirects are not followed at all (see
/// `run_stream`'s note): a redirect response
/// surfaces as the error it is, and neither the
/// credential nor anything else reaches a second
/// origin.
pub fn list_models_stored(
    base_url: &str,
    key: Option<&str>,
) -> Result<Vec<ModelInfo>, String> {
    list_models_impl(base_url, key, true)
}

/// A model-discovery failure with its HTTP
/// status kept beside the user-worded message:
/// [`list_models`] surfaces only the message
/// (its established contract), while
/// [`test_connection`] needs the status to tell
/// an endpoint that does not implement `/models`
/// (404/405 — a capability fact, not a failure)
/// from one that answered with an error.
struct ModelsFetchError {
    status: Option<u16>,
    message: String,
}

fn list_models_impl(
    base_url: &str,
    key: Option<&str>,
    stored_auth: bool,
) -> Result<Vec<ModelInfo>, String> {
    list_models_status(base_url, key, stored_auth).map_err(|e| e.message)
}

fn list_models_status(
    base_url: &str,
    key: Option<&str>,
    stored_auth: bool,
) -> Result<Vec<ModelInfo>, ModelsFetchError> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .max_redirects(if stored_auth { 0 } else { 10 })
        .build()
        .new_agent();
    let mut req = agent
        .get(&url)
        .header("HTTP-Referer", "https://github.com/black-ether/gev")
        .header("X-Title", "gev");
    if let Some(key) = key {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    let mut resp = req.call().map_err(|e| ModelsFetchError {
        status: None,
        message: friendly_transport_error(&e),
    })?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(ModelsFetchError {
            status: Some(status),
            message: http_error_message(status, &text),
        });
    }
    parse_models(&text).map_err(|message| ModelsFetchError {
        status: Some(status),
        message,
    })
}

/// The models step of a connection test
/// ([`test_connection`]): discovery is reported
/// separately from chat because the two fail
/// independently — an endpoint may not implement
/// `/models` at all while answering chat fine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelsStep {
    /// `GET /models` answered 2xx with a parseable
    /// list; the count is how many models it
    /// named.
    Ok { count: usize },
    /// The endpoint answered 404 or 405: it does
    /// not implement model discovery. A capability
    /// fact, not a failure — chat may still work.
    Unsupported,
    /// Discovery was attempted and failed (any
    /// other HTTP status, a transport error, or
    /// an unparseable list); the message is the
    /// discovery fetch's own user-worded error.
    Failed(String),
}

/// The chat step of a connection test
/// ([`test_connection`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatStep {
    /// The provider names no model, so no chat
    /// request was attempted: there is nothing to
    /// send a completion to. No charge can have
    /// been incurred.
    NotRunNoModel,
    /// The minimal chat completion completed.
    Ok,
    /// The chat request was attempted and failed;
    /// the message is the request path's own
    /// user-worded error (which never contains
    /// the key).
    Failed(String),
}

/// The result of [`test_connection`]: the two
/// steps reported separately (D5), never folded
/// into one verdict — a host presents them as
/// they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionReport {
    pub models: ModelsStep,
    pub chat: ChatStep,
    /// Whether the chat step ran. **The chat step
    /// sends a real (minimal) chat completion and
    /// can incur provider charges**; this field
    /// records after the fact what the operation's
    /// contract states before it: a host must
    /// disclose the possibly-billable step before
    /// invoking [`test_connection`], and can use
    /// this field to confirm whether it ran.
    pub chat_attempted: bool,
}

impl ConnectionReport {
    /// Whether the provider can actually be
    /// chatted with — the chat step is the usable
    /// signal (D5): a provider whose discovery
    /// fails but whose chat answers is usable,
    /// and one whose discovery works but whose
    /// chat fails is not.
    pub fn usable(&self) -> bool {
        matches!(self.chat, ChatStep::Ok)
    }

    /// Whether the usable verdict carries the
    /// discovery caveat: chat works, model
    /// discovery did not answer — the host notes
    /// that the model list could not be verified.
    pub fn discovery_caveat(&self) -> bool {
        self.usable() && !matches!(self.models, ModelsStep::Ok { .. })
    }
}

/// Test a provider definition end to end (A6f-2,
/// D5): two separately reported steps over the
/// engine's existing transport primitives — the
/// model-discovery fetch ([`list_models`]'s own
/// implementation) and one minimal chat
/// completion through the real request path
/// ([`spawn_request`] over [`build_request_body`](crate::client::build_request_body)'s
/// body). It is an engine operation beside
/// `list_models`, deliberately **not** a Session
/// method: no conversation is created, nothing
/// is written to the research log, and no state
/// changes.
///
/// **Billing disclosure (part of this
/// operation's contract):** the chat step sends
/// a real one-message chat completion to the
/// provider's configured model and **can incur
/// provider charges** (a few tokens). A host
/// must disclose that before invoking this
/// operation; [`ConnectionReport::chat_attempted`]
/// records whether the step ran. The step runs
/// only when the provider names a model.
///
/// Key discipline (the E4 rules, preserved): the
/// caller resolves the key through the A6d/A6e
/// resolution path ([`resolve_provider_key_live`](crate::client::resolve_provider_key_live))
/// — which is where stored credentials are
/// origin-bound and non-HTTPS destinations
/// refused — and hands the resolved value in,
/// exactly as with [`list_models`]; this
/// operation resolves nothing itself. The key
/// travels only in the transports' `Authorization`
/// header: a stored-auth provider's requests run
/// under the stored-auth redirect discipline
/// (redirects not followed, on both steps), and
/// no step's outcome carries the key — the
/// report's strings are the transports' own
/// error wordings, which never contain it.
pub fn test_connection(provider: &Provider, key: Option<&str>) -> ConnectionReport {
    let stored_auth = provider.auth == AuthMethod::Stored;
    let models = match list_models_status(&provider.base_url, key, stored_auth) {
        Ok(models) => ModelsStep::Ok {
            count: models.len(),
        },
        Err(e) => match e.status {
            Some(404) | Some(405) => ModelsStep::Unsupported,
            _ => ModelsStep::Failed(e.message),
        },
    };
    let chat = if provider.model.trim().is_empty() {
        ChatStep::NotRunNoModel
    } else {
        test_chat_step(provider, key)
    };
    ConnectionReport {
        chat_attempted: !matches!(chat, ChatStep::NotRunNoModel),
        models,
        chat,
    }
}

/// The chat step: one minimal completion ("ping")
/// through the real request spawn, awaited on
/// this thread with a bounded wait. Token and
/// reasoning events are drained; the terminal
/// event decides. On timeout the request is
/// cancelled and reported failed — the worker's
/// own sends tolerate the dropped receiver, so
/// abandoning it is safe.
fn test_chat_step(provider: &Provider, key: Option<&str>) -> ChatStep {
    let cfg = config_for(provider, None, "", ContextPolicy::View);
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    spawn_request(
        cfg,
        key.map(str::to_string),
        vec![ChatMessage::user("ping".to_string())],
        tx,
        cancel.clone(),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(75);
    loop {
        let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            return ChatStep::Failed(
                "the provider did not answer the test message within 75 seconds".to_string(),
            );
        };
        match rx.recv_timeout(remaining) {
            Ok(AiEvent::Done { .. }) => return ChatStep::Ok,
            Ok(AiEvent::Completed(_)) => {
                return ChatStep::Failed("unexpected native completion event".to_string())
            }
            Ok(AiEvent::Error(message)) => return ChatStep::Failed(message),
            Ok(AiEvent::Token(_)) | Ok(AiEvent::Reasoning(_)) => continue,
            Err(_) => {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                return ChatStep::Failed(
                    "the provider did not answer the test message within 75 seconds".to_string(),
                );
            }
        }
    }
}
