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

use std::collections::HashSet;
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

/// Which initial context a conversation starts with
/// (the `context_policy` key in `ai.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextPolicy {
    /// The folded view the user is looking at, and
    /// nothing else: every row of the current folded
    /// document, no cursor target at all (no reference,
    /// no source — the question concerns the document
    /// as a whole), and a selection's lines attached
    /// only where the view does not already show them.
    View,
    /// The folded view plus the cursor target as a
    /// reference only (no source attached); a
    /// selection's lines attach as under `View`.
    Folded,
    /// The original assembly (the preserved baseline):
    /// the complete outline hierarchy plus the target's
    /// full source attached.
    Full,
}

impl ContextPolicy {
    /// Parse the `ai.toml` spelling. Anything that is
    /// not a recognised value falls back to `View` —
    /// silently, the way every other invalid `ai.toml`
    /// value falls back to its default.
    pub fn parse(value: &str) -> ContextPolicy {
        match value.trim().to_ascii_lowercase().as_str() {
            "folded" => ContextPolicy::Folded,
            "full" => ContextPolicy::Full,
            _ => ContextPolicy::View,
        }
    }

    /// The `ai.toml` / log spelling of the policy.
    pub fn as_str(&self) -> &'static str {
        match self {
            ContextPolicy::View => "view",
            ContextPolicy::Folded => "folded",
            ContextPolicy::Full => "full",
        }
    }
}

impl Default for ContextPolicy {
    fn default() -> Self {
        ContextPolicy::View
    }
}
/// Fetch rounds allowed per user question before the
/// model is told to answer with what it has.
pub const MAX_FETCH_ROUNDS: usize = 4;

/// One named provider: an OpenAI-shaped endpoint, the
/// environment variable holding its key, and its
/// default model. Providers come from `ai.toml`'s
/// `[[providers]]` list (or the v1 flat fields, which
/// synthesise one), plus any the user added from the
/// panel that live in `state.toml` instead.
#[derive(Debug, Clone, PartialEq)]
pub struct Provider {
    pub name: String,
    /// Provider endpoint base; requests go to
    /// `{base_url}/chat/completions`, the model list to
    /// `{base_url}/models`.
    pub base_url: String,
    /// The provider's default model slug. May be empty:
    /// no model chosen yet (the panel's switcher is how
    /// one gets picked).
    pub model: String,
    /// The environment variable holding the API key.
    /// Empty = no key is sent (keyless local providers).
    pub api_key_env: String,
}

impl Provider {
    /// The built-in default: OpenRouter with its free
    /// starter model.
    pub fn default_openrouter() -> Provider {
        Provider {
            name: "OpenRouter".to_string(),
            base_url: DEFAULT_BASE_URL.to_string(),
            model: DEFAULT_MODEL.to_string(),
            api_key_env: DEFAULT_KEY_ENV.to_string(),
        }
    }

    /// Whether this provider expects a key at all.
    pub fn wants_key(&self) -> bool {
        !self.api_key_env.is_empty()
    }
}

/// The resolved AI configuration: one provider with
/// its effective model (a per-provider `state.toml`
/// override beats the provider's own default), plus
/// the shared system-prompt layer.
#[derive(Debug, Clone, PartialEq)]
pub struct AiConfig {
    /// The active provider's display name.
    pub provider_name: String,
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
    /// The initial-context policy (see `ContextPolicy`):
    /// resolved from `ai.toml`'s `context_policy` key.
    pub context_policy: ContextPolicy,
}

impl Default for AiConfig {
    fn default() -> Self {
        AiConfig {
            provider_name: "OpenRouter".to_string(),
            base_url: DEFAULT_BASE_URL.to_string(),
            model: DEFAULT_MODEL.to_string(),
            api_key_env: DEFAULT_KEY_ENV.to_string(),
            system_prompt_extra: String::new(),
            context_policy: ContextPolicy::default(),
        }
    }
}

/// The `ai.toml` deserialisation shape: the v1 flat
/// fields (all optional), the optional `provider`
/// selector naming the default-active entry of the
/// `[[providers]]` list, and the list itself.
#[derive(Debug, Default, serde::Deserialize)]
struct AiFile {
    base_url: Option<String>,
    model: Option<String>,
    api_key_env: Option<String>,
    system_prompt_extra: Option<String>,
    context_policy: Option<String>,
    provider: Option<String>,
    providers: Option<Vec<ProviderFile>>,
    /// Opt-in research logging directory (see
    /// `crate::ailog`); the `GEV_AI_LOG_DIR` env var
    /// beats it when both are set.
    log_dir: Option<String>,
}

/// One `[[providers]]` entry as written in `ai.toml`.
#[derive(Debug, serde::Deserialize)]
struct ProviderFile {
    name: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    api_key_env: Option<String>,
}

/// The parsed provider set from one `ai.toml`: the
/// list (never empty — the built-in default stands in
/// when the file names none), the config-level
/// preferred provider name, and the shared
/// system-prompt layer.
#[derive(Debug, Clone, PartialEq)]
pub struct AiProviders {
    pub list: Vec<Provider>,
    pub preferred: Option<String>,
    pub system_prompt_extra: String,
    /// The `log_dir` from `ai.toml` (research logging,
    /// see `crate::ailog`), when configured.
    pub log_dir: Option<String>,
    /// The initial-context policy from `ai.toml`'s
    /// `context_policy` key (see `ContextPolicy`);
    /// `Folded` when the key is absent or invalid.
    pub context_policy: ContextPolicy,
}

impl Default for AiProviders {
    fn default() -> Self {
        AiProviders {
            list: vec![Provider::default_openrouter()],
            preferred: None,
            system_prompt_extra: String::new(),
            log_dir: None,
            context_policy: ContextPolicy::default(),
        }
    }
}

impl AiProviders {
    /// Parse config text. The v1 flat fields, when any
    /// is present, synthesise the FIRST provider (named
    /// "OpenRouter" when its endpoint is OpenRouter's,
    /// else "default"), with per-field defaults exactly
    /// as the flat format always applied them; the
    /// `[[providers]]` entries follow. Entries without
    /// a usable name or endpoint are skipped, duplicate
    /// names keep the first, and an empty result falls
    /// back to the built-in default — so a malformed or
    /// partial file still yields a usable set.
    pub fn from_toml_str(text: &str) -> AiProviders {
        let Ok(file) = toml::from_str::<AiFile>(text) else {
            return AiProviders::default();
        };
        let mut out = AiProviders {
            list: Vec::new(),
            preferred: file
                .provider
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            system_prompt_extra: file
                .system_prompt_extra
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .to_string(),
            log_dir: file
                .log_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            context_policy: file
                .context_policy
                .as_deref()
                .map(ContextPolicy::parse)
                .unwrap_or_default(),
        };
        // The v1 flat provider, synthesised from the
        // flat resolution (defaults per missing field).
        if file.base_url.is_some() || file.model.is_some() || file.api_key_env.is_some() {
            let mut flat = AiConfig::default();
            if let Some(v) = file.base_url.filter(|s| !s.trim().is_empty()) {
                flat.base_url = v.trim().trim_end_matches('/').to_string();
            }
            if let Some(v) = file.model.filter(|s| !s.trim().is_empty()) {
                flat.model = v.trim().to_string();
            }
            if let Some(v) = file.api_key_env {
                flat.api_key_env = v.trim().to_string();
            }
            let name = if flat.base_url.contains("openrouter.ai") {
                "OpenRouter"
            } else {
                "default"
            };
            out.list.push(Provider {
                name: name.to_string(),
                base_url: flat.base_url,
                model: flat.model,
                api_key_env: flat.api_key_env,
            });
        }
        for entry in file.providers.unwrap_or_default() {
            let (Some(name), Some(base_url)) = (
                entry.name.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                entry
                    .base_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
            ) else {
                continue;
            };
            if out.list.iter().any(|p| p.name == name) {
                continue;
            }
            out.list.push(Provider {
                name: name.to_string(),
                base_url: base_url.trim_end_matches('/').to_string(),
                model: entry
                    .model
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string(),
                api_key_env: entry
                    .api_key_env
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string(),
            });
        }
        if out.list.is_empty() {
            out.list.push(Provider::default_openrouter());
        }
        out
    }

    /// Load the provider set from `ai.toml`'s default
    /// location. A missing or unreadable file yields
    /// the defaults.
    pub fn load() -> AiProviders {
        match ai_path() {
            Some(path) => match std::fs::read_to_string(&path) {
                Ok(text) => AiProviders::from_toml_str(&text),
                Err(_) => AiProviders::default(),
            },
            None => AiProviders::default(),
        }
    }

    /// The provider with this exact name, when present.
    pub fn provider_named(&self, name: &str) -> Option<&Provider> {
        self.list.iter().find(|p| p.name == name)
    }

    /// Resolve the effective config: the provider named
    /// by `active` (the state override) when it exists,
    /// else the config's `provider` selector, else the
    /// first entry; the model is the per-provider
    /// `model_override` when given, else the provider's
    /// own default.
    pub fn resolve(
        &self,
        active: Option<&str>,
        model_override: Option<&str>,
    ) -> AiConfig {
        let provider = active
            .and_then(|n| self.provider_named(n))
            .or_else(|| {
                self.preferred
                    .as_deref()
                    .and_then(|n| self.provider_named(n))
            })
            .or_else(|| self.list.first())
            .cloned()
            .unwrap_or_else(Provider::default_openrouter);
        let model = model_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| provider.model.clone());
        AiConfig {
            provider_name: provider.name,
            base_url: provider.base_url,
            model,
            api_key_env: provider.api_key_env,
            system_prompt_extra: self.system_prompt_extra.clone(),
            context_policy: self.context_policy,
        }
    }
}

impl AiConfig {
    /// Parse config text into the single effective
    /// config (no state overrides): the provider
    /// resolution of `AiProviders::from_toml_str`. A
    /// malformed file yields the defaults wholesale, a
    /// partial file the defaults per missing field.
    pub fn from_toml_str(text: &str) -> AiConfig {
        AiProviders::from_toml_str(text).resolve(None, None)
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
# PRIVACY, plainly: when you ask a question, gev sends
# your current folded view of the file (see
# context_policy below), any lines you explicitly
# selected that the view does not already show, your
# question, and the conversation so far to the active
# provider below —
# nothing else: no whole file beyond what the view
# shows, no other files, no config, and never your API
# key inside a prompt. Keys are read from environment
# variables (each provider's api_key_env), so they
# never sit in this file.
#
# Providers: each [[providers]] entry names an endpoint,
# the environment variable holding its key, and a default
# model. In the ask panel, Ctrl+P switches provider and
# model; the switcher can also add a provider, which gev
# APPENDS to this file as a new [[providers]] entry (it
# never rewrites what is already here). Your panel choices
# — the active provider and a per-provider model override —
# are remembered in state.toml and beat this file's model
# until you change them; delete those lines there to fall
# back to the defaults below.

[[providers]]
# Shown in the panel's provider switcher.
name = "OpenRouter"
# The provider endpoint. OpenRouter is the default; any
# OpenAI-compatible endpoint works (OpenAI, DeepSeek, a
# local Ollama at http://localhost:11434/v1, ...).
base_url = "https://openrouter.ai/api/v1"
# The environment variable holding your API key, e.g.
#   export OPENROUTER_API_KEY="sk-or-..."
# Set it in your shell, not here. An empty value ("")
# means "send no key" — right for keyless local providers.
api_key_env = "OPENROUTER_API_KEY"
# The model to ask. OpenRouter slugs look like
# "vendor/model"; ":free" variants are free-tier (with
# their own rate limits). This default was a current free
# model when gev shipped; if it has been retired, pick
# another from https://openrouter.ai/models, or press
# Ctrl+P in the panel and pick from the live list.
model = "google/gemma-4-31b-it:free"

# A second provider looks like this (uncomment to use):
# [[providers]]
# name = "Ollama (local)"
# base_url = "http://localhost:11434/v1"
# api_key_env = ""
# model = "llama3.1"

# Optional: which provider is active when no panel choice
# has been remembered yet — a provider name from the list.
# provider = "OpenRouter"

# Optional: the context policy — what the first message
# of a conversation contains:
#   "view" (the default): your current folded view of
#     the file — every row as you see it folded — and
#     nothing else. The cursor plays no part: no target
#     is named and no source is attached, so the model
#     fetches what it needs through the fetch loop.
#     Lines you select are attached only where the view
#     does not already show them.
#   "folded": the view, plus the cursor's section named
#     as a reference only — its source is still NOT
#     attached.
#   "full": the original assembly, kept as a baseline —
#     the complete outline hierarchy plus the target
#     section's full source, attached up front.
# context_policy = "view"

# Optional extra system prompt: your style and domain
# instructions ("answer tersely", "explain for a Rust
# beginner", ...). It is inserted before gev's fixed
# protocol instructions, which always apply.
# system_prompt_extra = ""

# Optional research logging (off unless set): when a
# log directory is configured here — or via the
# GEV_AI_LOG_DIR environment variable, which wins —
# each run records its AI sessions (questions, request
# bodies, responses, usage, fetches) as JSONL plus
# payload files under <dir>/<session>/. API keys are
# never recorded. See docs/tui/AI.md, "Research
# logging".
# log_dir = ""
"##;

/// The outcome of trying to persist a panel-added
/// provider into `ai.toml`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AppendOutcome {
    /// The `[[providers]]` entry was appended to the
    /// file, existing content untouched.
    Appended,
    /// The append was not safe (or not possible); the
    /// caller keeps the provider in `state.toml`
    /// instead.
    FellBack,
}

/// Escape a string as a TOML basic string (the subset
/// the appended entry needs).
fn toml_basic_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Append a provider to `ai.toml` as a new
/// `[[providers]]` entry — append-only: the existing
/// bytes are never rewritten or reformatted. The
/// append is attempted only when it is provably safe:
/// the file exists, parses as TOML, and contains no
/// table header other than `[[providers]]` (a value
/// written under a trailing table header would silently
/// land in that table, not in the new entry; a `[` at a
/// line start inside a multi-line string also trips
/// this check, which simply falls back — the safe
/// direction). Anything else returns `FellBack` and the
/// caller stores the provider in `state.toml` instead.
pub fn append_provider_to_config(path: &std::path::Path, provider: &Provider) -> AppendOutcome {
    use std::io::Write as _;
    let Ok(text) = std::fs::read_to_string(path) else {
        return AppendOutcome::FellBack;
    };
    if toml::from_str::<toml::Value>(&text).is_err() {
        return AppendOutcome::FellBack;
    }
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with('[') && !t.starts_with("[[providers]]") {
            return AppendOutcome::FellBack;
        }
    }
    let block = format!(
        "\n[[providers]]\nname = {}\nbase_url = {}\napi_key_env = {}\nmodel = {}\n",
        toml_basic_string(&provider.name),
        toml_basic_string(&provider.base_url),
        toml_basic_string(&provider.api_key_env),
        toml_basic_string(&provider.model),
    );
    let appended = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .and_then(|mut f| f.write_all(block.as_bytes()));
    match appended {
        Ok(()) => AppendOutcome::Appended,
        Err(_) => AppendOutcome::FellBack,
    }
}

/// Append a provider to the `ai.toml` at its default
/// location (see `append_provider_to_config`).
pub fn append_provider(provider: &Provider) -> AppendOutcome {
    match ai_path() {
        Some(path) => append_provider_to_config(&path, provider),
        None => AppendOutcome::FellBack,
    }
}

/// One entry of a provider's `GET /models` list, as the
/// panel's switcher shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    /// The model's context length, when the provider
    /// reports one.
    pub context_length: Option<u64>,
    /// Zero-priced, or a `:free` slug: shown with a
    /// FREE tag in the switcher.
    pub free: bool,
}

/// Parse an OpenAI-shaped `GET /models` response body.
/// Per-entry tolerant: entries without a usable id are
/// skipped; a body without a `data` array is an error.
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
        out.push(ModelInfo {
            id: id.to_string(),
            context_length: entry.get("context_length").and_then(|c| c.as_u64()),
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
        let _ = tx.send(fetch_models(&base_url, key.as_deref()));
    });
}

fn fetch_models(base_url: &str, key: Option<&str>) -> Result<Vec<ModelInfo>, String> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut req = agent
        .get(&url)
        .header("HTTP-Referer", "https://github.com/black-ether/rrg")
        .header("X-Title", "gev");
    if let Some(key) = key {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    let mut resp = req
        .call()
        .map_err(|e| friendly_transport_error(&e))?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(http_error_message(status, &text));
    }
    parse_models(&text)
}

/// Read the API key from the environment variable the
/// config names, at send time. `None` when the config
/// wants no key, or when the variable is unset/empty —
/// the caller turns the latter into the setup notice.
pub fn resolve_key(cfg: &AiConfig) -> Option<String> {
    resolve_provider_key(&Provider {
        name: cfg.provider_name.clone(),
        base_url: cfg.base_url.clone(),
        model: cfg.model.clone(),
        api_key_env: cfg.api_key_env.clone(),
    })
}

/// `resolve_key` for a bare provider (the model-list
/// fetch resolves the key before any config exists).
pub fn resolve_provider_key(provider: &Provider) -> Option<String> {
    if !provider.wants_key() {
        return None;
    }
    std::env::var(&provider.api_key_env)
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
target's source code in a fenced block. The target may instead be \
lines the user selected in the viewer: the \"Target:\" line then reads \
\"selection, lines ...\" and the source arrives in one or more labeled \
fenced blocks, one per contiguous range. Code gev fetched for you later \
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

/// The context-description paragraph of the protocol
/// core under the `folded` policy: same slot as
/// `PROTOCOL_CORE`'s first paragraph, describing the
/// folded view instead of the outline-plus-source
/// assembly. Everything after that paragraph — the
/// answer instruction and the NEED protocol — is
/// shared verbatim (see `protocol_core`).
pub const PROTOCOL_CONTEXT_FOLDED: &str = "\
You are an AI assistant inside gev, a terminal code-outline viewer. \
The user is reading one source file. You are given the user's current \
folded view of the file: one line per visible row — section headers \
indented by depth, each with its line range and title, and the source \
lines of expanded sections, each prefixed with its line number. \
Collapsed sections appear as header lines only: their bodies are NOT \
in your context, and neither is anything else the view does not show. \
A \"Target:\" line names the section, block, or lines the user is \
asking about. Unless source is attached under it in a fenced block, \
the target is a reference only — its source is not attached, so fetch \
it before answering about it. The target may instead be lines the \
user selected in the viewer: the \"Target:\" line then reads \
\"selection, lines ...\" and any selected lines that are not already \
visible in the view arrive in one or more labeled fenced blocks, one \
per contiguous range. Code gev fetched for you later is labeled \
\"[gev fetched: ...]\".";

/// The context-description paragraph of the protocol
/// core under the `view` policy: same slot as
/// `PROTOCOL_CORE`'s first paragraph, describing the
/// folded view with no target marked — the question
/// concerns the document as a whole unless a selection
/// is attached. Everything after that paragraph is
/// shared verbatim (see `protocol_core`).
pub const PROTOCOL_CONTEXT_VIEW: &str = "\
You are an AI assistant inside gev, a terminal code-outline viewer. \
The user is reading one source file. You are given the user's current \
folded view of the whole file: one line per visible row — section \
headers indented by depth, each with its line range and title, and \
the source lines of expanded sections, each prefixed with its line \
number. Collapsed sections appear as header lines only: their bodies \
are NOT in your context, and neither is anything else the view does \
not show. No target is marked and no source is attached: the user's \
question concerns the document as a whole, so fetch anything you \
need before answering about it. The one exception is lines the user \
selected in the viewer: a \"Target:\" line then reads \"selection, \
lines ...\" and any selected lines that are not already visible in \
the view arrive in one or more labeled fenced blocks, one per \
contiguous range. Code gev fetched for you later is labeled \
\"[gev fetched: ...]\".";

/// `PROTOCOL_CORE` with its first (context-description)
/// paragraph replaced by `paragraph`: the separator
/// and everything after the original paragraph — the
/// answer instruction and the NEED protocol — stay
/// byte-identical.
fn core_with_context_paragraph(paragraph: &str) -> String {
    let marker = "labeled \"[gev fetched: ...]\".";
    let Some(m_end) = PROTOCOL_CORE.find(marker).map(|i| i + marker.len()) else {
        return PROTOCOL_CORE.to_string();
    };
    let Some(a_start) = PROTOCOL_CORE.find("Answer the user's question") else {
        return PROTOCOL_CORE.to_string();
    };
    if a_start < m_end {
        return PROTOCOL_CORE.to_string();
    }
    // `m_end..` carries the original paragraph
    // separator and the whole shared tail.
    format!("{}{}", paragraph, &PROTOCOL_CORE[m_end..])
}

/// The protocol core for a context policy: `Full`
/// yields `PROTOCOL_CORE` itself; `Folded` and `View`
/// swap only its context-description paragraph,
/// keeping the separator and everything after it
/// byte-identical — the NEED instructions do not
/// change with the policy.
pub fn protocol_core(policy: ContextPolicy) -> String {
    match policy {
        ContextPolicy::Full => PROTOCOL_CORE.to_string(),
        ContextPolicy::Folded => core_with_context_paragraph(PROTOCOL_CONTEXT_FOLDED),
        ContextPolicy::View => core_with_context_paragraph(PROTOCOL_CONTEXT_VIEW),
    }
}

/// The system message content: the user's extra layer
/// (when any) followed by the protocol core for the
/// config's context policy.
pub fn system_content(cfg: &AiConfig) -> String {
    let core = protocol_core(cfg.context_policy);
    if cfg.system_prompt_extra.is_empty() {
        core
    } else {
        format!("{}\n\n{}", cfg.system_prompt_extra, core)
    }
}

/// One contiguous chunk of a target's source: a
/// 1-based inclusive line range and its exact text.
/// Section and gap targets have exactly one block; a
/// selection target has one per merged range.
#[derive(Debug, Clone, PartialEq)]
pub struct TargetBlock {
    pub start_line: usize,
    pub end_line: usize,
    pub source: String,
}

/// The ask target: the section at the cursor, the gap
/// block when the cursor sits on uncovered lines, or
/// the view-mode text selection when the ask was
/// triggered with one active.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// Short display name for the preview line (the
    /// breadcrumb's last element, or `gap block`).
    pub title: String,
    /// The full breadcrumb: `file › parent › section`.
    pub breadcrumb: String,
    /// 1-based inclusive line range of the target: for
    /// a selection, the whole span from the first
    /// range's start to the last range's end.
    pub start_line: usize,
    pub end_line: usize,
    /// The target's exact source lines, joined (all
    /// blocks, in order).
    pub source: String,
    /// True when the target is a gap block (uncovered
    /// lines), not a section.
    pub gap: bool,
    /// True when the target is a view-mode text
    /// selection, snapshotted when the panel opened.
    pub selection: bool,
    /// The target's source as contiguous blocks (see
    /// `TargetBlock`): one for section/gap targets,
    /// one per merged range for a selection.
    pub blocks: Vec<TargetBlock>,
    /// For a selection target: the display path of the
    /// single section containing the whole selection
    /// (`impl App > handle_key`, no file element), when
    /// there is one.
    pub container: Option<String>,
}

impl Target {
    /// The target's merged source ranges, in order —
    /// one per block. Two targets covering the same
    /// lines have the same ranges, whatever kind of
    /// target each is.
    pub fn ranges(&self) -> Vec<(usize, usize)> {
        self.blocks
            .iter()
            .map(|b| (b.start_line, b.end_line))
            .collect()
    }

    /// Total source lines across all blocks.
    pub fn total_lines(&self) -> usize {
        self.blocks
            .iter()
            .map(|b| b.end_line.saturating_sub(b.start_line) + 1)
            .sum()
    }
}

/// Merge 1-based inclusive line ranges that overlap
/// or touch (`next.start <= last.end + 1`): the
/// selection mapping's ranges, built row by row, come
/// out as one block per contiguous run of source.
pub fn merge_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (a, b) in ranges {
        if let Some(last) = out.last_mut() {
            if a <= last.1.saturating_add(1) {
                if b > last.1 {
                    last.1 = b;
                }
                continue;
            }
        }
        out.push((a, b));
    }
    out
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
    let target_desc = if target.selection {
        match &target.container {
            Some(c) => format!(
                "selection, lines {}-{} (in {})",
                target.start_line, target.end_line, c
            ),
            None => format!(
                "selection, lines {}-{}",
                target.start_line, target.end_line
            ),
        }
    } else if target.gap {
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
    // One block renders exactly as a section target
    // always has — a single unlabeled fence. Several
    // (a selection spanning disjoint ranges) each get
    // a `Lines a–b:` label over their own fence.
    let source_part = if target.blocks.len() > 1 {
        target
            .blocks
            .iter()
            .map(|b| {
                format!(
                    "Lines {}–{}:\n```{lang}\n{}\n```",
                    b.start_line, b.end_line, b.source
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        format!("```{lang}\n{}\n```", target.source)
    };
    format!(
        "File: {file_path} ({lang})\n\nOutline:\n{outline}\nTarget: {target_desc}\n{source_part}\n\nQuestion: {question}"
    )
}

/// The parts of `ranges` whose lines are NOT in
/// `visible` — the folded policy's line-level dedupe:
/// a selection attaches only the lines the folded
/// view does not already show. The input ranges are
/// merged (sorted, disjoint); the output keeps that
/// shape, splitting a range around visible lines.
pub fn subtract_visible(
    ranges: &[(usize, usize)],
    visible: &HashSet<usize>,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for &(a, b) in ranges {
        let mut start: Option<usize> = None;
        for n in a..=b {
            if visible.contains(&n) {
                if let Some(s) = start.take() {
                    out.push((s, n - 1));
                }
            } else if start.is_none() {
                start = Some(n);
            }
        }
        if let Some(s) = start {
            out.push((s, b));
        }
    }
    out
}

/// Render attached source blocks the way
/// `context_message` renders a target's: a single
/// block as one unlabeled fence, several as a
/// `Lines a–b:` label over each fence.
fn render_blocks(blocks: &[TargetBlock], lang: &str) -> String {
    if blocks.len() > 1 {
        blocks
            .iter()
            .map(|b| {
                format!(
                    "Lines {}–{}:\n```{lang}\n{}\n```",
                    b.start_line, b.end_line, b.source
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        format!("```{lang}\n{}\n```", blocks[0].source)
    }
}

/// The first user message of a conversation under the
/// `folded` policy: the current folded view (built by
/// the app from its row model), a `Target:` line whose
/// description the caller composes (a reference for a
/// cursor target; the selection's ranges for a
/// selection target), the attached source blocks —
/// only the selected lines the view does not already
/// show, and empty for a cursor target — and the
/// question. No separate outline is attached: the
/// view replaces it.
pub fn folded_context_message(
    file_path: &str,
    lang: &str,
    view: &str,
    target_desc: &str,
    attached: &[TargetBlock],
    question: &str,
) -> String {
    if attached.is_empty() {
        format!(
            "File: {file_path} ({lang})\n\nView:\n{view}\nTarget: {target_desc}\n\nQuestion: {question}"
        )
    } else {
        let source_part = render_blocks(attached, lang);
        format!(
            "File: {file_path} ({lang})\n\nView:\n{view}\nTarget: {target_desc}\n{source_part}\n\nQuestion: {question}"
        )
    }
}

/// The first user message of a conversation under the
/// `view` policy when the ask carries no selection:
/// the current folded view and the question, nothing
/// else — no `Target:` line, no attached source; the
/// question concerns the document as a whole. (A
/// selection ask under `view` renders through
/// `folded_context_message`, exactly as under
/// `folded`.)
pub fn view_context_message(
    file_path: &str,
    lang: &str,
    view: &str,
    question: &str,
) -> String {
    format!("File: {file_path} ({lang})\n\nView:\n{view}\nQuestion: {question}")
}

/// The send preview's target phrase: `section <path>`,
/// `gap lines <a>–<b>`, or `selection` (whose preview
/// line carries the span and line count itself — see
/// `Model::ai_preview`).
pub fn preview_target(target: &Target) -> String {
    if target.selection {
        return "selection".to_string();
    }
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
    /// The provider's usage object verbatim, as
    /// received (cache/reasoning token details and
    /// all); the research logger records and sums
    /// from this. `None` when the provider sent no
    /// usage (or in hand-built values, e.g. tests).
    pub raw: Option<serde_json::Value>,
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

/// The exact request body a chat request sends, as a
/// JSON value: the model, the messages, and gev's
/// fixed streaming/usage asks. One builder for the
/// wire and the research logger, so both see the same
/// request (see `request_body_bytes`).
pub fn build_request_body(cfg: &AiConfig, messages: &[ChatMessage]) -> serde_json::Value {
    let msgs: Vec<serde_json::Value> = messages
        .iter()
        .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
        .collect();
    serde_json::json!({
        "model": cfg.model,
        "messages": msgs,
        "stream": true,
        "usage": { "include": true },
        "stream_options": { "include_usage": true },
    })
}

/// The request body's exact bytes. The client sends
/// these very bytes (never a re-serialisation), so a
/// recorded copy is byte-identical to the wire.
pub fn request_body_bytes(cfg: &AiConfig, messages: &[ChatMessage]) -> Vec<u8> {
    serde_json::to_vec(&build_request_body(cfg, messages)).unwrap_or_default()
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
) {
    std::thread::spawn(move || {
        run_request(&cfg, key.as_deref(), &body, &tx, &cancel, trace.as_ref());
    });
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
    trace: Option<&crate::ailog::RequestTrace>,
) {
    let outcome = run_stream(cfg, key, body, tx, cancel);
    if let Some(t) = trace {
        let need_line = if outcome.error.is_none() && parse_need(&outcome.content).is_some() {
            outcome
                .content
                .lines()
                .find(|l| l.trim_start().starts_with("NEED:"))
                .map(|l| l.trim().to_string())
        } else {
            None
        };
        t.logger.request_end(crate::ailog::RequestEnd {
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
            usage: outcome.usage.as_ref().and_then(|u| u.raw.clone()),
            error: outcome.error.clone(),
            response: Some(crate::ailog::ResponseData {
                content: outcome.content.clone(),
                reasoning: outcome.reasoning.clone(),
                need_line,
                partial: outcome.partial,
            }),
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

fn run_stream(
    cfg: &AiConfig,
    key: Option<&str>,
    body: &[u8],
    tx: &Sender<AiEvent>,
    cancel: &AtomicBool,
) -> ReqOutcome {
    let started = std::time::Instant::now();
    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(600)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut req = agent
        .post(&url)
        .header("Content-Type", "application/json")
        .header("HTTP-Referer", "https://github.com/black-ether/rrg")
        .header("X-Title", "gev");
    if let Some(key) = key {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    let resp = req.send(body);
    let mut resp = match resp {
        Ok(r) => r,
        Err(e) => {
            return ReqOutcome::failed(started, None, friendly_transport_error(&e), String::new());
        }
    };
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let text = resp.body_mut().read_to_string().unwrap_or_default();
        return ReqOutcome::failed(
            started,
            Some(status),
            http_error_message(status, &text),
            text,
        );
    }
    let mut partial = ReqPartial {
        status: Some(status),
        ttft_ms: None,
        usage: None,
        content: String::new(),
        reasoning: String::new(),
    };
    let reader = resp.into_body().into_reader();
    let mut lines = BufReader::new(reader).lines();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return ReqOutcome::cancelled(started, partial);
        }
        let line = match lines.next() {
            Some(Ok(l)) => l,
            Some(Err(e)) => {
                let mut out = ReqOutcome::failed(
                    started,
                    Some(status),
                    format!("stream broke: {e}"),
                    std::mem::take(&mut partial.content),
                );
                out.reasoning = partial.reasoning;
                out.ttft_ms = partial.ttft_ms;
                out.usage = partial.usage;
                out.partial = true;
                return out;
            }
            None => break,
        };
        // …and again after the read: a chunk that
        // landed while the read was blocked must not be
        // delivered once the user has cancelled.
        if cancel.load(Ordering::Relaxed) {
            return ReqOutcome::cancelled(started, partial);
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
            let mut out = ReqOutcome::failed(
                started,
                Some(status),
                msg.to_string(),
                std::mem::take(&mut partial.content),
            );
            out.reasoning = partial.reasoning;
            out.ttft_ms = partial.ttft_ms;
            out.usage = partial.usage;
            out.partial = true;
            return out;
        }
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            partial.usage = Some(Usage {
                prompt_tokens: u.get("prompt_tokens").and_then(|t| t.as_u64()),
                completion_tokens: u.get("completion_tokens").and_then(|t| t.as_u64()),
                cost: u.get("cost").and_then(|c| c.as_f64()),
                raw: Some(u.clone()),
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
            if partial.ttft_ms.is_none() {
                partial.ttft_ms = Some(started.elapsed().as_millis() as u64);
            }
            partial.reasoning.push_str(r);
            if tx.send(AiEvent::Reasoning(r.to_string())).is_err() {
                return ReqOutcome::cancelled(started, partial);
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
                return ReqOutcome::cancelled(started, partial);
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return ReqOutcome::cancelled(started, partial);
    }
    ReqOutcome {
        status: Some(status),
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
        // The layering pin is against the `full`
        // policy's core (the default config is now
        // `view`; see the next tests).
        let mut cfg = AiConfig {
            context_policy: ContextPolicy::Full,
            ..AiConfig::default()
        };
        assert_eq!(system_content(&cfg), PROTOCOL_CORE);
        cfg.system_prompt_extra = "Be terse.".to_string();
        let s = system_content(&cfg);
        assert!(s.starts_with("Be terse."));
        assert!(s.ends_with(PROTOCOL_CORE));
    }

    #[test]
    fn context_policy_parses_with_view_as_default() {
        assert_eq!(ContextPolicy::parse("full"), ContextPolicy::Full);
        assert_eq!(ContextPolicy::parse(" Full "), ContextPolicy::Full);
        assert_eq!(ContextPolicy::parse("folded"), ContextPolicy::Folded);
        assert_eq!(ContextPolicy::parse("view"), ContextPolicy::View);
        assert_eq!(ContextPolicy::parse(" View "), ContextPolicy::View);
        // Unrecognised values fall back to the default,
        // silently — the way other invalid ai.toml
        // values fall back.
        assert_eq!(ContextPolicy::parse("banana"), ContextPolicy::View);
        assert_eq!(ContextPolicy::parse(""), ContextPolicy::View);
        assert_eq!(ContextPolicy::default(), ContextPolicy::View);
        // Absent key → view; the key resolves through
        // the provider set into the effective config.
        assert_eq!(
            AiConfig::from_toml_str("").context_policy,
            ContextPolicy::View
        );
        assert_eq!(
            AiConfig::from_toml_str("context_policy = \"full\"\n").context_policy,
            ContextPolicy::Full
        );
        assert_eq!(
            AiConfig::from_toml_str("context_policy = \"folded\"\n").context_policy,
            ContextPolicy::Folded
        );
        assert_eq!(
            AiConfig::from_toml_str("context_policy = \"sideways\"\n").context_policy,
            ContextPolicy::View
        );
        let p = AiProviders::from_toml_str("context_policy = \"full\"\n");
        assert_eq!(p.resolve(None, None).context_policy, ContextPolicy::Full);
    }

    #[test]
    fn folded_core_swaps_only_the_context_paragraph() {
        assert_eq!(protocol_core(ContextPolicy::Full), PROTOCOL_CORE);
        let folded = protocol_core(ContextPolicy::Folded);
        assert!(folded.starts_with(PROTOCOL_CONTEXT_FOLDED), "{folded}");
        // The folded paragraph says what the policy
        // promises: a folded view, collapsed = header
        // only, fetch before answering.
        assert!(folded.contains("current folded view of the file"), "{folded}");
        assert!(folded.contains("Collapsed sections appear as header lines only"), "{folded}");
        assert!(folded.contains("their bodies are NOT"), "{folded}");
        assert!(folded.contains("fetch it before answering about it"), "{folded}");
        // The full policy's context description is gone.
        assert!(!folded.contains("You are given: the file's folded outline"), "{folded}");
        // Everything after the first paragraph — the
        // answer instruction and the NEED protocol — is
        // byte-identical to the full core's.
        let tail = PROTOCOL_CORE
            .split_once("Answer the user's question")
            .map(|(_, t)| t)
            .unwrap();
        assert!(folded.contains(&format!("Answer the user's question{tail}")), "{folded}");
        assert!(folded.contains("NEED: lines <start>-<end>"), "{folded}");
    }

    #[test]
    fn view_core_swaps_only_the_context_paragraph() {
        let view = protocol_core(ContextPolicy::View);
        assert!(view.starts_with(PROTOCOL_CONTEXT_VIEW), "{view}");
        // The view paragraph says what the policy
        // promises: the whole document's folded view,
        // no target marked, collapsed = header only.
        assert!(view.contains("current folded view of the whole file"), "{view}");
        assert!(view.contains("No target is marked"), "{view}");
        assert!(view.contains("concerns the document as a whole"), "{view}");
        assert!(view.contains("Collapsed sections appear as header lines only"), "{view}");
        // Neither the full nor the folded context
        // description survives.
        assert!(!view.contains("You are given: the file's folded outline"), "{view}");
        assert!(!view.contains("A \"Target:\" line names the section, block, or lines"), "{view}");
        // Everything after the first paragraph — the
        // answer instruction and the NEED protocol — is
        // byte-identical to the full core's.
        let tail = PROTOCOL_CORE
            .split_once("Answer the user's question")
            .map(|(_, t)| t)
            .unwrap();
        assert!(view.contains(&format!("Answer the user's question{tail}")), "{view}");
        assert!(view.contains("NEED: lines <start>-<end>"), "{view}");
        // And the default config's system content is
        // the view core.
        assert_eq!(system_content(&AiConfig::default()), view);
    }

    #[test]
    fn view_context_message_is_view_and_question_only() {
        let view = "    1-3  fn a() {\n    5-7  fn b() {\n";
        let msg = view_context_message("src/two.rs", "rust", view, "Why?");
        assert_eq!(
            msg,
            "File: src/two.rs (rust)\n\nView:\n    1-3  fn a() {\n    5-7  fn b() {\n\nQuestion: Why?"
        );
        assert!(!msg.contains("Target:"), "{msg}");
        assert!(!msg.contains("```"), "{msg}");
    }

    #[test]
    fn subtract_visible_splits_ranges_around_visible_lines() {
        let vis: HashSet<usize> = [2, 3, 7].into_iter().collect();
        // A range fully visible leaves nothing.
        assert_eq!(subtract_visible(&[(2, 3)], &vis), Vec::<(usize, usize)>::new());
        // A range fully hidden stays whole.
        assert_eq!(subtract_visible(&[(10, 12)], &vis), vec![(10, 12)]);
        // Visible lines split a range into runs.
        assert_eq!(
            subtract_visible(&[(1, 9)], &vis),
            vec![(1, 1), (4, 6), (8, 9)]
        );
        // The folded-header case: the header line is
        // visible, its hidden body attaches.
        assert_eq!(subtract_visible(&[(7, 9)], &vis), vec![(8, 9)]);
        // Multiple ranges keep their order and shape.
        assert_eq!(
            subtract_visible(&[(2, 4), (6, 8)], &vis),
            vec![(4, 4), (6, 6), (8, 8)]
        );
        assert_eq!(subtract_visible(&[], &vis), Vec::<(usize, usize)>::new());
    }

    #[test]
    fn folded_context_message_formats_view_target_and_blocks() {
        let view = "    1-3  fn a() {\n    5-7  fn b() {\n";
        // No attached blocks: view + reference + question.
        let msg = folded_context_message(
            "src/two.rs",
            "rust",
            view,
            "two.rs › fn a() { (lines 1-3) — reference only: its source is not attached",
            &[],
            "Why?",
        );
        assert!(msg.starts_with("File: src/two.rs (rust)\n\nView:\n"), "{msg}");
        assert!(msg.contains("    1-3  fn a() {\n"), "{msg}");
        assert!(msg.contains("\nTarget: two.rs › fn a() { (lines 1-3) — reference only"), "{msg}");
        assert!(!msg.contains("```"), "no fence without blocks: {msg}");
        assert!(msg.ends_with("\n\nQuestion: Why?"), "{msg}");
        // One attached block: the single unlabeled fence.
        let one = [TargetBlock {
            start_line: 6,
            end_line: 7,
            source: "    y();\n}".into(),
        }];
        let msg = folded_context_message("src/two.rs", "rust", view, "selection, lines 5-7", &one, "Why?");
        assert!(msg.contains("Target: selection, lines 5-7\n```rust\n    y();\n}\n```"), "{msg}");
        // Several: each labeled, like the full policy's.
        let two = [
            TargetBlock { start_line: 6, end_line: 6, source: "    y();".into() },
            TargetBlock { start_line: 9, end_line: 9, source: "    z();".into() },
        ];
        let msg = folded_context_message("src/two.rs", "rust", view, "selection, lines 5-9", &two, "Why?");
        assert!(msg.contains("Lines 6–6:\n```rust\n    y();\n```"), "{msg}");
        assert!(msg.contains("Lines 9–9:\n```rust\n    z();\n```"), "{msg}");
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
            selection: false,
            blocks: vec![TargetBlock {
                start_line: 20,
                end_line: 40,
                source: "fn handle_key() {}".into(),
            }],
            container: None,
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
    fn merge_ranges_merges_overlaps_and_adjacency_only() {
        // Overlapping and touching ranges coalesce.
        assert_eq!(merge_ranges(vec![(2, 3), (4, 4)]), vec![(2, 4)]);
        assert_eq!(merge_ranges(vec![(1, 10), (3, 5)]), vec![(1, 10)]);
        assert_eq!(merge_ranges(vec![(5, 7), (1, 3)]), vec![(1, 3), (5, 7)]);
        // A gap of one uncovered line keeps ranges apart.
        assert_eq!(merge_ranges(vec![(3, 3), (5, 6)]), vec![(3, 3), (5, 6)]);
        assert_eq!(merge_ranges(vec![]), Vec::<(usize, usize)>::new());
        assert_eq!(merge_ranges(vec![(9, 9)]), vec![(9, 9)]);
    }

    #[test]
    fn context_message_renders_a_selection_target() {
        let block = |a: usize, b: usize, s: &str| TargetBlock {
            start_line: a,
            end_line: b,
            source: s.into(),
        };
        let mut target = Target {
            title: "selection".into(),
            breadcrumb: "app.rs".into(),
            start_line: 20,
            end_line: 22,
            source: "l20\nl21\nl22".into(),
            gap: false,
            selection: true,
            blocks: vec![block(20, 22, "l20\nl21\nl22")],
            container: Some("impl App > fn handle_key".into()),
        };
        // One range: the plain single fence, and the
        // Target line names the selection and its
        // container.
        let msg = context_message("src/app.rs", "rust", "", &target, "Why?");
        assert!(
            msg.contains("Target: selection, lines 20-22 (in impl App > fn handle_key)"),
            "{msg}"
        );
        assert!(msg.contains("```rust\nl20\nl21\nl22\n```"), "{msg}");
        assert!(!msg.contains("Lines 20–22:"), "one block stays unlabeled: {msg}");
        // No container: the parenthetical goes away.
        target.container = None;
        let msg = context_message("src/app.rs", "rust", "", &target, "Why?");
        assert!(msg.contains("Target: selection, lines 20-22\n"), "{msg}");
        // Two disjoint ranges: each block gets its own
        // label and fence.
        target.start_line = 20;
        target.end_line = 30;
        target.blocks = vec![block(20, 22, "l20\nl21\nl22"), block(28, 30, "l28\nl29\nl30")];
        target.source = "l20\nl21\nl22\nl28\nl29\nl30".into();
        assert_eq!(target.total_lines(), 6);
        let msg = context_message("src/app.rs", "rust", "", &target, "Why?");
        assert!(
            msg.contains("Lines 20–22:\n```rust\nl20\nl21\nl22\n```"),
            "{msg}"
        );
        assert!(
            msg.contains("Lines 28–30:\n```rust\nl28\nl29\nl30\n```"),
            "{msg}"
        );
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
    fn v1_flat_fields_synthesise_a_single_provider() {
        // The Phase-1 shape: only flat fields. An
        // OpenRouter endpoint names the provider
        // "OpenRouter"; anything else is "default".
        let p = AiProviders::from_toml_str(
            "base_url = \"https://openrouter.ai/api/v1\"\nmodel = \"m/1\"\napi_key_env = \"K\"\n",
        );
        assert_eq!(p.list.len(), 1);
        assert_eq!(p.list[0].name, "OpenRouter");
        assert_eq!(p.list[0].model, "m/1");
        assert_eq!(p.list[0].api_key_env, "K");
        let p = AiProviders::from_toml_str(
            "base_url = \"http://localhost:11434/v1\"\napi_key_env = \"\"\n",
        );
        assert_eq!(p.list.len(), 1);
        assert_eq!(p.list[0].name, "default");
        assert_eq!(p.list[0].model, DEFAULT_MODEL, "flat defaults still fill");
        // No provider fields at all: the built-in
        // default stands in.
        let p = AiProviders::from_toml_str("system_prompt_extra = \"be terse\"\n");
        assert_eq!(p.list, vec![Provider::default_openrouter()]);
        assert_eq!(p.system_prompt_extra, "be terse");
    }

    #[test]
    fn providers_list_parsing_skips_and_dedups() {
        let text = r#"
provider = "Second"

[[providers]]
name = "First"
base_url = "https://one.example/v1"
api_key_env = "K1"
model = "m1"

[[providers]]
name = "Second"
base_url = "https://two.example/v1"

[[providers]]
name = "First"
base_url = "https://dupe.example/v1"

[[providers]]
name = ""
base_url = "https://blank-name.example/v1"

[[providers]]
name = "NoEndpoint"
"#;
        let p = AiProviders::from_toml_str(text);
        assert_eq!(p.list.len(), 2, "dupes and unusable entries drop: {:?}", p.list);
        assert_eq!(p.list[0].name, "First");
        assert_eq!(p.list[1].name, "Second");
        assert_eq!(p.list[1].model, "", "an absent model stays unchosen");
        assert_eq!(p.list[1].api_key_env, "", "an absent key env is keyless");
        assert_eq!(p.preferred.as_deref(), Some("Second"));
    }

    #[test]
    fn resolve_prefers_state_then_config_then_first_and_model_override_wins() {
        let p = AiProviders::from_toml_str(
            "provider = \"Second\"\n\
             [[providers]]\nname = \"First\"\nbase_url = \"https://one/v1\"\nmodel = \"m1\"\n\
             [[providers]]\nname = \"Second\"\nbase_url = \"https://two/v1\"\nmodel = \"m2\"\n",
        );
        // Config selector beats list order.
        let cfg = p.resolve(None, None);
        assert_eq!(cfg.provider_name, "Second");
        assert_eq!(cfg.model, "m2");
        // The state-active provider beats the selector.
        let cfg = p.resolve(Some("First"), None);
        assert_eq!(cfg.provider_name, "First");
        assert_eq!(cfg.base_url, "https://one/v1");
        // A stale state name falls back to the selector.
        let cfg = p.resolve(Some("Gone"), None);
        assert_eq!(cfg.provider_name, "Second");
        // The per-provider model override beats the
        // provider's own model; a blank one does not.
        let cfg = p.resolve(Some("First"), Some("picked/model"));
        assert_eq!(cfg.model, "picked/model");
        let cfg = p.resolve(Some("First"), Some("  "));
        assert_eq!(cfg.model, "m1");
    }

    #[test]
    fn append_provider_appends_without_touching_existing_bytes() {
        let dir = std::env::temp_dir().join(format!("gev-append-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ai.toml");
        let original = "base_url = \"https://openrouter.ai/api/v1\"\nmodel = \"m/1\"\napi_key_env = \"K\"\n";
        std::fs::write(&path, original).unwrap();
        let new = Provider {
            name: "Local \"quoted\"".to_string(),
            base_url: "http://localhost:11434/v1".to_string(),
            model: String::new(),
            api_key_env: String::new(),
        };
        assert_eq!(append_provider_to_config(&path, &new), AppendOutcome::Appended);
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.starts_with(original), "existing bytes untouched");
        // The merged file parses as BOTH providers: the
        // flat synthesis first, the appended entry after.
        let p = AiProviders::from_toml_str(&after);
        assert_eq!(p.list.len(), 2);
        assert_eq!(p.list[0].name, "OpenRouter");
        assert_eq!(p.list[1].name, "Local \"quoted\"");
        assert_eq!(p.list[1].base_url, "http://localhost:11434/v1");
        // A missing file cannot be appended to.
        assert_eq!(
            append_provider_to_config(&dir.join("nope.toml"), &new),
            AppendOutcome::FellBack
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_provider_refuses_when_a_table_header_would_capture_the_entry() {
        let dir = std::env::temp_dir().join(format!("gev-append2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ai.toml");
        std::fs::write(&path, "[other]\nx = 1\n").unwrap();
        let new = Provider::default_openrouter();
        assert_eq!(append_provider_to_config(&path, &new), AppendOutcome::FellBack);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[other]\nx = 1\n",
            "a refused append writes nothing"
        );
        // Unparseable content refuses too.
        std::fs::write(&path, "this is = not toml =\n").unwrap();
        assert_eq!(append_provider_to_config(&path, &new), AppendOutcome::FellBack);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_models_reads_ids_context_and_free() {
        let body = r#"{"data": [
            {"id": "vendor/big", "context_length": 262144,
             "pricing": {"prompt": "0.000001", "completion": "0.000002"}},
            {"id": "vendor/free-one:free", "context_length": 128000,
             "pricing": {"prompt": "0.5", "completion": "0.5"}},
            {"id": "vendor/zero", "pricing": {"prompt": "0", "completion": "0.0"}},
            {"name": "no id here"},
            {"id": "vendor/plain"}
        ]}"#;
        let models = parse_models(body).expect("the list parses");
        assert_eq!(models.len(), 4, "the id-less entry is skipped");
        assert_eq!(models[0].context_length, Some(262144));
        assert!(!models[0].free, "priced is not free");
        assert!(models[1].free, "the :free suffix marks it");
        assert!(models[2].free, "zero pricing marks it");
        assert_eq!(models[2].context_length, None);
        assert!(!models[3].free);
        assert!(parse_models("{}").is_err(), "no data array is an error");
        assert!(parse_models("not json").is_err());
    }

    #[test]
    fn resolve_key_reads_the_named_variable_at_call_time() {
        // A2 characterization: the key comes from the
        // environment variable the provider names, read
        // when asked — unset, empty, and whitespace-only
        // all mean "no key"; a present value is trimmed.
        // The variable name is unique to this test, so
        // no other test can observe the mutation.
        const VAR: &str = "GEV_A2_CHAR_KEY_ONE";
        std::env::remove_var(VAR);
        let provider = Provider {
            name: "Char".to_string(),
            base_url: "https://char.example/v1".to_string(),
            model: "m".to_string(),
            api_key_env: VAR.to_string(),
        };
        assert_eq!(resolve_provider_key(&provider), None, "unset");
        std::env::set_var(VAR, "");
        assert_eq!(resolve_provider_key(&provider), None, "empty");
        std::env::set_var(VAR, "   ");
        assert_eq!(resolve_provider_key(&provider), None, "whitespace only");
        std::env::set_var(VAR, "  sk-char  ");
        assert_eq!(
            resolve_provider_key(&provider),
            Some("sk-char".to_string()),
            "a present value is trimmed"
        );
        std::env::remove_var(VAR);
        // A provider naming no variable never has a key.
        let keyless = Provider {
            api_key_env: String::new(),
            ..provider.clone()
        };
        assert_eq!(resolve_provider_key(&keyless), None);
        // `resolve_key` reads the config's named
        // variable the same way.
        let cfg = AiConfig {
            api_key_env: VAR.to_string(),
            ..AiConfig::default()
        };
        assert_eq!(resolve_key(&cfg), None, "unset for the config too");
        std::env::set_var(VAR, "sk-cfg");
        assert_eq!(resolve_key(&cfg), Some("sk-cfg".to_string()));
        std::env::remove_var(VAR);
    }

    #[test]
    fn usage_line_formats_present_parts() {
        let u = Usage {
            prompt_tokens: Some(1234),
            completion_tokens: Some(567),
            cost: Some(0.004),
            raw: None,
        };
        assert_eq!(u.line(), "· 1,234 in / 567 out · $0.0040");
        let u = Usage {
            prompt_tokens: None,
            completion_tokens: None,
            cost: None,
            raw: None,
        };
        assert_eq!(u.line(), "");
    }
}
