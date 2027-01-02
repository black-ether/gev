/// The default provider endpoint: OpenRouter (Jojo's
/// decision — its free tier is the on-ramp).
pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";
/// The template's default model: a current OpenRouter
/// `:free` slug, verified against the live model list at
/// build time (see `docs/tui/AI.md`).
pub const DEFAULT_MODEL: &str = "google/gemma-4-31b-it:free";
/// The environment variable the default provider's
/// entry names for the `env` method. The shipped
/// default authenticates with a stored credential
/// (see [`Provider::default_openrouter`]); this
/// variable is NOT consulted unless the entry is
/// switched to `auth = "env"`.
pub const DEFAULT_KEY_ENV: &str = "OPENROUTER_API_KEY";
/// The credential identifier the default provider's
/// stored key lives under (A6g completion
/// follow-up 2): the same identifier the template's
/// authentication comments have always used as the
/// stored example.
pub const DEFAULT_CREDENTIAL: &str = "openrouter-main";
/// The Ollama profile's default endpoint: a local
/// Ollama server's OpenAI-compatible API (Jojo,
/// 2026-12-11). It is a DEFAULT, not a constant of
/// the profile — the setup flows present it as the
/// prefilled base URL, and the user's own value
/// (another port, another host) replaces it.
pub const OLLAMA_BASE_URL: &str = "http://localhost:11434/v1";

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

/// How a provider authenticates (A6d; the plan's
/// D2/D3): exactly one method per provider, selected
/// by the `auth` field alone, and resolution consults
/// exactly that method's source — there is no
/// fallback chain across methods, in either
/// direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMethod {
    /// The key is read at send time from the
    /// environment variable named by `api_key_env`.
    /// Nothing is stored by gev.
    Env,
    /// The key lives in the gevcard credential store
    /// under the stable credential identifier the
    /// provider's `credential` field names (D7).
    /// Resolved at send time from the store the
    /// persisted policy selects (A6e-E4) — with no
    /// store installed, a stored provider's sends
    /// refuse as unavailable rather than ever going
    /// out keyless.
    Stored,
    /// No key is sent (keyless endpoints: local
    /// servers, stubs).
    None,
}

impl AuthMethod {
    /// The `ai.toml` spelling.
    pub fn as_str(&self) -> &'static str {
        match self {
            AuthMethod::Env => "env",
            AuthMethod::Stored => "stored",
            AuthMethod::None => "none",
        }
    }

    /// Parse an explicit `auth` value: trimmed and
    /// case-insensitive, the way `ContextPolicy`
    /// parses. Anything else is unrecognized — the
    /// caller rejects it (an explicitly invalid
    /// value is a configuration error, never a
    /// silent derivation).
    pub(super) fn parse(value: &str) -> Option<AuthMethod> {
        match value.trim().to_ascii_lowercase().as_str() {
            "env" => Some(AuthMethod::Env),
            "stored" => Some(AuthMethod::Stored),
            "none" => Some(AuthMethod::None),
            _ => None,
        }
    }

    /// The legacy derivation (D2's backward-
    /// compatibility rule): with `auth` absent, the
    /// method is exactly what today's semantics say
    /// — a non-empty `api_key_env` means the key
    /// comes from that variable; empty means no key
    /// is sent.
    pub fn derive(api_key_env: &str) -> AuthMethod {
        if api_key_env.is_empty() {
            AuthMethod::None
        } else {
            AuthMethod::Env
        }
    }
}

impl Default for AuthMethod {
    /// The derivation era's answer for a bare method
    /// value. NOT the built-in default provider's
    /// method: that is `Stored` (see
    /// [`Provider::default_openrouter`]).
    fn default() -> Self {
        AuthMethod::Env
    }
}

/// Interpret one provider entry's authentication
/// fields — the one implementation every parse
/// path uses (the `ai.toml` list, the v1 flat
/// shape, and the viewer's state-fallback entries,
/// whose parser calls this and drops an entry it
/// rejects, the state file's discipline for
/// unusable entries).
///
/// With `auth` absent (or blank, the file format's
/// usual absent-spelling for an optional string)
/// the method is the legacy derivation from
/// `api_key_env` and always succeeds. An explicit
/// value must be a recognized method, and `stored`
/// must name its credential (D7): a stored provider
/// without a reference is invalid, never silently
/// keyless. The `Err` is the rejection reason,
/// worded for the user; the caller records or
/// drops, but never derives around it.
pub fn interpret_auth(
    auth: Option<&str>,
    api_key_env: &str,
    credential: Option<&str>,
) -> Result<(AuthMethod, String), String> {
    let credential = credential.map(str::trim).unwrap_or_default().to_string();
    let Some(raw) = auth.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok((AuthMethod::derive(api_key_env), credential));
    };
    let Some(method) = AuthMethod::parse(raw) else {
        return Err(format!(
            "unrecognized auth value {raw:?} — expected \"env\", \"stored\", or \"none\""
        ));
    };
    if method == AuthMethod::Stored && credential.is_empty() {
        return Err(
            "auth = \"stored\" requires a credential reference (credential = \"...\")".to_string(),
        );
    }
    Ok((method, credential))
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
    /// The authentication method (A6d): selected by
    /// the entry's `auth` field, or derived from
    /// `api_key_env` when the field is absent (the
    /// legacy rule, so every existing file keeps its
    /// exact meaning). Consulted by the resolver
    /// alone — never carries a key value.
    pub auth: AuthMethod,
    /// The stable credential identifier a `stored`
    /// provider references in the gevcard store
    /// (D7). A reference, never a key value; empty
    /// for the other methods (and invalid for
    /// `stored` — the parsers reject it).
    pub credential: String,
}

impl Provider {
    /// The built-in default: OpenRouter with its free
    /// starter model. It authenticates with a STORED
    /// credential (A6g completion follow-up 2): on a
    /// clean configuration the panel opens on this
    /// provider with its credential absent, and the
    /// provider-driven prompt asks for the key —
    /// nobody is told to set an environment variable
    /// to use the default provider. `api_key_env`
    /// keeps naming `OPENROUTER_API_KEY` for the
    /// `env` alternative (the template documents it);
    /// under `stored` the field is never consulted —
    /// resolution dispatches on `auth` alone.
    pub fn default_openrouter() -> Provider {
        Provider {
            name: "OpenRouter".to_string(),
            base_url: DEFAULT_BASE_URL.to_string(),
            model: DEFAULT_MODEL.to_string(),
            api_key_env: DEFAULT_KEY_ENV.to_string(),
            auth: AuthMethod::Stored,
            credential: DEFAULT_CREDENTIAL.to_string(),
        }
    }

    /// The Ollama profile (Jojo, 2026-12-11): a
    /// keyless local provider. Ollama has no API
    /// key, so the profile's authentication is
    /// `none` — no credential, no key prompt, ever —
    /// and the base URL is the profile's primary
    /// input: [`OLLAMA_BASE_URL`] is the default the
    /// setup flows prefill, and the user's own
    /// endpoint replaces it. The model starts empty:
    /// a local server's models are whatever it has
    /// pulled, so discovery (or a manual pick) is
    /// how one is chosen.
    pub fn default_ollama() -> Provider {
        Provider {
            name: "Ollama".to_string(),
            base_url: OLLAMA_BASE_URL.to_string(),
            model: String::new(),
            api_key_env: String::new(),
            auth: AuthMethod::None,
            credential: String::new(),
        }
    }

    /// Whether this provider expects a key at all:
    /// the `env` and `stored` methods do; `none`
    /// is keyless by design (A6d — this replaces
    /// the `api_key_env`-emptiness test, which is
    /// now just the derivation's input).
    pub fn wants_key(&self) -> bool {
        matches!(self.auth, AuthMethod::Env | AuthMethod::Stored)
    }
}

/// The transmission block on a resolved config
/// (A6d follow-up): the explicitly selected provider
/// was rejected for an invalid authentication
/// definition, so no request may be transmitted —
/// not to another provider, and not to the built-in
/// default — until the definition is repaired (a
/// later load resolves the selection normally
/// again) or the user explicitly selects another
/// provider. The block is computed in
/// `AiProviders::resolve` and carried on the config
/// so EVERY host resolving through the engine
/// inherits it; `Session::send` refuses on it
/// before any other check.
///
/// The same shape carries the A6f-3 removal blocks
/// (see `AiProviders::selection_blocks`): the reason
/// there is the removal's own wording, and the lift
/// is the management layer clearing the record (an
/// explicit selection landing through a management
/// operation, or the name's definition being
/// re-asserted or removed) — resolution itself only
/// ever reads the set it is handed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionBlock {
    /// The explicitly selected provider's name.
    pub provider_name: String,
    /// Why its definition was rejected (the
    /// `interpret_auth` reason, verbatim).
    pub reason: String,
}

/// Default and hard safety bounds for the inline SHELL tool result.
/// Profiles may lower or raise the inline limits within the hard
/// bounds; no profile setting may disable the independent memory,
/// queue, artifact or Session disk limits.
pub const DEFAULT_MAX_INLINE_OUTPUT_BYTES: usize = 50 * 1024;
pub const DEFAULT_MAX_INLINE_OUTPUT_LINES: usize = 2_000;
pub const HARD_MAX_INLINE_OUTPUT_BYTES: usize = 1024 * 1024;
pub const HARD_MAX_INLINE_OUTPUT_LINES: usize = 100_000;
/// Default and hard bounds for concurrent native SHELL executions in
/// one batch. The limit is per Session profile and changes nothing
/// about the shared custody capacity.
pub const DEFAULT_MAX_PARALLEL_SHELL_CALLS: usize = 10;
pub const HARD_MAX_PARALLEL_SHELL_CALLS: usize = 32;

/// Context-management mode selected by a profile's `context_management`
/// setting. `Checkpoint` (the default) enables Parts 1–3 behavior; `Off`
/// stops the whole feature for the turn without clearing prior segment
/// state. New modes can be added here without changing hosts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContextManagement {
    /// Checkpointing, proactive collapse and reactive recovery are active.
    #[default]
    Checkpoint,
    /// Context management is disabled for the turn.
    Off,
}

impl ContextManagement {
    /// Parse the strict profile spelling: only `"checkpoint"` and `"off"`.
    /// Every error names `context_management`.
    pub fn parse(value: &str) -> Result<ContextManagement, String> {
        match value {
            "checkpoint" => Ok(ContextManagement::Checkpoint),
            "off" => Ok(ContextManagement::Off),
            other => Err(format!(
                "'context_management' value '{other}' is not recognized — use \"checkpoint\" or \"off\""
            )),
        }
    }

    /// The profile spelling for this mode.
    pub fn as_str(self) -> &'static str {
        match self {
            ContextManagement::Checkpoint => "checkpoint",
            ContextManagement::Off => "off",
        }
    }

    /// Whether context management runs for a turn in this mode.
    pub fn is_enabled(self) -> bool {
        matches!(self, ContextManagement::Checkpoint)
    }
}

/// The default context-management mode (checkpointing enabled).
pub const DEFAULT_CONTEXT_MANAGEMENT: ContextManagement = ContextManagement::Checkpoint;

/// Model-directed trimming of long tool results, selected by a profile's
/// `intelligent_tool_result_trim` setting. Independent of `context_management`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IntelligentToolResultTrim {
    /// Eligible long tool results are numbered and noted, then trimmed
    /// according to the model's summary block.
    #[default]
    On,
    /// Tool-result trimming is disabled for the turn.
    Off,
}

impl IntelligentToolResultTrim {
    /// Parse the strict profile spelling: only `"on"` and `"off"`.
    /// Every error names `intelligent_tool_result_trim`.
    pub fn parse(value: &str) -> Result<IntelligentToolResultTrim, String> {
        match value {
            "on" => Ok(IntelligentToolResultTrim::On),
            "off" => Ok(IntelligentToolResultTrim::Off),
            other => Err(format!(
                "'intelligent_tool_result_trim' value '{other}' is not recognized — use \"on\" or \"off\""
            )),
        }
    }

    /// The profile spelling for this mode.
    pub fn as_str(self) -> &'static str {
        match self {
            IntelligentToolResultTrim::On => "on",
            IntelligentToolResultTrim::Off => "off",
        }
    }

    /// Whether intelligent tool-result trimming runs for a turn in this mode.
    pub fn is_enabled(self) -> bool {
        matches!(self, IntelligentToolResultTrim::On)
    }
}

/// The default intelligent tool-result trim mode (enabled).
pub const DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM: IntelligentToolResultTrim =
    IntelligentToolResultTrim::On;

/// Direct-edit inline diff display selected by a profile's `edit_diff`
/// setting. `Off` keeps only the existing Direct edit file row; `Summary`
/// adds unified hunk headers; `Full` adds bounded unified diff hunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditDiff {
    /// Show the existing Direct edit row only.
    Off,
    /// Show the row plus hunk headers.
    #[default]
    Summary,
    /// Show the row plus bounded inline unified diff hunks.
    Full,
}

impl EditDiff {
    /// Parse the strict profile spelling: `"off"`, `"summary"` or `"full"`.
    /// Every error names `edit_diff`.
    pub fn parse(value: &str) -> Result<EditDiff, String> {
        match value {
            "off" => Ok(EditDiff::Off),
            "summary" => Ok(EditDiff::Summary),
            "full" => Ok(EditDiff::Full),
            other => Err(format!(
                "'edit_diff' value '{other}' is not recognized — use \"off\", \"summary\" or \"full\""
            )),
        }
    }

    /// The profile spelling for this mode.
    pub fn as_str(self) -> &'static str {
        match self {
            EditDiff::Off => "off",
            EditDiff::Summary => "summary",
            EditDiff::Full => "full",
        }
    }
}

/// The default direct-edit diff display mode (hunk-header summary).
pub const DEFAULT_EDIT_DIFF: EditDiff = EditDiff::Summary;

/// The default byte threshold at which a tool result becomes eligible for
/// model-directed trimming.
pub const DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES: usize = 8192;

/// Default context-management thresholds and cadence. The Part 1/2
/// constants in `session::segments` define these defaults; the profile
/// settings and resolved `AiConfig` values govern behavior.
pub const DEFAULT_CHECKPOINT_ACTIVATION_PERCENT: u64 =
    crate::session::segments::EARLY_TRIGGER_PERCENT;
pub const DEFAULT_CHECKPOINT_INTERVAL_ROUNDS: u64 =
    crate::session::segments::SEGMENT_ROUNDS;
pub const DEFAULT_COLLAPSE_TRIGGER_PERCENT: u64 =
    crate::session::segments::COLLAPSE_TRIGGER_PERCENT;
pub const DEFAULT_COLLAPSE_TARGET_PERCENT: u64 =
    crate::session::segments::COLLAPSE_TARGET_PERCENT;
pub const DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS: u64 =
    crate::session::segments::COLLAPSE_PROTECT_RECENT_SEGMENTS;
/// Live reasoning display lines (profile setting `reasoning_lines`):
/// 0 = off (the thinking line only), 1..=10 = show that many of the
/// most recent reasoning lines, 11 = uncapped.
pub const DEFAULT_REASONING_LINES: u64 = 0;
pub const MAX_REASONING_LINES: u64 = 11;
/// Commit streamed reasoning text to scrollback when a round finishes
/// (profile setting `reasoning_keep`), default off.
pub const DEFAULT_REASONING_KEEP: bool = false;
/// Show the turn summary block after a turn (profile setting
/// `turn_summary`), default on.
pub const DEFAULT_TURN_SUMMARY: bool = true;
/// Report the session's cumulative active time in the round status
/// (profile setting `session_active_time`), default off.
pub const DEFAULT_SESSION_ACTIVE_TIME: bool = false;
/// Rounds between session active-time status updates (profile setting
/// `session_active_time_rounds`); 1 means every round.
pub const DEFAULT_SESSION_ACTIVE_TIME_ROUNDS: u64 = 1;
/// Report the host's local wall-clock time in the round status (profile
/// setting `wall_clock_timestamp`), default off.
pub const DEFAULT_WALL_CLOCK_TIMESTAMP: bool = false;
/// Rounds between wall-clock timestamp status updates (profile setting
/// `wall_clock_timestamp_rounds`); 1 means every round.
pub const DEFAULT_WALL_CLOCK_TIMESTAMP_ROUNDS: u64 = 1;
/// Default and accepted range for the profile shell-execution timeout.
pub const DEFAULT_SHELL_TIMEOUT_SECONDS: u64 = 300;
/// Default non-execution turn timeout in seconds (0 = no cap).
pub const DEFAULT_TURN_TIMEOUT_S: u64 = 0;
pub const DEFAULT_DAEMON_PROVIDER_KEYS: bool = true;
pub const MIN_SHELL_TIMEOUT_SECONDS: u64 = 1;
pub const MAX_SHELL_TIMEOUT_SECONDS: u64 = 86_400;
/// Profile display and recording defaults.
pub const DEFAULT_RECORDING: bool = true;
pub const DEFAULT_MARKDOWN: bool = true;
pub const DEFAULT_QUIET: bool = false;
/// Load AGENTS.md project instructions into pro sessions by default.
pub const DEFAULT_AGENTS_MD: bool = true;

/// Retention policy for segment files, parsed from the global
/// `segment_retention` setting in `ai.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SegmentRetention {
    /// Segment files are never auto-cleaned (the default).
    #[default]
    Keep,
    /// A startup sweep removes segment files from session directories
    /// whose last-modified time is older than this many days.
    Days(u64),
    /// A session's segment files are deleted when that session ends.
    WithSession,
}

impl SegmentRetention {
    /// Parse the strict `ai.toml` spelling: `keep`, `with-session`, or
    /// `days:N` with a positive integer N. Every error names
    /// `segment_retention`.
    pub fn parse(value: &str) -> Result<SegmentRetention, String> {
        let value = value.trim();
        match value {
            "keep" => Ok(SegmentRetention::Keep),
            "with-session" => Ok(SegmentRetention::WithSession),
            other => {
                if let Some(raw) = other.strip_prefix("days:") {
                    if !raw.is_empty() && raw.bytes().all(|byte| byte.is_ascii_digit()) {
                        if let Ok(days) = raw.parse::<u64>() {
                            if days > 0 {
                                return Ok(SegmentRetention::Days(days));
                            }
                        }
                    }
                    return Err(format!(
                        "'segment_retention' value '{other}' must be \"days:N\" where N is a positive integer"
                    ));
                }
                Err(format!(
                    "'segment_retention' value '{other}' is not recognized — use \"keep\", \"with-session\", or \"days:N\" where N is a positive integer"
                ))
            }
        }
    }
}

fn parse_sfx_value(value: Option<&toml::Value>) -> Result<bool, String> {
    match value {
        None => Ok(false),
        Some(toml::Value::String(raw)) => match raw.trim() {
            "on" => Ok(true),
            "off" => Ok(false),
            other => Err(format!(
                "'sfx' value '{other}' is not recognized — use \"on\" or \"off\""
            )),
        },
        Some(_) => Err("'sfx' must be a string: \"on\" or \"off\"".to_string()),
    }
}

fn parse_segment_retention_value(value: Option<&toml::Value>) -> Result<SegmentRetention, String> {
    let Some(value) = value else {
        return Ok(SegmentRetention::Keep);
    };
    let Some(text) = value.as_str() else {
        return Err(
            "'segment_retention' must be a string: \"keep\", \"with-session\", or \"days:N\" where N is a positive integer"
                .to_string(),
        );
    };
    SegmentRetention::parse(text)
}

/// The typed capability configuration (C2/SE1): the
/// behavioral toggles a named profile controls,
/// shared through gev-ai so every host enforces the
/// same resolved values. `shell` is the shell-execution
/// request capability. There are no placeholder fields:
/// a new capability joins this struct when it is
/// implemented, not before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// The shell-execution request protocol is active:
    /// a model reply containing the SHELL grammar is an
    /// authorized autonomous execution request when a host
    /// executor is available. Disabled by default.
    pub shell: bool,
}

impl Default for Capabilities {
    /// Shell execution is disabled by default. The
    /// built-in default profile and every profile that
    /// omits the setting resolve to this.
    fn default() -> Self {
        Capabilities { shell: false }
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
    /// The active provider's authentication method
    /// (A6d), carried from its definition so the
    /// resolver dispatches on the method alone.
    pub auth: AuthMethod,
    /// The credential reference a `stored` provider
    /// names (D7) — an identifier, never a key
    /// value. Key values are never carried in this
    /// struct: resolution produces them at send
    /// time and they live only in the worker call
    /// and the logger's scrub set.
    pub credential: String,
    /// The user's system-prompt layer, inserted before
    /// the fixed protocol core (see `system_content`).
    pub system_prompt_extra: String,
    /// The initial-context policy (see `ContextPolicy`):
    /// resolved from `ai.toml`'s `context_policy` key.
    pub context_policy: ContextPolicy,
    /// The declared context window for the effective provider +
    /// model pair from `ai.toml`'s `[[models]]` table, when one
    /// matches; `None` when no declaration matches. This is
    /// declared metadata only in this stage — the provider's
    /// `/models` listing is never consulted at ask time.
    pub context_window: Option<u64>,
    /// Profile model sampling temperature (0.0..=2.0); `None` means the
    /// request omits the field entirely (byte-identical to before).
    pub temperature: Option<f64>,
    /// Profile shell-execution timeout in seconds (1..=86400, default 300).
    pub shell_timeout_seconds: u64,
    /// Profile non-execution turn timeout in seconds (0 = no cap).
    pub turn_timeout_s: u64,
    /// Profile recording switch (`recording = "on"|"off"`, default on).
    pub recording: bool,
    /// Allow scheduling on hosts that install a schedule submitter.
    pub schedule_tool: bool,
    /// Effective profile switch. Native edits also require explicit host permission.
    pub edit_tool: bool,
    /// Profile direct-edit inline diff display mode (`off` | `summary` | `full`,
    /// default `summary`).
    pub edit_diff: EditDiff,
    /// Profile markdown rendering default (`markdown = "on"|"off"`, default on).
    pub markdown: bool,
    /// Profile quiet output default (`quiet = "on"|"off"`, default off).
    pub quiet: bool,
    /// Load AGENTS.md project instructions into pro sessions
    /// (`agents_md = "on"|"off"`, default on).
    pub agents_md: bool,
    /// The ai.toml location this configuration was resolved from, when a
    /// host supplied it. Lazy context-window detection uses it to cache a
    /// detected window under the same locked transaction as `config set`.
    pub config_path: Option<std::path::PathBuf>,
    /// Maximum inline SHELL tool-result bytes (resolved profile
    /// limit, clamped to the independent hard safety bound at use).
    pub max_inline_output_bytes: usize,
    /// Maximum inline SHELL tool-result lines (resolved profile
    /// limit, clamped to the independent hard safety bound at use).
    pub max_inline_output_lines: usize,
    /// Maximum concurrent native SHELL executions admitted from one
    /// batch (resolved profile limit, 1..=32).
    pub max_parallel_shell_calls: usize,
    /// Prompt-usage percent of the declared window at which checkpointing
    /// activates (resolved profile setting, 1..=99).
    pub checkpoint_activation_percent: u64,
    /// Rounds between checkpoints once checkpointing is activated
    /// (resolved profile setting, positive).
    pub checkpoint_interval_rounds: u64,
    /// Reported prompt-usage percent triggering proactive collapse
    /// (resolved profile setting, 1..=99).
    pub collapse_trigger_percent: u64,
    /// Collapse target percent of the declared window (resolved profile
    /// setting, 1..=99, always less than `collapse_trigger_percent`).
    pub collapse_target_percent: u64,
    /// Number of newest closed segments proactively excluded from collapse
    /// (resolved profile setting, non-negative, default 1). Reactive
    /// recovery ignores this protection.
    pub collapse_protect_recent_segments: u64,
    /// Live reasoning lines to show while a round streams (resolved
    /// profile setting, 0..=11; 0 off, 11 uncapped).
    pub reasoning_lines: u64,
    /// Keep streamed reasoning in scrollback when a round finishes
    /// (resolved profile setting `reasoning_keep`; default off).
    pub reasoning_keep: bool,
    /// Show the turn summary block after a turn (resolved profile setting
    /// `turn_summary`; default on).
    pub turn_summary: bool,
    /// Inject the session's cumulative active time as round-status harness
    /// metadata every `session_active_time_rounds` rounds (resolved profile
    /// setting `session_active_time`; default off).
    pub session_active_time: bool,
    /// Rounds between active-time status updates; 1 means every round.
    pub session_active_time_rounds: u64,
    /// Inject the host's local wall-clock time as round-status harness
    /// metadata every `wall_clock_timestamp_rounds` rounds (resolved profile
    /// setting `wall_clock_timestamp`; default off).
    pub wall_clock_timestamp: bool,
    /// Rounds between wall-clock status updates; 1 means every round.
    pub wall_clock_timestamp_rounds: u64,
    /// Execute a shell call printed as exact JSON text (resolved
    /// profile setting `textual_tool_calls = "execute"`; default off).
    pub textual_tool_calls_execute: bool,
    /// Context-management mode (resolved profile setting; `checkpoint`
    /// default, or `off` to stop the feature for the turn).
    pub context_management: ContextManagement,
    /// Model-directed tool-result trimming mode (resolved profile setting;
    /// `on` default, or `off` to stop trimming for the turn). Independent
    /// of `context_management`.
    pub intelligent_tool_result_trim: IntelligentToolResultTrim,
    /// Minimum canonical tool-result byte length eligible for trimming
    /// (resolved profile setting, positive, default 8192).
    pub intelligent_tool_result_trim_threshold_bytes: usize,
    /// File extensions (each beginning with `.`) whose producing command
    /// exempts a tool result from trimming (resolved profile setting,
    /// default empty). Compared case-insensitively.
    pub intelligent_tool_result_trim_bypass_extensions: Vec<String>,
    /// Repo-relative paths whose producing command exempts a tool result
    /// from trimming (resolved profile setting, default empty). Compared
    /// case-insensitively.
    pub intelligent_tool_result_trim_bypass_paths: Vec<String>,
    /// CLI sound effects (global `ai.toml` `sfx` setting; off by
    /// default). Hosts gate playback on a terminal.
    pub sfx: bool,
    /// Global `ai.toml` `segment_retention` setting carried with the
    /// resolved configuration so the shared Session setup can apply it.
    pub segment_retention: SegmentRetention,
    /// Global `ai.toml` `log_dir` setting carried with the resolved
    /// configuration for session-root resolution (sweeps and recording).
    pub log_dir: Option<String>,
    /// Per-profile allowlist of exact environment names exempted from the
    /// shell secret-name suffix filter. Empty by default and set only from
    /// user-owned profile configuration. Provider credential names are
    /// always excluded regardless of this list.
    pub shell_env_allow: Vec<String>,
    /// The profile this config was resolved under
    /// (C1): `default` for the built-in legacy regime,
    /// or the named profile's name. Carried for session
    /// binding, the freshness gate's identity check and
    /// the research log — it is an identity, not a
    /// security field.
    pub profile_name: String,
    /// The resolved capability configuration (C2):
    /// under the default profile this is always the
    /// enabled default; under a named profile it is
    /// the profile's `[capabilities]` section as
    /// resolved by `profile::resolve_profile_config`.
    /// The Session engine enforces it; hosts never
    /// interpret it on their own.
    pub capabilities: Capabilities,
}

impl Default for AiConfig {
    fn default() -> Self {
        AiConfig {
            provider_name: "OpenRouter".to_string(),
            base_url: DEFAULT_BASE_URL.to_string(),
            model: DEFAULT_MODEL.to_string(),
            api_key_env: DEFAULT_KEY_ENV.to_string(),
            auth: AuthMethod::Stored,
            credential: DEFAULT_CREDENTIAL.to_string(),
            system_prompt_extra: String::new(),
            context_policy: ContextPolicy::default(),
            context_window: None,
            temperature: None,
            shell_timeout_seconds: DEFAULT_SHELL_TIMEOUT_SECONDS,
            turn_timeout_s: DEFAULT_TURN_TIMEOUT_S,
            recording: DEFAULT_RECORDING,
            schedule_tool: crate::schedule::DEFAULT_SCHEDULE_TOOL,
            edit_tool: true,
            edit_diff: DEFAULT_EDIT_DIFF,
            markdown: DEFAULT_MARKDOWN,
            quiet: DEFAULT_QUIET,
            agents_md: DEFAULT_AGENTS_MD,
            config_path: None,
            max_inline_output_bytes: DEFAULT_MAX_INLINE_OUTPUT_BYTES,
            max_inline_output_lines: DEFAULT_MAX_INLINE_OUTPUT_LINES,
            max_parallel_shell_calls: DEFAULT_MAX_PARALLEL_SHELL_CALLS,
            checkpoint_activation_percent: DEFAULT_CHECKPOINT_ACTIVATION_PERCENT,
            checkpoint_interval_rounds: DEFAULT_CHECKPOINT_INTERVAL_ROUNDS,
            collapse_trigger_percent: DEFAULT_COLLAPSE_TRIGGER_PERCENT,
            collapse_target_percent: DEFAULT_COLLAPSE_TARGET_PERCENT,
            collapse_protect_recent_segments: DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS,
            reasoning_lines: DEFAULT_REASONING_LINES,
            reasoning_keep: DEFAULT_REASONING_KEEP,
            turn_summary: DEFAULT_TURN_SUMMARY,
            session_active_time: DEFAULT_SESSION_ACTIVE_TIME,
            session_active_time_rounds: DEFAULT_SESSION_ACTIVE_TIME_ROUNDS,
            wall_clock_timestamp: DEFAULT_WALL_CLOCK_TIMESTAMP,
            wall_clock_timestamp_rounds: DEFAULT_WALL_CLOCK_TIMESTAMP_ROUNDS,
            textual_tool_calls_execute: false,
            context_management: DEFAULT_CONTEXT_MANAGEMENT,
            intelligent_tool_result_trim: DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM,
            intelligent_tool_result_trim_threshold_bytes:
                DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES,
            intelligent_tool_result_trim_bypass_extensions: Vec::new(),
            intelligent_tool_result_trim_bypass_paths: Vec::new(),
            sfx: false,
            segment_retention: SegmentRetention::Keep,
            log_dir: None,
            shell_env_allow: Vec::new(),
            profile_name: "default".to_string(),
            capabilities: Capabilities::default(),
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
    auth: Option<String>,
    credential: Option<String>,
    system_prompt_extra: Option<String>,
    context_policy: Option<String>,
    provider: Option<String>,
    providers: Option<Vec<ProviderFile>>,
    /// The optional `[[models]]` declarations. Kept as a raw
    /// TOML value so the strict metadata validator can report
    /// the offending entry instead of serde's generic shape error.
    models: Option<toml::Value>,
    /// Opt-in research logging directory (see
    /// `crate::ailog`); the `GEV_AI_LOG_DIR` env var
    /// beats it when both are set.
    log_dir: Option<String>,
    /// Segment-file retention policy; kept as raw TOML so the strict
    /// loader reports malformed values and unknown spellings clearly.
    segment_retention: Option<toml::Value>,
    /// CLI sound effects; raw TOML so the strict loader reports
    /// malformed values clearly. `"on"` or `"off"`, default off.
    sfx: Option<toml::Value>,
    daemon_provider_keys: Option<bool>,
}

/// One `[[providers]]` entry as written in `ai.toml`.
#[derive(Debug, serde::Deserialize)]
struct ProviderFile {
    name: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    api_key_env: Option<String>,
    auth: Option<String>,
    credential: Option<String>,
}

/// One declared `[[models]]` entry from `ai.toml`: a provider
/// name, a model slug and that model's context window in tokens.
/// Entries are validated strictly at config load; an entry naming
/// a provider or model that is not configured is inert, not an
/// error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelMetadata {
    pub provider: String,
    pub model: String,
    pub context_window: u64,
    /// True when this entry was cached by lazy detection (the
    /// `[[models]]` entry carries a `# detected <date>` comment).
    pub detected: bool,
}

/// Format an entry label for validation errors: the index plus any
/// provider/model spellings already present, so every message names
/// the offending entry even when a required field is missing.
fn model_entry_label(index: usize, table: &toml::map::Map<String, toml::Value>) -> String {
    let mut parts = Vec::new();
    for key in ["provider", "model"] {
        if let Some(value) = table.get(key).and_then(|v| v.as_str()) {
            let value = value.trim();
            if !value.is_empty() {
                parts.push(format!("{key} = {value:?}"));
            }
        }
    }
    if parts.is_empty() {
        format!("[[models]] entry {}", index + 1)
    } else {
        format!("[[models]] entry {} ({})", index + 1, parts.join(", "))
    }
}

/// Strictly validate the optional `[[models]]` table. All three keys
/// are required, unknown keys reject the entry, `context_window` is a
/// positive integer, and duplicate provider + model pairs are rejected
/// as ambiguous. Every error names the offending entry.
fn parse_model_metadata(value: Option<&toml::Value>) -> Result<Vec<ModelMetadata>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let entries = value
        .as_array()
        .ok_or_else(|| "[[models]] must be an array of tables".to_string())?;
    let mut out: Vec<ModelMetadata> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let table = entry.as_table().ok_or_else(|| {
            format!("[[models]] entry {}: must be a table", index + 1)
        })?;
        let label = model_entry_label(index, table);
        for key in table.keys() {
            if !matches!(key.as_str(), "provider" | "model" | "context_window") {
                return Err(format!(
                    "{label}: unknown key '{key}' — a [[models]] entry may only set provider, model and context_window"
                ));
            }
        }
        let required_string = |key: &str| -> Result<String, String> {
            let Some(value) = table.get(key) else {
                return Err(format!("{label}: missing required '{key}'"));
            };
            let text = value
                .as_str()
                .ok_or_else(|| format!("{label}: '{key}' must be a string"))?;
            let text = text.trim();
            if text.is_empty() {
                return Err(format!("{label}: '{key}' must not be empty"));
            }
            Ok(text.to_string())
        };
        let provider = required_string("provider")?;
        let model = required_string("model")?;
        let Some(window) = table.get("context_window") else {
            return Err(format!("{label}: missing required 'context_window'"));
        };
        let window = window
            .as_integer()
            .ok_or_else(|| format!("{label}: 'context_window' must be a positive integer"))?;
        if window <= 0 {
            return Err(format!(
                "{label}: 'context_window' must be a positive integer (got {window})"
            ));
        }
        let context_window = window as u64;
        if let Some(previous) = out
            .iter()
            .position(|m| m.provider == provider && m.model == model)
        {
            return Err(format!(
                "{label}: duplicate entry for provider {provider:?} and model {model:?} (also entry {}) — ambiguous",
                previous + 1
            ));
        }
        out.push(ModelMetadata {
            provider,
            model,
            context_window,
            detected: false,
        });
    }
    Ok(out)
}

/// Mark entries whose `[[models]]` block carries a `# detected`
/// comment outside a string, so the settings surface can distinguish a
/// detected cache row from a hand-declared one. Line-oriented and
/// comment-aware for the simple block shape the writer emits.
fn mark_detected_model_entries(text: &str, models: &mut [ModelMetadata]) {
    let mut blocks: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("[[models]]") {
            if let Some(block) = current.take() {
                blocks.push(block);
            }
            current = Some(format!("{line}\n"));
        } else if trimmed.starts_with('[') && current.is_some() {
            blocks.push(current.take().unwrap());
        } else if let Some(block) = current.as_mut() {
            block.push_str(line);
            block.push('\n');
        }
    }
    if let Some(block) = current.take() {
        blocks.push(block);
    }
    for (index, block) in blocks.iter().enumerate() {
        let Some(model) = models.get_mut(index) else { break };
        let mut has_detected = false;
        for line in block.lines() {
            if let Some(comment) = comment_tail(line) {
                if comment.trim_start().starts_with("# detected") {
                    has_detected = true;
                    break;
                }
            }
        }
        if has_detected {
            model.detected = true;
        }
    }
}

/// The comment suffix of one TOML line, ignoring `#` inside strings.
fn comment_tail(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut quote = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if q == b'"' && b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'#' => return Some(&line[i..]),
                _ => {}
            },
        }
        i += 1;
    }
    None
}

/// One provider entry the parser rejected for an
/// invalid explicit authentication shape (A6d), in
/// structured form: the entry's name and the
/// rejection's reason. `AiProviders::auth_errors`
/// carries the same rejections as user-worded
/// messages for display; this list is what
/// resolution consults — an explicitly selected
/// entry found here blocks the send instead of
/// silently yielding to a substitute (A6d
/// follow-up; see `AiProviders::resolve`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthRejection {
    /// The rejected entry's name.
    pub name: String,
    /// Why it was rejected (the `interpret_auth`
    /// reason, verbatim).
    pub reason: String,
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
    /// The global `segment_retention` policy from `ai.toml`.
    pub segment_retention: SegmentRetention,
    /// The global `sfx` setting from `ai.toml` (default off).
    pub sfx: bool,
    /// Whether scheduled daemon agent turns may use a stored provider key.
    pub daemon_provider_keys: bool,
    /// The initial-context policy from `ai.toml`'s
    /// `context_policy` key (see `ContextPolicy`);
    /// `Folded` when the key is absent or invalid.
    pub context_policy: ContextPolicy,
    /// The valid declared `[[models]]` metadata entries, in file
    /// order. Resolution matches the effective provider + model
    /// pair against this list; unmatched entries stay inert.
    pub models: Vec<ModelMetadata>,
    /// Validation errors from a tolerant parse's `[[models]]` table,
    /// one per rejected table. The strict loader returns these as
    /// an error before a host resolves or asks.
    pub model_errors: Vec<String>,
    /// Provider entries the parser REJECTED for an
    /// invalid explicit authentication shape (A6d:
    /// an unrecognized `auth` value, or `stored`
    /// without a credential reference), one
    /// user-worded message each. A rejected entry
    /// never enters the list — no method is derived
    /// around an explicit value — and the rejection
    /// is recorded here so the host can surface it
    /// (the panel shows these at open) instead of
    /// the provider silently vanishing.
    pub auth_errors: Vec<String>,
    /// The same rejections in structured form
    /// (name + reason), parallel to `auth_errors`:
    /// resolution matches explicit selections
    /// against these names to enforce the
    /// no-substitution block (A6d follow-up).
    pub auth_rejections: Vec<AuthRejection>,
    /// Selection blocks recorded by provider
    /// removals (A6f-3, carried requirement 4): a
    /// removal promoted a shadowed definition — or
    /// restored the built-in default — under a
    /// name that was the selected provider, and
    /// the management layer recorded a block so
    /// the name stays un-sendable until an
    /// explicit selection. The parser never
    /// produces these (they are not file facts);
    /// they enter a set through
    /// [`AiProviders::merged_with_state`], which
    /// threads them from the state snapshot as
    /// part of the one assembly (A7e) — the field
    /// stays public for the crate's own tests and
    /// for set inspection, but assigning it by
    /// hand is no longer any host's assembly path,
    /// and [`AiProviders::resolve`] enforces what
    /// it holds through the same blocked stand-in
    /// as an auth rejection.
    pub selection_blocks: Vec<SelectionBlock>,
}

impl Default for AiProviders {
    fn default() -> Self {
        AiProviders {
            list: vec![Provider::default_openrouter()],
            preferred: None,
            system_prompt_extra: String::new(),
            log_dir: None,
            segment_retention: SegmentRetention::Keep,
            sfx: false,
            daemon_provider_keys: DEFAULT_DAEMON_PROVIDER_KEYS,
            context_policy: ContextPolicy::default(),
            models: Vec::new(),
            model_errors: Vec::new(),
            auth_errors: Vec::new(),
            auth_rejections: Vec::new(),
            selection_blocks: Vec::new(),
        }
    }
}

/// Interpret one `[[providers]]` entry exactly as
/// the parser does: `None` when the entry is
/// unusable (no usable name or endpoint — silently
/// skipped everywhere), `Some(Err)` when its
/// explicit authentication shape is invalid (A6d:
/// rejected, never derived around), `Some(Ok)`
/// with the interpreted provider otherwise. The
/// one interpretation both the effective parse
/// ([`AiProviders::from_toml_str`], which dedups
/// over it) and the un-deduped definitions view
/// ([`AiProviders::all_definitions_from_toml_str`])
/// share, so the two can never disagree about what
/// an entry says.
fn interpret_provider_entry(entry: &ProviderFile) -> Option<Result<Provider, AuthRejection>> {
    let (name, base_url) = (
        entry.name.as_deref().map(str::trim).filter(|s| !s.is_empty())?,
        entry
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?,
    );
    let api_key_env = entry
        .api_key_env
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let (auth, credential) = match interpret_auth(
        entry.auth.as_deref(),
        &api_key_env,
        entry.credential.as_deref(),
    ) {
        Ok(pair) => pair,
        Err(reason) => {
            return Some(Err(AuthRejection {
                name: name.to_string(),
                reason,
            }));
        }
    };
    Some(Ok(Provider {
        name: name.to_string(),
        base_url: base_url.trim_end_matches('/').to_string(),
        model: entry
            .model
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_string(),
        api_key_env,
        auth,
        credential,
    }))
}

/// Complete shell exclusions from the checked provider parse and the same
/// checked state document used to resolve the invocation. Collect names even
/// when the source's tolerant provider parser skipped the definition.
pub fn shell_credential_names(
    file_names: &[String],
    state: Option<&toml::Value>,
    slice: &crate::aistate::AiSlice,
    selected: &AiConfig,
) -> Option<Vec<std::ffi::OsString>> {
    let mut names = Vec::<std::ffi::OsString>::new();
    let mut add = |name: &str| {
        let name = std::ffi::OsStr::new(name.trim());
        if !name.is_empty() && !names.iter().any(|n| crate::exec::env_names_equal(n, name)) {
            names.push(name.to_owned());
        }
    };
    add(DEFAULT_KEY_ENV);
    add(&selected.api_key_env);
    for name in file_names {
        add(name);
    }
    for provider in &slice.providers {
        add(&provider.api_key_env);
    }
    if let Some(entries) = state.and_then(|doc| doc.get("ai_providers")) {
        for entry in entries.as_array()? {
            if let Some(name) = entry.as_table()?.get("api_key_env") {
                add(name.as_str()?);
            }
        }
    }
    Some(names)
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
    /// partial file still yields a usable set. Entries
    /// with an explicitly invalid authentication shape
    /// are likewise skipped, but their rejection is
    /// recorded in `auth_errors` (see `interpret_auth`).
    pub fn from_toml_str(text: &str) -> AiProviders {
        let Ok(file) = toml::from_str::<AiFile>(text) else {
            return AiProviders::default();
        };
        Self::from_file(file)
    }

    /// Strict config parse: the same provider-set parse as
    /// [`AiProviders::from_toml_str`], but malformed TOML and invalid
    /// `[[models]]` entries are returned as an error naming the
    /// offending entry instead of being tolerated. Ask paths load
    /// configuration through this entry point so declared model
    /// metadata is validated at load.
    pub fn from_toml_str_checked(text: &str) -> Result<AiProviders, String> {
        let file = toml::from_str::<AiFile>(text)
            .map_err(|error| format!("ai.toml is not valid TOML: {error}"))?;
        let models = parse_model_metadata(file.models.as_ref())?;
        let retention = parse_segment_retention_value(file.segment_retention.as_ref())?;
        let sfx = parse_sfx_value(file.sfx.as_ref())?;
        let mut out = Self::from_file(file);
        out.sfx = sfx;
        out.models = models;
        mark_detected_model_entries(text, &mut out.models);
        out.model_errors.clear();
        out.segment_retention = retention;
        Ok(out)
    }

    /// Resolve from the same typed parse that accounts for explicit env-key
    /// names, including shadowed, rejected and incomplete definitions.
    /// A tolerant default on parse failure cannot establish coverage.
    pub fn from_toml_str_with_credential_names(text: &str) -> Option<(Self, Vec<String>)> {
        let file = toml::from_str::<AiFile>(text).ok()?;
        let names = file
            .api_key_env
            .iter()
            .chain(file.providers.iter().flatten().filter_map(|p| p.api_key_env.as_ref()))
            .cloned()
            .collect();
        // Move the same file through ordinary provider resolution.
        Some((Self::from_file(file), names))
    }

    fn from_file(file: AiFile) -> AiProviders {
        let (models, model_errors) = match parse_model_metadata(file.models.as_ref()) {
            Ok(models) => (models, Vec::new()),
            Err(error) => (Vec::new(), vec![error]),
        };
        let segment_retention =
            parse_segment_retention_value(file.segment_retention.as_ref())
                .unwrap_or(SegmentRetention::Keep);
        let sfx = parse_sfx_value(file.sfx.as_ref()).unwrap_or(false);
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
            // Preserve an explicitly present empty value: it is
            // the explicit recording-disable setting (the
            // canonical default session root applies only when
            // no custom destination and no disable were set).
            log_dir: file.log_dir.as_deref().map(|s| s.trim().to_string()),
            segment_retention,
            sfx,
            daemon_provider_keys: file
                .daemon_provider_keys
                .unwrap_or(DEFAULT_DAEMON_PROVIDER_KEYS),
            context_policy: file
                .context_policy
                .as_deref()
                .map(ContextPolicy::parse)
                .unwrap_or_default(),
            models,
            model_errors,
            auth_errors: Vec::new(),
            auth_rejections: Vec::new(),
            selection_blocks: Vec::new(),
        };
        // The v1 flat provider, synthesised from the
        // flat resolution (defaults per missing field).
        // The flat `auth`/`credential` fields shape
        // this provider when it is synthesised; on
        // their own (no endpoint fields at all) they
        // synthesise nothing.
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
            match interpret_auth(
                file.auth.as_deref(),
                &flat.api_key_env,
                file.credential.as_deref(),
            ) {
                Ok((auth, credential)) => {
                    flat.auth = auth;
                    flat.credential = credential;
                    out.list.push(Provider {
                        name: name.to_string(),
                        base_url: flat.base_url,
                        model: flat.model,
                        api_key_env: flat.api_key_env,
                        auth: flat.auth,
                        credential: flat.credential,
                    });
                }
                Err(reason) => {
                    out.auth_errors.push(format!(
                        "provider \"{name}\": {reason} — the entry was ignored"
                    ));
                    out.auth_rejections.push(AuthRejection {
                        name: name.to_string(),
                        reason,
                    });
                }
            }
        }
        for entry in file.providers.unwrap_or_default() {
            let Some(interpreted) = interpret_provider_entry(&entry) else {
                continue;
            };
            match interpreted {
                Ok(provider) => {
                    // First wins: a later entry
                    // naming a listed provider is a
                    // shadowed definition — it never
                    // enters the effective list (it
                    // stays visible through
                    // `all_definitions_from_toml_str`).
                    if out.list.iter().any(|p| p.name == provider.name) {
                        continue;
                    }
                    out.list.push(provider);
                }
                Err(rejection) => {
                    // An explicitly invalid
                    // authentication shape rejects
                    // the entry (A6d): it never
                    // enters the list under a derived
                    // method, and the rejection is
                    // recorded for the host to
                    // surface. A shadowed entry's
                    // rejection is not recorded —
                    // the standing definition owns
                    // the name (the pre-extraction
                    // order: dedup before recording).
                    if out.list.iter().any(|p| p.name == rejection.name) {
                        continue;
                    }
                    out.auth_errors.push(format!(
                        "provider \"{}\": {} — the entry was ignored",
                        rejection.name, rejection.reason
                    ));
                    out.auth_rejections.push(rejection);
                }
            }
        }
        if out.list.is_empty() {
            out.list.push(Provider::default_openrouter());
        }
        out
    }

    /// Every usable `[[providers]]` definition in
    /// the text, in file order, WITHOUT the
    /// first-wins dedup [`AiProviders::from_toml_str`]
    /// applies: shadowed definitions (a later entry
    /// naming an already-listed provider) are
    /// included, interpreted by the same code, so a
    /// scan that must not miss a definition — the
    /// management layer's credential-reference scan
    /// before a deletion (A6g follow-up) — sees
    /// what a promotion would surface. Unusable
    /// entries and auth-rejected entries are
    /// excluded (a rejected entry can use nothing).
    /// The v1 flat provider is NOT part of this
    /// view: it is synthesised only by
    /// `from_toml_str`, whose list is where a scan
    /// finds it.
    pub fn all_definitions_from_toml_str(text: &str) -> Vec<Provider> {
        let Ok(file) = toml::from_str::<AiFile>(text) else {
            return Vec::new();
        };
        file.providers
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| interpret_provider_entry(entry).and_then(|r| r.ok()))
            .collect()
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

    /// Strict config load: read `path` and validate it through
    /// [`AiProviders::from_toml_str_checked`]. Missing/unreadable files
    /// are errors here (the ask paths check existence before calling).
    pub fn load_from_checked(path: &std::path::Path) -> Result<AiProviders, String> {
        let text = std::fs::read_to_string(path).map_err(|error| {
            format!("ai.toml at {} could not be read: {error}", path.display())
        })?;
        Self::from_toml_str_checked(&text)
    }

    /// The provider with this exact name, when present.
    pub fn provider_named(&self, name: &str) -> Option<&Provider> {
        self.list.iter().find(|p| p.name == name)
    }

    /// The declared context window for this exact provider + model
    /// pair, if an entry matches. Unmatched pairs have no known window.
    pub fn context_window_for(&self, provider: &str, model: &str) -> Option<u64> {
        self.model_metadata_for(provider, model)
            .map(|entry| entry.context_window)
    }

    /// The complete `[[models]]` metadata entry for an exact pair.
    pub fn model_metadata_for(&self, provider: &str, model: &str) -> Option<&ModelMetadata> {
        self.models
            .iter()
            .find(|entry| entry.provider == provider && entry.model == model)
    }

    /// Whether the matching metadata entry was lazily detected rather
    /// than hand-declared.
    pub fn context_window_detected(&self, provider: &str, model: &str) -> bool {
        self.model_metadata_for(provider, model)
            .is_some_and(|entry| entry.detected)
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
    ///
    /// Crate-private since A7e: this is the merge
    /// primitive the snapshot builder
    /// ([`AiProviders::merged_with_state`]) is
    /// implemented over, and the management layer's
    /// list-only effective-list assembly. It threads
    /// NO selection blocks — a set built with it
    /// alone is not the send-path assembly, and
    /// hosts outside this crate cannot reach it:
    /// the only way in is the snapshot builder,
    /// where block threading is not optional.
    pub(crate) fn merged_with_fallbacks(&self, fallbacks: &[Provider]) -> AiProviders {
        let mut merged = self.clone();
        for added in fallbacks {
            if merged.list.iter().any(|p| p.name == added.name) {
                continue;
            }
            merged.list.push(added.clone());
        }
        merged
    }

    /// Assemble the effective provider set from the
    /// complete AI-state snapshot (A7e): the file's
    /// set merged with the snapshot's fallback
    /// definitions, with the snapshot's removal
    /// blocks threaded in as this set's
    /// `selection_blocks`. This is the ONE assembly
    /// every host resolves a send through — before
    /// it, each host hand-wrote the fallback mapping,
    /// the merge and the block threading, and the
    /// block step was the one a host could silently
    /// omit (the promoted-twin protection depended
    /// on every caller remembering it). Taking the
    /// whole snapshot makes the blocks
    /// un-omittable: they are part of the input
    /// type, not a step in a recipe.
    ///
    /// The snapshot is the caller's to keep fresh:
    /// the builder reads the slice it is handed and
    /// nothing else (see the A7e freshness finding
    /// in docs/archive/checkpoints/A7E-RECOVERY.md — a host that holds a
    /// slice across another process's management
    /// writes holds those writes' blocks neither).
    pub fn merged_with_state(&self, slice: &crate::aistate::AiSlice) -> AiProviders {
        let fallbacks: Vec<Provider> = slice.providers.iter().map(Provider::from).collect();
        let mut merged = self.merged_with_fallbacks(&fallbacks);
        merged.selection_blocks = slice
            .blocked
            .iter()
            .map(SelectionBlock::from)
            .collect();
        merged
    }

    /// Resolve the effective config over THIS set.
    /// A host resolving under a profile belongs on
    /// [`crate::profile::resolve_profile_config`]
    /// (over [`AiProviders::merged_with_state`]),
    /// where the state's fallback definitions and
    /// removal blocks are part of the input. Resolving a set assembled without
    /// them — a bare parse — resolves the file's
    /// facts alone, which is the documented
    /// config-only behaviour
    /// (`AiConfig::from_toml_str`), never a
    /// substitute for the state-aware path.
    ///
    /// The explicit
    /// selections are walked in resolution order —
    /// `active` (the state pick) first, then the
    /// config's `provider` selector — and the first
    /// one naming a listed provider selects it; with
    /// no explicit selection in the list, the first
    /// entry (or the built-in default) stands in.
    /// The model is the per-provider `model_override`
    /// when given, else the provider's own default.
    /// The assembly itself — override application
    /// included — is `config_for`, the one
    /// implementation every host resolves through.
    ///
    /// One stop in the walk is new (A6d follow-up):
    /// an explicit selection naming a provider the
    /// parser REJECTED for an invalid authentication
    /// definition does not fall through — not to the
    /// next selection, not to the first entry, not
    /// to the built-in default. Resolution returns
    /// the blocked stand-in (`blocked_config`)
    /// instead, so no host can transmit the user's
    /// request to an endpoint the user did not
    /// choose. A selection absent for any other
    /// reason (deleted, renamed, never existed) is
    /// not in the rejection set and falls through
    /// exactly as it always has.
    ///
    /// A6f-3 adds the removal blocks
    /// (`selection_blocks`) to the same walk, with
    /// the same stand-in: a selection naming a
    /// blocked name stops there — BEFORE the list
    /// lookup, because the definition now standing
    /// under that name (a promoted shadowed twin)
    /// is precisely what must not be sent to. The
    /// fallthrough is guarded too, for these
    /// blocks only: when no selection names a
    /// listed provider, resolution still stops if
    /// the stand-in it would use IS the blocked
    /// name (the promoted twin standing first), or
    /// — A6g step 1 generalizes this from the
    /// built-in default standing alone to ANY
    /// stand-in — a block names a provider no
    /// longer in the list: the removed selection's
    /// name, whose sends no other provider (a
    /// listed one, a state fallback, or the
    /// default) may silently inherit. A block only
    /// ever exists for a name that was the
    /// selection when it was removed, so an
    /// absent-named block in the fallthrough means
    /// the walk fell through past the removed
    /// selection. Auth rejections deliberately do
    /// NOT extend to the fallthrough — the A6d pin
    /// stands: with no explicit selection, a
    /// rejected provider's set resolves to the
    /// default exactly as before.
    pub fn resolve(
        &self,
        active: Option<&str>,
        model_override: Option<&str>,
    ) -> Result<AiConfig, String> {
        for name in [active, self.preferred.as_deref()].into_iter().flatten() {
            if let Some(block) = self
                .selection_blocks
                .iter()
                .find(|b| b.provider_name == name)
            {
                return Err(format!(
                    "the selected provider '{}' is blocked: {}",
                    block.provider_name, block.reason
                ));
            }
            if let Some(provider) = self.provider_named(name) {
                let mut cfg = config_for(
                    provider,
                    model_override,
                    &self.system_prompt_extra,
                    self.context_policy,
                );
                cfg.context_window =
                    self.context_window_for(&cfg.provider_name, &cfg.model);
                cfg.segment_retention = self.segment_retention;
                cfg.sfx = self.sfx;
                cfg.log_dir = self.log_dir.clone();
                return Ok(cfg);
            }
            if let Some(rejection) = self.auth_rejections.iter().find(|r| r.name == name) {
                return Err(format!(
                    "the selected provider '{}' is blocked: {}",
                    rejection.name, rejection.reason
                ));
            }
        }
        let provider = self
            .list
            .first()
            .cloned()
            .unwrap_or_else(Provider::default_openrouter);
        if let Some(block) = self
            .selection_blocks
            .iter()
            .find(|b| b.provider_name == provider.name)
        {
            return Err(format!(
                "the selected provider '{}' is blocked: {}",
                block.provider_name, block.reason
            ));
        }
        if let Some(block) = self
            .selection_blocks
            .iter()
            .find(|b| self.provider_named(&b.provider_name).is_none())
        {
            return Err(format!(
                "the selected provider '{}' is blocked: {}",
                block.provider_name, block.reason
            ));
        }
        let mut cfg = config_for(
            &provider,
            model_override,
            &self.system_prompt_extra,
            self.context_policy,
        );
        cfg.context_window = self.context_window_for(&cfg.provider_name, &cfg.model);
        cfg.segment_retention = self.segment_retention;
                cfg.sfx = self.sfx;
        cfg.log_dir = self.log_dir.clone();
        Ok(cfg)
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
        auth: provider.auth,
        credential: provider.credential.clone(),
        system_prompt_extra: system_prompt_extra.to_string(),
        context_policy,
        context_window: None,
        temperature: None,
        shell_timeout_seconds: DEFAULT_SHELL_TIMEOUT_SECONDS,
        turn_timeout_s: DEFAULT_TURN_TIMEOUT_S,
        recording: DEFAULT_RECORDING,
        schedule_tool: crate::schedule::DEFAULT_SCHEDULE_TOOL,
        edit_tool: true,
        edit_diff: DEFAULT_EDIT_DIFF,
        markdown: DEFAULT_MARKDOWN,
        quiet: DEFAULT_QUIET,
        agents_md: DEFAULT_AGENTS_MD,
        config_path: None,
        max_inline_output_bytes: DEFAULT_MAX_INLINE_OUTPUT_BYTES,
        max_inline_output_lines: DEFAULT_MAX_INLINE_OUTPUT_LINES,
        max_parallel_shell_calls: DEFAULT_MAX_PARALLEL_SHELL_CALLS,
        checkpoint_activation_percent: DEFAULT_CHECKPOINT_ACTIVATION_PERCENT,
        checkpoint_interval_rounds: DEFAULT_CHECKPOINT_INTERVAL_ROUNDS,
        collapse_trigger_percent: DEFAULT_COLLAPSE_TRIGGER_PERCENT,
        collapse_target_percent: DEFAULT_COLLAPSE_TARGET_PERCENT,
        collapse_protect_recent_segments: DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS,
        reasoning_lines: DEFAULT_REASONING_LINES,
        reasoning_keep: DEFAULT_REASONING_KEEP,
        turn_summary: DEFAULT_TURN_SUMMARY,
        session_active_time: DEFAULT_SESSION_ACTIVE_TIME,
        session_active_time_rounds: DEFAULT_SESSION_ACTIVE_TIME_ROUNDS,
        wall_clock_timestamp: DEFAULT_WALL_CLOCK_TIMESTAMP,
        wall_clock_timestamp_rounds: DEFAULT_WALL_CLOCK_TIMESTAMP_ROUNDS,
        textual_tool_calls_execute: false,
        context_management: DEFAULT_CONTEXT_MANAGEMENT,
        intelligent_tool_result_trim: DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM,
        intelligent_tool_result_trim_threshold_bytes:
            DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES,
        intelligent_tool_result_trim_bypass_extensions: Vec::new(),
        intelligent_tool_result_trim_bypass_paths: Vec::new(),
            sfx: false,
        segment_retention: SegmentRetention::Keep,
        log_dir: None,
        shell_env_allow: Vec::new(),
        profile_name: "default".to_string(),
        capabilities: Capabilities::default(),
    }
}

impl AiConfig {
    /// Parse config text into the single effective
    /// config (no state overrides): the provider
    /// resolution of `AiProviders::from_toml_str`. A
    /// malformed file yields the defaults wholesale, a
    /// partial file the defaults per missing field.
    pub fn from_toml_str(text: &str) -> AiConfig {
        AiProviders::from_toml_str(text).resolve(None, None).unwrap_or_default()
    }

    /// Strict single-config parse through
    /// [`AiProviders::from_toml_str_checked`].
    pub fn from_toml_str_checked(text: &str) -> Result<AiConfig, String> {
        AiProviders::from_toml_str_checked(text)?
            .resolve(None, None)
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

    /// Whether this config expects a key at all:
    /// the `env` and `stored` methods do (A6d).
    pub fn wants_key(&self) -> bool {
        matches!(self.auth, AuthMethod::Env | AuthMethod::Stored)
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
/// engine resolves no paths of its own. Creation
/// goes through the persistence mechanism's
/// `create_new_file` primitive (A6c-3): a write
/// that fails partway removes the partial file, so
/// a later start retries the creation instead of
/// treating a truncated template as the user's
/// file (A6c-1's hardening, observable from this
/// adoption; the hand-rolled `create_new` sequence
/// it replaces left the partial in place).
pub fn ensure_template_at(path: &std::path::Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = crate::persist::create_new_file(path, AI_TEMPLATE.as_bytes());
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
# key inside a prompt. Keys never sit in this file: a
# provider's key comes from gev's credential store
# (with auth = "stored", the default provider's
# method), or from the environment variable it names
# (with auth = "env") — see Authentication below.
#
# Providers: each [[providers]] entry names an endpoint,
# how it authenticates, and a default model. In the ask
# panel, Ctrl+P switches provider and model; the switcher
# can also add a provider, which gev APPENDS to this file
# as a new [[providers]] entry (it never rewrites what is
# already here). Your panel choices — the active provider
# and a per-provider model override — are remembered in
# state.toml and beat this file's model until you change
# them; delete those lines there to fall back to the
# defaults below.
#
# Authentication: each provider uses exactly one method,
# chosen by its optional `auth` field:
#   "stored": the key is held by gev's credential store
#     (gevcard) under the identifier the entry's
#     `credential` field names:
#       auth = "stored"
#       credential = "openrouter-main"
#     This is the default provider's method, and the
#     ordinary way to set a provider up: you never type
#     the identifier or edit it — when a stored provider
#     is selected and its credential is missing, the
#     panel asks for the key itself, masked, and stores
#     it bound to the provider's endpoint (see
#     Credential storage below).
#   "env": the key is read at send time from the
#     environment variable api_key_env names. Set it in
#     your shell; the key itself never goes in this
#     file. An alternative for people who already
#     manage keys in their shell — not the default
#     provider's method.
#   "none": no key is sent — right for keyless local
#     providers.
# With no `auth` field, the method is derived from
# api_key_env ("env" when it names a variable, "none"
# when it is empty), so files written before `auth`
# existed keep their meaning. An unrecognized
# `auth` value is an error: the entry is ignored and the
# panel says so — gev never guesses a method.
#
# Credential storage (gevcard): the keys of
# auth = "stored" providers live in gev's
# credential store — never in this file, which
# holds policy only. The [gevcard] table below
# says which store:
#   storage = "auto" (the default): the first
#     stored credential goes to your operating
#     system's credential store (Windows
#     Credential Manager, macOS Keychain, Linux
#     Secret Service). Once that choice is made
#     it is recorded in the table's `backend`
#     line, and gev never moves it silently
#     afterwards — if that store later becomes
#     unavailable, stored providers report the
#     store unavailable rather than falling back
#     to anything else.
#   storage = "keyring": always the operating
#     system's credential store.
#   storage = "file": the restricted plaintext
#     file gevcard.toml beside this one (owner-
#     only permissions on Unix, a restricted
#     ACL on Windows). Plaintext at rest is a
#     real weakening, so gev asks for explicit
#     approval before a key is first stored
#     there — and "auto" never lands there
#     without that approval.
# An unrecognized storage value is an error,
# never a silent choice.

[gevcard]
storage = "auto"

[[providers]]
# Shown in the panel's provider switcher.
name = "OpenRouter"
# The provider endpoint. OpenRouter is the default; any
# OpenAI-compatible endpoint works (OpenAI, DeepSeek, a
# local Ollama at http://localhost:11434/v1, ...).
base_url = "https://openrouter.ai/api/v1"
# How this provider authenticates: a stored key (see
# Authentication above). The panel asks for the key —
# masked — the first time this provider is selected
# with no credential stored, and keeps it in the
# credential store under the identifier below. You
# never need to type or manage that identifier.
auth = "stored"
credential = "openrouter-main"
# The environment variable an "env" provider would
# read its key from. Under auth = "stored" this field
# is NOT consulted — it is kept so switching this
# entry to auth = "env" has the variable ready (you
# would then set it in your shell, not here:
#   export OPENROUTER_API_KEY="sk-or-..."
# With no auth field at all, an empty value ("")
# would mean "send no key".)
api_key_env = "OPENROUTER_API_KEY"
# The model to ask. OpenRouter slugs look like
# "vendor/model"; ":free" variants are free-tier (with
# their own rate limits). This default was a current free
# model when gev shipped; if it has been retired, pick
# another from https://openrouter.ai/models, or press
# Ctrl+P in the panel and pick from the live list.
model = "google/gemma-4-31b-it:free"

# A keyless local provider looks like this (uncomment
# to use):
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
#     is named and no source is attached.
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

# Research logs retain prompts, document context, requests, responses
# and usage as JSONL and payload files. Embedded asks record by default
# with effective SHELL only; gev -c defaults to off. A leading --log
# requests recording for one CLI invocation. A nonblank GEV_AI_LOG_DIR
# overrides log_dir. With neither set, a requested recording uses
# ~/.gev/sessions. Empty GEV_AI_LOG_DIR or log_dir values count as unset
# and fall through. The editor requires a configured destination.
# API keys are scrubbed.
# log_dir = ""
#
# Segment-file retention: "keep" (the default) never auto-cleans
# segment files; "days:N" sweeps segment files at startup from session
# directories inactive for more than N days (leaving logs untouched);
# "with-session" deletes a session's segment files when that session ends.
# segment_retention = "keep"
"##;
