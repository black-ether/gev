use super::config::AiConfig;

/// One chat message in the API conversation.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub role: &'static str,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: String) -> ChatMessage {
        ChatMessage {
            role: "system",
            content,
        }
    }
    pub fn user(content: String) -> ChatMessage {
        ChatMessage {
            role: "user",
            content,
        }
    }
    pub fn assistant(content: String) -> ChatMessage {
        ChatMessage {
            role: "assistant",
            content,
        }
    }
}

/// A fetch request parsed out of a completed assistant
/// reply (the NEED protocol).
#[derive(Debug, Clone, PartialEq)]
pub enum Need {
    Lines(usize, usize),
    Section(String),
    Find(String),
}

/// Parse the first `NEED:` line of a reply, if any. The
/// scan covers the whole reply; a reply containing a
/// NEED line is a request, not a final answer. Malformed
/// lines yield `None` (the reply is then shown as-is).
pub fn parse_need(reply: &str) -> Option<Need> {
    Some(match borrowed_need(reply)?.1 {
        NeedRef::Lines(a, b) => Need::Lines(a, b),
        NeedRef::Section(s) => Need::Section(s.to_owned()),
        NeedRef::Find(s) => Need::Find(s.to_owned()),
    })
}

enum NeedRef<'a> {
    Lines(usize, usize),
    Section(&'a str),
    Find(&'a str),
}

pub(super) fn need_line(reply: &str) -> Option<&str> {
    Some(borrowed_need(reply)?.0)
}

fn borrowed_need(reply: &str) -> Option<(&str, NeedRef<'_>)> {
    for line in reply.lines() {
        let Some(rest) = line.trim_start().strip_prefix("NEED:") else {
            continue;
        };
        let rest = rest.trim();
        if let Some(arg) = rest.strip_prefix("lines") {
            let arg = arg.trim().trim_matches('"');
            let (a, b) = match arg.split_once('-') {
                Some((a, b)) => (a.trim().parse().ok()?, b.trim().parse().ok()?),
                None => {
                    let a: usize = arg.parse().ok()?;
                    (a, a)
                }
            };
            if a == 0 || b == 0 {
                return None;
            }
            return Some((line.trim(), NeedRef::Lines(a, b)));
        }
        if let Some(arg) = rest.strip_prefix("section") {
            let name = unquote(arg);
            if !name.is_empty() {
                return Some((line.trim(), NeedRef::Section(name)));
            }
            return None;
        }
        if let Some(arg) = rest.strip_prefix("find") {
            let term = unquote(arg);
            if !term.is_empty() {
                return Some((line.trim(), NeedRef::Find(term)));
            }
            return None;
        }
        return None;
    }
    None
}

/// Strip one layer of surrounding double quotes (the
/// protocol's spelling), else take the text as-is.
fn unquote(arg: &str) -> &str {
    let arg = arg.trim();
    if arg.len() >= 2 && arg.starts_with('"') && arg.ends_with('"') {
        &arg[1..arg.len() - 1]
    } else {
        arg
    }
}

/// The single native SHELL tool name.
pub const SHELL_TOOL_NAME: &str = "shell";

/// Native response allocation bounds. They are checked before a
/// partial assembly can be admitted or turned into a completed
/// response; exceeding one blocks the whole batch.
pub const MAX_NATIVE_CALLS: usize = 32;
pub const MAX_NATIVE_ARGUMENTS_BYTES: usize = 1024 * 1024;
pub const MAX_NATIVE_REASONING_BYTES: usize = 1024 * 1024;
pub const MAX_NATIVE_TEXT_BYTES: usize = 1024 * 1024;

/// The one SHELL function declaration advertised on an eligible
/// native turn. The resolved dialect and default cwd are exposed in
/// the description; no executable, environment, privilege or
/// retention override is included.
pub fn shell_tool_declaration(dialect: &str, default_cwd: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "function",
        "function": {
            "name": SHELL_TOOL_NAME,
            "description": format!(
                "Execute one command in a fresh process with the resolved shell. Resolved shell: {dialect}. cwd defaults to the pinned invocation directory: {default_cwd}. Larger output can include a private file reference."
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "command": {"type": "string"},
                    "cwd": {"type": "string"},
                    "timeout_s": {"type": "integer", "minimum": 1}
                },
                "required": ["command"],
                "additionalProperties": false
            }
        }
    })
}

/// Strict typed SHELL arguments decoded from a native call's
/// original JSON string. No coercion or repair is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellToolArguments {
    pub command: String,
    pub cwd: Option<String>,
    pub timeout_s: Option<u64>,
}

/// Decode one shell call's argument JSON once. Duplicate fields,
/// unknown fields, wrong types and out-of-contract values are
/// rejected. The original string remains the replay value.
pub fn decode_shell_arguments(arguments_json: &str) -> Result<ShellToolArguments, String> {
    if let Err(e) = crate::exec::reject_duplicate_json_fields(arguments_json) {
        if e.contains("duplicate field") {
            return Err(format!("duplicate JSON field: {e}"));
        }
    }
    let value: serde_json::Value =
        serde_json::from_str(arguments_json).map_err(|e| format!("invalid JSON: {e}"))?;
    let Some(object) = value.as_object() else {
        return Err("the shell arguments must be a JSON object".to_string());
    };
    for key in object.keys() {
        if !matches!(key.as_str(), "command" | "cwd" | "timeout_s") {
            return Err(format!("unknown field '{key}'"));
        }
    }
    let command = match object.get("command") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(_) => return Err("'command' must be a string".to_string()),
        None => return Err("'command' is required".to_string()),
    };
    if command.contains('\0') {
        return Err("'command' must not contain NUL".to_string());
    }
    if command.len() > crate::exec::MAX_SHELL_COMMAND_BYTES {
        return Err(format!(
            "'command' exceeds the {} byte source bound",
            crate::exec::MAX_SHELL_COMMAND_BYTES
        ));
    }
    let cwd = match object.get("cwd") {
        None => None,
        Some(serde_json::Value::String(s)) => {
            if s.contains('\0') {
                return Err("'cwd' must not contain NUL".to_string());
            }
            Some(s.clone())
        }
        Some(_) => return Err("'cwd' must be a string".to_string()),
    };
    let timeout_s = match object.get("timeout_s") {
        None => None,
        Some(value) => {
            let n = value
                .as_u64()
                .ok_or_else(|| "'timeout_s' must be a positive integer".to_string())?;
            if n == 0 {
                return Err("'timeout_s' must be greater than 0".to_string());
            }
            Some(n)
        }
    };
    Ok(ShellToolArguments {
        command,
        cwd,
        timeout_s,
    })
}

/// Provider replay data kept separate from displayed reasoning. Only
/// the concrete carriers understood by the client wire format live
/// here.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReasoningReplay {
    pub reasoning_content: Option<String>,
    pub reasoning_details: Option<Vec<serde_json::Value>>,
}

/// One assembled native tool call, in provider index order.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeCall {
    pub provider_call_id: String,
    pub name: String,
    pub arguments_json: String,
    pub ordinal: usize,
    pub decoded_arguments: Result<ShellToolArguments, String>,
}

/// One terminal tool result for replay in the conversation history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    pub provider_call_id: String,
    pub invocation_id: u64,
    pub status: String,
    pub bounded_text: String,
}

/// Structured conversation message at the client boundary. Wire JSON
/// encoding stays in this module.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    System(String),
    User(String),
    Assistant {
        text: Option<String>,
        reasoning_replay: Option<ReasoningReplay>,
        calls: Vec<NativeCall>,
    },
    ToolResults(Vec<ToolResult>),
}

impl Message {
    pub fn system(content: impl Into<String>) -> Message {
        Message::System(content.into())
    }
    pub fn user(content: impl Into<String>) -> Message {
        Message::User(content.into())
    }
    pub fn assistant(
        text: Option<String>,
        reasoning_replay: Option<ReasoningReplay>,
        calls: Vec<NativeCall>,
    ) -> Message {
        Message::Assistant {
            text,
            reasoning_replay,
            calls,
        }
    }
    pub fn tool_results(results: Vec<ToolResult>) -> Message {
        Message::ToolResults(results)
    }
}

/// A fully validated native response. A tool batch reaches this type
/// only when the whole response is clean; per-call argument errors
/// remain on the individual call for correlated slot handling.
#[derive(Debug, Clone, PartialEq)]
pub struct CompletedResponse {
    pub text: String,
    pub reasoning: String,
    pub reasoning_replay: Option<ReasoningReplay>,
    pub calls: Vec<NativeCall>,
    pub finish_reason: Option<String>,
    pub usage: Option<Usage>,
}

/// Provider usage facts from a completed response.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Usage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub cost: Option<f64>,
    /// The provider's usage object verbatim, as
    /// received (cache/reasoning token details and
    /// all); the research logger records and sums
    /// from this. `None` when the provider sent no
    /// usage (or in hand-built values, e.g. tests).
    pub raw: Option<serde_json::Value>,
}

impl Usage {
    pub(crate) fn from_provider(u: &serde_json::Value) -> Self {
        Self {
            prompt_tokens: u.get("prompt_tokens").and_then(|t| t.as_u64()),
            completion_tokens: u.get("completion_tokens").and_then(|t| t.as_u64()),
            cost: u.get("cost").and_then(|c| c.as_f64()),
            raw: Some(u.clone()),
        }
    }

    /// The muted line under an answer: `· 1,234 in /
    /// 567 out · $0.0040`, with the parts that exist.
    pub fn line(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let (Some(i), Some(o)) = (self.prompt_tokens, self.completion_tokens) {
            parts.push(format!(
                "{} in / {} out",
                group_thousands(i),
                group_thousands(o)
            ));
        } else if let Some(t) = self.prompt_tokens.or(self.completion_tokens) {
            parts.push(format!("{} tokens", group_thousands(t)));
        }
        if let Some(c) = self.cost {
            parts.push(format!("${c:.4}"));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("· {}", parts.join(" · "))
        }
    }
}

fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Events from the worker thread to the event loop.
#[derive(Debug, Clone, PartialEq)]
pub enum AiEvent {
    /// A chunk of the model's thinking.
    Reasoning(String),
    /// A chunk of the answer text.
    Token(String),
    /// The stream completed.
    Done { usage: Option<Usage> },
    /// A native request completed with full validated wire
    /// information. Production tool-free requests keep using
    /// `Done` until the planned cutover.
    Completed(CompletedResponse),
    /// The request failed; the string is user-facing and
    /// never contains the key or the Authorization header.
    Error(String),
}

/// The exact request body a chat request sends, as a
/// JSON value: the model, the messages, and gev's
/// fixed streaming ask. One builder for the wire and
/// the research logger, so both see the same request
/// (see `request_body_bytes`).
///
/// The body never carries OpenRouter's
/// usage-accounting extension
/// (`"usage": { "include": true }`): it is not a
/// standard OpenAI property and strict providers
/// reject the whole request over the unknown
/// top-level property (Groq: HTTP 400, "property
/// 'usage' is unsupported" — Hana's repro,
/// 2026-12-08). OpenRouter returns usage and cost
/// automatically without the ask — confirmed live
/// by Jojo on Windows, 2026-12-08 — so the field
/// is dropped for every provider. The standard
/// `stream_options.include_usage` ask is unrelated
/// and goes to every provider. See the GROQ-USAGE-FIX
/// record in docs/archive/checkpoints/A8E-RECOVERY.md.
pub fn build_request_body(cfg: &AiConfig, messages: &[ChatMessage]) -> serde_json::Value {
    let msgs: Vec<serde_json::Value> = messages
        .iter()
        .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
        .collect();
    request_body_from_messages(cfg, msgs, None)
}

fn request_body_from_messages(
    cfg: &AiConfig,
    msgs: Vec<serde_json::Value>,
    shell: Option<(&str, &str)>,
) -> serde_json::Value {
    let mut body = serde_json::json!({
        "model": cfg.model,
        "messages": msgs,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if let Some((dialect, default_cwd)) = shell {
        body["tools"] = serde_json::json!([shell_tool_declaration(dialect, default_cwd)]);
    }
    body
}

/// Request body for the structured native message boundary. With
/// `shell` present it carries the one SHELL function declaration;
/// with `None` it is the unchanged tool-free request shape.
pub fn build_native_request_body(
    cfg: &AiConfig,
    messages: &[Message],
    shell: Option<(&str, &str)>,
) -> serde_json::Value {
    let mut msgs = Vec::new();
    for message in messages {
        match message {
            Message::System(content) => {
                msgs.push(serde_json::json!({ "role": "system", "content": content }));
            }
            Message::User(content) => {
                msgs.push(serde_json::json!({ "role": "user", "content": content }));
            }
            Message::Assistant {
                text,
                reasoning_replay,
                calls,
            } => {
                let mut assistant = serde_json::Map::new();
                assistant.insert("role".to_string(), serde_json::json!("assistant"));
                assistant.insert(
                    "content".to_string(),
                    serde_json::json!(text.as_deref().unwrap_or("")),
                );
                if let Some(replay) = reasoning_replay {
                    if let Some(reasoning_content) = &replay.reasoning_content {
                        assistant.insert(
                            "reasoning_content".to_string(),
                            serde_json::json!(reasoning_content),
                        );
                    }
                    if let Some(reasoning_details) = &replay.reasoning_details {
                        assistant.insert(
                            "reasoning_details".to_string(),
                            serde_json::json!(reasoning_details),
                        );
                    }
                }
                if !calls.is_empty() {
                    let mut ordered: Vec<&NativeCall> = calls.iter().collect();
                    ordered.sort_by_key(|call| call.ordinal);
                    let tool_calls: Vec<serde_json::Value> = ordered
                        .into_iter()
                        .map(|call| {
                            serde_json::json!({
                                "id": call.provider_call_id,
                                "type": "function",
                                "function": {
                                    "name": call.name,
                                    "arguments": call.arguments_json,
                                }
                            })
                        })
                        .collect();
                    assistant.insert("tool_calls".to_string(), serde_json::json!(tool_calls));
                }
                msgs.push(serde_json::Value::Object(assistant));
            }
            Message::ToolResults(results) => {
                for result in results {
                    msgs.push(serde_json::json!({
                        "role": "tool",
                        "tool_call_id": result.provider_call_id,
                        "content": result.bounded_text,
                    }));
                }
            }
        }
    }
    request_body_from_messages(cfg, msgs, shell)
}

/// The request body's exact bytes. The client sends
/// these very bytes (never a re-serialisation), so a
/// recorded copy is byte-identical to the wire.
pub fn request_body_bytes(cfg: &AiConfig, messages: &[ChatMessage]) -> Vec<u8> {
    serde_json::to_vec(&build_request_body(cfg, messages)).unwrap_or_default()
}

/// Exact bytes for a structured native request body.
pub fn native_request_body_bytes(
    cfg: &AiConfig,
    messages: &[Message],
    shell: Option<(&str, &str)>,
) -> Vec<u8> {
    serde_json::to_vec(&build_native_request_body(cfg, messages, shell)).unwrap_or_default()
}
