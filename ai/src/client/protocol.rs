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
    serde_json::json!({
        "model": cfg.model,
        "messages": msgs,
        "stream": true,
        "stream_options": { "include_usage": true },
    })
}

/// The request body's exact bytes. The client sends
/// these very bytes (never a re-serialisation), so a
/// recorded copy is byte-identical to the wire.
pub fn request_body_bytes(cfg: &AiConfig, messages: &[ChatMessage]) -> Vec<u8> {
    serde_json::to_vec(&build_request_body(cfg, messages)).unwrap_or_default()
}
