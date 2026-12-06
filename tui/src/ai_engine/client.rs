//! The AI engine's provider-configuration and
//! API-transport core: the `ai.toml` provider set
//! (parsing, resolution, the template, provider
//! appends), the API-key lookup, and the streaming
//! chat-completions client (OpenRouter first),
//! including the traced request path the research
//! logger (`super::ailog`) records.
//!
//! Design rules (see `docs/tui/AI.md` and
//! `~/workspace/rrg-ai-design.md`): AI is a guest in
//! the viewer. The key lives only in the environment
//! variable the config names — it is read at send
//! time and never stored, logged, or placed in a
//! prompt. Requests run on a worker thread and report
//! over a channel; the caller never blocks on the
//! network. Nothing here modifies a source file:
//! the only writes are the config template and the
//! provider appends the user explicitly requests.
//!
//! This module sits behind the `ai_engine` boundary
//! and resolves no paths of its own: the host
//! resolves the `ai.toml` location (the viewer's
//! home chain) and hands the path in, so the editor
//! and any future standalone interface share the one
//! config file and this one loader.

use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;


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
    /// `super::ailog`); the `GEV_AI_LOG_DIR` env var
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
    /// see `super::ailog`), when configured.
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

    /// Load the provider set from the `ai.toml` at
    /// `path`. The host resolves the location (the
    /// viewer's home chain — `ai_path` in the viewer
    /// module) and hands it in — the engine resolves no paths
    /// of its own, so the editor and any future
    /// standalone interface share the one config file
    /// and this one loader. A missing or unreadable
    /// file yields the defaults.
    pub fn load_from(path: &std::path::Path) -> AiProviders {
        match std::fs::read_to_string(path) {
            Ok(text) => AiProviders::from_toml_str(&text),
            Err(_) => AiProviders::default(),
        }
    }

    /// The provider with this exact name, when present.
    pub fn provider_named(&self, name: &str) -> Option<&Provider> {
        self.list.iter().find(|p| p.name == name)
    }

    /// Merge host-side fallback providers into this
    /// set: providers a host added that live outside
    /// `ai.toml` (the editor's state file) join AFTER
    /// the file's list, except any whose name exactly
    /// matches an entry already present — the file
    /// wins name clashes, and the check is exact
    /// (case-sensitive), the rule the panel's open
    /// applied by hand before the merge moved here
    /// (A6b). The set's shared layers (the selector,
    /// the system prompt, the log dir, the context
    /// policy) carry across untouched.
    pub fn merged_with_fallbacks(&self, fallbacks: &[Provider]) -> AiProviders {
        let mut merged = self.clone();
        for added in fallbacks {
            if merged.list.iter().any(|p| p.name == added.name) {
                continue;
            }
            merged.list.push(added.clone());
        }
        merged
    }

    /// Resolve the effective config: the provider named
    /// by `active` (the state override) when it exists,
    /// else the config's `provider` selector, else the
    /// first entry; the model is the per-provider
    /// `model_override` when given, else the provider's
    /// own default. The assembly itself — override
    /// application included — is `config_for`, the one
    /// implementation every host resolves through.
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
        config_for(
            &provider,
            model_override,
            &self.system_prompt_extra,
            self.context_policy,
        )
    }
}

/// Assemble the effective config for one provider a
/// host has already selected from a set, under the
/// set's shared layers: the per-provider model
/// override — trimmed, with a blank override ignored
/// — beats the provider's own default model. This is
/// the assembly half of `AiProviders::resolve` (which
/// is by-name selection plus this), extracted so a
/// host holding its own working list (the editor's
/// panel) resolves through the same one
/// implementation instead of a hand-built twin (A6b).
pub fn config_for(
    provider: &Provider,
    model_override: Option<&str>,
    system_prompt_extra: &str,
    context_policy: ContextPolicy,
) -> AiConfig {
    let model = model_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| provider.model.clone());
    AiConfig {
        provider_name: provider.name.clone(),
        base_url: provider.base_url.clone(),
        model,
        api_key_env: provider.api_key_env.clone(),
        system_prompt_extra: system_prompt_extra.to_string(),
        context_policy,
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

/// Load the config from the `ai.toml` at `path` (the
/// host resolves the location; see
/// `AiProviders::load_from`). A missing or unreadable
/// file yields the defaults.
pub fn load_config_from(path: &std::path::Path) -> AiConfig {
    match std::fs::read_to_string(path) {
        Ok(text) => AiConfig::from_toml_str(&text),
        Err(_) => AiConfig::default(),
    }
}

/// Create the template `ai.toml` at `path` when none
/// exists there (best-effort, never overwrites — the
/// theme template's discipline). The host resolves
/// the location (see `AiProviders::load_from`); the
/// engine resolves no paths of its own.
pub fn ensure_template_at(path: &std::path::Path) {
    if path.exists() {
        return;
    }
    use std::io::Write as _;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        let _ = file.write_all(AI_TEMPLATE.as_bytes());
    }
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
        let _ = tx.send(list_models(&base_url, key.as_deref()));
    });
}

/// Fetch a provider's model list, blocking
/// (`GET {base_url}/models`, OpenAI-shaped). The
/// blocking model-discovery entry point (A6b):
/// interactive hosts use `spawn_models` — this same
/// fetch on a worker thread — while a batch host
/// (the future standalone CLI) calls this directly.
pub fn list_models(base_url: &str, key: Option<&str>) -> Result<Vec<ModelInfo>, String> {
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
    trace: Option<super::ailog::RequestTrace>,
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
    trace: Option<&super::ailog::RequestTrace>,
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
        t.logger.request_end(super::ailog::RequestEnd {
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
            response: Some(super::ailog::ResponseData {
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

    // A6a characterization: the append safety matrix,
    // completed. The two tests above pin the flat-file
    // append, the missing file, a foreign table header,
    // and unparseable content; the tests below pin the
    // remaining cells the A6 management work will rely
    // on. Expectations are derived from the documented
    // rule (append only when the file parses and no
    // table header other than `[[providers]]` appears).

    fn a6a_append_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gev-a6a-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn a6a_provider(name: &str, base_url: &str) -> Provider {
        Provider {
            name: name.to_string(),
            base_url: base_url.to_string(),
            model: String::new(),
            api_key_env: String::new(),
        }
    }

    #[test]
    fn append_provider_appends_to_a_providers_only_file() {
        // A file whose only table headers are
        // `[[providers]]` is the canonical safe case.
        let dir = a6a_append_dir("provonly");
        let path = dir.join("ai.toml");
        std::fs::write(
            &path,
            "[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\napi_key_env = \"K1\"\nmodel = \"m1\"\n",
        )
        .unwrap();
        assert_eq!(
            append_provider_to_config(&path, &a6a_provider("Two", "https://two.example/v1")),
            AppendOutcome::Appended
        );
        let p = AiProviders::from_toml_str(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(p.list.len(), 2);
        assert_eq!(p.list[0].name, "One");
        assert_eq!(p.list[1].name, "Two");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_provider_refuses_a_foreign_table_after_providers_entries() {
        // The foreign header need not come first: any
        // non-`[[providers]]` header anywhere in the
        // file refuses the append, and a refused append
        // writes nothing.
        let dir = a6a_append_dir("foreign-after");
        let path = dir.join("ai.toml");
        let original = "[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\n\n[other]\nx = 1\n";
        std::fs::write(&path, original).unwrap();
        assert_eq!(
            append_provider_to_config(&path, &a6a_provider("Two", "https://two.example/v1")),
            AppendOutcome::FellBack
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_provider_with_a_duplicate_name_still_appends_and_the_first_wins() {
        // The safety check is about table headers
        // only: it performs NO name-uniqueness check.
        // Appending a name the file already has
        // succeeds — and the parse then keeps the
        // FIRST entry with that name, so the appended
        // duplicate is silently shadowed. (The panel's
        // form refuses duplicates before ever reaching
        // the append; this pins the engine-level
        // behavior the form's check is load-bearing
        // for.)
        let dir = a6a_append_dir("dupname");
        let path = dir.join("ai.toml");
        std::fs::write(
            &path,
            "[[providers]]\nname = \"Dup\"\nbase_url = \"https://first.example/v1\"\n",
        )
        .unwrap();
        assert_eq!(
            append_provider_to_config(&path, &a6a_provider("Dup", "https://second.example/v1")),
            AppendOutcome::Appended
        );
        let p = AiProviders::from_toml_str(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(p.list.len(), 1, "the duplicate is shadowed: {:?}", p.list);
        assert_eq!(p.list[0].base_url, "https://first.example/v1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_provider_refuses_when_a_bracket_line_hides_in_a_multiline_string() {
        // Documented conservative direction: a `[` at
        // a line start inside a multi-line string is
        // not a header, but the scan cannot tell — the
        // file parses cleanly as TOML, yet the append
        // still refuses (falls back).
        let dir = a6a_append_dir("multiline");
        let path = dir.join("ai.toml");
        let original = "system_prompt_extra = \"\"\"\n[not a header\n\"\"\"\n";
        std::fs::write(&path, original).unwrap();
        assert!(
            toml::from_str::<toml::Value>(original).is_ok(),
            "the fixture itself is valid TOML"
        );
        assert_eq!(
            append_provider_to_config(&path, &a6a_provider("Two", "https://two.example/v1")),
            AppendOutcome::FellBack
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_provider_appends_to_an_empty_file() {
        // An empty file parses as empty TOML and has
        // no headers: safe, and the appended entry is
        // then the file's only provider.
        let dir = a6a_append_dir("empty");
        let path = dir.join("ai.toml");
        std::fs::write(&path, "").unwrap();
        assert_eq!(
            append_provider_to_config(&path, &a6a_provider("Only", "https://only.example/v1")),
            AppendOutcome::Appended
        );
        let p = AiProviders::from_toml_str(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(p.list.len(), 1);
        assert_eq!(p.list[0].name, "Only");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_provider_appends_when_the_providers_header_is_indented() {
        // Leading whitespace before a header is legal
        // TOML, and the scan trims line starts before
        // its prefix check — so an indented
        // `[[providers]]` header does not refuse.
        let dir = a6a_append_dir("indented");
        let path = dir.join("ai.toml");
        std::fs::write(
            &path,
            "  [[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\n",
        )
        .unwrap();
        assert_eq!(
            append_provider_to_config(&path, &a6a_provider("Two", "https://two.example/v1")),
            AppendOutcome::Appended
        );
        let p = AiProviders::from_toml_str(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(p.list.len(), 2);
        assert_eq!(p.list[1].name, "Two");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_provider_falls_back_when_the_path_is_a_directory() {
        // A directory where the file belongs cannot be
        // read as text: the same FellBack as a missing
        // file, never a panic.
        let dir = a6a_append_dir("dirpath");
        assert_eq!(
            append_provider_to_config(&dir, &a6a_provider("Two", "https://two.example/v1")),
            AppendOutcome::FellBack
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A6c-3 characterization, written against the
    // pre-adoption append (which writes the block
    // with one physical `write_all` in append
    // mode): a gev killed mid-append leaves the
    // original bytes plus a truncated block. The
    // file no longer parses, so every later append
    // refuses — the file is wedged: no provider
    // can ever be appended again, and every future
    // add falls back to state, until the user
    // hand-fixes the file. This pins the outcome
    // the A6c-3 adoption eliminates: the atomic
    // append-by-replacement can only ever leave
    // the original bytes or the original plus the
    // whole block, so the append path itself can
    // no longer produce this state.
    #[test]
    fn a6c3_char_interrupted_append_wedges_ai_toml() {
        let dir = a6a_append_dir("wedge");
        let path = dir.join("ai.toml");
        let original =
            "[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\n";
        // The state a killed physical append
        // leaves: the whole original plus a prefix
        // of the block it was writing (here cut
        // mid-string, exactly where a torn
        // `write_all` can stop).
        let torn =
            format!("{original}\n[[providers]]\nname = \"Torn\"\nbase_url = \"https://tor");
        std::fs::write(&path, &torn).unwrap();
        assert!(
            toml::from_str::<toml::Value>(&torn).is_err(),
            "the torn fixture does not parse"
        );
        let new = a6a_provider("Two", "https://two.example/v1");
        assert_eq!(
            append_provider_to_config(&path, &new),
            AppendOutcome::FellBack
        );
        // Wedged: a second attempt refuses too,
        // and neither attempt wrote anything.
        assert_eq!(
            append_provider_to_config(&path, &new),
            AppendOutcome::FellBack
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), torn);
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

    /// Restores an env var's previous value on drop,
    /// so a panicking assertion in a test that mutates
    /// the environment cannot leak the mutation.
    struct VarRestore(&'static str, Option<std::ffi::OsString>);

    impl VarRestore {
        fn capture(name: &'static str) -> VarRestore {
            VarRestore(name, std::env::var_os(name))
        }
    }

    impl Drop for VarRestore {
        fn drop(&mut self) {
            match &self.1 {
                Some(v) => std::env::set_var(self.0, v),
                None => std::env::remove_var(self.0),
            }
        }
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
        let _var = VarRestore::capture(VAR);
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
