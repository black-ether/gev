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
    /// Maximum inline SHELL tool-result bytes (resolved profile
    /// limit, clamped to the independent hard safety bound at use).
    pub max_inline_output_bytes: usize,
    /// Maximum inline SHELL tool-result lines (resolved profile
    /// limit, clamped to the independent hard safety bound at use).
    pub max_inline_output_lines: usize,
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
    /// Set when this config is the blocked stand-in
    /// for a rejected selected provider (see
    /// `SelectionBlock`): the endpoint fields are
    /// empty — the config names the rejected
    /// provider and can send nothing.
    pub selection_block: Option<SelectionBlock>,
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
            max_inline_output_bytes: DEFAULT_MAX_INLINE_OUTPUT_BYTES,
            max_inline_output_lines: DEFAULT_MAX_INLINE_OUTPUT_LINES,
            profile_name: "default".to_string(),
            capabilities: Capabilities::default(),
            selection_block: None,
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
    auth: Option<String>,
    credential: Option<String>,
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
    /// The initial-context policy from `ai.toml`'s
    /// `context_policy` key (see `ContextPolicy`);
    /// `Folded` when the key is absent or invalid.
    pub context_policy: ContextPolicy,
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
            context_policy: ContextPolicy::default(),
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
            context_policy: file
                .context_policy
                .as_deref()
                .map(ContextPolicy::parse)
                .unwrap_or_default(),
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

    /// Resolve the effective config for use (A7e):
    /// the thin form over [`AiProviders::merged_with_state`]
    /// for hosts that need only the config. The
    /// selection is the snapshot's remembered pick
    /// (the config's own `provider` selector stands
    /// behind it, per `resolve`'s walk), and the
    /// model override is the snapshot's remembered
    /// override for that pick — the established
    /// host-shape semantics (A6h), canonised.
    ///
    /// A host that applies its own per-provider
    /// override at a second step instead (the
    /// editor's panel: `resolve(pick, None)` at
    /// re-resolve, then `config_for` with the
    /// displayed provider's override) uses the
    /// builder and `resolve` directly — that
    /// difference is deliberate and named, not a
    /// divergence this operation papers over.
    pub fn resolve_for_use(&self, slice: &crate::aistate::AiSlice) -> AiConfig {
        self.merged_with_state(slice).resolve(
            slice.provider.as_deref(),
            slice.provider.as_deref().and_then(|p| slice.model_for(p)),
        )
    }

    /// Resolve the effective config over THIS set.
    /// A host resolving against persisted state
    /// belongs on [`AiProviders::resolve_for_use`]
    /// (or the [`AiProviders::merged_with_state`]
    /// builder when it also needs the set): those
    /// are the paths where the state's fallback
    /// definitions and removal blocks are part of
    /// the input. Resolving a set assembled without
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
    ) -> AiConfig {
        for name in [active, self.preferred.as_deref()].into_iter().flatten() {
            if let Some(block) = self
                .selection_blocks
                .iter()
                .find(|b| b.provider_name == name)
            {
                return blocked_config(block, &self.system_prompt_extra, self.context_policy);
            }
            if let Some(provider) = self.provider_named(name) {
                return config_for(
                    provider,
                    model_override,
                    &self.system_prompt_extra,
                    self.context_policy,
                );
            }
            if let Some(rejection) = self.auth_rejections.iter().find(|r| r.name == name) {
                return blocked_config(
                    &SelectionBlock {
                        provider_name: rejection.name.clone(),
                        reason: rejection.reason.clone(),
                    },
                    &self.system_prompt_extra,
                    self.context_policy,
                );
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
            return blocked_config(block, &self.system_prompt_extra, self.context_policy);
        }
        if let Some(block) = self
            .selection_blocks
            .iter()
            .find(|b| self.provider_named(&b.provider_name).is_none())
        {
            return blocked_config(block, &self.system_prompt_extra, self.context_policy);
        }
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
        auth: provider.auth,
        credential: provider.credential.clone(),
        system_prompt_extra: system_prompt_extra.to_string(),
        context_policy,
        max_inline_output_bytes: DEFAULT_MAX_INLINE_OUTPUT_BYTES,
        max_inline_output_lines: DEFAULT_MAX_INLINE_OUTPUT_LINES,
        profile_name: "default".to_string(),
        capabilities: Capabilities::default(),
        selection_block: None,
    }
}

/// The blocked stand-in config for a rejected
/// selected provider: it names the provider and
/// carries the `SelectionBlock`, with no endpoint,
/// no key source and no model — nothing about it
/// can be sent anywhere. This is the assembly
/// `AiProviders::resolve` returns for the blocked
/// case, shared with hosts that hold their own
/// working list (the editor's panel re-applies it
/// for as long as the blocked selection stands).
pub fn blocked_config(
    block: &SelectionBlock,
    system_prompt_extra: &str,
    context_policy: ContextPolicy,
) -> AiConfig {
    AiConfig {
        provider_name: block.provider_name.clone(),
        base_url: String::new(),
        model: String::new(),
        api_key_env: String::new(),
        auth: AuthMethod::None,
        credential: String::new(),
        system_prompt_extra: system_prompt_extra.to_string(),
        context_policy,
        max_inline_output_bytes: DEFAULT_MAX_INLINE_OUTPUT_BYTES,
        max_inline_output_lines: DEFAULT_MAX_INLINE_OUTPUT_LINES,
        profile_name: "default".to_string(),
        capabilities: Capabilities::default(),
        selection_block: Some(block.clone()),
    }
}

/// One security-relevant way a freshly resolved
/// config can differ from the config a session was
/// installed with (A8d, the W2 freshness gate). The
/// classes are the refusal vocabulary both hosts
/// render: a gate that finds one of these refuses
/// the turn before dispatch — it never silently
/// substitutes the fresh values, and never sends
/// under the stale ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreshnessChange {
    /// The profile identity the config was resolved
    /// under changed (C1): the assignment or binding
    /// moved to a different profile between resolution
    /// and dispatch. Identity only — a profile's
    /// *contents* changing is caught by the fields
    /// below when it moves anything security-relevant,
    /// and prompt/policy contents are deliberately not
    /// compared, as before.
    ProfileChanged,
    /// A removal block now covers the selected
    /// provider (it was removed by another process,
    /// or its definition is now rejected): the fresh
    /// resolution is the blocked stand-in.
    ProviderBlocked,
    /// The fresh resolution names a different
    /// provider than the installed config (the
    /// selection moved, or the installed provider
    /// is gone and resolution fell through).
    ProviderChanged,
    /// The full endpoint — origin AND path — of the
    /// selected provider changed.
    EndpointChanged,
    /// The selected provider's authentication
    /// method changed.
    AuthChanged,
    /// The credential reference the selected
    /// provider resolves its key through changed:
    /// the stored credential identifier, or the
    /// environment variable an `env` provider names.
    CredentialChanged,
    /// The effective model changed.
    ModelChanged,
    /// The effective capability `shell` moved between
    /// the installed and fresh resolutions (SE1-F).
    CapabilitiesChanged,
}

/// The W2 send-time freshness comparison (A8d):
/// `installed` (the config a session was resolved
/// with) against `fresh` (a resolution made from
/// freshly loaded state at turn start, through
/// [`AiProviders::merged_with_state`] /
/// [`AiProviders::resolve_for_use`]). Returns the
/// FIRST differing freshness-relevant field, or
/// `None` when the two agree on all of:
///
/// 1. the profile identity,
/// 2. removal blocks covering the selection,
/// 3. the selected provider's identity,
/// 4. the full endpoint (the whole `base_url`
///    string — origin and path, not origin alone),
/// 5. the authentication method,
/// 6. the credential reference (`credential`, and
///    `api_key_env` — the reference an `env`
///    provider's key is resolved through),
/// 7. the model,
/// 8. the effective capability (`capabilities.shell`).
///
/// The comparison is deliberately field-scoped,
/// NOT a whole-config equality: the shared layers
/// (`system_prompt_extra`, `context_policy`) are
/// not compared, and a change to any OTHER
/// provider cannot register here at all, because
/// both inputs are single-provider resolutions of
/// the same selection. A host that finds a change
/// refuses the turn; the fresh values are adopted,
/// if at all, by the host's ordinary re-resolution
/// for the NEXT turn — never adopted silently for
/// the turn that detected them.
pub fn freshness_change(installed: &AiConfig, fresh: &AiConfig) -> Option<FreshnessChange> {
    if fresh.profile_name != installed.profile_name {
        return Some(FreshnessChange::ProfileChanged);
    }
    if fresh.selection_block != installed.selection_block {
        return Some(if fresh.selection_block.is_some() {
            FreshnessChange::ProviderBlocked
        } else {
            // The block the installed config carries
            // no longer stands in the fresh
            // resolution: the selection's security
            // posture changed under the session.
            FreshnessChange::ProviderChanged
        });
    }
    if fresh.provider_name != installed.provider_name {
        return Some(FreshnessChange::ProviderChanged);
    }
    if fresh.base_url != installed.base_url {
        return Some(FreshnessChange::EndpointChanged);
    }
    if fresh.auth != installed.auth {
        return Some(FreshnessChange::AuthChanged);
    }
    if fresh.credential != installed.credential || fresh.api_key_env != installed.api_key_env {
        return Some(FreshnessChange::CredentialChanged);
    }
    if fresh.model != installed.model {
        return Some(FreshnessChange::ModelChanged);
    }
    if fresh.capabilities != installed.capabilities {
        return Some(FreshnessChange::CapabilitiesChanged);
    }
    None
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
# ~/.gev/sessions. Set log_dir = "" to disable recording if there is no
# environment override. The editor requires a configured destination.
# API keys are scrubbed.
# log_dir = ""
"##;
