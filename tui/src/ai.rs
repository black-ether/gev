//! AI explain (Phase 1): the `ai.toml` config, context
//! assembly, the `NEED:` fetch protocol, and the streaming
//! chat-completions client (OpenRouter first).
//!
//! Design rules (see `docs/tui/AI.md` and
//! `~/workspace/rrg-ai-design.md`): AI is a guest in the
//! viewer. The key lives only in the environment variable
//! the config names — it is read at send time and never
//! stored, logged, or placed in a prompt. Requests run on
//! a worker thread and report over a channel; the viewer
//! never blocks on the network. Nothing here can modify a
//! file: Phase 1 is explain-only.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use rrg::model::Section;

/// The default provider endpoint: OpenRouter (Jojo's
/// decision — its free tier is the on-ramp).
pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";
/// The template's default model: a current OpenRouter
/// `:free` slug, verified against the live model list at
/// build time (see `docs/tui/AI.md`).
pub const DEFAULT_MODEL: &str = "google/gemma-4-31b-it:free";
/// The environment variable the default config reads the
/// API key from.
pub const DEFAULT_KEY_ENV: &str = "OPENROUTER_API_KEY";
/// The whole-request soft cap, in estimated tokens: a
/// first Enter over the cap only warns; a second sends.
pub const SOFT_CAP_TOKENS: usize = 8_000;
/// Fetch rounds allowed per user question before the
/// model is told to answer with what it has.
pub const MAX_FETCH_ROUNDS: usize = 4;

/// The resolved AI configuration: the flat `ai.toml`
/// fields with their defaults applied per field, so a
/// partial or malformed file still yields a usable
/// config (the theme loader's per-entry discipline).
#[derive(Debug, Clone, PartialEq)]
pub struct AiConfig {
    /// Provider endpoint base; requests go to
    /// `{base_url}/chat/completions`.
    pub base_url: String,
    /// The model slug sent with every request.
    pub model: String,
    /// The environment variable holding the API key.
    /// Empty = no key is sent (keyless local providers).
    pub api_key_env: String,
    /// The user's system-prompt layer, inserted before
    /// the fixed protocol core (see `system_content`).
    pub system_prompt_extra: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        AiConfig {
            base_url: DEFAULT_BASE_URL.to_string(),
            model: DEFAULT_MODEL.to_string(),
            api_key_env: DEFAULT_KEY_ENV.to_string(),
            system_prompt_extra: String::new(),
        }
    }
}

/// The `ai.toml` deserialisation shape: every field
/// optional, defaults filled by `AiConfig::default`.
#[derive(Debug, Default, serde::Deserialize)]
struct AiFile {
    base_url: Option<String>,
    model: Option<String>,
    api_key_env: Option<String>,
    system_prompt_extra: Option<String>,
}

impl AiConfig {
    /// Parse config text; a malformed file yields the
    /// defaults wholesale, a partial file the defaults
    /// per missing field. Blank strings for `base_url` /
    /// `model` count as missing (a request cannot be
    /// built on them); a blank `api_key_env` is
    /// meaningful (no key) and is kept.
    pub fn from_toml_str(text: &str) -> AiConfig {
        let mut cfg = AiConfig::default();
        if let Ok(file) = toml::from_str::<AiFile>(text) {
            if let Some(v) = file.base_url.filter(|s| !s.trim().is_empty()) {
                cfg.base_url = v.trim().trim_end_matches('/').to_string();
            }
            if let Some(v) = file.model.filter(|s| !s.trim().is_empty()) {
                cfg.model = v.trim().to_string();
            }
            if let Some(v) = file.api_key_env {
                cfg.api_key_env = v.trim().to_string();
            }
            if let Some(v) = file.system_prompt_extra {
                cfg.system_prompt_extra = v.trim().to_string();
            }
        }
        cfg
    }

    /// The host the preview line names: the base URL
    /// without its scheme or path.
    pub fn host(&self) -> String {
        let rest = self
            .base_url
            .split_once("://")
            .map_or(self.base_url.as_str(), |(_, r)| r);
        rest.split('/').next().unwrap_or(rest).to_string()
    }

    /// Whether this config expects a key at all.
    pub fn wants_key(&self) -> bool {
        !self.api_key_env.is_empty()
    }
}

/// The `ai.toml` path: `<home>/.config/gev/ai.toml`,
/// beside the theme and state files.
pub fn ai_path() -> Option<PathBuf> {
    crate::theme::config_file_path("ai.toml")
}

/// Load the config from its default location. A missing
/// or unreadable file yields the defaults.
pub fn load_config() -> AiConfig {
    match ai_path() {
        Some(path) => match std::fs::read_to_string(&path) {
            Ok(text) => AiConfig::from_toml_str(&text),
            Err(_) => AiConfig::default(),
        },
        None => AiConfig::default(),
    }
}

/// Create the template `ai.toml` when none exists
/// (best-effort, never overwrites — the theme template's
/// discipline). Returns the path when one is known.
pub fn ensure_template() -> Option<PathBuf> {
    let path = ai_path()?;
    if path.exists() {
        return Some(path);
    }
    use std::io::Write as _;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        let _ = file.write_all(AI_TEMPLATE.as_bytes());
    }
    Some(path)
}

/// The template written when no `ai.toml` exists: the
/// defaults spelled out, with the privacy facts stated
/// where the user will read them.
pub const AI_TEMPLATE: &str = r##"# gev AI — provider configuration for the `a` (ask) key.
#
# This file was created automatically because no ai.toml
# existed. It is read only when you press `a`. Deleting it
# recreates this template on the next run; editing it takes
# effect the next time you open the ask panel.
#
# PRIVACY, plainly: when you ask a question, gev sends the
# file's folded outline, the section (or block) your cursor
# is on, your question, and the conversation so far to the
# provider below — nothing else: no whole file, no other
# files, no config, and never your API key inside a prompt.
# The key itself is read from an environment variable
# (api_key_env below), so it never sits in this file.

# The provider endpoint. OpenRouter is the default; any
# OpenAI-compatible endpoint works (OpenAI, DeepSeek, a
# local Ollama at http://localhost:11434/v1, ...).
base_url = "https://openrouter.ai/api/v1"

# The model to ask. OpenRouter slugs look like
# "vendor/model"; ":free" variants are free-tier (with
# their own rate limits). This default was a current free
# model when gev shipped; if it has been retired, pick
# another from https://openrouter.ai/models.
model = "google/gemma-4-31b-it:free"

# The environment variable holding your API key, e.g.
#   export OPENROUTER_API_KEY="sk-or-..."
# Set it in your shell, not here. An empty value ("")
# means "send no key" — right for keyless local providers.
api_key_env = "OPENROUTER_API_KEY"

# Optional extra system prompt: your style and domain
# instructions ("answer tersely", "explain for a Rust
# beginner", ...). It is inserted before gev's fixed
# protocol instructions, which always apply.
# system_prompt_extra = ""
"##;

/// Read the API key from the environment variable the
/// config names, at send time. `None` when the config
/// wants no key, or when the variable is unset/empty —
/// the caller turns the latter into the setup notice.
pub fn resolve_key(cfg: &AiConfig) -> Option<String> {
    if !cfg.wants_key() {
        return None;
    }
    std::env::var(&cfg.api_key_env)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Token estimate: chars/4, always labelled an estimate
/// where it is shown.
pub fn est_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// The estimate for a whole message list.
pub fn est_messages_tokens(messages: &[ChatMessage]) -> usize {
    messages.iter().map(|m| est_tokens(&m.content) + 4).sum()
}

/// Compact token formatting for the preview and usage
/// lines: `~950`, `~1.2k`, `~12k`.
pub fn fmt_tokens(n: usize) -> String {
    if n < 1_000 {
        format!("~{n}")
    } else if n < 10_000 {
        format!("~{:.1}k", n as f64 / 1_000.0)
    } else {
        format!("~{}k", n / 1_000)
    }
}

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

/// The fixed protocol core of the system prompt: the
/// machine contract (context format, the NEED syntax,
/// ask-don't-guess). Always present, always after any
/// user layer — if it could be edited away, the fetch
/// loop would break silently.
pub const PROTOCOL_CORE: &str = "\
You are an AI assistant inside gev, a terminal code-outline viewer. \
The user is reading one source file. You are given: the file's folded \
outline (section headers indented by depth, each with its line range; \
the target section's header line is prefixed with \">>>\"), a \"Target:\" \
line naming the section or block the user is asking about, and that \
target's source code in a fenced block. Code gev fetched for you later \
is labeled \"[gev fetched: ...]\".

Answer the user's question about the target. Use the outline to locate \
anything else you need.

If the provided context is not enough to answer correctly, do NOT guess. \
Reply with exactly one request line and nothing else, in one of these forms:
NEED: lines <start>-<end>
NEED: section \"<breadcrumb path, e.g. impl App > handle_key>\"
NEED: find \"<term>\"
gev will fetch that part of the current file and send it to you; then \
answer. You get at most a few fetches per question; when told to answer \
with what you have, do so and say what you could not verify.";

/// The system message content: the user's extra layer
/// (when any) followed by the protocol core.
pub fn system_content(cfg: &AiConfig) -> String {
    if cfg.system_prompt_extra.is_empty() {
        PROTOCOL_CORE.to_string()
    } else {
        format!("{}\n\n{}", cfg.system_prompt_extra, PROTOCOL_CORE)
    }
}

/// The ask target: the section at the cursor, or the
/// gap block when the cursor sits on uncovered lines.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// Short display name for the preview line (the
    /// breadcrumb's last element, or `gap block`).
    pub title: String,
    /// The full breadcrumb: `file › parent › section`.
    pub breadcrumb: String,
    /// 1-based inclusive line range of the target.
    pub start_line: usize,
    pub end_line: usize,
    /// The target's exact source lines, joined.
    pub source: String,
    /// True when the target is a gap block (uncovered
    /// lines), not a section.
    pub gap: bool,
}

/// A section's display title: its description, falling
/// back to its kind when the description is empty.
pub fn section_title(section: &Section) -> String {
    let d = section.description.trim();
    if d.is_empty() {
        section.kind.trim().to_string()
    } else {
        d.to_string()
    }
}

/// The folded outline as context text: one line per
/// section, indented two spaces per depth, carrying its
/// line range and title. The section at `target_path`
/// (an index path into `sections`) gets the `>>>`
/// prefix the protocol core describes.
pub fn outline_context(sections: &[Section], target_path: Option<&[usize]>) -> String {
    fn walk(
        out: &mut String,
        sections: &[Section],
        depth: usize,
        path: &mut Vec<usize>,
        target: Option<&[usize]>,
    ) {
        for (i, s) in sections.iter().enumerate() {
            path.push(i);
            let marked = target == Some(path.as_slice());
            out.push_str(if marked { ">>> " } else { "    " });
            for _ in 0..depth {
                out.push_str("  ");
            }
            out.push_str(&format!(
                "{}-{}  {}\n",
                s.start_line,
                s.end_line,
                section_title(s)
            ));
            walk(out, &s.children, depth + 1, path, target);
            path.pop();
        }
    }
    let mut out = String::new();
    walk(&mut out, sections, 0, &mut Vec::new(), target_path);
    out
}

/// The first user message of a conversation: the
/// context block plus the question. Follow-up questions
/// travel bare — the context stays in history.
pub fn context_message(
    file_path: &str,
    lang: &str,
    outline: &str,
    target: &Target,
    question: &str,
) -> String {
    let target_desc = if target.gap {
        format!(
            "lines {}-{} (code outside any section)",
            target.start_line, target.end_line
        )
    } else {
        format!(
            "{} (lines {}-{})",
            target.breadcrumb, target.start_line, target.end_line
        )
    };
    format!(
        "File: {file_path} ({lang})\n\nOutline:\n{outline}\nTarget: {target_desc}\n```{lang}\n{}\n```\n\nQuestion: {question}",
        target.source
    )
}

/// The send preview's target phrase: `section <path>`
/// or `gap lines <a>–<b>`.
pub fn preview_target(target: &Target) -> String {
    if target.gap {
        format!("gap lines {}–{}", target.start_line, target.end_line)
    } else {
        let path = target
            .breadcrumb
            .split(" › ")
            .skip(1)
            .collect::<Vec<_>>()
            .join(" > ");
        if path.is_empty() {
            format!("section {}", target.title)
        } else {
            format!("section {path}")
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
            return Some(Need::Lines(a, b));
        }
        if let Some(arg) = rest.strip_prefix("section") {
            let name = unquote(arg);
            if !name.is_empty() {
                return Some(Need::Section(name));
            }
            return None;
        }
        if let Some(arg) = rest.strip_prefix("find") {
            let term = unquote(arg);
            if !term.is_empty() {
                return Some(Need::Find(term));
            }
            return None;
        }
        return None;
    }
    None
}

/// Strip one layer of surrounding double quotes (the
/// protocol's spelling), else take the text as-is.
fn unquote(arg: &str) -> String {
    let arg = arg.trim();
    if arg.len() >= 2 && arg.starts_with('"') && arg.ends_with('"') {
        arg[1..arg.len() - 1].to_string()
    } else {
        arg.to_string()
    }
}

/// The label a fetched chunk carries into the
/// conversation and the transcript notice is built
/// from: `lines 500–560 · +38 lines` style facts.
#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    /// Short label, e.g. `lines 500–560`.
    pub label: String,
    /// How many source lines the chunk carries.
    pub line_count: usize,
    /// The user-message content appended to history.
    pub content: String,
}

/// Provider usage facts from a completed response.
#[derive(Debug, Clone, PartialEq)]
pub struct Usage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub cost: Option<f64>,
}

impl Usage {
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

/// Spawn the streaming request on a worker thread.
/// Events arrive on `tx`; setting `cancel` makes the
/// worker stop at the next chunk boundary and exit
/// silently (the caller owns the cancelled UI state).
pub fn spawn_request(
    cfg: AiConfig,
    key: Option<String>,
    messages: Vec<ChatMessage>,
    tx: Sender<AiEvent>,
    cancel: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        run_request(&cfg, key.as_deref(), &messages, &tx, &cancel);
    });
}

fn run_request(
    cfg: &AiConfig,
    key: Option<&str>,
    messages: &[ChatMessage],
    tx: &Sender<AiEvent>,
    cancel: &AtomicBool,
) {
    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let msgs: Vec<serde_json::Value> = messages
        .iter()
        .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
        .collect();
    let body = serde_json::json!({
        "model": cfg.model,
        "messages": msgs,
        "stream": true,
        "usage": { "include": true },
        "stream_options": { "include_usage": true },
    });
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(600)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut req = agent
        .post(&url)
        .header("HTTP-Referer", "https://github.com/black-ether/rrg")
        .header("X-Title", "gev");
    if let Some(key) = key {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    let resp = req.send_json(&body);
    let mut resp = match resp {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(AiEvent::Error(friendly_transport_error(&e)));
            return;
        }
    };
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let text = resp.body_mut().read_to_string().unwrap_or_default();
        let _ = tx.send(AiEvent::Error(http_error_message(status, &text)));
        return;
    }
    let reader = resp.into_body().into_reader();
    let mut lines = BufReader::new(reader).lines();
    let mut usage: Option<Usage> = None;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let line = match lines.next() {
            Some(Ok(l)) => l,
            Some(Err(e)) => {
                let _ = tx.send(AiEvent::Error(format!("stream broke: {e}")));
                return;
            }
            None => break,
        };
        // …and again after the read: a chunk that
        // landed while the read was blocked must not be
        // delivered once the user has cancelled.
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Some(data) = line.strip_prefix("data:") else {
            continue; // SSE comments / keepalives (": OPENROUTER PROCESSING", ...)
        };
        let data = data.trim();
        if data == "[DONE]" {
            break;
        }
        if data.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
            continue; // a malformed chunk must not kill the stream
        };
        if let Some(err) = v.get("error") {
            let msg = err
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("provider error");
            let _ = tx.send(AiEvent::Error(msg.to_string()));
            return;
        }
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            usage = Some(Usage {
                prompt_tokens: u.get("prompt_tokens").and_then(|t| t.as_u64()),
                completion_tokens: u.get("completion_tokens").and_then(|t| t.as_u64()),
                cost: u.get("cost").and_then(|c| c.as_f64()),
            });
        }
        let Some(delta) = v
            .pointer("/choices/0/delta")
            .cloned()
            .filter(|d| !d.is_null())
        else {
            continue;
        };
        if let Some(r) = delta
            .get("reasoning")
            .or_else(|| delta.get("reasoning_content"))
            .and_then(|r| r.as_str())
            .filter(|s| !s.is_empty())
        {
            if tx.send(AiEvent::Reasoning(r.to_string())).is_err() {
                return;
            }
        }
        if let Some(c) = delta
            .get("content")
            .and_then(|c| c.as_str())
            .filter(|s| !s.is_empty())
        {
            if tx.send(AiEvent::Token(c.to_string())).is_err() {
                return;
            }
        }
    }
    if !cancel.load(Ordering::Relaxed) {
        let _ = tx.send(AiEvent::Done { usage });
    }
}

/// The user-facing text for a non-2xx response: the
/// provider's own error message when the body carries
/// one, behind the status code. Never includes request
/// material.
fn http_error_message(status: u16, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(msg) = v.pointer("/error/message").and_then(|m| m.as_str()) {
            return format!("HTTP {status}: {msg}");
        }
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
fn friendly_transport_error(e: &ureq::Error) -> String {
    format!("request failed: {e}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(kind: &str, desc: &str, a: usize, b: usize, children: Vec<Section>) -> Section {
        Section {
            kind: kind.to_string(),
            description: desc.to_string(),
            start_line: a,
            end_line: b,
            start_byte: None,
            end_byte: None,
            comment: None,
            comment_origin: rrg::model::CommentOrigin::Leading,
            comment_lines: None,
            children,
            members: Vec::new(),
            synthetic: false,
            gap: false,
            skipped: Vec::new(),
            hidden_descendants: 0,
        }
    }

    #[test]
    fn config_defaults_and_per_field_fallback() {
        let cfg = AiConfig::from_toml_str("");
        assert_eq!(cfg, AiConfig::default());
        let cfg = AiConfig::from_toml_str("model = \"x/y:free\"\n");
        assert_eq!(cfg.model, "x/y:free");
        assert_eq!(cfg.base_url, DEFAULT_BASE_URL);
        assert_eq!(cfg.api_key_env, DEFAULT_KEY_ENV);
        // Blank base_url/model fall back; blank key env is kept.
        let cfg = AiConfig::from_toml_str("base_url = \" \"\napi_key_env = \"\"\n");
        assert_eq!(cfg.base_url, DEFAULT_BASE_URL);
        assert_eq!(cfg.api_key_env, "");
        assert!(!cfg.wants_key());
        // Malformed TOML yields the defaults wholesale.
        let cfg = AiConfig::from_toml_str("this is = = not toml");
        assert_eq!(cfg, AiConfig::default());
        // Trailing slashes on the base URL are normalised away.
        let cfg = AiConfig::from_toml_str("base_url = \"http://localhost:11434/v1/\"\n");
        assert_eq!(cfg.base_url, "http://localhost:11434/v1");
        assert_eq!(cfg.host(), "localhost:11434");
        assert_eq!(AiConfig::default().host(), "openrouter.ai");
    }

    #[test]
    fn template_parses_to_the_defaults() {
        // The shipped template must resolve to exactly the
        // built-in defaults, like the theme template's pin.
        assert_eq!(AiConfig::from_toml_str(AI_TEMPLATE), AiConfig::default());
    }

    #[test]
    fn token_estimates_and_formatting() {
        assert_eq!(est_tokens(""), 0);
        assert_eq!(est_tokens("abcd"), 1);
        assert_eq!(est_tokens("abcde"), 2);
        assert_eq!(fmt_tokens(950), "~950");
        assert_eq!(fmt_tokens(1_234), "~1.2k");
        assert_eq!(fmt_tokens(12_345), "~12k");
    }

    #[test]
    fn system_content_layers_extra_before_core() {
        let mut cfg = AiConfig::default();
        assert_eq!(system_content(&cfg), PROTOCOL_CORE);
        cfg.system_prompt_extra = "Be terse.".to_string();
        let s = system_content(&cfg);
        assert!(s.starts_with("Be terse."));
        assert!(s.ends_with(PROTOCOL_CORE));
    }

    #[test]
    fn outline_context_marks_the_target_line() {
        let tree = vec![section(
            "impl",
            "impl App",
            10,
            90,
            vec![section("fn", "fn handle_key", 20, 40, vec![])],
        )];
        let out = outline_context(&tree, Some(&[0, 0]));
        assert!(out.contains("    10-90  impl App\n"), "got:\n{out}");
        assert!(out.contains(">>>   20-40  fn handle_key\n"), "got:\n{out}");
        let out = outline_context(&tree, None);
        assert!(!out.contains(">>>"), "got:\n{out}");
    }

    #[test]
    fn context_message_carries_outline_target_and_question() {
        let target = Target {
            title: "fn handle_key".into(),
            breadcrumb: "app.rs › impl App › fn handle_key".into(),
            start_line: 20,
            end_line: 40,
            source: "fn handle_key() {}".into(),
            gap: false,
        };
        let msg = context_message(
            "src/app.rs",
            "rust",
            ">>> 20-40  fn handle_key\n",
            &target,
            "Why?",
        );
        assert!(msg.starts_with("File: src/app.rs (rust)"));
        assert!(msg.contains("Target: app.rs › impl App › fn handle_key (lines 20-40)"));
        assert!(msg.contains("```rust\nfn handle_key() {}\n```"));
        assert!(msg.ends_with("Question: Why?"));
        // Gap targets describe themselves plainly.
        let gap = Target {
            gap: true,
            ..target.clone()
        };
        let msg = context_message("src/app.rs", "rust", "", &gap, "Why?");
        assert!(msg.contains("Target: lines 20-40 (code outside any section)"));
    }

    #[test]
    fn need_parsing_all_three_forms() {
        assert_eq!(
            parse_need("Let me check.\nNEED: lines 500-560\n"),
            Some(Need::Lines(500, 560))
        );
        assert_eq!(parse_need("NEED: lines 42"), Some(Need::Lines(42, 42)));
        assert_eq!(
            parse_need("NEED: section \"impl App > handle_key\""),
            Some(Need::Section("impl App > handle_key".into()))
        );
        assert_eq!(
            parse_need("NEED: find \"retry\""),
            Some(Need::Find("retry".into()))
        );
        // Unquoted arguments are accepted too.
        assert_eq!(
            parse_need("NEED: section impl App > handle_key"),
            Some(Need::Section("impl App > handle_key".into()))
        );
    }

    #[test]
    fn need_parsing_rejects_malformed() {
        assert_eq!(parse_need("NEED: lines x-y"), None);
        assert_eq!(parse_need("NEED: lines 0-5"), None);
        assert_eq!(parse_need("NEED: section \"\""), None);
        assert_eq!(parse_need("NEED: find \"\""), None);
        assert_eq!(parse_need("NEED: something else"), None);
        assert_eq!(parse_need("The answer is 42."), None);
        assert_eq!(parse_need(""), None);
    }

    #[test]
    fn usage_line_formats_present_parts() {
        let u = Usage {
            prompt_tokens: Some(1234),
            completion_tokens: Some(567),
            cost: Some(0.004),
        };
        assert_eq!(u.line(), "· 1,234 in / 567 out · $0.0040");
        let u = Usage {
            prompt_tokens: None,
            completion_tokens: None,
            cost: None,
        };
        assert_eq!(u.line(), "");
    }
}
