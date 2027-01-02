//! Configuration profiles: the typed schema, strict
//! validation, unified resolution, and atomic persistence
//! for `profiles/<name>.toml` under the configuration root.
//!
//! Every profile — including `default` — is an ordinary profile
//! file. The default name is only distinguished by automatic
//! selection when no profile is specified; when its file has not
//! been materialised yet it resolves as an empty profile (intrinsic
//! defaults). Provider and model selection, the user system-prompt
//! layer, the context policy and all behavioral limits come from
//! the profile alone. Shared infrastructure still applies: provider
//! *definitions* (endpoint, auth, credential reference), the
//! credential store, and the removal/auth-rejection selection
//! blocks. Legacy `ai.toml` profile fields and the legacy default
//! state pick are migrated once into `profiles/default.toml` by
//! [`load_profile`].
//!
//! A profile file can never carry key material: the
//! schema is a whitelist — the four scalar keys plus
//! the `[capabilities]` table (C2) — strictly
//! validated (D7 — an unknown key makes the profile
//! malformed).
//!
//! Containment (C1.3, as amended by the E1 corrective
//! round): symlinks are not followed at all. The
//! `profiles/` directory itself must be a real
//! directory, and every profile file must be a real
//! file directly inside it (validated against the
//! canonical directory); a symlink in either place —
//! including a Windows directory junction or other
//! reparse-point redirection, which presents as a
//! symlink to this check — is refused for reads,
//! enumeration, creation, updates, copies and
//! deletion alike. The one operation permitted on a
//! symlinked profile *file* is removing the link
//! itself, which never touches its target.
//!
//! Race limits, stated plainly: these checks are
//! `lstat`-at-use. They defend against accidental
//! escape and misconfiguration, not against a hostile
//! local process with write access to the
//! configuration root swapping entries between a
//! check and its use (a TOCTOU window no userspace
//! check of this shape closes). Cooperating gev
//! processes are serialized by the persistence lock;
//! that lock does not bind other writers.

use std::path::{Path, PathBuf};

use crate::aistate::AiSlice;
use crate::client::{
    config_for, AiConfig, AiProviders, Capabilities, ContextManagement, ContextPolicy,
    EditDiff, IntelligentToolResultTrim, DEFAULT_CHECKPOINT_ACTIVATION_PERCENT,
    DEFAULT_EDIT_DIFF,
    DEFAULT_CHECKPOINT_INTERVAL_ROUNDS, DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS,
    DEFAULT_AGENTS_MD,
    DEFAULT_REASONING_KEEP, DEFAULT_REASONING_LINES, MAX_REASONING_LINES,
    DEFAULT_SESSION_ACTIVE_TIME, DEFAULT_SESSION_ACTIVE_TIME_ROUNDS,
    DEFAULT_TURN_SUMMARY,
    DEFAULT_WALL_CLOCK_TIMESTAMP, DEFAULT_WALL_CLOCK_TIMESTAMP_ROUNDS,
    DEFAULT_COLLAPSE_TARGET_PERCENT, DEFAULT_COLLAPSE_TRIGGER_PERCENT,
    DEFAULT_CONTEXT_MANAGEMENT,
    DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM,
    DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES, DEFAULT_MAX_INLINE_OUTPUT_BYTES,
    DEFAULT_MAX_INLINE_OUTPUT_LINES, DEFAULT_MAX_PARALLEL_SHELL_CALLS,
    DEFAULT_MARKDOWN, DEFAULT_QUIET, DEFAULT_RECORDING,
    DEFAULT_SHELL_TIMEOUT_SECONDS, DEFAULT_TURN_TIMEOUT_S, HARD_MAX_INLINE_OUTPUT_BYTES, HARD_MAX_INLINE_OUTPUT_LINES,
    HARD_MAX_PARALLEL_SHELL_CALLS, MAX_SHELL_TIMEOUT_SECONDS, MIN_SHELL_TIMEOUT_SECONDS,
};
use crate::persist::{self, TransactOpts};

/// The automatically selected profile name when no profile is
/// specified. It is an ordinary profile like any other.
pub const DEFAULT_PROFILE: &str = "default";

/// Durable marker recording that the one-time legacy profile migration
/// ran, stored beside `ai.toml`/`state.toml` under the configuration root.
pub(crate) const PROFILE_MIGRATION_MARKER: &str = ".profile-migration-v1";

/// A frontend that can hold a profile assignment.
/// Assignments are per-frontend records in the state
/// file's AI slice (D2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frontend {
    Cli,
    Editor,
}

impl Frontend {
    /// The state-file key recording this frontend's
    /// remembered profile assignment.
    pub fn assignment_key(&self) -> &'static str {
        match self {
            Frontend::Cli => "profile_cli",
            Frontend::Editor => "profile_editor",
        }
    }

    /// The plain-words frontend name for messages.
    pub fn label(&self) -> &'static str {
        match self {
            Frontend::Cli => "gev",
            Frontend::Editor => "gev-editor",
        }
    }
}

/// One profile: the behavioral fields, each optional in
/// the file, plus the typed capability configuration.
/// An absent field takes its intrinsic default (see
/// [`resolve_profile_config`]); an absent capability
/// likewise takes its intrinsic default (disabled).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Profile {
    pub name: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub system_prompt_extra: Option<String>,
    pub context_policy: Option<ContextPolicy>,
    /// Maximum inline SHELL tool-result bytes; omitted means the
    /// intrinsic 50 KiB default.
    pub max_inline_output_bytes: Option<usize>,
    /// Maximum inline SHELL tool-result lines; omitted means the
    /// intrinsic 2,000-line default.
    pub max_inline_output_lines: Option<usize>,
    /// Maximum concurrent native SHELL calls per batch; omitted means
    /// the intrinsic default of 10. Accepted range is 1..=32.
    pub max_parallel_shell_calls: Option<usize>,
    /// Prompt-usage percent of the declared window that activates
    /// checkpointing; omitted means 7. Accepted range is 1..=99.
    pub checkpoint_activation_percent: Option<u64>,
    /// Rounds between checkpoints once activated; omitted means 5.
    /// Positive integer.
    pub checkpoint_interval_rounds: Option<u64>,
    /// Prompt-usage percent that triggers proactive collapse; omitted
    /// means 50. Accepted range is 1..=99.
    pub collapse_trigger_percent: Option<u64>,
    /// Collapse target percent; omitted means 40. Accepted range is
    /// 1..=99 and must be less than `collapse_trigger_percent`.
    pub collapse_target_percent: Option<u64>,
    /// Newest closed segments proactively skipped by collapse; omitted
    /// means 1. Non-negative integer; reactive recovery ignores it.
    pub collapse_protect_recent_segments: Option<u64>,
    /// Live reasoning lines shown while streaming; omitted means 0
    /// (off). Accepted range is 0..=11, where 11 means uncapped.
    pub reasoning_lines: Option<u64>,
    /// Commit streamed reasoning text to scrollback when a round
    /// finishes instead of collapsing to the thinking line; omitted
    /// means off.
    pub reasoning_keep: Option<bool>,
    /// Show the turn summary block after a turn; omitted means on.
    pub turn_summary: Option<bool>,
    /// Report the session's cumulative active time as round-status harness
    /// metadata; omitted means off.
    pub session_active_time: Option<bool>,
    /// Rounds between session active-time status updates; omitted means 1
    /// (every round). Positive integer.
    pub session_active_time_rounds: Option<u64>,
    /// Report the host's local wall-clock timestamp as round-status harness
    /// metadata; omitted means off.
    pub wall_clock_timestamp: Option<bool>,
    /// Rounds between wall-clock timestamp status updates; omitted means 1
    /// (every round). Positive integer.
    pub wall_clock_timestamp_rounds: Option<u64>,
    /// Shell-execution timeout in seconds; omitted means 300.
    /// Accepted range is 1..=86400.
    pub shell_timeout_seconds: Option<u64>,
    /// Non-execution turn timeout in seconds; omitted means 0 (no cap).
    /// A positive value caps model/provider waiting time.
    pub turn_timeout_s: Option<u64>,
    /// Research recording switch; omitted means on.
    pub recording: Option<bool>,
    /// Permit the native schedule tool on supporting hosts. Omitted means on.
    pub schedule_tool: Option<bool>,
    /// Permit native exact edits on supporting hosts. Omitted means on.
    pub edit_tool: Option<bool>,
    /// Inline direct-edit diff display: `"off"`, `"summary"` (default),
    /// or `"full"`.
    pub edit_diff: Option<EditDiff>,
    /// Model sampling temperature (0.0..=2.0); omitted means the request
    /// carries no temperature field.
    pub temperature: Option<f64>,
    /// Markdown rendering default; omitted means on.
    pub markdown: Option<bool>,
    /// Quiet output default; omitted means off.
    pub quiet: Option<bool>,
    /// Load AGENTS.md project instructions in pro sessions; omitted means on.
    pub agents_md: Option<bool>,
    /// Exact environment variable names restored by the shell secret-name
    /// filter (for example `GITHUB_TOKEN`). Empty by default; only this
    /// user-owned profile file can set it. Provider credential names remain
    /// excluded and cannot be allowlisted.
    pub shell_env_allow: Option<Vec<String>>,
    /// Execute exact textual shell JSON (`"execute"`); omitted/`"off"`
    /// means nudge only. For local models whose template cannot emit
    /// native tool calls.
    pub textual_tool_calls: Option<bool>,
    /// Context-management mode (`"checkpoint"` default, or `"off"`).
    pub context_management: Option<ContextManagement>,
    /// Model-directed tool-result trimming (`"on"` default, or `"off"`).
    /// Independent of `context_management`.
    pub intelligent_tool_result_trim: Option<IntelligentToolResultTrim>,
    /// Minimum canonical tool-result byte length eligible for trimming;
    /// omitted means the intrinsic 8,192-byte default. Positive integer.
    pub intelligent_tool_result_trim_threshold_bytes: Option<usize>,
    /// Comma-separated file extensions whose producing command exempts a
    /// tool result from trimming; each starts with `.` and contains no path
    /// separator. Omitted means the empty list.
    pub intelligent_tool_result_trim_bypass_extensions: Option<Vec<String>>,
    /// Comma-separated repo-relative paths whose producing command exempts a
    /// tool result from trimming. Omitted means the empty list.
    pub intelligent_tool_result_trim_bypass_paths: Option<Vec<String>>,
    /// The `[capabilities]` section, typed. The retired
    /// `need` key is accepted on read and ignored.
    pub capabilities: Capabilities,
    /// Whether the profile file explicitly set
    /// `capabilities.shell`. The shared resolver treats
    /// an omitted setting as enabled; an explicit
    /// `shell = false` is a standing opt-out.
    pub shell_explicit: bool,
}

impl Profile {
    /// The empty default profile used when no
    /// `profiles/default.toml` has been materialised yet.
    pub fn builtin_default() -> Profile {
        Profile {
            name: DEFAULT_PROFILE.to_string(),
            ..Profile::default()
        }
    }

    pub fn is_default(&self) -> bool {
        self.name == DEFAULT_PROFILE
    }

    /// Apply this profile's limit/cadence/policy/capability fields to an
    /// already-built config. Used by hosts that rebuild a config from parts
    /// for a run-only provider/model pick while staying under this profile.
    pub fn apply_limits(&self, cfg: &mut AiConfig) {
        apply_profile_limits(cfg, self);
    }
}

/// Why a profile could not be loaded or used. Every
/// variant is a refusal before dispatch (D4): no
/// fallback to another profile ever happens implicitly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    /// The name violates the grammar or is a Windows
    /// reserved device name (C1.3).
    InvalidName { name: String, reason: String },
    /// The name is valid but no file exists for it.
    NotFound { name: String, path: PathBuf },
    /// The file exists but fails strict validation.
    Malformed { name: String, reason: String },
    /// The profile file, or the profiles directory
    /// itself, is a symbolic link (or an equivalent
    /// redirection). Symlinks are never followed
    /// (C1.3 as amended): the entry is refused
    /// wherever it stands, whatever it points at.
    Symlink { name: String, path: PathBuf },
    /// A create named a profile that already exists.
    AlreadyExists { name: String },
    /// An underlying I/O or persistence failure.
    Io(String),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileError::InvalidName { name, reason } => {
                write!(f, "invalid profile name '{name}': {reason}")
            }
            ProfileError::NotFound { name, path } => write!(
                f,
                "profile '{name}' does not exist (no file at {})",
                path.display()
            ),
            ProfileError::Malformed { name, reason } => {
                write!(f, "profile '{name}' is malformed: {reason}")
            }
            ProfileError::Symlink { name, path } => write!(
                f,
                "profile '{name}' at {} is a symbolic link — symlinked profiles are not followed; replace the link with a regular file (or remove it with `gev profile rm {name}`)",
                path.display()
            ),
            ProfileError::AlreadyExists { name } => {
                write!(f, "profile '{name}' already exists")
            }
            ProfileError::Io(reason) => write!(f, "{reason}"),
        }
    }
}

impl std::error::Error for ProfileError {}

/// Windows reserved device names (C1.3): the grammar
/// admits these spellings, so they are refused
/// explicitly, case-insensitively.
const WINDOWS_RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Validate a profile name (assessment §2.2 + C1.3):
/// `^[a-z0-9][a-z0-9_-]{0,63}$`, and not a Windows
/// reserved device name. `default` is grammatically
/// valid and is an ordinary profile name.
pub fn validate_profile_name(name: &str) -> Result<(), ProfileError> {
    let invalid = |reason: &str| ProfileError::InvalidName {
        name: name.to_string(),
        reason: reason.to_string(),
    };
    if name.is_empty() {
        return Err(invalid("the name is empty"));
    }
    if name.len() > 64 {
        return Err(invalid("the name is longer than 64 characters"));
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return Err(invalid(
            "the name must start with a lowercase letter or a digit",
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err(invalid(
            "the name may only contain lowercase letters, digits, '-' and '_'",
        ));
    }
    if WINDOWS_RESERVED.contains(&name) {
        return Err(invalid("the name is a reserved device name on Windows"));
    }
    Ok(())
}

/// Whether `name` is grammatically usable at all
/// (enumeration filter).
pub fn name_is_valid(name: &str) -> bool {
    validate_profile_name(name).is_ok()
}

/// The path a profile name maps to under `dir`. The
/// caller is responsible for containment checks when
/// the path is actually used (see
/// [`resolve_profile_path`]).
pub fn profile_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.toml"))
}

/// The profiles directory must be a real directory:
/// a symlinked (or otherwise redirected) `profiles/`
/// is refused wherever it stands (C1.3 as amended).
/// A *missing* directory is not an error here — each
/// operation decides what absence means to it.
fn guard_profiles_dir(dir: &Path) -> Result<(), ProfileError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(ProfileError::Io(format!(
                    "the profiles directory at {} is a symbolic link — symlinked profile directories are not followed; replace the link with a real directory",
                    dir.display()
                )));
            }
            if !meta.is_dir() {
                return Err(ProfileError::Io(format!(
                    "the profiles location at {} is not a directory",
                    dir.display()
                )));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ProfileError::Io(format!("profiles directory: {e}"))),
    }
}

/// A plain-words statement of the profiles
/// directory's containment problem, when it has one
/// (for surfaces like `gev profile list` that report
/// rather than refuse).
pub fn profiles_dir_problem(dir: &Path) -> Option<String> {
    guard_profiles_dir(dir).err().map(|e| e.to_string())
}

/// Resolve a named profile's file with containment
/// (C1.3 as amended): the name is validated, the
/// directory passes [`guard_profiles_dir`], and the
/// file itself must be a regular file — never a
/// symlink — sitting directly inside the canonical
/// profiles directory (the canonical configuration
/// root's `profiles/` as resolved by the caller).
pub fn resolve_profile_path(dir: &Path, name: &str) -> Result<PathBuf, ProfileError> {
    validate_profile_name(name)?;
    guard_profiles_dir(dir)?;
    let path = profile_path(dir, name);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ProfileError::NotFound {
                name: name.to_string(),
                path,
            })
        }
        Err(e) => return Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    };
    if meta.file_type().is_symlink() {
        return Err(ProfileError::Symlink {
            name: name.to_string(),
            path: path.clone(),
        });
    }
    if !meta.is_file() {
        return Err(ProfileError::Io(format!(
            "profile '{name}' at {} is not a regular file",
            path.display()
        )));
    }
    // Anchor: the canonical file must sit directly in
    // the canonical directory — no intermediate
    // redirection survives this even where `lstat`
    // shapes differ by platform.
    let canonical_dir = std::fs::canonicalize(dir)
        .map_err(|e| ProfileError::Io(format!("profiles directory: {e}")))?;
    let canonical_file = std::fs::canonicalize(&path)
        .map_err(|e| ProfileError::Io(format!("profile '{name}': {e}")))?;
    if canonical_file.parent() != Some(canonical_dir.as_path()) {
        return Err(ProfileError::Io(format!(
            "profile '{name}' does not resolve directly inside the profiles directory and was refused"
        )));
    }
    Ok(path)
}

fn parse_shell_env_allow_value(value: &toml::Value) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut add = |raw: &str| -> Result<(), String> {
        let name = raw.trim();
        if name.is_empty() {
            return Err("'shell_env_allow' contains an empty name".to_string());
        }
        if name.contains('=') || name.contains('\0') {
            return Err(format!(
                "'shell_env_allow' entry '{name}' is not a valid environment variable name"
            ));
        }
        if !out.iter().any(|existing| existing == name) {
            out.push(name.to_string());
        }
        Ok(())
    };
    match value {
        toml::Value::Array(items) => {
            for item in items {
                let raw = item.as_str().ok_or_else(|| {
                    "'shell_env_allow' must be an array of strings or a comma-separated string"
                        .to_string()
                })?;
                add(raw)?;
            }
        }
        toml::Value::String(raw) => {
            if !raw.trim().is_empty() {
                for part in raw.split(',') {
                    add(part)?;
                }
            }
        }
        _ => {
            return Err(
                "'shell_env_allow' must be an array of strings or a comma-separated string"
                    .to_string(),
            )
        }
    }
    Ok(out)
}

/// Parse and strictly validate profile text (D7).
/// Unknown keys, wrong types, an unrecognised
/// `context_policy`, and a `model` without a
/// `provider` (C1.1) are all malformed. So are an
/// unknown key inside `[capabilities]`, a
/// non-table `capabilities`, and a non-boolean
/// `shell` or retired `need`.
pub fn parse_profile(name: &str, text: &str) -> Result<Profile, ProfileError> {
    let malformed = |reason: String| ProfileError::Malformed {
        name: name.to_string(),
        reason,
    };
    let value: toml::Value = toml::from_str(text)
        .map_err(|e| malformed(format!("the file is not valid TOML: {e}")))?;
    let table = value
        .as_table()
        .ok_or_else(|| malformed("the file does not hold a TOML table".to_string()))?;
    let profile_keys = crate::settings::profile_keys();
    let mut top_level_keys: Vec<&str> = Vec::new();
    for key in &profile_keys {
        let top = key.split('.').next().unwrap_or(key);
        if !top_level_keys.contains(&top) {
            top_level_keys.push(top);
        }
    }
    for key in table.keys() {
        // `context_policy` is the editor's own legacy profile key: it is no
        // longer a settings-registry row, but existing profile files that
        // carry it must keep loading and resolving.
        let legacy_editor_key = key == "context_policy";
        if !top_level_keys.contains(&key.as_str()) && !legacy_editor_key {
            let listed = profile_keys.join(", ");
            return Err(malformed(format!(
                "unknown key '{key}' — a profile may only set {listed}, and [capabilities] (credentials and endpoints belong to provider definitions, never to a profile)"
            )));
        }
    }
    // The capabilities section (SE1): a table holding `shell`, a
    // boolean. The retired `need` key is accepted and ignored so
    // old profile files keep loading; other unknown keys still
    // reject. Raw omitted section/key parses as shell disabled with
    // shell_explicit=false; the shared resolver enables it.
    let (capabilities, shell_explicit) = match table.get("capabilities") {
        None => (Capabilities::default(), false),
        Some(v) => {
            let caps = v.as_table().ok_or_else(|| {
                malformed("'capabilities' must be a table (write [capabilities] with shell = true/false)".to_string())
            })?;
            for key in caps.keys() {
                if key != "need" && key != "shell" {
                    return Err(malformed(format!(
                        "unknown capability '{key}' — the implemented capability is 'shell' (the retired 'need' key is accepted but ignored)"
                    )));
                }
            }
            if let Some(v) = caps.get("need") {
                if v.as_bool().is_none() {
                    return Err(malformed(
                        "'capabilities.need' must be a boolean (true or false)".to_string(),
                    ));
                }
            }
            let shell = match caps.get("shell") {
                None => None,
                Some(v) => Some(v.as_bool().ok_or_else(|| {
                    malformed("'capabilities.shell' must be a boolean (true or false)".to_string())
                })?),
            };
            (
                Capabilities {
                    shell: shell.unwrap_or(false),
                },
                shell.is_some(),
            )
        }
    };
    let string_field = |key: &str| -> Result<Option<String>, ProfileError> {
        match table.get(key) {
            None => Ok(None),
            Some(v) => v
                .as_str()
                .map(|s| Some(s.to_string()))
                .ok_or_else(|| malformed(format!("'{key}' must be a string"))),
        }
    };
    let provider = string_field("provider")?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let model = string_field("model")?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if model.is_some() && provider.is_none() {
        return Err(malformed(
            "'model' requires an explicit 'provider' — a model is bound to the provider named in the same profile (C1.1)"
                .to_string(),
        ));
    }
    let context_policy = match string_field("context_policy")? {
        None => None,
        Some(raw) => match raw.trim() {
            "view" => Some(ContextPolicy::View),
            "folded" => Some(ContextPolicy::Folded),
            "full" => Some(ContextPolicy::Full),
            other => {
                return Err(malformed(format!(
                    "context_policy '{other}' is not one of \"view\", \"folded\", \"full\""
                )))
            }
        },
    };
    let positive_limit = |key: &str, hard: usize| -> Result<Option<usize>, ProfileError> {
        let Some(value) = table.get(key) else {
            return Ok(None);
        };
        let number = value.as_integer().ok_or_else(|| {
            malformed(format!("'{key}' must be a positive integer"))
        })?;
        if number <= 0 {
            return Err(malformed(format!("'{key}' must be greater than 0")));
        }
        let number = usize::try_from(number).map_err(|_| {
            malformed(format!("'{key}' is outside the supported integer range"))
        })?;
        if number > hard {
            return Err(malformed(format!(
                "'{key}' must not exceed the hard safety limit of {hard}"
            )));
        }
        Ok(Some(number))
    };
    let max_inline_output_bytes = positive_limit(
        "max_inline_output_bytes",
        HARD_MAX_INLINE_OUTPUT_BYTES,
    )?;
    let max_inline_output_lines = positive_limit(
        "max_inline_output_lines",
        HARD_MAX_INLINE_OUTPUT_LINES,
    )?;
    let max_parallel_shell_calls = positive_limit(
        "max_parallel_shell_calls",
        HARD_MAX_PARALLEL_SHELL_CALLS,
    )?;
    let percent_field = |key: &str| -> Result<Option<u64>, ProfileError> {
        let Some(value) = table.get(key) else {
            return Ok(None);
        };
        let number = value.as_integer().ok_or_else(|| {
            malformed(format!("'{key}' must be an integer in 1..=99"))
        })?;
        if !(1..=99).contains(&number) {
            return Err(malformed(format!(
                "'{key}' must be an integer in 1..=99 (got {number})"
            )));
        }
        Ok(Some(number as u64))
    };
    let positive_rounds = |key: &str| -> Result<Option<u64>, ProfileError> {
        let Some(value) = table.get(key) else {
            return Ok(None);
        };
        let number = value.as_integer().ok_or_else(|| {
            malformed(format!("'{key}' must be a positive integer"))
        })?;
        if number <= 0 {
            return Err(malformed(format!(
                "'{key}' must be a positive integer greater than 0 (got {number})"
            )));
        }
        Ok(Some(number as u64))
    };
    let checkpoint_activation_percent = percent_field("checkpoint_activation_percent")?;
    let checkpoint_interval_rounds = positive_rounds("checkpoint_interval_rounds")?;
    let collapse_trigger_percent = percent_field("collapse_trigger_percent")?;
    let collapse_target_percent = percent_field("collapse_target_percent")?;
    let collapse_protect_recent_segments = match table.get("collapse_protect_recent_segments") {
        None => None,
        Some(value) => {
            let number = value.as_integer().ok_or_else(|| {
                malformed(
                    "'collapse_protect_recent_segments' must be a non-negative integer".to_string(),
                )
            })?;
            if number < 0 {
                return Err(malformed(format!(
                    "'collapse_protect_recent_segments' must be a non-negative integer (got {number})"
                )));
            }
            Some(number as u64)
        }
    };
    let reasoning_lines = match table.get("reasoning_lines") {
        None => None,
        Some(value) => {
            let number = value.as_integer().ok_or_else(|| {
                malformed(
                    "'reasoning_lines' must be an integer from 0 to 11 (11 means uncapped)"
                        .to_string(),
                )
            })?;
            if !(0..=MAX_REASONING_LINES as i64).contains(&number) {
                return Err(malformed(format!(
                    "'reasoning_lines' must be an integer from 0 to 11 (11 means uncapped; got {number})"
                )));
            }
            Some(number as u64)
        }
    };
    let shell_timeout_seconds = match table.get("shell_timeout_seconds") {
        None => None,
        Some(value) => {
            let number = value.as_integer().ok_or_else(|| {
                malformed(format!(
                    "'shell_timeout_seconds' must be an integer in {MIN_SHELL_TIMEOUT_SECONDS}..={MAX_SHELL_TIMEOUT_SECONDS}"
                ))
            })?;
            if number < MIN_SHELL_TIMEOUT_SECONDS as i64 || number > MAX_SHELL_TIMEOUT_SECONDS as i64 {
                return Err(malformed(format!(
                    "'shell_timeout_seconds' must be an integer in {MIN_SHELL_TIMEOUT_SECONDS}..={MAX_SHELL_TIMEOUT_SECONDS} (got {number})"
                )));
            }
            Some(number as u64)
        }
    };
    let turn_timeout_s = match table.get("turn_timeout_s") {
        None => None,
        Some(value) => {
            let number = value.as_integer().ok_or_else(|| {
                malformed("'turn_timeout_s' must be a non-negative integer".to_string())
            })?;
            if number < 0 {
                return Err(malformed(format!(
                    "'turn_timeout_s' must be a non-negative integer (got {number})"
                )));
            }
            Some(number as u64)
        }
    };
    let shell_env_allow = match table.get("shell_env_allow") {
        None => None,
        Some(value) => Some(parse_shell_env_allow_value(value).map_err(malformed)?),
    };
    let on_off_field = |key: &str| -> Result<Option<bool>, ProfileError> {
        let Some(value) = table.get(key) else {
            return Ok(None);
        };
        match value.as_str() {
            Some("on") => Ok(Some(true)),
            Some("off") => Ok(Some(false)),
            _ => Err(malformed(format!(
                "'{key}' must be \"on\" or \"off\""
            ))),
        }
    };
    let reasoning_keep = on_off_field("reasoning_keep")?;
    let turn_summary = on_off_field("turn_summary")?;
    let session_active_time = on_off_field("session_active_time")?;
    let session_active_time_rounds = positive_rounds("session_active_time_rounds")?;
    let wall_clock_timestamp = on_off_field("wall_clock_timestamp")?;
    let wall_clock_timestamp_rounds = positive_rounds("wall_clock_timestamp_rounds")?;
    let recording = on_off_field("recording")?;
    let schedule_tool = table
        .get("schedule_tool")
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| malformed("'schedule_tool' must be a boolean".into()))
        })
        .transpose()?;
    let edit_tool = table
        .get("edit_tool")
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| malformed("'edit_tool' must be a boolean".into()))
        })
        .transpose()?;
    let edit_diff = match table.get("edit_diff") {
        None => None,
        Some(value) => {
            let raw = value.as_str().ok_or_else(|| {
                malformed(
                    "'edit_diff' must be a string: \"off\", \"summary\" or \"full\"".to_string(),
                )
            })?;
            Some(EditDiff::parse(raw).map_err(|reason| malformed(reason))?)
        }
    };
    let markdown = on_off_field("markdown")?;
    let quiet = on_off_field("quiet")?;
    let agents_md = on_off_field("agents_md")?;
    let temperature = match table.get("temperature") {
        None => None,
        Some(value) => {
            let number = value
                .as_float()
                .or_else(|| value.as_integer().map(|n| n as f64))
                .ok_or_else(|| {
                    malformed("'temperature' must be a number from 0 to 2".to_string())
                })?;
            if !number.is_finite() || !(0.0..=2.0).contains(&number) {
                return Err(malformed(format!(
                    "'temperature' must be a number from 0 to 2 (got {number})"
                )));
            }
            Some(number)
        }
    };
    let textual_tool_calls = match table.get("textual_tool_calls") {
        None => None,
        Some(value) => match value.as_str() {
            Some("execute") => Some(true),
            Some("off") => Some(false),
            _ => {
                return Err(malformed(
                    "'textual_tool_calls' must be \"execute\" or \"off\"".to_string(),
                ))
            }
        },
    };
    let context_management = match table.get("context_management") {
        None => None,
        Some(value) => {
            let raw = value.as_str().ok_or_else(|| {
                malformed(
                    "'context_management' must be a string: \"checkpoint\" or \"off\"".to_string(),
                )
            })?;
            Some(ContextManagement::parse(raw).map_err(|reason| malformed(reason))?)
        }
    };
    let intelligent_tool_result_trim = match table.get("intelligent_tool_result_trim") {
        None => None,
        Some(value) => {
            let raw = value.as_str().ok_or_else(|| {
                malformed(
                    "'intelligent_tool_result_trim' must be a string: \"on\" or \"off\"".to_string(),
                )
            })?;
            Some(IntelligentToolResultTrim::parse(raw).map_err(|reason| malformed(reason))?)
        }
    };
    let intelligent_tool_result_trim_threshold_bytes =
        match table.get("intelligent_tool_result_trim_threshold_bytes") {
            None => None,
            Some(value) => {
                let number = value.as_integer().ok_or_else(|| {
                    malformed(
                        "'intelligent_tool_result_trim_threshold_bytes' must be a positive integer"
                            .to_string(),
                    )
                })?;
                if number <= 0 {
                    return Err(malformed(format!(
                        "'intelligent_tool_result_trim_threshold_bytes' must be a positive integer greater than 0 (got {number})"
                    )));
                }
                let number = usize::try_from(number).map_err(|_| {
                    malformed(
                        "'intelligent_tool_result_trim_threshold_bytes' is outside the supported integer range"
                            .to_string(),
                    )
                })?;
                Some(number)
            }
        };
    let comma_list_field = |key: &str| -> Result<Option<String>, ProfileError> {
        let Some(value) = table.get(key) else {
            return Ok(None);
        };
        let raw = value.as_str().ok_or_else(|| {
            malformed(format!("'{key}' must be a string (comma-separated list)"))
        })?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(Some(String::new()));
        }
        Ok(Some(trimmed.to_string()))
    };
    let intelligent_tool_result_trim_bypass_extensions =
        match comma_list_field("intelligent_tool_result_trim_bypass_extensions")? {
            None => None,
            Some(raw) if raw.is_empty() => Some(Vec::new()),
            Some(raw) => {
                let mut entries = Vec::new();
                for part in raw.split(',') {
                    let entry = part.trim();
                    if entry.is_empty() {
                        return Err(malformed(
                            "'intelligent_tool_result_trim_bypass_extensions' contains an empty entry"
                                .to_string(),
                        ));
                    }
                    if !entry.starts_with('.') {
                        return Err(malformed(format!(
                            "'intelligent_tool_result_trim_bypass_extensions' entry '{entry}' must start with '.'"
                        )));
                    }
                    if entry.contains('/') || entry.contains('\\') {
                        return Err(malformed(format!(
                            "'intelligent_tool_result_trim_bypass_extensions' entry '{entry}' must not contain a path separator"
                        )));
                    }
                    entries.push(entry.to_string());
                }
                Some(entries)
            }
        };
    let intelligent_tool_result_trim_bypass_paths =
        match comma_list_field("intelligent_tool_result_trim_bypass_paths")? {
            None => None,
            Some(raw) if raw.is_empty() => Some(Vec::new()),
            Some(raw) => {
                let mut entries = Vec::new();
                for part in raw.split(',') {
                    let entry = part.trim();
                    if entry.is_empty() {
                        return Err(malformed(
                            "'intelligent_tool_result_trim_bypass_paths' contains an empty entry"
                                .to_string(),
                        ));
                    }
                    let normalized = entry.replace('\\', "/");
                    let bytes = normalized.as_bytes();
                    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                        return Err(malformed(format!(
                            "'intelligent_tool_result_trim_bypass_paths' entry '{entry}' must be relative (no drive letter)"
                        )));
                    }
                    if normalized.starts_with('/') {
                        return Err(malformed(format!(
                            "'intelligent_tool_result_trim_bypass_paths' entry '{entry}' must be relative (no leading '/' or '\\')"
                        )));
                    }
                    let mut stripped = normalized.as_str();
                    while let Some(rest) = stripped.strip_prefix("./") {
                        stripped = rest;
                    }
                    if stripped.is_empty() {
                        return Err(malformed(format!(
                            "'intelligent_tool_result_trim_bypass_paths' entry '{entry}' must name a file"
                        )));
                    }
                    if stripped.split('/').any(|component| component == "..") {
                        return Err(malformed(format!(
                            "'intelligent_tool_result_trim_bypass_paths' entry '{entry}' must not contain a '..' component"
                        )));
                    }
                    entries.push(stripped.to_string());
                }
                Some(entries)
            }
        };
    let effective_trigger =
        collapse_trigger_percent.unwrap_or(DEFAULT_COLLAPSE_TRIGGER_PERCENT);
    let effective_target =
        collapse_target_percent.unwrap_or(DEFAULT_COLLAPSE_TARGET_PERCENT);
    if effective_target >= effective_trigger {
        return Err(malformed(format!(
            "'collapse_target_percent' ({effective_target}) must be less than 'collapse_trigger_percent' ({effective_trigger})"
        )));
    }
    Ok(Profile {
        name: name.to_string(),
        provider,
        model,
        system_prompt_extra: string_field("system_prompt_extra")?,
        context_policy,
        max_inline_output_bytes,
        max_inline_output_lines,
        max_parallel_shell_calls,
        checkpoint_activation_percent,
        checkpoint_interval_rounds,
        collapse_trigger_percent,
        collapse_target_percent,
        collapse_protect_recent_segments,
        reasoning_lines,
        reasoning_keep,
        turn_summary,
        session_active_time,
        session_active_time_rounds,
        wall_clock_timestamp,
        wall_clock_timestamp_rounds,
        shell_timeout_seconds,
        turn_timeout_s,
        shell_env_allow,
        recording,
        schedule_tool,
        edit_tool,
        edit_diff,
        temperature,
        markdown,
        quiet,
        agents_md,
        textual_tool_calls,
        context_management,
        intelligent_tool_result_trim,
        intelligent_tool_result_trim_threshold_bytes,
        intelligent_tool_result_trim_bypass_extensions,
        intelligent_tool_result_trim_bypass_paths,
        capabilities,
        shell_explicit,
    })
}

/// Load a profile by name from `dir`. Every profile is an
/// ordinary file under `profiles/`; the default name is
/// auto-selected when no profile is specified and resolves as
/// an empty profile before its first write or migration.
pub fn load_profile(dir: &Path, name: &str) -> Result<Profile, ProfileError> {
    migrate_legacy_default_profile(dir)?;
    load_profile_raw(dir, name)
}

/// The raw file loader used after migration (and by migration
/// itself), with no legacy `ai.toml`/state fallback.
fn load_profile_raw(dir: &Path, name: &str) -> Result<Profile, ProfileError> {
    validate_profile_name(name)?;
    let path = profile_path(dir, name);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => {
            let path = resolve_profile_path(dir, name)?;
            let text = std::fs::read_to_string(&path)
                .map_err(|e| ProfileError::Io(format!("profile '{name}': {e}")))?;
            parse_profile(name, &text)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && name == DEFAULT_PROFILE => {
            Ok(Profile::builtin_default())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(ProfileError::NotFound {
            name: name.to_string(),
            path,
        }),
        Err(e) => Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    }
}

fn valid_provider_name(value: Option<&toml::Value>) -> Option<String> {
    value
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// One-time, non-destructive migration of legacy profile fields
/// from `ai.toml` (and the legacy default-profile state pick)
/// into `profiles/default.toml`. Existing explicit profile fields
/// win and are never overwritten; a conflicting legacy key is
/// left in `ai.toml` rather than silently discarded. Legacy keys
/// are removed only after the profile write succeeds and only
/// when their value is represented in the profile. A durable
/// marker beside `ai.toml`/`state.toml` is written after the
/// migration completes so deleting, recreating or clearing the
/// default profile can never resurrect legacy values on a later
/// load. Once marked, this is a no-op.
fn migrate_legacy_default_profile(dir: &Path) -> Result<(), ProfileError> {
    let Some(root) = dir.parent() else {
        return Ok(());
    };
    let marker = root.join(PROFILE_MIGRATION_MARKER);
    if std::fs::symlink_metadata(&marker).is_ok() {
        return Ok(());
    }
    let ai_path = root.join("ai.toml");
    let state_path = root.join("state.toml");
    // Nothing in this configuration root can carry legacy profile state
    // (and the root may not even exist): stay side-effect free.
    if std::fs::symlink_metadata(&ai_path).is_err()
        && std::fs::symlink_metadata(&state_path).is_err()
        && std::fs::symlink_metadata(dir).is_err()
    {
        return Ok(());
    }
    let default_path = profile_path(dir, DEFAULT_PROFILE);

    let existing = match std::fs::symlink_metadata(&default_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Ok(());
            }
            let text = std::fs::read_to_string(&default_path)
                .map_err(|e| ProfileError::Io(format!("profile 'default': {e}")))?;
            match parse_profile(DEFAULT_PROFILE, &text) {
                Ok(profile) => profile,
                // A malformed existing profile is surfaced by the
                // loader; never migrate over it or strip its source.
                Err(_) => return Ok(()),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Profile::builtin_default(),
        Err(e) => return Err(ProfileError::Io(format!("profile 'default': {e}"))),
    };

    let mut ai_provider: Option<String> = None;
    let mut ai_model: Option<String> = None;
    let mut ai_prompt: Option<String> = None;
    let mut ai_policy: Option<ContextPolicy> = None;
    let mut flat_provider = false;
    let mut parsed_ai = false;
    if let Ok(text) = std::fs::read_to_string(&ai_path) {
        if let Ok(toml::Value::Table(table)) = toml::from_str::<toml::Value>(&text) {
            parsed_ai = true;
            let has_providers = table.get("providers").is_some();
            flat_provider = ["base_url", "api_key_env", "auth", "credential"]
                .iter()
                .any(|key| table.contains_key(*key))
                || (table.contains_key("model") && !has_providers);
            ai_provider = valid_provider_name(table.get("provider"));
            if !flat_provider {
                ai_model = table
                    .get("model")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            if let Some(text) = table
                .get("system_prompt_extra")
                .and_then(|v| v.as_str())
            {
                ai_prompt = Some(text.to_string());
            }
            if let Some(raw) = table
                .get("context_policy")
                .and_then(|v| v.as_str())
                .map(str::trim)
            {
                ai_policy = match raw {
                    "view" => Some(ContextPolicy::View),
                    "folded" => Some(ContextPolicy::Folded),
                    "full" => Some(ContextPolicy::Full),
                    _ => None,
                };
            }
        }
    }

    let mut state_provider: Option<String> = None;
    let mut state_models: Vec<(String, String)> = Vec::new();
    if let Ok(text) = std::fs::read_to_string(&state_path) {
        if let Ok(toml::Value::Table(table)) = toml::from_str::<toml::Value>(&text) {
            state_provider = valid_provider_name(table.get("ai_provider"));
            if let Some(models) = table.get("ai_models").and_then(|v| v.as_table()) {
                for (provider, value) in models {
                    if let Some(model) = value
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        state_models.push((provider.clone(), model.to_string()));
                    }
                }
            }
        }
    }

    let mut changes = ProfileChanges::default();

    let mut final_provider = existing.provider.clone();
    if final_provider.is_none() {
        if let Some(provider) = state_provider.clone().or_else(|| ai_provider.clone()) {
            final_provider = Some(provider.clone());
            changes.provider = Some(Some(provider));
        }
    }

    let mut final_model = existing.model.clone();
    if final_model.is_none() {
        if let Some(provider) = final_provider.as_deref() {
            let state_model = if state_provider
                .as_deref()
                .map_or(true, |picked| picked == provider)
            {
                state_models
                    .iter()
                    .find(|(name, _)| name == provider)
                    .map(|(_, model)| model.clone())
            } else {
                None
            };
            if let Some(model) = state_model.or_else(|| ai_model.clone()) {
                final_model = Some(model.clone());
                changes.model = Some(Some(model));
            }
        }
    }

    let mut final_prompt = existing.system_prompt_extra.clone();
    if final_prompt.is_none() {
        if let Some(prompt) = ai_prompt.clone() {
            final_prompt = Some(prompt.clone());
            changes.system_prompt_extra = Some(Some(prompt));
        }
    }

    let mut final_policy = existing.context_policy;
    if final_policy.is_none() {
        if let Some(policy) = ai_policy {
            final_policy = Some(policy);
            changes.context_policy = Some(Some(policy));
        }
    }

    let mut remove_keys: Vec<&str> = Vec::new();
    if parsed_ai {
        if let Some(legacy) = &ai_provider {
            if final_provider.as_deref() == Some(legacy.as_str()) {
                remove_keys.push("provider");
            }
        }
        if !flat_provider {
            if let Some(legacy) = &ai_model {
                if final_model.as_deref() == Some(legacy.as_str()) {
                    remove_keys.push("model");
                }
            }
        }
        if let Some(legacy) = &ai_prompt {
            if final_prompt.as_deref() == Some(legacy.as_str()) {
                remove_keys.push("system_prompt_extra");
            }
        }
        if let Some(legacy) = ai_policy {
            if final_policy == Some(legacy) {
                remove_keys.push("context_policy");
            }
        }
    }

    if changes != ProfileChanges::default() {
        apply_profile_changes(dir, DEFAULT_PROFILE, &changes, true)?;
    }
    if !remove_keys.is_empty() {
        remove_legacy_ai_profile_keys(&ai_path, &remove_keys)?;
    }
    if std::fs::symlink_metadata(&marker).is_err() {
        std::fs::create_dir_all(root).map_err(|e| {
            ProfileError::Io(format!(
                "profile migration marker at {}: {e}",
                marker.display()
            ))
        })?;
        persist::create_new_file(&marker, b"v1\n").map_err(|e| {
            ProfileError::Io(format!(
                "profile migration marker at {}: {e}",
                marker.display()
            ))
        })?;
    }
    Ok(())
}

fn remove_legacy_ai_profile_keys(ai_path: &Path, keys: &[&str]) -> Result<(), ProfileError> {
    let opts = TransactOpts::default();
    let result = persist::transact(
        ai_path,
        &opts,
        |current: Option<&str>| -> Result<Option<String>, ProfileError> {
            let Some(text) = current else {
                return Ok(None);
            };
            let mut edited = text.to_string();
            for key in keys {
                edited = edit_top_level_scalar(&edited, key, None);
            }
            if edited == text {
                return Ok(None);
            }
            toml::from_str::<toml::Value>(&edited).map_err(|e| {
                ProfileError::Io(format!("ai.toml at {}: {e}", ai_path.display()))
            })?;
            Ok(Some(edited))
        },
    );
    match result {
        Ok(_) => Ok(()),
        Err(persist::PersistError::Aborted(e)) => Err(e),
        Err(e) => Err(ProfileError::Io(format!(
            "ai.toml at {}: {e}",
            ai_path.display()
        ))),
    }
}

/// One entry from enumerating the profiles directory.
#[derive(Debug, Clone, PartialEq)]
pub enum ProfileEntry {
    Builtin,
    Valid(Profile),
    Malformed { name: String, reason: String },
}

impl ProfileEntry {
    pub fn name(&self) -> &str {
        match self {
            ProfileEntry::Builtin => DEFAULT_PROFILE,
            ProfileEntry::Valid(p) => &p.name,
            ProfileEntry::Malformed { name, .. } => name,
        }
    }
}

/// Enumerate profiles: `default` first (as the virtual empty
/// entry when no file exists yet, otherwise as its ordinary
/// file), then every other `*.toml` file in `dir`, sorted by
/// name. Files that cannot stand as profiles — malformed
/// contents, an invalid name, a symlink — are reported as
/// malformed entries, never silently omitted (D4, E1). A
/// missing directory enumerates as just the virtual default;
/// a symlinked directory is not followed and also enumerates
/// as just the default (its problem is reported by
/// [`profiles_dir_problem`]).
pub fn list_profiles(dir: &Path) -> Vec<ProfileEntry> {
    let _ = migrate_legacy_default_profile(dir);
    let has_default_file = std::fs::symlink_metadata(profile_path(dir, DEFAULT_PROFILE))
        .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink());
    let mut out = Vec::new();
    if !has_default_file {
        out.push(ProfileEntry::Builtin);
    }
    if guard_profiles_dir(dir).is_err() {
        return out;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("toml") {
                return None;
            }
            path.file_stem().and_then(|x| x.to_str()).map(str::to_string)
        })
        .collect();
    names.sort();
    names.dedup();
    for name in names {
        if let Err(e) = validate_profile_name(&name) {
            out.push(ProfileEntry::Malformed {
                name,
                reason: e.to_string(),
            });
            continue;
        }
        match load_profile_raw(dir, &name) {
            Ok(p) => out.push(ProfileEntry::Valid(p)),
            Err(ProfileError::Malformed { reason, .. }) => {
                out.push(ProfileEntry::Malformed { name, reason })
            }
            Err(e) => out.push(ProfileEntry::Malformed {
                name,
                reason: e.to_string(),
            }),
        }
    }
    out
}

/// Render a profile canonically (creation and capture).
/// Fields are written in schema order; `None` fields
/// are omitted except where a caller renders a capture
/// (see [`render_capture`]).
pub fn render_profile(profile: &Profile, header_note: Option<&str>) -> String {
    let mut text = String::new();
    text.push_str(&format!("# gev profile \"{}\".\n", profile.name));
    text.push_str(
        "# Behavioral settings for this profile only: provider/model selection,\n\
         # the user system-prompt layer and the context policy. Provider\n\
         # definitions and credentials are shared and live elsewhere — a\n\
         # profile never holds a key. An omitted field does NOT fall back to\n\
         # ai.toml or remembered selections: it takes this profile's own\n\
         # default (first defined provider, that provider's own model, an\n\
         # empty prompt, the \"view\" context policy).\n",
    );
    if let Some(note) = header_note {
        for line in note.lines() {
            text.push_str(&format!("# {line}\n"));
        }
    }
    text.push('\n');
    text.push_str(&render_fields(profile, false));
    text
}

/// Render a captured profile (C1.2): every field is
/// written explicitly at its captured value, so the
/// snapshot cannot drift with its source.
pub fn render_capture(profile: &Profile, header_note: Option<&str>) -> String {
    let mut text = String::new();
    text.push_str(&format!("# gev profile \"{}\" — captured effective configuration.\n", profile.name));
    text.push_str(
        "# Every field is written explicitly: this file is a frozen snapshot\n\
         # and does not track later changes to ai.toml, remembered selections\n\
         # or any other profile.\n",
    );
    if let Some(note) = header_note {
        for line in note.lines() {
            text.push_str(&format!("# {line}\n"));
        }
    }
    text.push('\n');
    text.push_str(&render_fields(profile, true));
    text
}

fn render_fields(profile: &Profile, explicit: bool) -> String {
    let mut text = String::new();
    let basic = crate::statefile::basic_string;
    if explicit || profile.provider.is_some() {
        text.push_str(&format!(
            "provider = {}\n",
            basic(profile.provider.as_deref().unwrap_or_default())
        ));
    }
    if explicit || profile.model.is_some() {
        text.push_str(&format!(
            "model = {}\n",
            basic(profile.model.as_deref().unwrap_or_default())
        ));
    }
    if explicit || profile.system_prompt_extra.is_some() {
        text.push_str(&format!(
            "system_prompt_extra = {}\n",
            basic(profile.system_prompt_extra.as_deref().unwrap_or_default())
        ));
    }
    if explicit || profile.context_policy.is_some() {
        text.push_str(&format!(
            "context_policy = {}\n",
            basic(
                profile
                    .context_policy
                    .unwrap_or_default()
                    .as_str()
            )
        ));
    }
    if explicit || profile.max_inline_output_bytes.is_some() {
        text.push_str(&format!(
            "max_inline_output_bytes = {}\n",
            profile
                .max_inline_output_bytes
                .unwrap_or(DEFAULT_MAX_INLINE_OUTPUT_BYTES)
        ));
    }
    if explicit || profile.max_inline_output_lines.is_some() {
        text.push_str(&format!(
            "max_inline_output_lines = {}\n",
            profile
                .max_inline_output_lines
                .unwrap_or(DEFAULT_MAX_INLINE_OUTPUT_LINES)
        ));
    }
    if explicit || profile.max_parallel_shell_calls.is_some() {
        text.push_str(&format!(
            "max_parallel_shell_calls = {}\n",
            profile
                .max_parallel_shell_calls
                .unwrap_or(DEFAULT_MAX_PARALLEL_SHELL_CALLS)
        ));
    }
    if explicit || profile.checkpoint_activation_percent.is_some() {
        text.push_str(&format!(
            "checkpoint_activation_percent = {}\n",
            profile
                .checkpoint_activation_percent
                .unwrap_or(DEFAULT_CHECKPOINT_ACTIVATION_PERCENT)
        ));
    }
    if explicit || profile.checkpoint_interval_rounds.is_some() {
        text.push_str(&format!(
            "checkpoint_interval_rounds = {}\n",
            profile
                .checkpoint_interval_rounds
                .unwrap_or(DEFAULT_CHECKPOINT_INTERVAL_ROUNDS)
        ));
    }
    if explicit || profile.collapse_trigger_percent.is_some() {
        text.push_str(&format!(
            "collapse_trigger_percent = {}\n",
            profile
                .collapse_trigger_percent
                .unwrap_or(DEFAULT_COLLAPSE_TRIGGER_PERCENT)
        ));
    }
    if explicit || profile.collapse_target_percent.is_some() {
        text.push_str(&format!(
            "collapse_target_percent = {}\n",
            profile
                .collapse_target_percent
                .unwrap_or(DEFAULT_COLLAPSE_TARGET_PERCENT)
        ));
    }
    if explicit || profile.collapse_protect_recent_segments.is_some() {
        text.push_str(&format!(
            "collapse_protect_recent_segments = {}\n",
            profile
                .collapse_protect_recent_segments
                .unwrap_or(DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS)
        ));
    }
    if explicit || profile.reasoning_lines.is_some() {
        text.push_str(&format!(
            "reasoning_lines = {}\n",
            profile.reasoning_lines.unwrap_or(DEFAULT_REASONING_LINES)
        ));
    }
    if explicit || profile.reasoning_keep.is_some() {
        text.push_str(&format!(
            "reasoning_keep = \"{}\"\n",
            if profile.reasoning_keep.unwrap_or(DEFAULT_REASONING_KEEP) {
                "on"
            } else {
                "off"
            }
        ));
    }
    if explicit || profile.turn_summary.is_some() {
        text.push_str(&format!(
            "turn_summary = \"{}\"\n",
            if profile.turn_summary.unwrap_or(DEFAULT_TURN_SUMMARY) {
                "on"
            } else {
                "off"
            }
        ));
    }
    if explicit || profile.session_active_time.is_some() {
        text.push_str(&format!(
            "session_active_time = \"{}\"\n",
            if profile
                .session_active_time
                .unwrap_or(DEFAULT_SESSION_ACTIVE_TIME)
            {
                "on"
            } else {
                "off"
            }
        ));
    }
    if explicit || profile.session_active_time_rounds.is_some() {
        text.push_str(&format!(
            "session_active_time_rounds = {}\n",
            profile
                .session_active_time_rounds
                .unwrap_or(DEFAULT_SESSION_ACTIVE_TIME_ROUNDS)
        ));
    }
    if explicit || profile.wall_clock_timestamp.is_some() {
        text.push_str(&format!(
            "wall_clock_timestamp = \"{}\"\n",
            if profile
                .wall_clock_timestamp
                .unwrap_or(DEFAULT_WALL_CLOCK_TIMESTAMP)
            {
                "on"
            } else {
                "off"
            }
        ));
    }
    if explicit || profile.wall_clock_timestamp_rounds.is_some() {
        text.push_str(&format!(
            "wall_clock_timestamp_rounds = {}\n",
            profile
                .wall_clock_timestamp_rounds
                .unwrap_or(DEFAULT_WALL_CLOCK_TIMESTAMP_ROUNDS)
        ));
    }
    if explicit || profile.shell_timeout_seconds.is_some() {
        text.push_str(&format!(
            "shell_timeout_seconds = {}\n",
            profile
                .shell_timeout_seconds
                .unwrap_or(DEFAULT_SHELL_TIMEOUT_SECONDS)
        ));
    }
    if explicit || profile.turn_timeout_s.is_some() {
        text.push_str(&format!(
            "turn_timeout_s = {}\n",
            profile.turn_timeout_s.unwrap_or(DEFAULT_TURN_TIMEOUT_S)
        ));
    }
    if explicit || profile.recording.is_some() {
        text.push_str(&format!(
            "recording = \"{}\"\n",
            if profile.recording.unwrap_or(DEFAULT_RECORDING) {
                "on"
            } else {
                "off"
            }
        ));
    }
    if explicit || profile.schedule_tool.is_some() {
        text.push_str(&format!(
            "schedule_tool = {}\n",
            profile
                .schedule_tool
                .unwrap_or(crate::schedule::DEFAULT_SCHEDULE_TOOL)
        ));
    }
    if explicit || profile.edit_tool.is_some() {
        text.push_str(&format!(
            "edit_tool = {}\n",
            profile.edit_tool.unwrap_or(true)
        ));
    }
    if explicit || profile.edit_diff.is_some() {
        text.push_str(&format!(
            "edit_diff = \"{}\"\n",
            profile.edit_diff.unwrap_or(DEFAULT_EDIT_DIFF).as_str()
        ));
    }
    if profile.temperature.is_some() {
        text.push_str(&format!(
            "temperature = {}\n",
            profile.temperature.unwrap()
        ));
    }
    if explicit || profile.markdown.is_some() {
        text.push_str(&format!(
            "markdown = \"{}\"\n",
            if profile.markdown.unwrap_or(DEFAULT_MARKDOWN) {
                "on"
            } else {
                "off"
            }
        ));
    }
    if explicit || profile.quiet.is_some() {
        text.push_str(&format!(
            "quiet = \"{}\"\n",
            if profile.quiet.unwrap_or(DEFAULT_QUIET) {
                "on"
            } else {
                "off"
            }
        ));
    }
    if explicit || profile.agents_md.is_some() {
        text.push_str(&format!(
            "agents_md = \"{}\"\n",
            if profile.agents_md.unwrap_or(DEFAULT_AGENTS_MD) {
                "on"
            } else {
                "off"
            }
        ));
    }
    if explicit || profile.textual_tool_calls.is_some() {
        text.push_str(&format!(
            "textual_tool_calls = {}\n",
            basic(if profile.textual_tool_calls.unwrap_or(false) {
                "execute"
            } else {
                "off"
            })
        ));
    }
    if explicit || profile.context_management.is_some() {
        text.push_str(&format!(
            "context_management = {}\n",
            basic(
                profile
                    .context_management
                    .unwrap_or(DEFAULT_CONTEXT_MANAGEMENT)
                    .as_str()
            )
        ));
    }
    if explicit || profile.intelligent_tool_result_trim.is_some() {
        text.push_str(&format!(
            "intelligent_tool_result_trim = {}\n",
            basic(
                profile
                    .intelligent_tool_result_trim
                    .unwrap_or(DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM)
                    .as_str()
            )
        ));
    }
    if explicit || profile.intelligent_tool_result_trim_threshold_bytes.is_some() {
        text.push_str(&format!(
            "intelligent_tool_result_trim_threshold_bytes = {}\n",
            profile
                .intelligent_tool_result_trim_threshold_bytes
                .unwrap_or(DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES)
        ));
    }
    if explicit || profile.intelligent_tool_result_trim_bypass_extensions.is_some() {
        let extensions = profile
            .intelligent_tool_result_trim_bypass_extensions
            .as_deref()
            .unwrap_or(&[])
            .join(",");
        text.push_str(&format!(
            "intelligent_tool_result_trim_bypass_extensions = {}\n",
            basic(&extensions)
        ));
    }
    if explicit || profile.intelligent_tool_result_trim_bypass_paths.is_some() {
        let paths = profile
            .intelligent_tool_result_trim_bypass_paths
            .as_deref()
            .unwrap_or(&[])
            .join(",");
        text.push_str(&format!(
            "intelligent_tool_result_trim_bypass_paths = {}\n",
            basic(&paths)
        ));
    }
    if explicit || profile.shell_env_allow.is_some() {
        let allow = profile
            .shell_env_allow
            .as_deref()
            .unwrap_or(&[])
            .join(",");
        text.push_str(&format!("shell_env_allow = {}\n", basic(&allow)));
    }
    // The capabilities section: a capture writes `shell`
    // explicitly at its resolved value; a plain render writes it
    // whenever the profile set it explicitly — an explicit
    // `shell = false` is a standing opt-out and must survive a
    // rewrite. New writes never emit the retired `need` key.
    let shell_explicit = explicit || profile.shell_explicit;
    if shell_explicit {
        text.push_str("\n[capabilities]\n");
        text.push_str(&format!("shell = {}\n", profile.capabilities.shell));
    }
    text
}

/// The header comment shared by the generated template and a
/// materialised default profile file.
fn profile_template_header(name: &str) -> String {
    format!(
        "# gev profile \"{name}\".\n\
         # Behavioral settings for this profile only. An omitted field does\n\
         # NOT fall back to ai.toml or remembered selections: it takes this\n\
         # profile's own default (first defined provider, that provider's\n\
         # own model, an empty prompt, the \"view\" context policy). A model\n\
         # requires an explicit provider in the same file. Credentials and\n\
         # endpoints never belong in a profile.\n"
    )
}

/// The commented template a plain `create` writes: all
/// fields present but commented out, so a hand-authored
/// profile starts from the schema's own documentation.
/// Generated from the shared settings registry, so the template cannot
/// drift from the schema; global settings are not profile fields.
pub fn profile_template(name: &str) -> String {
    let mut out = profile_template_header(name);
    out.push('\n');
    for def in crate::settings::registry()
        .iter()
        .filter(|def| def.scope == crate::settings::Scope::Profile)
    {
        if def.key == "capabilities.shell" {
            continue;
        }
        out.push_str(&format!(
            "# {} = {}\n",
            def.key,
            def.template_literal()
        ));
    }
    out.push_str("\n# [capabilities]\n# shell = false\n");
    out
}

/// Create a profile file with the given contents.
/// Never overwrites (the `create_new_file` discipline).
pub fn create_profile_file(dir: &Path, name: &str, contents: &str) -> Result<PathBuf, ProfileError> {
    validate_profile_name(name)?;
    // Validate before writing: a created profile is
    // never born malformed.
    parse_profile(name, contents)?;
    // The directory guard runs BEFORE any creation:
    // `create_dir_all` on a symlinked directory
    // would silently write through the link.
    guard_profiles_dir(dir)?;
    std::fs::create_dir_all(dir)
        .map_err(|e| ProfileError::Io(format!("profiles directory: {e}")))?;
    guard_profiles_dir(dir)?;
    let path = profile_path(dir, name);
    match persist::create_new_file(&path, contents.as_bytes()) {
        Ok(true) => Ok(path),
        Ok(false) => Err(ProfileError::AlreadyExists {
            name: name.to_string(),
        }),
        Err(e) => Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    }
}

/// Remove a profile file. Removing a missing profile is
/// `NotFound`; removing `default` simply leaves the virtual
/// empty default profile. Assignments or sessions naming the
/// removed profile are NOT rewritten — they refuse at
/// resolution (D4).
///
/// The removal runs under the profile's persistence
/// lock, so a cooperating process's concurrent update
/// cannot resurrect the file mid-removal. A symlinked
/// entry is unlinked itself — the one operation
/// permitted on it — and its target is never touched;
/// a symlinked profiles *directory* still refuses.
pub fn remove_profile(dir: &Path, name: &str) -> Result<(), ProfileError> {
    validate_profile_name(name)?;
    guard_profiles_dir(dir)?;
    let path = profile_path(dir, name);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ProfileError::NotFound {
                name: name.to_string(),
                path,
            })
        }
        Err(e) => return Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    };
    let _guard = persist::acquire_lock_guard(&path, TransactOpts::default().deadline)
        .map_err(|e| ProfileError::Io(format!("profile '{name}': {e}")))?;
    // Re-check under the lock: what is removed is what
    // stands now, not what stood before it.
    match std::fs::symlink_metadata(&path) {
        Ok(now) => {
            if now.file_type() != meta.file_type() {
                return Err(ProfileError::Io(format!(
                    "profile '{name}' changed while it was being removed; nothing was removed"
                )));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ProfileError::NotFound {
                name: name.to_string(),
                path,
            })
        }
        Err(e) => return Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    }
    std::fs::remove_file(&path)
        .map_err(|e| ProfileError::Io(format!("profile '{name}': {e}")))
}

/// Field-level changes to a profile file. `None` means
/// "leave the field"; `Some(None)` clears it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProfileChanges {
    pub provider: Option<Option<String>>,
    pub model: Option<Option<String>>,
    pub system_prompt_extra: Option<Option<String>>,
    pub context_policy: Option<Option<ContextPolicy>>,
    /// `Some(Some(n))` sets the inline output byte bound;
    /// `Some(None)` clears it back to the intrinsic default.
    pub max_inline_output_bytes: Option<Option<usize>>,
    /// `Some(Some(n))` sets the inline output line bound;
    /// `Some(None)` clears it back to the intrinsic default.
    pub max_inline_output_lines: Option<Option<usize>>,
    /// `Some(Some(n))` sets the per-batch concurrency limit;
    /// `Some(None)` clears it back to the intrinsic default.
    pub max_parallel_shell_calls: Option<Option<usize>>,
    pub checkpoint_activation_percent: Option<Option<u64>>,
    pub checkpoint_interval_rounds: Option<Option<u64>>,
    pub collapse_trigger_percent: Option<Option<u64>>,
    pub collapse_target_percent: Option<Option<u64>>,
    /// `Some(Some(n))` sets the tail protection count; `Some(None)` clears
    /// it back to the intrinsic default of 1.
    pub collapse_protect_recent_segments: Option<Option<u64>>,
    /// `Some(Some(n))` sets live reasoning lines (0..=11, 11 uncapped);
    /// `Some(None)` clears it back to the intrinsic default of 0.
    pub reasoning_lines: Option<Option<u64>>,
    /// `Some(Some(b))` keeps completed reasoning in scrollback;
    /// `Some(None)` clears it back to off.
    pub reasoning_keep: Option<Option<bool>>,
    /// `Some(Some(b))` shows/hides the turn summary block;
    /// `Some(None)` clears it back to on.
    pub turn_summary: Option<Option<bool>>,
    /// `Some(Some(b))` reports the session active time in the round status;
    /// `Some(None)` clears it back to off.
    pub session_active_time: Option<Option<bool>>,
    /// `Some(Some(n))` sets the active-time interval in rounds;
    /// `Some(None)` clears it back to 1.
    pub session_active_time_rounds: Option<Option<u64>>,
    /// `Some(Some(b))` reports the wall-clock timestamp in the round status;
    /// `Some(None)` clears it back to off.
    pub wall_clock_timestamp: Option<Option<bool>>,
    /// `Some(Some(n))` sets the wall-clock interval in rounds;
    /// `Some(None)` clears it back to 1.
    pub wall_clock_timestamp_rounds: Option<Option<u64>>,
    /// `Some(Some(n))` sets shell timeout seconds (1..=86400);
    /// `Some(None)` clears it back to 300.
    pub shell_timeout_seconds: Option<Option<u64>>,
    /// `Some(Some(n))` sets non-execution turn timeout seconds;
    /// `Some(None)` clears it back to 0 (no cap).
    pub turn_timeout_s: Option<Option<u64>>,
    /// `Some(Some(entries))` sets exact shell-environment allowlist names;
    /// `Some(None)` clears the list back to empty.
    pub shell_env_allow: Option<Option<Vec<String>>>,
    /// `Some(Some(b))` sets recording on/off; `Some(None)` clears to on.
    pub recording: Option<Option<bool>>,
    pub schedule_tool: Option<Option<bool>>,
    /// Set or reset the native exact editing switch.
    pub edit_tool: Option<Option<bool>>,
    /// Set or reset the direct-edit inline diff display mode.
    pub edit_diff: Option<Option<EditDiff>>,
    /// `Some(Some(n))` sets sampling temperature (0..=2);
    /// `Some(None)` clears it (the request omits temperature).
    pub temperature: Option<Option<f64>>,
    /// `Some(Some(b))` sets markdown default on/off; `Some(None)` clears to on.
    pub markdown: Option<Option<bool>>,
    /// `Some(Some(b))` sets quiet default on/off; `Some(None)` clears to off.
    pub quiet: Option<Option<bool>>,
    /// `Some(Some(b))` sets AGENTS.md loading on/off; `Some(None)` clears to on.
    pub agents_md: Option<Option<bool>>,
    /// `Some(Some(true))` sets `textual_tool_calls = "execute"`;
    /// `Some(None)` clears it back to off.
    pub textual_tool_calls: Option<Option<bool>>,
    /// `Some(Some(mode))` sets the context-management mode; `Some(None)`
    /// clears it back to the intrinsic `"checkpoint"` default.
    pub context_management: Option<Option<ContextManagement>>,
    /// `Some(Some(mode))` sets the intelligent tool-result trim mode;
    /// `Some(None)` clears it back to the intrinsic `"on"` default.
    pub intelligent_tool_result_trim: Option<Option<IntelligentToolResultTrim>>,
    /// `Some(Some(bytes))` sets the trim threshold; `Some(None)` clears it
    /// back to the intrinsic 8,192-byte default.
    pub intelligent_tool_result_trim_threshold_bytes: Option<Option<usize>>,
    /// `Some(Some(entries))` sets the bypass extension list; `Some(None)`
    /// clears it back to the intrinsic empty default.
    pub intelligent_tool_result_trim_bypass_extensions: Option<Option<Vec<String>>>,
    /// `Some(Some(entries))` sets the bypass path list; `Some(None)`
    /// clears it back to the intrinsic empty default.
    pub intelligent_tool_result_trim_bypass_paths: Option<Option<Vec<String>>>,
    /// The `[capabilities] shell` setting (SE1):
    /// `Some(Some(b))` sets it, `Some(None)` clears
    /// it (back to the intrinsic default, disabled).
    pub shell: Option<Option<bool>>,
}

/// Apply field changes to a profile file through the
/// locked atomic transaction machinery, with
/// span-scoped edits that preserve every other byte —
/// comments included. The result is re-validated
/// inside the transaction: a change that would make
/// the profile malformed (e.g. clearing the provider
/// while a model stands, C1.1) refuses and writes
/// nothing.
pub fn update_profile(
    dir: &Path,
    name: &str,
    changes: &ProfileChanges,
) -> Result<Profile, ProfileError> {
    apply_profile_changes(dir, name, changes, name == DEFAULT_PROFILE)
}

/// Shared locked profile edit path. Named profiles must already
/// exist unless `create_if_absent`; the default profile may
/// materialise its file from the template header on first write.
fn checked_profile_write_path(dir: &Path, name: &str) -> Result<PathBuf, ProfileError> {
    validate_profile_name(name)?;
    guard_profiles_dir(dir)?;
    let path = profile_path(dir, name);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(ProfileError::Symlink {
                name: name.to_string(),
                path,
            })
        }
        Ok(meta) if !meta.is_file() => Err(ProfileError::Io(format!(
            "profile '{name}' at {} is not a regular file",
            path.display()
        ))),
        Ok(_) => Ok(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(path),
        Err(e) => Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    }
}

fn apply_profile_changes(
    dir: &Path,
    name: &str,
    changes: &ProfileChanges,
    create_if_absent: bool,
) -> Result<Profile, ProfileError> {
    let path = checked_profile_write_path(dir, name)?;
    let changes = changes.clone();
    let name_owned = name.to_string();
    let outcome = persist::transact(
        &path,
        &TransactOpts::default(),
        |current: Option<&str>| -> Result<Option<String>, ProfileError> {
            let (base, existed) = match current {
                Some(text) => {
                    parse_profile(&name_owned, text)?;
                    (text.to_string(), true)
                }
                None => {
                    if !create_if_absent {
                        if name_owned == DEFAULT_PROFILE {
                            return Ok(None);
                        }
                        return Err(ProfileError::NotFound {
                            name: name_owned.clone(),
                            path: path.clone(),
                        });
                    }
                    (profile_template_header(&name_owned), false)
                }
            };
            let edited = edit_profile_text(&base, &changes);
            parse_profile(&name_owned, &edited)?;
            if existed && edited == base {
                Ok(None)
            } else if !existed && !create_if_absent {
                Ok(None)
            } else {
                Ok(Some(edited))
            }
        },
    );
    match outcome {
        Ok(_) => load_profile_raw(dir, name),
        Err(persist::PersistError::Aborted(e)) => Err(e),
        Err(e) => Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    }
}

/// Load a profile for runtime resolution: identical to [`load_profile`]
/// for every profile, including the one-time legacy migration.
pub fn load_profile_effective(dir: &Path, name: &str) -> Result<Profile, ProfileError> {
    load_profile(dir, name)
}

/// Load a profile for the settings core; every profile uses the
/// same loader, including the one-time legacy migration.
pub(crate) fn load_profile_for_settings(
    dir: &Path,
    name: &str,
) -> Result<Profile, ProfileError> {
    load_profile(dir, name)
}

/// Settings-core profile update: named profiles go through
/// [`update_profile`]; the built-in `default` is materialised on its
/// first write (template header plus the key) and edited in place
/// thereafter. With `create_if_absent == false`, an absent default file
/// is a no-op (reset of an unset key).
pub(crate) fn apply_profile_changes_for_settings(
    dir: &Path,
    name: &str,
    changes: &ProfileChanges,
    create_if_absent: bool,
) -> Result<Profile, ProfileError> {
    apply_profile_changes(dir, name, changes, create_if_absent)
}

/// Edit one top-level scalar in `ai.toml` text with the same
/// comment-preserving span discipline as profile scalar edits.
pub(crate) fn edit_top_level_scalar(
    text: &str,
    key: &str,
    rendered: Option<String>,
) -> String {
    let mut out = text.to_string();
    set_scalar_span(&mut out, key, rendered);
    out
}

/// The span edit underneath [`update_profile`]:
/// syntax-aware top-level scalar replacement over a
/// profile file. The scanner below tokenizes TOML
/// properly — every string form (basic, literal, and
/// both multiline forms, with escapes), quoted keys,
/// comments, and nested array/inline-table values —
/// so a field is identified by the grammar, never by
/// line shape: text inside a string value is never
/// mistaken for a field, and a field's value span
/// ends where the value ends (a trailing comment on
/// the line is outside the span and survives a
/// replacement). A profile file has no tables (the
/// schema forbids them); scanning stops at the first
/// table header, below which no top-level field can
/// stand. Everything outside the touched spans is
/// preserved byte-for-byte.
///
/// E2/N3 assessment (recorded in the C1 task file
/// §14.2): `toml_edit` was spiked as a replacement
/// and not adopted — its value assignment silently
/// drops trailing comments (measured), which are
/// exactly what this span editor exists to preserve;
/// the tokenizer's only content interpretation is
/// key decoding, now spec-complete.
pub fn edit_profile_text(text: &str, changes: &ProfileChanges) -> String {
    let mut out = text.to_string();
    let basic = crate::statefile::basic_string;
    let apply = |key: &str, change: &Option<Option<String>>, out: &mut String| {
        if let Some(value) = change {
            set_scalar_span(out, key, value.as_ref().map(|v| basic(v)));
        }
    };
    apply("provider", &changes.provider, &mut out);
    apply("model", &changes.model, &mut out);
    apply(
        "system_prompt_extra",
        &changes.system_prompt_extra,
        &mut out,
    );
    let policy_change = changes
        .context_policy
        .map(|v| v.map(|p| p.as_str().to_string()));
    apply("context_policy", &policy_change, &mut out);
    if let Some(limit) = &changes.max_inline_output_bytes {
        set_scalar_span(
            &mut out,
            "max_inline_output_bytes",
            limit.as_ref().map(|n| n.to_string()),
        );
    }
    if let Some(limit) = &changes.max_inline_output_lines {
        set_scalar_span(
            &mut out,
            "max_inline_output_lines",
            limit.as_ref().map(|n| n.to_string()),
        );
    }
    if let Some(limit) = &changes.max_parallel_shell_calls {
        set_scalar_span(
            &mut out,
            "max_parallel_shell_calls",
            limit.as_ref().map(|n| n.to_string()),
        );
    }
    for (key, change) in [
        ("checkpoint_activation_percent", &changes.checkpoint_activation_percent),
        ("checkpoint_interval_rounds", &changes.checkpoint_interval_rounds),
        ("collapse_trigger_percent", &changes.collapse_trigger_percent),
        ("collapse_target_percent", &changes.collapse_target_percent),
        (
            "collapse_protect_recent_segments",
            &changes.collapse_protect_recent_segments,
        ),
        ("reasoning_lines", &changes.reasoning_lines),
        (
            "session_active_time_rounds",
            &changes.session_active_time_rounds,
        ),
        (
            "wall_clock_timestamp_rounds",
            &changes.wall_clock_timestamp_rounds,
        ),
    ] {
        if let Some(value) = change {
            set_scalar_span(&mut out, key, value.as_ref().map(|n| n.to_string()));
        }
    }
    if let Some(timeout) = &changes.shell_timeout_seconds {
        set_scalar_span(
            &mut out,
            "shell_timeout_seconds",
            timeout.as_ref().map(|n| n.to_string()),
        );
    }
    if let Some(timeout) = &changes.turn_timeout_s {
        set_scalar_span(
            &mut out,
            "turn_timeout_s",
            timeout.as_ref().map(|n| n.to_string()),
        );
    }
    for (key, change) in [
        ("reasoning_keep", &changes.reasoning_keep),
        ("turn_summary", &changes.turn_summary),
        ("session_active_time", &changes.session_active_time),
        ("wall_clock_timestamp", &changes.wall_clock_timestamp),
        ("recording", &changes.recording),
        ("markdown", &changes.markdown),
        ("quiet", &changes.quiet),
        ("agents_md", &changes.agents_md),
    ] {
        if let Some(value) = change {
            set_scalar_span(
                &mut out,
                key,
                value.as_ref().map(|on| basic(if *on { "on" } else { "off" })),
            );
        }
    }
    if let Some(temperature) = &changes.temperature {
        set_scalar_span(
            &mut out,
            "temperature",
            temperature.as_ref().map(|n| n.to_string()),
        );
    }
    if let Some(schedule) = &changes.schedule_tool {
        set_scalar_span(&mut out, "schedule_tool", schedule.map(|on| on.to_string()));
    }
    if let Some(edit) = &changes.edit_tool {
        set_scalar_span(&mut out, "edit_tool", edit.map(|on| on.to_string()));
    }
    if let Some(mode) = &changes.edit_diff {
        set_scalar_span(
            &mut out,
            "edit_diff",
            mode.as_ref().map(|mode| basic(mode.as_str())),
        );
    }
    if let Some(execute) = &changes.textual_tool_calls {
        set_scalar_span(
            &mut out,
            "textual_tool_calls",
            execute
                .as_ref()
                .map(|execute| basic(if *execute { "execute" } else { "off" })),
        );
    }
    if let Some(mode) = &changes.context_management {
        set_scalar_span(
            &mut out,
            "context_management",
            mode.as_ref().map(|mode| basic(mode.as_str())),
        );
    }
    if let Some(mode) = &changes.intelligent_tool_result_trim {
        set_scalar_span(
            &mut out,
            "intelligent_tool_result_trim",
            mode.as_ref().map(|mode| basic(mode.as_str())),
        );
    }
    if let Some(threshold) = &changes.intelligent_tool_result_trim_threshold_bytes {
        set_scalar_span(
            &mut out,
            "intelligent_tool_result_trim_threshold_bytes",
            threshold.as_ref().map(|bytes| bytes.to_string()),
        );
    }
    if let Some(extensions) = &changes.intelligent_tool_result_trim_bypass_extensions {
        set_scalar_span(
            &mut out,
            "intelligent_tool_result_trim_bypass_extensions",
            extensions.as_ref().map(|entries| basic(&entries.join(","))),
        );
    }
    if let Some(paths) = &changes.intelligent_tool_result_trim_bypass_paths {
        set_scalar_span(
            &mut out,
            "intelligent_tool_result_trim_bypass_paths",
            paths.as_ref().map(|entries| basic(&entries.join(","))),
        );
    }
    if let Some(allow) = &changes.shell_env_allow {
        set_scalar_span(
            &mut out,
            "shell_env_allow",
            allow.as_ref().map(|entries| basic(&entries.join(","))),
        );
    }
    if let Some(shell) = &changes.shell {
        set_capability_span(&mut out, "shell", *shell);
    }
    // A profile write omits the retired `need` key: loading old
    // files ignores it, and editing one retires it safely on the
    // next write without touching any other field or comment.
    set_capability_span(&mut out, "need", None);
    out
}

/// Set (or, with `None`, clear) one capability key (`shell`, or
/// the retired `need` key when clearing it on a profile write)
/// inside the `[capabilities]` table of profile text.
/// The scalar span editor stops at the first table header by
/// design, so the capability lives behind its own section-aware
/// edit with the same preservation discipline: an existing value
/// span is replaced in place (key spelling, spacing and trailing
/// comment survive); a missing key is inserted at the end of the
/// existing section; with no section standing, a
/// `[capabilities]` section is appended. Headerless
/// representations (dotted keys and inline tables) are edited in
/// place. Clearing removes the key line (a trailing comment on it
/// survives as its own comment line, as with scalar clears), and a
/// section left holding nothing but comments/blank lines loses its
/// header too, so no dangling empty `[capabilities]` remains.
/// Everything else is preserved byte-for-byte.
fn set_capability_span(text: &mut String, key: &str, rendered: Option<bool>) {
    // Locate the section: its header line span and
    // the byte range of its body (up to the next
    // table header or EOF).
    let section = find_capabilities_section(text);
    // No header section stands: the capability may
    // still be written as a dotted key or an inline
    // table (§5 item 3) — representations the parser
    // accepts, so the edit must land THERE, never as
    // an appended duplicate section, and a clear must
    // not silently do nothing.
    if section.is_none() {
        let (alt, has_dotted) = scan_capabilities(text, Some(key));
        if let Some(alt) = alt {
            apply_capabilities_value_edit(text, alt, key, rendered);
            return;
        }
        if has_dotted {
            if let Some(value) = rendered {
                let value = if value { "true" } else { "false" };
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&format!("capabilities.{key} = {value}\n"));
            }
            return;
        }
    }
    match rendered {
        Some(value) => {
            let value = if value { "true" } else { "false" };
            match &section {
                Some(sec) => {
                    if let Some(span) = find_assignment_in(text, sec.body.clone(), key) {
                        text.replace_range(span.value_start..span.value_end, value);
                    } else {
                        // Insert at the end of the
                        // section body.
                        let mut at = sec.body.end;
                        if at > 0 && !text[..at].ends_with('\n') {
                            text.insert(at, '\n');
                            at += 1;
                        }
                        text.insert_str(at, &format!("{key} = {value}\n"));
                    }
                }
                None => {
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(&format!("\n[capabilities]\n{key} = {value}\n"));
                }
            }
        }
        None => {
            let Some(sec) = section else { return };
            let Some(span) = find_assignment_in(text, sec.body.clone(), key) else {
                return;
            };
            // Remove the capability line, preserving a
            // trailing comment as its own line (the
            // scalar clear's rule).
            let mut end = span.value_end;
            while end < text.len() && !text[end..].starts_with('\n') {
                end += 1;
            }
            let comment = {
                let tail = &text[span.value_end..end];
                let tail = tail.trim_start_matches([' ', '\t']);
                if tail.starts_with('#') {
                    Some(tail.trim_end().to_string())
                } else {
                    None
                }
            };
            if end < text.len() {
                end += 1;
            }
            match comment {
                Some(comment) => {
                    let indent_len = text[span.line_start..]
                        .chars()
                        .take_while(|c| *c == ' ' || *c == '\t')
                        .map(char::len_utf8)
                        .sum::<usize>();
                    let indent = text[span.line_start..span.line_start + indent_len].to_string();
                    let kept = format!("{indent}{comment}\n");
                    text.replace_range(span.line_start..end, &kept);
                }
                None => {
                    text.replace_range(span.line_start..end, "");
                }
            }
            // If the section now holds nothing but
            // comments and blank lines, remove its
            // header line as well — but a comment
            // trailing the header itself is unrelated
            // user text (§5 item 4): it stays behind
            // as its own comment line, the same rule
            // the scalar clear applies (E2/N3).
            if let Some(sec) = find_capabilities_section(text) {
                let body = &text[sec.body.clone()];
                let empty = body
                    .lines()
                    .all(|l| l.trim().is_empty() || l.trim_start().starts_with('#'));
                if empty {
                    let header_line = &text[sec.header_start..sec.body.start];
                    let comment = header_line
                        .rfind(']')
                        .map(|close| &header_line[close + 1..])
                        .and_then(|tail| {
                            let tail = tail.trim_start_matches([' ', '\t']);
                            tail.starts_with('#').then(|| tail.trim_end().to_string())
                        });
                    match comment {
                        Some(comment) => {
                            let kept = format!("{comment}\n");
                            text.replace_range(sec.header_start..sec.body.start, &kept);
                        }
                        None => {
                            text.replace_range(sec.header_start..sec.body.start, "");
                        }
                    }
                }
            }
        }
    }
}

/// A `capabilities` value written WITHOUT a table
/// header (§5 item 3): a dotted key
/// (`capabilities.shell = true`, or a legacy `capabilities.need`)
/// or an inline table (`capabilities = { need = false }`).
/// Both are valid TOML that `parse_profile` accepts, so the
/// editor must agree with the parser on them.
enum CapabilitiesValue {
    /// `capabilities.<key> = <value>`: the span is the value's.
    Dotted(AssignmentSpan),
    /// `capabilities = { ... }`: the span is the whole inline
    /// table's.
    Inline(AssignmentSpan),
}

/// Locate a headerless `capabilities` value in the top-level
/// space: the same tokenizer walk as [`find_assignment`],
/// matching the decoded key path. Stops at the first table
/// header. Returns the matching dotted key or the inline table,
/// plus whether any dotted capability assignment exists.
fn scan_capabilities(text: &str, key: Option<&str>) -> (Option<CapabilitiesValue>, bool) {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    let mut inline: Option<AssignmentSpan> = None;
    let mut dotted: Option<AssignmentSpan> = None;
    let mut has_dotted = false;
    while pos < bytes.len() {
        let line_start = pos;
        let mut i = skip_inline_ws(bytes, pos);
        match bytes.get(i) {
            None => break,
            Some(b'\n') => {
                pos = i + 1;
                continue;
            }
            Some(b'#') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                pos = i + usize::from(i < bytes.len());
                continue;
            }
            Some(b'[') => break,
            _ => {}
        }
        let Some((first, after_key)) = parse_key(bytes, i) else {
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            pos = j + usize::from(j < bytes.len());
            continue;
        };
        let mut segments = vec![first];
        i = skip_inline_ws(bytes, after_key);
        while bytes.get(i) == Some(&b'.') {
            let seg_start = skip_inline_ws(bytes, i + 1);
            let Some((seg, seg_end)) = parse_key(bytes, seg_start) else {
                break;
            };
            segments.push(seg);
            i = skip_inline_ws(bytes, seg_end);
        }
        if bytes.get(i) != Some(&b'=') {
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            pos = j + usize::from(j < bytes.len());
            continue;
        }
        let value_start = skip_inline_ws(bytes, i + 1);
        let vend = value_end(bytes, value_start);
        let span = AssignmentSpan {
            line_start,
            value_start,
            value_end: vend,
        };
        if segments.len() == 2 && segments[0] == "capabilities" {
            has_dotted = true;
            if key.is_some_and(|k| segments[1] == k) && dotted.is_none() {
                dotted = Some(span);
            }
        } else if segments.len() == 1
            && segments[0] == "capabilities"
            && bytes.get(value_start) == Some(&b'{')
            && inline.is_none()
        {
            inline = Some(span);
        }
        let mut j = vend;
        while j < bytes.len() && bytes[j] != b'\n' {
            j += 1;
        }
        pos = j + usize::from(j < bytes.len());
    }
    let matched = dotted
        .map(CapabilitiesValue::Dotted)
        .or_else(|| inline.map(CapabilitiesValue::Inline));
    (matched, has_dotted)
}

/// One entry inside an inline table: its key start
/// and its value's byte span.
struct InlineEntry {
    key_start: usize,
    value_start: usize,
    value_end: usize,
}

/// Locate one capability entry (`key`) inside an inline
/// table's braces (`range` excludes the braces themselves).
fn find_inline_capability(
    text: &str,
    range: std::ops::Range<usize>,
    wanted: &str,
) -> Option<InlineEntry> {
    let bytes = text.as_bytes();
    let mut pos = range.start;
    while pos < range.end {
        while pos < range.end
            && matches!(bytes[pos], b' ' | b'\t' | b',' | b'\n' | b'\r')
        {
            pos += 1;
        }
        if pos >= range.end {
            break;
        }
        let key_start = pos;
        let Some((key, after_key)) = parse_key(bytes, pos) else {
            return None;
        };
        let mut i = skip_inline_ws(bytes, after_key);
        let mut dotted = false;
        while bytes.get(i) == Some(&b'.') {
            dotted = true;
            let seg_start = skip_inline_ws(bytes, i + 1);
            let Some((_, seg_end)) = parse_key(bytes, seg_start) else {
                break;
            };
            i = skip_inline_ws(bytes, seg_end);
        }
        if bytes.get(i) != Some(&b'=') {
            return None;
        }
        let value_start = skip_inline_ws(bytes, i + 1);
        // A bare scalar inside an inline table ends
        // at its delimiter (`,` / `}` / whitespace) —
        // `value_end` alone would scan to the end of
        // the line and swallow the closing brace.
        let vend = if matches!(bytes[value_start], b'"' | b'\'' | b'[' | b'{') {
            value_end(bytes, value_start)
        } else {
            let mut e = value_start;
            while e < range.end
                && !matches!(bytes[e], b',' | b'}' | b' ' | b'\t' | b'\n' | b'\r')
            {
                e += 1;
            }
            e
        };
        if key == wanted && !dotted {
            return Some(InlineEntry {
                key_start,
                value_start,
                value_end: vend,
            });
        }
        pos = vend;
    }
    None
}

/// Apply a capability set/clear to a headerless
/// representation, in place: a dotted value's span
/// is replaced (a clear removes its line, rescuing
/// a trailing comment like any scalar clear); an
/// inline table's entry is replaced, inserted
/// inside the braces, or removed with one adjacent
/// comma — and a table a clear leaves empty loses
/// its whole assignment line (comment rescued), so
/// no `capabilities = {}` husk remains.
fn apply_capabilities_value_edit(
    text: &mut String,
    alt: CapabilitiesValue,
    key: &str,
    rendered: Option<bool>,
) {
    let rendered_value = rendered.map(|v| if v { "true" } else { "false" });
    match alt {
        CapabilitiesValue::Dotted(span) => match rendered_value {
            Some(value) => {
                text.replace_range(span.value_start..span.value_end, value);
            }
            None => remove_assignment_line(text, &span),
        },
        CapabilitiesValue::Inline(span) => {
            let inner = span.value_start + 1..span.value_end - 1;
            match find_inline_capability(text, inner.clone(), key) {
                Some(entry) => match rendered_value {
                    Some(value) => {
                        text.replace_range(entry.value_start..entry.value_end, value);
                    }
                    None => {
                        // Remove the entry with one
                        // adjacent comma.
                        let bytes = text.as_bytes();
                        let after = skip_inline_ws(bytes, entry.value_end);
                        if bytes.get(after) == Some(&b',') {
                            text.replace_range(entry.key_start..after + 1, "");
                        } else {
                            let mut start = entry.key_start;
                            let mut p = start;
                            while p > 0 && matches!(bytes[p - 1], b' ' | b'\t') {
                                p -= 1;
                            }
                            if p > 0 && bytes[p - 1] == b',' {
                                start = p - 1;
                            }
                            text.replace_range(start..entry.value_end, "");
                        }
                        // An emptied table loses its
                        // assignment line.
                        if let Some(CapabilitiesValue::Inline(span)) =
                            scan_capabilities(text, None).0
                        {
                            if text[span.value_start + 1..span.value_end - 1]
                                .trim()
                                .is_empty()
                            {
                                remove_assignment_line(text, &span);
                            }
                        }
                    }
                },
                None => {
                    if let Some(value) = rendered_value {
                        if text[inner.clone()].trim().is_empty() {
                            text.insert_str(inner.end, &format!(" {key} = {value} "));
                        } else {
                            text.insert_str(inner.end, &format!(", {key} = {value} "));
                        }
                    }
                }
            }
        }
    }
}

/// A located `[capabilities]` section: the header
/// line's start, and the body's byte range (from
/// just past the header line to the next table
/// header or EOF).
struct SectionSpan {
    header_start: usize,
    body: std::ops::Range<usize>,
}

/// Locate the `[capabilities]` table header in
/// profile text. The walk has the tokenizer's
/// discipline (the same shape as `find_assignment`):
/// comments and blank lines are skipped, every
/// top-level value is skipped by `value_end` — so a
/// `[capabilities]`-shaped line inside a multiline
/// string value is never mistaken for the header —
/// and the walk stops at the first real table
/// header. In a valid profile that header can only
/// be `[capabilities]` (it is the schema's only
/// table); any other header means no capabilities
/// section stands.
fn find_capabilities_section(text: &str) -> Option<SectionSpan> {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let line_start = pos;
        let mut i = skip_inline_ws(bytes, pos);
        match bytes.get(i) {
            None => break,
            Some(b'\n') => {
                pos = i + 1;
                continue;
            }
            Some(b'#') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                pos = i + usize::from(i < bytes.len());
                continue;
            }
            Some(b'[') => {
                // The first table header: parse its
                // line. `[[` is an array-of-tables
                // header — never this schema's.
                if bytes.get(i + 1) == Some(&b'[') {
                    return None;
                }
                let mut end = i;
                while end < bytes.len() && bytes[end] != b'\n' {
                    end += 1;
                }
                // The header key is DECODED with
                // `parse_key` (§5 item 3): quoted and
                // escaped spellings (`["capabilities"]`,
                // `["capabilit\u0069es"]`) name the
                // same table the parser sees — comparing
                // the raw text would miss them and a
                // later append would duplicate the
                // table.
                let Some((name, after_key)) = parse_key(bytes, skip_inline_ws(bytes, i + 1))
                else {
                    return None;
                };
                let close = skip_inline_ws(bytes, after_key);
                if bytes.get(close) != Some(&b']') {
                    return None;
                }
                let rest = text[close + 1..end].trim_start();
                if name != "capabilities" || !(rest.is_empty() || rest.starts_with('#')) {
                    return None;
                }
                let body_start = if end < bytes.len() { end + 1 } else { end };
                // The body runs to the next header
                // line or EOF (a valid profile has no
                // second table; this bound is purely
                // defensive).
                let mut body_end = text.len();
                let mut p = body_start;
                while p < bytes.len() {
                    let mut e = p;
                    while e < bytes.len() && bytes[e] != b'\n' {
                        e += 1;
                    }
                    if text[p..e].trim_start().starts_with('[') {
                        body_end = p;
                        break;
                    }
                    p = if e < bytes.len() { e + 1 } else { e };
                }
                return Some(SectionSpan {
                    header_start: line_start,
                    body: body_start..body_end,
                });
            }
            _ => {}
        }
        // Skip one top-level statement by its value,
        // exactly as `find_assignment` does.
        let Some((_, after_key)) = parse_key(bytes, i) else {
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            pos = j + usize::from(j < bytes.len());
            continue;
        };
        i = skip_inline_ws(bytes, after_key);
        while bytes.get(i) == Some(&b'.') {
            let seg_start = skip_inline_ws(bytes, i + 1);
            let Some((_, seg_end)) = parse_key(bytes, seg_start) else {
                break;
            };
            i = skip_inline_ws(bytes, seg_end);
        }
        if bytes.get(i) != Some(&b'=') {
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            pos = j + usize::from(j < bytes.len());
            continue;
        }
        let value_start = skip_inline_ws(bytes, i + 1);
        let vend = value_end(bytes, value_start);
        let mut j = vend;
        while j < bytes.len() && bytes[j] != b'\n' {
            j += 1;
        }
        pos = j + usize::from(j < bytes.len());
    }
    None
}

/// Locate an assignment for `key` within `range` of
/// `text` (a section body): the same tokenizer walk
/// as `find_assignment`, bounded to the range.
fn find_assignment_in(
    text: &str,
    range: std::ops::Range<usize>,
    key: &str,
) -> Option<AssignmentSpan> {
    let bytes = text.as_bytes();
    let mut pos = range.start;
    while pos < range.end {
        let line_start = pos;
        let mut i = skip_inline_ws(bytes, pos);
        match bytes.get(i) {
            None => break,
            Some(b'\n') => {
                pos = i + 1;
                continue;
            }
            Some(b'#') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                pos = i + usize::from(i < bytes.len());
                continue;
            }
            Some(b'[') => return None,
            _ => {}
        }
        let Some((found, after_key)) = parse_key(bytes, i) else {
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            pos = j + usize::from(j < bytes.len());
            continue;
        };
        i = skip_inline_ws(bytes, after_key);
        if bytes.get(i) != Some(&b'=') {
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            pos = j + usize::from(j < bytes.len());
            continue;
        }
        let value_start = skip_inline_ws(bytes, i + 1);
        let vend = value_end(bytes, value_start);
        if found == key {
            return Some(AssignmentSpan {
                line_start,
                value_start,
                value_end: vend,
            });
        }
        let mut j = vend;
        while j < bytes.len() && bytes[j] != b'\n' {
            j += 1;
        }
        pos = j + usize::from(j < bytes.len());
    }
    None
}

/// One located top-level assignment: the line it
/// starts on and its value's exact byte span.
struct AssignmentSpan {
    line_start: usize,
    value_start: usize,
    value_end: usize,
}

/// Remove the logical line an assignment stands on
/// (from its line start through the end of the line
/// its value ends on, newline included) — but a
/// trailing comment on that line is unrelated user
/// text (E2/N3): it stays behind as its own comment
/// line, at the removed line's indentation.
fn remove_assignment_line(text: &mut String, span: &AssignmentSpan) {
    let mut end = span.value_end;
    while end < text.len() && !text[end..].starts_with('\n') {
        end += 1;
    }
    let comment = {
        let tail = &text[span.value_end..end];
        let tail = tail.trim_start_matches([' ', '\t']);
        if tail.starts_with('#') {
            Some(tail.trim_end().to_string())
        } else {
            None
        }
    };
    if end < text.len() {
        end += 1;
    }
    match comment {
        Some(comment) => {
            let indent_len = text[span.line_start..]
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .map(char::len_utf8)
                .sum::<usize>();
            let indent = text[span.line_start..span.line_start + indent_len].to_string();
            let kept = format!("{indent}{comment}\n");
            text.replace_range(span.line_start..end, &kept);
        }
        None => {
            text.replace_range(span.line_start..end, "");
        }
    }
}

/// The end of the top-level space in profile text:
/// the offset where the first table header's line
/// begins, or the end of the text when no header
/// stands. The walk has the tokenizer's discipline
/// (values are skipped whole, so a header-shaped
/// line inside a multiline string is content, and
/// dotted-key statements are skipped by their
/// value). A missing top-level scalar is inserted
/// HERE, never appended at EOF (§5 item 1: at EOF it
/// would land inside a trailing `[capabilities]`
/// section and change meaning).
fn top_level_end(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let line_start = pos;
        let mut i = skip_inline_ws(bytes, pos);
        match bytes.get(i) {
            None => break,
            Some(b'\n') => {
                pos = i + 1;
                continue;
            }
            Some(b'#') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                pos = i + usize::from(i < bytes.len());
                continue;
            }
            Some(b'[') => return line_start,
            _ => {}
        }
        let Some((_, after_key)) = parse_key(bytes, i) else {
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            pos = j + usize::from(j < bytes.len());
            continue;
        };
        i = skip_inline_ws(bytes, after_key);
        while bytes.get(i) == Some(&b'.') {
            let seg_start = skip_inline_ws(bytes, i + 1);
            let Some((_, seg_end)) = parse_key(bytes, seg_start) else {
                break;
            };
            i = skip_inline_ws(bytes, seg_end);
        }
        if bytes.get(i) != Some(&b'=') {
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            pos = j + usize::from(j < bytes.len());
            continue;
        }
        let value_start = skip_inline_ws(bytes, i + 1);
        let vend = value_end(bytes, value_start);
        let mut j = vend;
        while j < bytes.len() && bytes[j] != b'\n' {
            j += 1;
        }
        pos = j + usize::from(j < bytes.len());
    }
    text.len()
}

/// Set (or, with `None`, remove) one top-level scalar
/// in profile text, replacing exactly its value span
/// (key spelling, spacing and any trailing comment
/// survive), removing its whole logical line(s), or
/// inserting a new line at the end of the top-level
/// space (before the first table header, if one
/// stands — §5 item 1).
fn set_scalar_span(text: &mut String, key: &str, rendered: Option<String>) {
    if let Some(span) = find_assignment(text, key) {
        match rendered {
            Some(value) => {
                text.replace_range(span.value_start..span.value_end, &value);
            }
            None => remove_assignment_line(text, &span),
        }
    } else if let Some(value) = rendered {
        let at = top_level_end(text);
        if at == text.len() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("{key} = {value}\n"));
        } else {
            text.insert_str(at, &format!("{key} = {value}\n"));
        }
    }
}

/// Skip spaces and tabs (never newlines).
fn skip_inline_ws(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
        pos += 1;
    }
    pos
}

/// The end of a string token starting at `pos`
/// (which must be at a quote). Handles basic and
/// literal strings, single-line and multiline, with
/// escapes in the basic forms. Returns the offset
/// one past the closing quote(s); an unterminated
/// string runs to the end of the text (the file is
/// invalid TOML — callers validate before editing,
/// so this is only a defensive bound).
fn string_end(bytes: &[u8], pos: usize) -> usize {
    let quote = bytes[pos];
    let multiline = bytes[pos..].starts_with(&[quote, quote, quote]);
    if multiline {
        let mut i = pos + 3;
        while i < bytes.len() {
            if quote == b'"' && bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == quote {
                // A run of quotes: 1–2 are content,
                // 3 close the string (a run of 4–5
                // is trailing content quotes plus
                // the closer).
                let mut run = 0;
                while i + run < bytes.len() && bytes[i + run] == quote {
                    run += 1;
                }
                if run >= 3 {
                    return i + run;
                }
                i += run;
                continue;
            }
            i += 1;
        }
        bytes.len()
    } else {
        let mut i = pos + 1;
        while i < bytes.len() {
            if quote == b'"' && bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == quote {
                return i + 1;
            }
            if bytes[i] == b'\n' {
                return i;
            }
            i += 1;
        }
        bytes.len()
    }
}

/// The end of a TOML value starting at `pos`.
/// Strings use [`string_end`]; arrays and inline
/// tables balance with string/comment awareness;
/// any other scalar runs to the end of its line,
/// trimmed of trailing whitespace and comment.
fn value_end(bytes: &[u8], pos: usize) -> usize {
    if pos >= bytes.len() {
        return pos;
    }
    match bytes[pos] {
        b'"' | b'\'' => string_end(bytes, pos),
        b'[' | b'{' => {
            let open = bytes[pos];
            let close = if open == b'[' { b']' } else { b'}' };
            let mut depth = 0usize;
            let mut i = pos;
            while i < bytes.len() {
                match bytes[i] {
                    b'"' | b'\'' => {
                        i = string_end(bytes, i);
                        continue;
                    }
                    b'#' => {
                        while i < bytes.len() && bytes[i] != b'\n' {
                            i += 1;
                        }
                        continue;
                    }
                    c if c == open => depth += 1,
                    c if c == close => {
                        depth -= 1;
                        if depth == 0 {
                            return i + 1;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            bytes.len()
        }
        _ => {
            let mut end = pos;
            while end < bytes.len() && bytes[end] != b'\n' && bytes[end] != b'#' {
                end += 1;
            }
            while end > pos && (bytes[end - 1] == b' ' || bytes[end - 1] == b'\t' || bytes[end - 1] == b'\r') {
                end -= 1;
            }
            end
        }
    }
}

/// Decode a TOML basic string's raw contents with
/// the FULL escape set (E2/N3): the named escapes
/// (`\b \t \n \f \r \" \\`, plus TOML 1.1's `\e`
/// and `\xHH`) and the unicode forms `\uXXXX` /
/// `\UXXXXXXXX`. This is the one place the editing
/// tokenizer interprets string CONTENT — values are
/// only span-located, their semantics come from the
/// real TOML parser in `parse_profile` — so the
/// decoding here must be spec-complete: a partial
/// table made a valid escaped quoted key
/// (`"provid\u0065r"`) unrecognizable, and the edit
/// appended a duplicate the revalidation then
/// blamed on the file. An invalid escape or scalar
/// yields `None` (such a file is malformed TOML and
/// `parse_profile` refuses it before any edit).
fn decode_basic_string(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'\\' {
            // Copy one UTF-8 char verbatim.
            let ch_len = utf8_len(bytes[i]);
            out.push_str(std::str::from_utf8(&bytes[i..i + ch_len]).ok()?);
            i += ch_len;
            continue;
        }
        i += 1;
        let esc = *bytes.get(i)?;
        i += 1;
        match esc {
            b'b' => out.push('\u{8}'),
            b't' => out.push('\t'),
            b'n' => out.push('\n'),
            b'f' => out.push('\u{c}'),
            b'r' => out.push('\r'),
            b'e' => out.push('\u{1b}'),
            b'"' => out.push('"'),
            b'\\' => out.push('\\'),
            b'x' | b'u' | b'U' => {
                let digits = match esc {
                    b'x' => 2,
                    b'u' => 4,
                    _ => 8,
                };
                let hex = std::str::from_utf8(bytes.get(i..i + digits)?).ok()?;
                let scalar = u32::from_str_radix(hex, 16).ok()?;
                out.push(char::from_u32(scalar)?);
                i += digits;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The byte length of the UTF-8 sequence starting
/// with `first` (1 for ASCII and for invalid lead
/// bytes, which the caller's UTF-8 check rejects).
fn utf8_len(first: u8) -> usize {
    match first {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

/// Parse the key starting at `pos`: a bare key, a
/// basic-string key, or a literal-string key.
/// Returns the key's decoded value and the offset
/// just past it. Basic-string keys are decoded with
/// the full TOML escape set ([`decode_basic_string`]);
/// literal-string keys have no escapes by spec.
fn parse_key(bytes: &[u8], pos: usize) -> Option<(String, usize)> {
    match *bytes.get(pos)? {
        b'"' => {
            let end = string_end(bytes, pos);
            let raw = std::str::from_utf8(&bytes[pos + 1..end.saturating_sub(1)]).ok()?;
            let value = decode_basic_string(raw)?;
            Some((value, end))
        }
        b'\'' => {
            let end = string_end(bytes, pos);
            let raw = std::str::from_utf8(&bytes[pos + 1..end.saturating_sub(1)]).ok()?;
            Some((raw.to_string(), end))
        }
        _ => {
            let mut end = pos;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'-')
            {
                end += 1;
            }
            if end == pos {
                return None;
            }
            Some((String::from_utf8_lossy(&bytes[pos..end]).into_owned(), end))
        }
    }
}

/// Locate the top-level assignment for `key`, if one
/// stands in `text`. Statements are walked with the
/// tokenizer: comments and blank lines are skipped,
/// every value is skipped by [`value_end`] (so string
/// contents are never mistaken for statements), and
/// the walk stops at the first table header.
fn find_assignment(text: &str, key: &str) -> Option<AssignmentSpan> {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        // Start of a logical line.
        let line_start = pos;
        let mut i = skip_inline_ws(bytes, pos);
        match bytes.get(i) {
            None => break,
            Some(b'\n') => {
                pos = i + 1;
                continue;
            }
            Some(b'#') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                pos = i + usize::from(i < bytes.len());
                continue;
            }
            // A table header ends the top-level space.
            Some(b'[') => return None,
            _ => {}
        }
        let Some((found, after_key)) = parse_key(bytes, i) else {
            // Not a recognizable statement: skip the
            // line defensively.
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            pos = j + usize::from(j < bytes.len());
            continue;
        };
        i = skip_inline_ws(bytes, after_key);
        // A dotted key names a nested table, never a
        // top-level field: skip its value whole.
        let dotted = bytes.get(i) == Some(&b'.');
        if dotted {
            while bytes.get(i) == Some(&b'.') {
                let seg_start = skip_inline_ws(bytes, i + 1);
                let Some((_, seg_end)) = parse_key(bytes, seg_start) else {
                    break;
                };
                i = skip_inline_ws(bytes, seg_end);
            }
        }
        if bytes.get(i) != Some(&b'=') {
            // Not an assignment: skip the line.
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            pos = j + usize::from(j < bytes.len());
            continue;
        }
        let value_start = skip_inline_ws(bytes, i + 1);
        let vend = value_end(bytes, value_start);
        if !dotted && found == key {
            return Some(AssignmentSpan {
                line_start,
                value_start,
                value_end: vend,
            });
        }
        // Continue at the next line after this value.
        let mut j = vend;
        while j < bytes.len() && bytes[j] != b'\n' {
            j += 1;
        }
        pos = j + usize::from(j < bytes.len());
    }
    None
}

/// Record a provider/model selection INTO a
/// profile (the profile-scoped write of §9.3): the
/// provider is set; an explicit model is set with it;
/// with no explicit model, the profile's model is
/// kept when the provider is unchanged and CLEARED
/// when the provider changes — a model is bound to
/// its provider (C1.1) and never carried across a
/// switch. Nothing outside the profile file is
/// written by this function.
pub fn record_selection(
    dir: &Path,
    name: &str,
    provider: &str,
    model: Option<&str>,
) -> Result<Profile, ProfileError> {
    let path = checked_profile_write_path(dir, name)?;
    let name_owned = name.to_string();
    let provider_owned = provider.to_string();
    let model_owned = model.map(str::to_string);
    // The whole decision — including whether the
    // provider changed, which decides the model's
    // fate — is computed from the file's contents
    // INSIDE the transaction, under its lock (E1:
    // deciding from a load taken before the lock let
    // a concurrent edit be silently overridden).
    let allow_new = name == DEFAULT_PROFILE;
    let outcome = persist::transact(
        &path,
        &TransactOpts::default(),
        |current: Option<&str>| -> Result<Option<String>, ProfileError> {
            let (text, existed) = match current {
                Some(text) => (text.to_string(), true),
                None if allow_new => (profile_template_header(&name_owned), false),
                None => {
                    return Err(ProfileError::NotFound {
                        name: name_owned.clone(),
                        path: path.clone(),
                    })
                }
            };
            let current_profile = parse_profile(&name_owned, &text)?;
            let provider_changed = current_profile.provider.as_deref()
                != Some(provider_owned.as_str());
            let changes = ProfileChanges {
                provider: Some(Some(provider_owned.clone())),
                model: match &model_owned {
                    Some(m) => Some(Some(m.clone())),
                    None if provider_changed => Some(None),
                    None => None,
                },
                ..ProfileChanges::default()
            };
            let edited = edit_profile_text(&text, &changes);
            parse_profile(&name_owned, &edited)?;
            if existed && edited == text {
                Ok(None)
            } else {
                Ok(Some(edited))
            }
        },
    );
    match outcome {
        Ok(_) => load_profile(dir, name),
        Err(persist::PersistError::Aborted(e)) => Err(e),
        Err(e) => Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    }
}

/// The outcome of [`record_model_pick`]: what the
/// profile file said about the pick's provider
/// association, decided inside the write transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPick {
    /// The profile already named the pick's provider
    /// explicitly: the model was written alone.
    ModelOnly,
    /// The profile omitted its provider: provider
    /// and model were written together, freezing the
    /// association the pick was made under (an
    /// omitted provider otherwise keeps resolving
    /// dynamically, and the pick would bind to
    /// whatever it resolves to later).
    ProviderAndModel,
    /// The profile names a DIFFERENT provider
    /// explicitly: nothing was written. The pick was
    /// made under an invocation/session override and
    /// is run-only — saving it would bind the model
    /// to a provider the profile does not select
    /// (C1.1).
    DifferentProvider {
        /// The provider the profile names.
        named: String,
    },
}

/// Persist a model pick INTO a profile — the
/// ONE model-selection persistence operation both
/// hosts use (E2/N2). The provider association is
/// validated from the file's contents INSIDE the
/// locked transaction, never from a read taken
/// before it: a provider switch landing between a
/// host's check and its write cannot leave the
/// picked model bound to the new provider. When the
/// profile omits its provider, provider and model
/// are written together (see
/// [`ModelPick::ProviderAndModel`]).
pub fn record_model_pick(
    dir: &Path,
    name: &str,
    provider: &str,
    model: &str,
) -> Result<ModelPick, ProfileError> {
    let path = checked_profile_write_path(dir, name)?;
    let name_owned = name.to_string();
    let provider_owned = provider.to_string();
    let model_owned = model.to_string();
    let mut outcome = ModelPick::ModelOnly;
    let allow_new = name == DEFAULT_PROFILE;
    let result = persist::transact(
        &path,
        &TransactOpts::default(),
        |current: Option<&str>| -> Result<Option<String>, ProfileError> {
            let (text, existed) = match current {
                Some(text) => (text.to_string(), true),
                None if allow_new => (profile_template_header(&name_owned), false),
                None => {
                    return Err(ProfileError::NotFound {
                        name: name_owned.clone(),
                        path: path.clone(),
                    })
                }
            };
            let current_profile = parse_profile(&name_owned, &text)?;
            let changes = match current_profile.provider.as_deref() {
                Some(named) if named == provider_owned => {
                    outcome = ModelPick::ModelOnly;
                    ProfileChanges {
                        model: Some(Some(model_owned.clone())),
                        ..ProfileChanges::default()
                    }
                }
                Some(named) => {
                    outcome = ModelPick::DifferentProvider {
                        named: named.to_string(),
                    };
                    return Ok(None);
                }
                None => {
                    outcome = ModelPick::ProviderAndModel;
                    ProfileChanges {
                        provider: Some(Some(provider_owned.clone())),
                        model: Some(Some(model_owned.clone())),
                        ..ProfileChanges::default()
                    }
                }
            };
            let edited = edit_profile_text(&text, &changes);
            parse_profile(&name_owned, &edited)?;
            if existed && edited == text {
                Ok(None)
            } else {
                Ok(Some(edited))
            }
        },
    );
    match result {
        Ok(_) => Ok(outcome),
        Err(persist::PersistError::Aborted(e)) => Err(e),
        Err(e) => Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    }
}

/// This frontend's remembered assignment, when the
/// slice carries a usable one.
pub fn assignment(slice: &AiSlice, frontend: Frontend) -> Option<&str> {
    match frontend {
        Frontend::Cli => slice.profile_cli.as_deref(),
        Frontend::Editor => slice.profile_editor.as_deref(),
    }
}

/// The active profile name for one invocation, in the
/// §3.2 order: per-invocation selection, then the
/// remembered assignment, then the frontend default
/// (`default`).
///
/// An explicit invocation name is taken EXACTLY as
/// given (E1 ruling): empty, whitespace-padded or
/// otherwise invalid names refuse — they are never
/// trimmed or normalized into a different selection,
/// and an empty name never silently falls through to
/// the assignment.
pub fn active_profile_name(
    slice: &AiSlice,
    frontend: Frontend,
    invocation: Option<&str>,
) -> Result<String, ProfileError> {
    if let Some(name) = invocation {
        validate_profile_name(name)?;
        return Ok(name.to_string());
    }
    if let Some(name) = assignment(slice, frontend) {
        return Ok(name.to_string());
    }
    Ok(DEFAULT_PROFILE.to_string())
}

fn apply_profile_limits(cfg: &mut AiConfig, profile: &Profile) {
    cfg.max_inline_output_bytes = profile
        .max_inline_output_bytes
        .unwrap_or(DEFAULT_MAX_INLINE_OUTPUT_BYTES);
    cfg.max_inline_output_lines = profile
        .max_inline_output_lines
        .unwrap_or(DEFAULT_MAX_INLINE_OUTPUT_LINES);
    cfg.max_parallel_shell_calls = profile
        .max_parallel_shell_calls
        .unwrap_or(DEFAULT_MAX_PARALLEL_SHELL_CALLS);
    cfg.checkpoint_activation_percent = profile
        .checkpoint_activation_percent
        .unwrap_or(DEFAULT_CHECKPOINT_ACTIVATION_PERCENT);
    cfg.checkpoint_interval_rounds = profile
        .checkpoint_interval_rounds
        .unwrap_or(DEFAULT_CHECKPOINT_INTERVAL_ROUNDS);
    cfg.collapse_trigger_percent = profile
        .collapse_trigger_percent
        .unwrap_or(DEFAULT_COLLAPSE_TRIGGER_PERCENT);
    cfg.collapse_target_percent = profile
        .collapse_target_percent
        .unwrap_or(DEFAULT_COLLAPSE_TARGET_PERCENT);
    cfg.collapse_protect_recent_segments = profile
        .collapse_protect_recent_segments
        .unwrap_or(DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS);
    cfg.reasoning_lines = profile
        .reasoning_lines
        .unwrap_or(DEFAULT_REASONING_LINES);
    cfg.reasoning_keep = profile
        .reasoning_keep
        .unwrap_or(DEFAULT_REASONING_KEEP);
    cfg.turn_summary = profile
        .turn_summary
        .unwrap_or(DEFAULT_TURN_SUMMARY);
    cfg.session_active_time = profile
        .session_active_time
        .unwrap_or(DEFAULT_SESSION_ACTIVE_TIME);
    cfg.session_active_time_rounds = profile
        .session_active_time_rounds
        .unwrap_or(DEFAULT_SESSION_ACTIVE_TIME_ROUNDS);
    cfg.wall_clock_timestamp = profile
        .wall_clock_timestamp
        .unwrap_or(DEFAULT_WALL_CLOCK_TIMESTAMP);
    cfg.wall_clock_timestamp_rounds = profile
        .wall_clock_timestamp_rounds
        .unwrap_or(DEFAULT_WALL_CLOCK_TIMESTAMP_ROUNDS);
    cfg.shell_timeout_seconds = profile
        .shell_timeout_seconds
        .unwrap_or(DEFAULT_SHELL_TIMEOUT_SECONDS);
    cfg.turn_timeout_s = profile.turn_timeout_s.unwrap_or(DEFAULT_TURN_TIMEOUT_S);
    cfg.shell_env_allow = profile.shell_env_allow.clone().unwrap_or_default();
    cfg.recording = profile.recording.unwrap_or(DEFAULT_RECORDING);
    cfg.schedule_tool = profile
        .schedule_tool
        .unwrap_or(crate::schedule::DEFAULT_SCHEDULE_TOOL);
    cfg.edit_tool = profile.edit_tool.unwrap_or(true);
    cfg.edit_diff = profile.edit_diff.unwrap_or(DEFAULT_EDIT_DIFF);
    cfg.temperature = profile.temperature;
    cfg.markdown = profile.markdown.unwrap_or(DEFAULT_MARKDOWN);
    cfg.quiet = profile.quiet.unwrap_or(DEFAULT_QUIET);
    cfg.agents_md = profile.agents_md.unwrap_or(DEFAULT_AGENTS_MD);
    cfg.textual_tool_calls_execute = profile.textual_tool_calls.unwrap_or(false);
    cfg.context_management = profile
        .context_management
        .unwrap_or(DEFAULT_CONTEXT_MANAGEMENT);
    cfg.intelligent_tool_result_trim = profile
        .intelligent_tool_result_trim
        .unwrap_or(DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM);
    cfg.intelligent_tool_result_trim_threshold_bytes = profile
        .intelligent_tool_result_trim_threshold_bytes
        .unwrap_or(DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES);
    cfg.intelligent_tool_result_trim_bypass_extensions = profile
        .intelligent_tool_result_trim_bypass_extensions
        .clone()
        .unwrap_or_default();
    cfg.intelligent_tool_result_trim_bypass_paths = profile
        .intelligent_tool_result_trim_bypass_paths
        .clone()
        .unwrap_or_default();
    cfg.capabilities = profile.capabilities;
    if !profile.shell_explicit {
        cfg.capabilities.shell = true;
    }
}

/// Resolve the effective configuration under a profile — the
/// ONE profile-aware resolution entry every host uses, for
/// `default` and named profiles alike. The result's
/// `profile_name` records the profile; a blocked or rejected
/// selected provider yields an `Err`; a profile naming an
/// undefined provider is an `Err` — never a fallthrough (D4).
/// The profile's prompt layer, context policy, limits and
/// capabilities apply uniformly.
pub fn resolve_profile_config(
    providers: &AiProviders,
    slice: &AiSlice,
    profile: &Profile,
) -> Result<AiConfig, String> {
    let merged = providers.merged_with_state(slice);
    let extra = profile.system_prompt_extra.as_deref().unwrap_or_default();
    let policy = profile.context_policy.unwrap_or_default();
    let name = match &profile.provider {
        Some(name) => name.clone(),
        None => merged
            .list
            .first()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "OpenRouter".to_string()),
    };
    if let Some(block) = merged
        .selection_blocks
        .iter()
        .find(|b| b.provider_name == name)
    {
        return Err(format!(
            "the selected provider '{}' is blocked: {}",
            block.provider_name, block.reason
        ));
    }
    if profile.provider.is_none() {
        if let Some(block) = merged
            .selection_blocks
            .iter()
            .find(|b| merged.provider_named(&b.provider_name).is_none())
        {
            return Err(format!(
                "the selected provider '{}' is blocked: {}",
                block.provider_name, block.reason
            ));
        }
    }
    let Some(provider) = merged.provider_named(&name) else {
        if let Some(rejection) = merged.auth_rejections.iter().find(|r| r.name == name) {
            return Err(format!(
                "the selected provider '{}' is blocked: {}",
                rejection.name, rejection.reason
            ));
        }
        return Err(format!(
            "profile '{}' names provider '{name}', which is not configured — see `gev model list`. Nothing was sent.",
            profile.name
        ));
    };
    // C1.1: the profile's model is bound to the
    // profile's provider. Validation guarantees a
    // model only stands beside its provider, and the
    // selected provider here IS the profile's provider
    // (or, with no provider field, no model can stand).
    let model_override = if profile.provider.as_deref() == Some(name.as_str()) {
        profile.model.as_deref()
    } else {
        None
    };
    let mut cfg = config_for(provider, model_override, extra, policy);
    cfg.profile_name = profile.name.clone();
    cfg.context_window = merged.context_window_for(&cfg.provider_name, &cfg.model);
    cfg.segment_retention = merged.segment_retention;
    cfg.sfx = merged.sfx;
    cfg.log_dir = merged.log_dir.clone();
    apply_profile_limits(&mut cfg, profile);
    Ok(cfg)
}

/// Apply invocation-local `--provider`/`--model`
/// overrides over a profile-resolved config (C1.1).
/// An explicit `--model` always wins. A `--provider`
/// naming a DIFFERENT provider than the config's
/// resolves that provider with ITS OWN definition
/// default model — the previous provider's model
/// (the profile's included) never carries over. Every
/// profile, including `default`, uses this same path.
pub fn apply_profile_overrides(
    providers: &AiProviders,
    slice: &AiSlice,
    profile: &Profile,
    base: &AiConfig,
    sel_provider: Option<&str>,
    sel_model: Option<&str>,
) -> Result<AiConfig, String> {
    let Some(name) = sel_provider else {
        let mut cfg = base.clone();
        if let Some(model) = sel_model {
            cfg.model = model.to_string();
        }
        cfg.context_window =
            providers.context_window_for(&cfg.provider_name, &cfg.model);
        return Ok(cfg);
    };
    if name == base.provider_name {
        let mut cfg = base.clone();
        if let Some(model) = sel_model {
            cfg.model = model.to_string();
        }
        cfg.context_window =
            providers.context_window_for(&cfg.provider_name, &cfg.model);
        return Ok(cfg);
    }
    let merged = providers.merged_with_state(slice);
    let extra = profile.system_prompt_extra.as_deref().unwrap_or_default();
    let policy = profile.context_policy.unwrap_or_default();
    if let Some(block) = merged
        .selection_blocks
        .iter()
        .find(|b| b.provider_name == name)
    {
        return Err(format!(
            "the selected provider '{}' is blocked: {}",
            block.provider_name, block.reason
        ));
    }
    let Some(provider) = merged.provider_named(name) else {
        if let Some(rejection) = merged.auth_rejections.iter().find(|r| r.name == name) {
            return Err(format!(
                "the selected provider '{}' is blocked: {}",
                rejection.name, rejection.reason
            ));
        }
        return Err(format!(
            "no provider named '{name}' is configured — see `gev model list`. Nothing was sent."
        ));
    };
    // No model_override from any remembered or profile
    // state: the definition default, or the explicit
    // invocation model — nothing else (C1.1).
    let mut cfg = config_for(provider, sel_model, extra, policy);
    cfg.profile_name = profile.name.clone();
    cfg.context_window = merged.context_window_for(&cfg.provider_name, &cfg.model);
    cfg.segment_retention = merged.segment_retention;
    cfg.sfx = merged.sfx;
    cfg.log_dir = merged.log_dir.clone();
    apply_profile_limits(&mut cfg, profile);
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn providers() -> AiProviders {
        AiProviders::from_toml_str(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://b/v1\"\nmodel = \"b-1\"\nauth = \"none\"\n",
        )
    }

    #[test]
    fn name_grammar_and_reserved() {
        assert!(validate_profile_name("research").is_ok());
        assert!(validate_profile_name("r-2_x").is_ok());
        assert!(validate_profile_name("").is_err());
        assert!(validate_profile_name("Research").is_err());
        assert!(validate_profile_name("../x").is_err());
        assert!(validate_profile_name("a/b").is_err());
        assert!(validate_profile_name("a b").is_err());
        assert!(validate_profile_name("-lead").is_err());
        assert!(validate_profile_name(&"a".repeat(65)).is_err());
        assert!(validate_profile_name("con").is_err());
        assert!(validate_profile_name("lpt1").is_err());
        assert!(validate_profile_name("com9").is_err());
        assert!(validate_profile_name("nul").is_err());
        assert!(validate_profile_name("console").is_ok());
    }

    #[test]
    fn old_profile_file_with_context_policy_still_loads() {
        let profile = parse_profile(
            "legacy",
            "provider = \"Alpha\"\ncontext_policy = \"folded\"\n",
        )
        .unwrap();
        assert_eq!(profile.context_policy, Some(ContextPolicy::Folded));
        let reloaded = parse_profile("legacy", &render_fields(&profile, false)).unwrap();
        assert_eq!(reloaded.context_policy, Some(ContextPolicy::Folded));
        let template = profile_template("legacy");
        assert!(!template.contains("context_policy"), "{template}");
        assert!(parse_profile("legacy", &template).is_ok());
    }

    #[test]
    fn parse_strictness() {
        let p = parse_profile("x", "provider = \"Alpha\"\n").unwrap();
        assert_eq!(p.provider.as_deref(), Some("Alpha"));
        // Unknown key (D7), incl. credential-shaped keys.
        assert!(parse_profile("x", "api_key = \"secret\"\n").is_err());
        assert!(parse_profile("x", "credential = \"c\"\n").is_err());
        assert!(parse_profile("x", "base_url = \"http://x\"\n").is_err());
        // Wrong type, bad policy, model without provider (C1.1).
        assert!(parse_profile("x", "provider = 3\n").is_err());
        assert!(parse_profile("x", "context_policy = \"sideways\"\n").is_err());
        assert!(parse_profile("x", "model = \"m\"\n").is_err());
        let p = parse_profile(
            "x",
            "provider = \"Alpha\"\nmodel = \"m\"\ncontext_policy = \"full\"\n",
        )
        .unwrap();
        assert_eq!(p.context_policy, Some(ContextPolicy::Full));
    }

    #[test]
    fn capabilities_parse_defaults_strictness_and_retired_need() {
        // Omitted section / omitted key ⇒ shell disabled.
        assert!(!parse_profile("x", "").unwrap().capabilities.shell);
        assert!(!parse_profile("x", "[capabilities]\n").unwrap().capabilities.shell);
        // Explicit shell values.
        assert!(parse_profile("x", "[capabilities]\nshell = true\n").unwrap().capabilities.shell);
        assert!(!parse_profile("x", "[capabilities]\nshell = false\n").unwrap().capabilities.shell);
        // The retired need key is accepted and ignored.
        assert!(!parse_profile("x", "[capabilities]\nneed = true\n").unwrap().capabilities.shell);
        assert!(!parse_profile("x", "[capabilities]\nneed = false\n").unwrap().capabilities.shell);
        assert!(parse_profile("x", "[capabilities]\nneed = false\nshell = true\n")
            .unwrap()
            .capabilities
            .shell);
        // Unknown capability, wrong types, non-table
        // section: all malformed through the strict contract.
        assert!(parse_profile("x", "[capabilities]\nneed = false\nbogus = true\n").is_err());
        let err = parse_profile("x", "[capabilities]\nbogus = true\n").unwrap_err();
        assert!(
            err.to_string().contains("need") && err.to_string().contains("shell"),
            "unknown-key message names the retired key and shell: {err}"
        );
        assert!(parse_profile("x", "[capabilities]\nneed = \"false\"\n").is_err());
        assert!(parse_profile("x", "[capabilities]\nneed = 0\n").is_err());
        assert!(parse_profile("x", "[capabilities]\nshell = \"true\"\n").is_err());
        assert!(parse_profile("x", "[capabilities]\nshell = 0\n").is_err());
        assert!(parse_profile("x", "capabilities = true\n").is_err());
        assert!(parse_profile("x", "capabilities = \"need\"\n").is_err());
        // The built-in default is shell disabled.
        assert!(!Profile::builtin_default().capabilities.shell);
        assert!(!Capabilities::default().shell);
    }

    #[test]
    fn capabilities_resolution_render_and_template() {
        let slice = AiSlice::default();
        let providers = providers();
        let profile = parse_profile(
            "r",
            "provider = \"Alpha\"\n[capabilities]\nneed = false\nshell = true\n",
        )
        .unwrap();
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert!(cfg.capabilities.shell, "the resolved config carries the profile's capability");
        // A provider override keeps the profile's
        // capability (it is the profile's, not the provider's).
        let switched =
            apply_profile_overrides(&providers, &slice, &profile, &cfg, Some("Beta"), None)
                .unwrap();
        assert!(switched.capabilities.shell);
        let default_cfg =
            resolve_profile_config(&providers, &slice, &Profile::builtin_default()).unwrap();
        assert!(
            default_cfg.capabilities.shell,
            "the shared resolver enables shell when the profile omits it"
        );
        let omitted = parse_profile("omitted", "provider = \"Alpha\"\n").unwrap();
        let omitted_cfg = resolve_profile_config(&providers, &slice, &omitted).unwrap();
        assert!(
            omitted_cfg.capabilities.shell,
            "an omitted capability resolves shell-on in the shared resolver"
        );
        let switched_omitted =
            apply_profile_overrides(&providers, &slice, &omitted, &omitted_cfg, Some("Beta"), None)
                .unwrap();
        assert!(switched_omitted.capabilities.shell);
        let explicit_off = parse_profile(
            "off",
            "provider = \"Alpha\"\n[capabilities]\nshell = false\n",
        )
        .unwrap();
        let off_cfg = resolve_profile_config(&providers, &slice, &explicit_off).unwrap();
        assert!(
            !off_cfg.capabilities.shell,
            "explicit shell=false is honoured by the shared resolver"
        );
        let switched_off =
            apply_profile_overrides(&providers, &slice, &explicit_off, &off_cfg, Some("Beta"), None)
                .unwrap();
        assert!(!switched_off.capabilities.shell);

        let mut profile = Profile {
            name: "r".to_string(),
            provider: Some("Alpha".to_string()),
            ..Profile::default()
        };
        // Plain render of the default omits the section; a
        // capture writes shell explicitly. Neither emits need.
        let rendered = render_profile(&profile, None);
        assert!(!rendered.contains("[capabilities]"), "{rendered}");
        let capture = render_capture(&profile, None);
        assert!(capture.contains("[capabilities]\nshell = false\n"), "{capture}");
        assert!(!capture.contains("need"), "{capture}");
        assert_eq!(parse_profile("r", &capture).unwrap().capabilities, profile.capabilities);
        profile.capabilities.shell = true;
        profile.shell_explicit = true;
        let rendered = render_profile(&profile, None);
        assert!(rendered.contains("[capabilities]\nshell = true\n"), "{rendered}");
        assert!(!rendered.contains("need"), "{rendered}");
        assert_eq!(parse_profile("r", &rendered).unwrap(), profile);
        let template = profile_template("r");
        assert!(template.contains("# shell = false"), "{template}");
        assert!(!template.contains("need"), "{template}");
        assert!(parse_profile("r", &template).is_ok());
    }

    #[test]
    fn shell_capability_renders_and_edits_in_every_representation() {
        // Section form: toggle shell both ways, preserving comments.
        let text = "provider = \"Alpha\"\n\n[capabilities] # caps\nshell = false # note\n# section note\n";
        let out = edit_profile_text(
            text,
            &ProfileChanges {
                shell: Some(Some(true)),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("x", &out).unwrap();
        assert!(parsed.capabilities.shell, "{out}");
        assert!(out.contains("shell = true # note"), "{out}");
        assert!(out.contains("# section note"), "{out}");
        let out = edit_profile_text(
            &out,
            &ProfileChanges {
                shell: Some(None),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("x", &out).unwrap();
        assert!(!parsed.capabilities.shell, "{out}");
        assert!(!out.contains("[capabilities]"), "{out}");
        assert!(out.contains("# note"), "{out}");
        assert!(out.contains("# section note"), "{out}");

        // Dotted form.
        let text = "provider = \"Alpha\"\ncapabilities.shell = false\n";
        let out = edit_profile_text(
            text,
            &ProfileChanges {
                shell: Some(Some(true)),
                ..ProfileChanges::default()
            },
        );
        assert!(parse_profile("x", &out).unwrap().capabilities.shell, "{out}");
        let out = edit_profile_text(
            &out,
            &ProfileChanges {
                shell: Some(None),
                ..ProfileChanges::default()
            },
        );
        assert!(!out.contains("capabilities.shell"), "{out}");
        assert!(!parse_profile("x", &out).unwrap().capabilities.shell, "{out}");

        // Inline-table form, including an empty table.
        let out = edit_profile_text(
            "capabilities = { shell = false }\n",
            &ProfileChanges {
                shell: Some(Some(true)),
                ..ProfileChanges::default()
            },
        );
        assert!(parse_profile("x", &out).unwrap().capabilities.shell, "{out}");
        let out = edit_profile_text(
            &out,
            &ProfileChanges {
                shell: Some(None),
                ..ProfileChanges::default()
            },
        );
        assert!(!out.contains("capabilities"), "no empty inline husk: {out}");
        let out = edit_profile_text(
            "capabilities = {}\n",
            &ProfileChanges {
                shell: Some(Some(true)),
                ..ProfileChanges::default()
            },
        );
        assert!(parse_profile("x", &out).unwrap().capabilities.shell, "{out}");

        // Retired need is omitted by a profile write, preserving
        // unrelated comments and string contents.
        let text = "provider = \"Alpha\"\n\n[capabilities] # caps\nneed = false # old note\n";
        let out = edit_profile_text(text, &ProfileChanges::default());
        let parsed = parse_profile("x", &out).unwrap();
        assert!(!parsed.capabilities.shell, "{out}");
        assert!(!out.contains("need ="), "{out}");
        assert!(out.contains("# old note"), "{out}");
        let text = "provider = \"Alpha\"\nsystem_prompt_extra = \"\"\"\n[capabilities]\nneed = false\n\"\"\"\n";
        let out = edit_profile_text(
            text,
            &ProfileChanges {
                shell: Some(Some(true)),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("x", &out).unwrap();
        assert!(parsed.capabilities.shell, "{out}");
        assert_eq!(
            parsed.system_prompt_extra.as_deref(),
            Some("[capabilities]\nneed = false\n"),
            "{out}"
        );
        assert_eq!(out.matches("[capabilities]").count(), 2, "one real section appended: {out}");
    }

    #[test]
    fn se1_f_omitted_and_explicit_default_capabilities_are_equivalent() {
        let slice = AiSlice::default();
        let providers = providers();
        let resolve = |text: &str| {
            let profile = parse_profile("r", text).unwrap();
            resolve_profile_config(&providers, &slice, &profile).unwrap()
        };
        let omitted = resolve("provider = \"Alpha\"\n");
        assert!(
            omitted.capabilities.shell,
            "the shared resolver's shell default is on"
        );
        for (label, text) in [
            ("shell explicit default", "provider = \"Alpha\"\n[capabilities]\nshell = true\n"),
            (
                "retired need explicit",
                "provider = \"Alpha\"\n[capabilities]\nneed = true\nshell = true\n",
            ),
        ] {
            let explicit = resolve(text);
            assert_eq!(explicit.capabilities, omitted.capabilities, "{label}");
        }
        let changed = resolve("provider = \"Alpha\"\n[capabilities]\nshell = false\n");
        assert_ne!(changed.capabilities, omitted.capabilities);
        assert!(!changed.capabilities.shell);
    }

    #[test]
    fn update_profile_writes_shell_and_retires_need_through_the_transaction() {
        let dir = crate::temp::TestDir::new("gev-c2-update");
        let pdir = dir.join("profiles");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(
            pdir.join("r.toml"),
            "# note\nprovider = \"Alpha\" # keep\n",
        )
        .unwrap();
        let updated = update_profile(
            &pdir,
            "r",
            &ProfileChanges {
                shell: Some(Some(true)),
                ..ProfileChanges::default()
            },
        )
        .unwrap();
        assert!(updated.capabilities.shell);
        let text = std::fs::read_to_string(pdir.join("r.toml")).unwrap();
        assert!(text.contains("shell = true"), "{text}");
        assert!(text.contains("# note"), "{text}");
        assert!(text.contains("provider = \"Alpha\" # keep"), "{text}");
        let updated = update_profile(
            &pdir,
            "r",
            &ProfileChanges {
                shell: Some(None),
                ..ProfileChanges::default()
            },
        )
        .unwrap();
        assert!(!updated.capabilities.shell);
        // A legacy file retires need on its next write.
        std::fs::write(
            pdir.join("legacy.toml"),
            "# keep\nprovider = \"Alpha\"\n[capabilities]\nneed = false\n",
        )
        .unwrap();
        let updated = update_profile(
            &pdir,
            "legacy",
            &ProfileChanges {
                provider: Some(Some("Beta".to_string())),
                ..ProfileChanges::default()
            },
        )
        .unwrap();
        assert_eq!(updated.provider.as_deref(), Some("Beta"));
        let text = std::fs::read_to_string(pdir.join("legacy.toml")).unwrap();
        assert!(!text.contains("need"), "{text}");
        assert!(text.contains("# keep"), "{text}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scalar_append_lands_above_the_capabilities_section() {
        let base = "provider = \"Alpha\"\n\n[capabilities]\nshell = true\n";
        let out = edit_profile_text(
            "[capabilities]\nshell = true\n",
            &ProfileChanges {
                provider: Some(Some("Alpha".to_string())),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("x", &out).unwrap();
        assert_eq!(parsed.provider.as_deref(), Some("Alpha"), "{out}");
        assert!(parsed.capabilities.shell, "{out}");
        for (label, changes, check) in [
            (
                "model",
                ProfileChanges {
                    model: Some(Some("a-9".to_string())),
                    ..ProfileChanges::default()
                },
                "a-9",
            ),
            (
                "prompt",
                ProfileChanges {
                    system_prompt_extra: Some(Some("be terse".to_string())),
                    ..ProfileChanges::default()
                },
                "be terse",
            ),
        ] {
            let out = edit_profile_text(base, &changes);
            let parsed = parse_profile("x", &out).unwrap();
            assert!(parsed.capabilities.shell, "{label}: {out}");
            if label == "model" {
                assert_eq!(parsed.model.as_deref(), Some(check), "{out}");
            } else {
                assert_eq!(parsed.system_prompt_extra.as_deref(), Some(check), "{out}");
            }
        }
        let out = edit_profile_text(
            base,
            &ProfileChanges {
                context_policy: Some(Some(ContextPolicy::Full)),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("x", &out).unwrap();
        assert_eq!(parsed.context_policy, Some(ContextPolicy::Full), "{out}");
        assert!(parsed.capabilities.shell, "{out}");
        let dir = crate::temp::TestDir::new("gev-c2x-scalar");
        let pdir = dir.join("profiles");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(pdir.join("r.toml"), "[capabilities]\nshell = true\n").unwrap();
        let updated = update_profile(
            &pdir,
            "r",
            &ProfileChanges {
                provider: Some(Some("Alpha".to_string())),
                model: Some(Some("a-9".to_string())),
                ..ProfileChanges::default()
            },
        )
        .unwrap();
        assert_eq!(updated.provider.as_deref(), Some("Alpha"));
        assert_eq!(updated.model.as_deref(), Some("a-9"));
        assert!(updated.capabilities.shell);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn record_model_pick_with_capabilities_section() {
        let dir = crate::temp::TestDir::new("gev-c2x-pick");
        let pdir = dir.join("profiles");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(pdir.join("a.toml"), "[capabilities]\nshell = true\n").unwrap();
        let outcome = record_model_pick(&pdir, "a", "Alpha", "a-2")
            .unwrap_or_else(|e| panic!("pick under omitted provider refused: {e:?}"));
        assert_eq!(outcome, ModelPick::ProviderAndModel);
        let loaded = load_profile(&pdir, "a").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
        assert_eq!(loaded.model.as_deref(), Some("a-2"));
        assert!(loaded.capabilities.shell, "the capability survives the pick");
        std::fs::write(
            pdir.join("b.toml"),
            "provider = \"Alpha\"\n\n[capabilities]\nshell = true\n",
        )
        .unwrap();
        let outcome = record_model_pick(&pdir, "b", "Alpha", "a-3")
            .unwrap_or_else(|e| panic!("pick under omitted model refused: {e:?}"));
        assert_eq!(outcome, ModelPick::ModelOnly);
        let loaded = load_profile(&pdir, "b").unwrap();
        assert_eq!(loaded.model.as_deref(), Some("a-3"));
        assert!(loaded.capabilities.shell);
        let before = "provider = \"Beta\"\n\n[capabilities]\nshell = true\n";
        std::fs::write(pdir.join("c.toml"), before).unwrap();
        let outcome = record_model_pick(&pdir, "c", "Alpha", "a-2").unwrap();
        assert_eq!(
            outcome,
            ModelPick::DifferentProvider {
                named: "Beta".to_string()
            }
        );
        assert_eq!(std::fs::read_to_string(pdir.join("c.toml")).unwrap(), before);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn capability_representations_parse_and_edit_in_agreement() {
        let representations = [
            "[\"capabilities\"]\nshell = true\n",
            "['capabilities']\nshell = true\n",
            "[\"capabilit\\u0069es\"]\nshell = true\n",
            "capabilities.shell = true\n",
            "capabilities = { shell = true }\n",
        ];
        for text in representations {
            let parsed = parse_profile("x", text)
                .unwrap_or_else(|e| panic!("representation must parse: {e:?}\n{text}"));
            assert!(parsed.capabilities.shell, "{text}");
            let out = edit_profile_text(
                text,
                &ProfileChanges {
                    shell: Some(Some(false)),
                    ..ProfileChanges::default()
                },
            );
            let parsed = parse_profile("x", &out).unwrap_or_else(|e| {
                panic!("set through the editor broke the representation: {e:?}\n{out}")
            });
            assert!(!parsed.capabilities.shell, "set must take effect:\n{out}");
            let out = edit_profile_text(
                text,
                &ProfileChanges {
                    shell: Some(None),
                    ..ProfileChanges::default()
                },
            );
            let parsed = parse_profile("x", &out).unwrap_or_else(|e| {
                panic!("clear through the editor broke the representation: {e:?}\n{out}")
            });
            assert!(!parsed.capabilities.shell, "clear returns to default:\n{out}");
        }
        assert!(parse_profile("x", "[\"capabilities\"]\nbogus = true\n").is_err());
        assert!(parse_profile("x", "capabilities.bogus = true\n").is_err());
        assert!(parse_profile("x", "capabilities = { bogus = true }\n").is_err());
    }

    #[test]
    fn clearing_capability_preserves_header_comment() {
        let text = "provider = \"Alpha\"\n[capabilities] # why this profile is quiet\nshell = true\n";
        let out = edit_profile_text(
            text,
            &ProfileChanges {
                shell: Some(None),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("x", &out).unwrap();
        assert!(!parsed.capabilities.shell, "cleared ⇒ default disabled: {out}");
        assert!(
            out.contains("# why this profile is quiet"),
            "the header comment survives the clear:\n{out}"
        );
        assert!(!out.contains("[capabilities]"), "no dangling header: {out}");
        let text = "[capabilities] # header note\nshell = true # line note\n";
        let out = edit_profile_text(
            text,
            &ProfileChanges {
                shell: Some(None),
                ..ProfileChanges::default()
            },
        );
        assert!(out.contains("# header note"), "{out}");
        assert!(out.contains("# line note"), "{out}");
        assert!(!parse_profile("x", &out).unwrap().capabilities.shell);
    }

    #[test]
    fn every_profile_ignores_legacy_state() {
        let mut slice = AiSlice::default();
        slice.provider = Some("Beta".to_string());
        slice.set_model("Alpha", "legacy-override");
        let providers = providers();
        // Named profile naming Alpha: profile wins, and
        // the state model override for Alpha is NOT read.
        let profile = parse_profile("r", "provider = \"Alpha\"\n").unwrap();
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert_eq!(cfg.provider_name, "Alpha");
        assert_eq!(cfg.model, "a-1");
        assert_eq!(cfg.profile_name, "r");
        // Named profile with NO fields: intrinsic
        // defaults — first defined provider, its own
        // model, empty prompt, View — despite the state
        // pick naming Beta and ai.toml carrying layers
        // (none here, so prompt/policy defaults show).
        let empty = parse_profile("e", "").unwrap();
        let cfg = resolve_profile_config(&providers, &slice, &empty).unwrap();
        assert_eq!(cfg.provider_name, "Alpha");
        assert_eq!(cfg.model, "a-1");
        assert_eq!(cfg.system_prompt_extra, "");
        assert_eq!(cfg.context_policy, ContextPolicy::View);
        // The default profile uses the same resolution, not the legacy pick.
        let cfg = resolve_profile_config(&providers, &slice, &Profile::builtin_default()).unwrap();
        assert_eq!(cfg.provider_name, "Alpha");
        assert_eq!(cfg.model, "a-1");
        assert_eq!(cfg.profile_name, "default");
    }

    #[test]
    fn closed_regime_unknown_provider_and_model_binding() {
        let slice = AiSlice::default();
        let providers = providers();
        let profile = parse_profile("r", "provider = \"Ghost\"\n").unwrap();
        assert!(resolve_profile_config(&providers, &slice, &profile).is_err());
        // C1.1: --provider switch does not carry the
        // profile's model.
        let profile =
            parse_profile("r", "provider = \"Alpha\"\nmodel = \"a-custom\"\n").unwrap();
        let base = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert_eq!(base.model, "a-custom");
        let switched =
            apply_profile_overrides(&providers, &slice, &profile, &base, Some("Beta"), None)
                .unwrap();
        assert_eq!(switched.provider_name, "Beta");
        assert_eq!(switched.model, "b-1");
        // Explicit --model still wins.
        let switched = apply_profile_overrides(
            &providers,
            &slice,
            &profile,
            &base,
            Some("Beta"),
            Some("explicit-1"),
        )
        .unwrap();
        assert_eq!(switched.model, "explicit-1");
    }

    #[test]
    fn e2_n2_record_model_pick_validates_association_in_the_transaction() {
        // E2/N2: the shared model-pick persistence.
        // The association is decided from the file's
        // contents inside the locked transaction:
        // omitted provider → provider+model written
        // together; matching provider → model alone;
        // a different named provider → nothing
        // written, run-only outcome.
        let base = crate::temp::TestDir::new("gev-e2-n2");
        let dir = base.join("profiles");
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(
            dir.join("omitted.toml"),
            "system_prompt_extra = \"hi\"\n",
        )
        .unwrap();
        let outcome = record_model_pick(&dir, "omitted", "Alpha", "picked-model").unwrap();
        assert_eq!(outcome, ModelPick::ProviderAndModel);
        let loaded = load_profile(&dir, "omitted").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
        assert_eq!(loaded.model.as_deref(), Some("picked-model"));
        assert_eq!(loaded.system_prompt_extra.as_deref(), Some("hi"));

        std::fs::write(dir.join("named.toml"), "provider = \"Alpha\"\n").unwrap();
        let outcome = record_model_pick(&dir, "named", "Alpha", "m2").unwrap();
        assert_eq!(outcome, ModelPick::ModelOnly);
        let loaded = load_profile(&dir, "named").unwrap();
        assert_eq!(loaded.model.as_deref(), Some("m2"));

        std::fs::write(
            dir.join("other.toml"),
            "provider = \"Beta\"\nmodel = \"b-1\"\n",
        )
        .unwrap();
        let outcome = record_model_pick(&dir, "other", "Alpha", "picked-model").unwrap();
        assert_eq!(
            outcome,
            ModelPick::DifferentProvider {
                named: "Beta".to_string()
            }
        );
        let loaded = load_profile(&dir, "other").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Beta"));
        assert_eq!(
            loaded.model.as_deref(),
            Some("b-1"),
            "a run-only pick never lands in the profile"
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn edit_preserves_comments_and_other_fields() {
        let text = "# my note\nprovider = \"Alpha\" # keep me\n# another\ncontext_policy = \"view\"\n";
        let changes = ProfileChanges {
            provider: Some(Some("Beta".to_string())),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(text, &changes);
        assert!(out.contains("# my note"), "{out}");
        assert!(out.contains("# another"), "{out}");
        // Only the value span is replaced: the
        // trailing comment on the edited line is
        // outside the span and survives (E1/B4).
        assert!(out.contains("provider = \"Beta\" # keep me"), "{out}");
        assert!(out.contains("context_policy = \"view\""), "{out}");
        // Clearing removes the line; appending adds one.
        let changes = ProfileChanges {
            context_policy: Some(None),
            system_prompt_extra: Some(Some("be terse".to_string())),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(&out, &changes);
        assert!(!out.contains("context_policy"), "{out}");
        assert!(out.contains("system_prompt_extra = \"be terse\""), "{out}");
    }

    #[test]
    fn edit_multiline_prompt_span() {
        let text = "provider = \"Alpha\"\nsystem_prompt_extra = \"\"\"\nline one\nline two\n\"\"\"\ncontext_policy = \"full\"\n";
        let changes = ProfileChanges {
            system_prompt_extra: Some(Some("short".to_string())),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(text, &changes);
        assert!(out.contains("system_prompt_extra = \"short\""), "{out}");
        assert!(!out.contains("line one"), "{out}");
        assert!(out.contains("context_policy = \"full\""), "{out}");
        let parsed = parse_profile("x", &out).unwrap();
        assert_eq!(parsed.system_prompt_extra.as_deref(), Some("short"));
    }

    // ---- E1 corrective round: B4/B5 reproductions
    // (Hana §11.2), retained as regression tests.

    #[test]
    fn e1_b4_literal_multiline_prompt_is_not_a_field() {
        // A literal multiline prompt CONTAINING a
        // provider-shaped line: switching the provider
        // must change the real provider, clear the
        // model, and leave the prompt byte-identical.
        let text = "provider = \"Alpha\"\nmodel = \"m1\"\nsystem_prompt_extra = '''\nprovider = \"Gamma\"\nbe helpful\n'''\n";
        let changes = ProfileChanges {
            provider: Some(Some("Beta".to_string())),
            model: Some(None),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(text, &changes);
        let parsed = parse_profile("x", &out).unwrap();
        assert_eq!(parsed.provider.as_deref(), Some("Beta"), "{out}");
        assert_eq!(parsed.model, None, "{out}");
        assert_eq!(
            parsed.system_prompt_extra.as_deref(),
            // TOML strips the newline right after the
            // opening ''' — the rest is byte-exact.
            Some("provider = \"Gamma\"\nbe helpful\n"),
            "{out}"
        );
    }

    #[test]
    fn e1_b4_quoted_keys_and_trailing_comments() {
        // Quoted keys are valid TOML: the edit must
        // find them (no duplicate key appended), and a
        // trailing comment on the edited line survives.
        let text = "\"provider\" = \"Alpha\" # the chosen one\n'model' = \"m1\"\n";
        let changes = ProfileChanges {
            provider: Some(Some("Beta".to_string())),
            model: Some(None),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(text, &changes);
        let parsed = parse_profile("x", &out).unwrap();
        assert_eq!(parsed.provider.as_deref(), Some("Beta"), "{out}");
        assert_eq!(parsed.model, None, "{out}");
        assert!(out.contains("# the chosen one"), "{out}");
        assert_eq!(out.matches("provider").count(), 1, "{out}");
    }

    #[test]
    fn e1_b4_multiline_values_replace_and_clear() {
        // Replacing a basic multiline value and
        // clearing a literal multiline value: spans
        // cover exactly the value, neighbours intact.
        let text = "system_prompt_extra = \"\"\"\nfirst\nsecond\n\"\"\"\nprovider = \"Alpha\"\ncontext_policy = \"full\"\n";
        let changes = ProfileChanges {
            system_prompt_extra: Some(Some("short".to_string())),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(text, &changes);
        let parsed = parse_profile("x", &out).unwrap();
        assert_eq!(parsed.system_prompt_extra.as_deref(), Some("short"), "{out}");
        assert_eq!(parsed.provider.as_deref(), Some("Alpha"), "{out}");
        let text2 = "provider = \"Alpha\"\nsystem_prompt_extra = '''\nkeep? no\n'''\nmodel = \"m\"\n";
        let changes = ProfileChanges {
            system_prompt_extra: Some(None),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(text2, &changes);
        let parsed = parse_profile("x", &out).unwrap();
        assert_eq!(parsed.system_prompt_extra, None, "{out}");
        assert_eq!(parsed.provider.as_deref(), Some("Alpha"), "{out}");
        assert_eq!(parsed.model.as_deref(), Some("m"), "{out}");
    }

    #[test]
    fn e2_n3_escaped_quoted_keys_are_manageable() {
        // E2/N3: a quoted key written with TOML
        // unicode escapes is valid TOML and resolves
        // normally, so scoped writes must manage it:
        // the key is decoded to the same field (no
        // duplicate appended, no misleading
        // "duplicate key" refusal), and the key's raw
        // spelling is preserved.
        for text in [
            "\"provid\\u0065r\" = \"Alpha\"\nmodel = \"m1\"\n",
            "\"provid\\U00000065r\" = \"Alpha\"\nmodel = \"m1\"\n",
        ] {
            let changes = ProfileChanges {
                provider: Some(Some("Beta".to_string())),
                model: Some(None),
                ..ProfileChanges::default()
            };
            let out = edit_profile_text(text, &changes);
            let parsed = parse_profile("x", &out)
                .unwrap_or_else(|e| panic!("the edited profile must parse: {e}\n{out}"));
            assert_eq!(parsed.provider.as_deref(), Some("Beta"), "{out}");
            assert_eq!(parsed.model, None, "{out}");
            assert_eq!(
                out.matches("provid").count(),
                1,
                "no duplicate provider key was appended: {out}"
            );
            assert!(
                out.contains("\\u0065") || out.contains("\\U00000065"),
                "the key's raw spelling is preserved: {out}"
            );
        }
        // An escaped quote inside a quoted key of an
        // UNRELATED field must not break the walk.
        let text = "\"provid\\u0065r\" = \"Alpha\"\n";
        let changes = ProfileChanges {
            model: Some(Some("m9".to_string())),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(text, &changes);
        let parsed = parse_profile("x", &out).unwrap();
        assert_eq!(parsed.provider.as_deref(), Some("Alpha"), "{out}");
        assert_eq!(parsed.model.as_deref(), Some("m9"), "{out}");
    }

    #[test]
    fn e2_n3_clearing_a_model_preserves_its_trailing_comment() {
        // E2 (§13.5) / N3: replacement preserved a
        // line's trailing comment but removal deleted
        // it with the line. The comment is unrelated
        // user text: clearing the field leaves it
        // standing as its own comment line.
        let text = "provider = \"Alpha\"\nmodel = \"m1\" # the fast one\ncontext_policy = \"view\"\n";
        let changes = ProfileChanges {
            model: Some(None),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(text, &changes);
        let parsed = parse_profile("x", &out).unwrap();
        assert_eq!(parsed.model, None, "{out}");
        assert_eq!(parsed.provider.as_deref(), Some("Alpha"), "{out}");
        assert!(out.contains("# the fast one"), "the comment survives: {out}");
        assert!(
            out.lines().any(|l| l.trim() == "# the fast one"),
            "the comment stands as its own line: {out}"
        );
    }

    #[test]
    fn e1_b5_symlinked_profiles_dir_is_refused() {
        let base = crate::temp::TestDir::new("gev-e1-b5");
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(
            outside.join("ext.toml"),
            "provider = \"Alpha\"\nsystem_prompt_extra = \"external\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, root.join("profiles")).unwrap();
        if cfg!(not(unix)) {
            return;
        }
        let dir = root.join("profiles");
        // Reads do not follow the symlinked directory.
        assert!(load_profile(&dir, "ext").is_err());
        // Creation does not write through it.
        let profile = Profile {
            name: "newone".to_string(),
            ..Profile::default()
        };
        assert!(create_profile_file(&dir, "newone", &render_profile(&profile, None)).is_err());
        assert!(!outside.join("newone.toml").exists());
        // Enumeration does not surface the external file.
        let entries = list_profiles(&dir);
        assert!(entries.iter().all(|e| e.name() != "ext"));
        std::fs::remove_dir_all(&base).ok();
    }

    #[cfg(windows)]
    #[test]
    fn e2_b5_windows_junction_profiles_dir_is_refused() {
        // E2 (§13.6): the Unix symlink tests above
        // early-return off-Unix, so Windows directory
        // redirections were never natively verified.
        // A junction (`mklink /J`, no administrator
        // needed) standing in for the profiles dir
        // must be refused exactly as a symlinked dir
        // is: reads do not follow it, creation does
        // not write through it, enumeration does not
        // surface its target's files. Runs in the CI
        // Windows leg.
        let base = crate::temp::TestDir::new("gev-e2-b5w");
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(
            outside.join("ext.toml"),
            "provider = \"Alpha\"\nsystem_prompt_extra = \"external\"\n",
        )
        .unwrap();
        let link = root.join("profiles");
        let output = std::process::Command::new("cmd")
            .args([
                "/c",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &outside.to_string_lossy(),
            ])
            .output()
            .expect("mklink runs");
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let dir = root.join("profiles");
        assert!(
            profiles_dir_problem(&dir).is_some(),
            "the junctioned profiles dir is reported as a problem"
        );
        assert!(load_profile(&dir, "ext").is_err());
        let profile = Profile {
            name: "newone".to_string(),
            ..Profile::default()
        };
        assert!(create_profile_file(&dir, "newone", &render_profile(&profile, None)).is_err());
        assert!(!outside.join("newone.toml").exists());
        let entries = list_profiles(&dir);
        assert!(entries.iter().all(|e| e.name() != "ext"));
        // Removing the junction itself does not touch
        // its target.
        std::fs::remove_dir(&link).unwrap();
        assert!(outside.join("ext.toml").exists());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn e1_b5_symlinked_profile_file_is_refused_and_removable() {
        let base = crate::temp::TestDir::new("gev-e1-b5f");
        let dir = base.join("profiles");
        let elsewhere = base.join("elsewhere.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&elsewhere, "provider = \"Alpha\"\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, dir.join("linked.toml")).unwrap();
        if cfg!(not(unix)) {
            return;
        }
        // A symlinked profile file is refused even
        // when its target sits inside the tree.
        assert!(load_profile(&dir, "linked").is_err());
        // Removal unlinks the entry itself; the
        // target is untouched.
        remove_profile(&dir, "linked").unwrap();
        assert!(!dir.join("linked.toml").exists());
        assert!(elsewhere.exists());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn e1_enumeration_surfaces_invalid_and_default_files() {
        let dir = crate::temp::TestDir::new("gev-e1-enum");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("con.toml"), "provider = \"Alpha\"\n").unwrap();
        std::fs::write(dir.join("default.toml"), "provider = \"Alpha\"\n").unwrap();
        let entries = list_profiles(&dir);
        assert!(
            entries.iter().any(|e| matches!(e, ProfileEntry::Malformed { name, .. } if name == "con")),
            "{entries:?}"
        );
        assert!(
            entries.iter().any(|e| matches!(e, ProfileEntry::Valid(p) if p.name == "default")),
            "{entries:?}"
        );
        assert!(
            !entries.iter().any(|e| matches!(e, ProfileEntry::Builtin)),
            "default is enumerated as its ordinary file: {entries:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn e1_explicit_names_are_never_normalized() {
        let mut slice = AiSlice::default();
        slice.profile_cli = Some("research".to_string());
        // Assignment governs when no explicit name.
        assert_eq!(
            active_profile_name(&slice, Frontend::Cli, None).unwrap(),
            "research"
        );
        // An exact explicit name wins.
        assert_eq!(
            active_profile_name(&slice, Frontend::Cli, Some("other")).unwrap(),
            "other"
        );
        // Empty and whitespace-padded explicit names
        // refuse — never trimmed into a selection,
        // never a silent fall-through to the
        // assignment.
        assert!(active_profile_name(&slice, Frontend::Cli, Some("")).is_err());
        assert!(active_profile_name(&slice, Frontend::Cli, Some(" research ")).is_err());
        assert!(active_profile_name(&slice, Frontend::Cli, Some(" ")).is_err());
    }

    #[test]
    fn create_list_remove_round_trip() {
        let dir = crate::temp::TestDir::new("gev-c1-profile");
        let pdir = dir.join("profiles");
        std::fs::create_dir_all(&pdir).unwrap();
        let profile = Profile {
            name: "research".to_string(),
            provider: Some("Alpha".to_string()),
            ..Profile::default()
        };
        create_profile_file(&pdir, "research", &render_profile(&profile, None)).unwrap();
        assert!(matches!(
            create_profile_file(&pdir, "research", &render_profile(&profile, None)),
            Err(ProfileError::AlreadyExists { .. })
        ));
        let loaded = load_profile(&pdir, "research").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
        // Malformed neighbour is listed, not hidden.
        std::fs::write(pdir.join("broken.toml"), "nope = 1\n").unwrap();
        let entries = list_profiles(&pdir);
        assert!(matches!(entries[0], ProfileEntry::Builtin));
        assert!(entries
            .iter()
            .any(|e| matches!(e, ProfileEntry::Malformed { name, .. } if name == "broken")));
        remove_profile(&pdir, "research").unwrap();
        assert!(matches!(
            load_profile(&pdir, "research"),
            Err(ProfileError::NotFound { .. })
        ));
        assert!(matches!(
            remove_profile(&pdir, "default"),
            Err(ProfileError::NotFound { .. })
        ));
        // default is an ordinary profile name for create/remove.
        create_profile_file(&pdir, "default", "").unwrap();
        assert!(load_profile(&pdir, "default").is_ok());
        remove_profile(&pdir, "default").unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    fn fixture(tag: &str) -> (crate::temp::TestDir, PathBuf, PathBuf, PathBuf) {
        let root = crate::temp::TestDir::new(tag);
        let profiles = root.join("profiles");
        let ai = root.join("ai.toml");
        let state = root.join("state.toml");
        (root, profiles, ai, state)
    }

    const PROVIDERS: &str = "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://b/v1\"\nmodel = \"b-1\"\nauth = \"none\"\n";

    #[test]
    fn legacy_ai_toml_profile_fields_migrate_non_destructively_and_idempotently() {
        let (_root, profiles, ai, _state) = fixture("gev-migrate-ai");
        std::fs::create_dir_all(&profiles).unwrap();
        let ai_text = format!(
            "# keep\nprovider = \"Beta\"\nmodel = \"b-custom\"\nsystem_prompt_extra = \"be brief\"\ncontext_policy = \"folded\"\nsfx = \"on\"\n\n{PROVIDERS}"
        );
        std::fs::write(&ai, &ai_text).unwrap();
        let default_file = profiles.join("default.toml");
        assert!(!default_file.exists());

        let loaded = load_profile(&profiles, "default").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Beta"));
        assert_eq!(loaded.model.as_deref(), Some("b-custom"));
        assert_eq!(loaded.system_prompt_extra.as_deref(), Some("be brief"));
        assert_eq!(loaded.context_policy, Some(ContextPolicy::Folded));
        assert!(default_file.exists());

        let ai_after = std::fs::read_to_string(&ai).unwrap();
        let value: toml::Value = toml::from_str(&ai_after).unwrap();
        let table = value.as_table().unwrap();
        for key in ["provider", "model", "system_prompt_extra", "context_policy"] {
            assert!(!table.contains_key(key), "{key} remained: {ai_after}");
        }
        assert_eq!(table.get("sfx").and_then(|v| v.as_str()), Some("on"));
        assert!(ai_after.contains("# keep"), "{ai_after}");
        assert!(ai_after.contains("[[providers]]"), "{ai_after}");

        // Idempotent: another load changes neither file.
        let profile_before = std::fs::read_to_string(&default_file).unwrap();
        let loaded_again = load_profile(&profiles, "default").unwrap();
        assert_eq!(loaded_again, loaded);
        assert_eq!(std::fs::read_to_string(&default_file).unwrap(), profile_before);
        assert_eq!(std::fs::read_to_string(&ai).unwrap(), ai_after);

        // Resolution uses the migrated profile fields.
        let providers = AiProviders::from_toml_str_checked(&ai_after).unwrap();
        let cfg =
            resolve_profile_config(&providers, &AiSlice::default(), &loaded_again).unwrap();
        assert_eq!(cfg.provider_name, "Beta");
        assert_eq!(cfg.model, "b-custom");
        assert_eq!(cfg.system_prompt_extra, "be brief");
        assert_eq!(cfg.context_policy, ContextPolicy::Folded);
    }

    #[test]
    fn existing_default_profile_wins_and_conflicting_legacy_keys_are_kept() {
        let (root, profiles, ai, _state) = fixture("gev-migrate-conflict");
        std::fs::create_dir_all(&profiles).unwrap();
        let default_file = profiles.join("default.toml");
        let existing = "provider = \"Alpha\"\nmodel = \"a-1\"\nsystem_prompt_extra = \"old\"\ncontext_policy = \"folded\"\n";
        std::fs::write(&default_file, existing).unwrap();
        let ai_text = format!(
            "provider = \"Beta\"\nmodel = \"b-custom\"\nsystem_prompt_extra = \"new\"\ncontext_policy = \"full\"\n{PROVIDERS}"
        );
        std::fs::write(&ai, &ai_text).unwrap();

        let loaded = load_profile(&profiles, "default").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
        assert_eq!(loaded.model.as_deref(), Some("a-1"));
        assert_eq!(loaded.system_prompt_extra.as_deref(), Some("old"));
        assert_eq!(loaded.context_policy, Some(ContextPolicy::Folded));
        assert_eq!(std::fs::read_to_string(&default_file).unwrap(), existing);

        let ai_after = std::fs::read_to_string(&ai).unwrap();
        let value: toml::Value = toml::from_str(&ai_after).unwrap();
        let table = value.as_table().unwrap();
        assert_eq!(table.get("provider").and_then(|v| v.as_str()), Some("Beta"));
        assert_eq!(table.get("model").and_then(|v| v.as_str()), Some("b-custom"));
        assert_eq!(
            table.get("system_prompt_extra").and_then(|v| v.as_str()),
            Some("new")
        );
        assert_eq!(
            table.get("context_policy").and_then(|v| v.as_str()),
            Some("full")
        );
        assert!(ai_after.contains("[[providers]]"), "{ai_after}");
        assert!(root.join(PROFILE_MIGRATION_MARKER).is_file());
        let again = load_profile(&profiles, "default").unwrap();
        assert_eq!(again, loaded);
        assert_eq!(std::fs::read_to_string(&default_file).unwrap(), existing);
        assert_eq!(std::fs::read_to_string(&ai).unwrap(), ai_after);
    }

    #[test]
    fn legacy_state_pick_and_model_migrate_and_only_missing_fields_are_filled() {
        let (_root, profiles, ai, state) = fixture("gev-migrate-state");
        std::fs::create_dir_all(&profiles).unwrap();
        let ai_text = format!("system_prompt_extra = \"legacy\"\n{PROVIDERS}");
        std::fs::write(&ai, ai_text).unwrap();
        std::fs::write(
            &state,
            "ai_provider = \"Beta\"\n\n[ai_models]\n\"Beta\" = \"b-override\"\n\"Alpha\" = \"a-override\"\n",
        )
        .unwrap();
        let state_before = std::fs::read_to_string(&state).unwrap();

        let loaded = load_profile(&profiles, "default").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Beta"));
        assert_eq!(loaded.model.as_deref(), Some("b-override"));
        assert_eq!(loaded.system_prompt_extra.as_deref(), Some("legacy"));
        assert_eq!(
            std::fs::read_to_string(&state).unwrap(),
            state_before,
            "migration leaves the legacy state source intact"
        );
        let ai_after = std::fs::read_to_string(&ai).unwrap();
        assert!(!ai_after.contains("system_prompt_extra"), "{ai_after}");

        // A profile provider already present is not overwritten by a
        // conflicting legacy state pick; its missing model can still
        // receive a state override keyed by that provider. Use a fresh
        // root so the one-time migration marker is not already present.
        let (_root2, profiles2, ai2, state2) = fixture("gev-migrate-state-conflict");
        std::fs::create_dir_all(&profiles2).unwrap();
        std::fs::write(profiles2.join("default.toml"), "provider = \"Alpha\"\n").unwrap();
        std::fs::write(&ai2, format!("{PROVIDERS}")).unwrap();
        std::fs::write(
            &state2,
            "ai_provider = \"Alpha\"\n\n[ai_models]\n\"Alpha\" = \"a-state\"\n",
        )
        .unwrap();
        let loaded = load_profile(&profiles2, "default").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
        assert_eq!(loaded.model.as_deref(), Some("a-state"));
    }

    #[test]
    fn delete_recreate_and_blank_create_default_do_not_resurrect_legacy() {
        let (root, profiles, ai, state) = fixture("gev-migrate-no-resurrect");
        std::fs::create_dir_all(&profiles).unwrap();
        std::fs::write(
            &ai,
            format!(
                "provider = \"Beta\"\nmodel = \"b-custom\"\nsystem_prompt_extra = \"be brief\"\ncontext_policy = \"folded\"\n{PROVIDERS}"
            ),
        )
        .unwrap();
        std::fs::write(
            &state,
            "ai_provider = \"Beta\"\n\n[ai_models]\n\"Beta\" = \"b-state\"\n",
        )
        .unwrap();

        let migrated = load_profile(&profiles, "default").unwrap();
        assert_eq!(migrated.provider.as_deref(), Some("Beta"));
        assert_eq!(migrated.model.as_deref(), Some("b-state"));
        assert_eq!(migrated.system_prompt_extra.as_deref(), Some("be brief"));
        assert_eq!(migrated.context_policy, Some(ContextPolicy::Folded));
        assert!(root.join(PROFILE_MIGRATION_MARKER).is_file());
        let default_file = profiles.join("default.toml");
        assert!(default_file.is_file());

        // Deleting the profile file leaves the virtual empty default,
        // not a re-migration from the still-present legacy state pick.
        std::fs::remove_file(&default_file).unwrap();
        let missing = load_profile(&profiles, "default").unwrap();
        assert_eq!(missing.provider, None);
        assert_eq!(missing.model, None);
        assert_eq!(missing.system_prompt_extra, None);
        assert_eq!(missing.context_policy, None);
        assert!(!default_file.exists(), "a load must not recreate the deleted file");

        // Creating a blank default file stays blank on every load.
        std::fs::write(&default_file, "").unwrap();
        let blank = load_profile(&profiles, "default").unwrap();
        assert_eq!(blank.provider, None);
        assert_eq!(blank.model, None);
        assert_eq!(blank.system_prompt_extra, None);
        assert_eq!(blank.context_policy, None);
        assert_eq!(std::fs::read_to_string(&default_file).unwrap(), "");
        assert_eq!(load_profile(&profiles, "default").unwrap(), blank);
        assert_eq!(std::fs::read_to_string(&default_file).unwrap(), "");
    }

    #[test]
    fn cleared_provider_model_and_prompt_stay_cleared_after_migration() {
        let (root, profiles, ai, state) = fixture("gev-migrate-clear");
        std::fs::create_dir_all(&profiles).unwrap();
        let default_file = profiles.join("default.toml");
        std::fs::write(
            &default_file,
            "provider = \"Alpha\"\nmodel = \"a-1\"\nsystem_prompt_extra = \"old\"\n",
        )
        .unwrap();
        std::fs::write(
            &ai,
            format!(
                "provider = \"Beta\"\nmodel = \"b-custom\"\nsystem_prompt_extra = \"new\"\ncontext_policy = \"full\"\n{PROVIDERS}"
            ),
        )
        .unwrap();
        std::fs::write(
            &state,
            "ai_provider = \"Beta\"\n\n[ai_models]\n\"Beta\" = \"b-state\"\n",
        )
        .unwrap();

        let migrated = load_profile(&profiles, "default").unwrap();
        assert_eq!(migrated.provider.as_deref(), Some("Alpha"));
        assert!(root.join(PROFILE_MIGRATION_MARKER).is_file());

        update_profile(
            &profiles,
            "default",
            &ProfileChanges {
                system_prompt_extra: Some(None),
                ..ProfileChanges::default()
            },
        )
        .unwrap();
        update_profile(
            &profiles,
            "default",
            &ProfileChanges {
                model: Some(None),
                ..ProfileChanges::default()
            },
        )
        .unwrap();
        update_profile(
            &profiles,
            "default",
            &ProfileChanges {
                provider: Some(None),
                ..ProfileChanges::default()
            },
        )
        .unwrap();

        let cleared = load_profile(&profiles, "default").unwrap();
        assert_eq!(cleared.provider, None);
        assert_eq!(cleared.model, None);
        assert_eq!(cleared.system_prompt_extra, None);
        assert_eq!(load_profile(&profiles, "default").unwrap(), cleared);
        let ai_after = std::fs::read_to_string(&ai).unwrap();
        let table: toml::Value = toml::from_str(&ai_after).unwrap();
        let table = table.as_table().unwrap();
        assert_eq!(table.get("provider").and_then(|v| v.as_str()), Some("Beta"));
        assert_eq!(table.get("model").and_then(|v| v.as_str()), Some("b-custom"));
        assert_eq!(
            table.get("system_prompt_extra").and_then(|v| v.as_str()),
            Some("new")
        );
    }
}

#[cfg(test)]
mod nt1_step4_profile_tests {
    use super::*;

    fn providers() -> AiProviders {
        AiProviders::from_toml_str(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://b/v1\"\nmodel = \"b-1\"\nauth = \"none\"\n",
        )
    }

    #[test]
    fn inline_output_defaults_apply_to_builtin_and_omitted_named_profiles() {
        let slice = AiSlice::default();
        let providers = providers();
        let builtin = resolve_profile_config(&providers, &slice, &Profile::builtin_default())
            .unwrap();
        assert_eq!(
            builtin.max_inline_output_bytes,
            DEFAULT_MAX_INLINE_OUTPUT_BYTES
        );
        assert_eq!(
            builtin.max_inline_output_lines,
            DEFAULT_MAX_INLINE_OUTPUT_LINES
        );
        for text in ["", "provider = \"Alpha\"\n", "context_policy = \"full\"\n"] {
            let profile = parse_profile("r", text).unwrap();
            assert_eq!(profile.max_inline_output_bytes, None);
            assert_eq!(profile.max_inline_output_lines, None);
            let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
            assert_eq!(
                cfg.max_inline_output_bytes,
                DEFAULT_MAX_INLINE_OUTPUT_BYTES
            );
            assert_eq!(
                cfg.max_inline_output_lines,
                DEFAULT_MAX_INLINE_OUTPUT_LINES
            );
        }
        assert_eq!(DEFAULT_MAX_INLINE_OUTPUT_BYTES, 50 * 1024);
        assert_eq!(DEFAULT_MAX_INLINE_OUTPUT_LINES, 2_000);
    }

    #[test]
    fn inline_output_custom_values_resolve_render_capture_and_edit() {
        let slice = AiSlice::default();
        let providers = providers();
        let profile = parse_profile(
            "r",
            "provider = \"Alpha\"\nmax_inline_output_bytes = 1234\nmax_inline_output_lines = 17\n",
        )
        .unwrap();
        assert_eq!(profile.max_inline_output_bytes, Some(1234));
        assert_eq!(profile.max_inline_output_lines, Some(17));
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert_eq!(cfg.max_inline_output_bytes, 1234);
        assert_eq!(cfg.max_inline_output_lines, 17);
        let switched =
            apply_profile_overrides(&providers, &slice, &profile, &cfg, Some("Beta"), None)
                .unwrap();
        assert_eq!(switched.max_inline_output_bytes, 1234);
        assert_eq!(switched.max_inline_output_lines, 17);
        let blocked_profile = parse_profile(
            "r",
            "provider = \"Ghost\"\nmax_inline_output_bytes = 777\nmax_inline_output_lines = 9\n",
        )
        .unwrap();
        assert!(resolve_profile_config(&providers, &slice, &blocked_profile).is_err());

        let rendered = render_profile(&profile, None);
        assert!(rendered.contains("max_inline_output_bytes = 1234"), "{rendered}");
        assert!(rendered.contains("max_inline_output_lines = 17"), "{rendered}");
        assert_eq!(parse_profile("r", &rendered).unwrap(), profile);
        let capture = render_capture(&profile, None);
        assert!(capture.contains("max_inline_output_bytes = 1234"), "{capture}");
        assert!(capture.contains("max_inline_output_lines = 17"), "{capture}");
        let default_capture = render_capture(&Profile::builtin_default(), None);
        assert!(
            default_capture.contains("max_inline_output_bytes = 51200"),
            "{default_capture}"
        );
        assert!(
            default_capture.contains("max_inline_output_lines = 2000"),
            "{default_capture}"
        );
        let template = profile_template("r");
        assert!(template.contains("# max_inline_output_bytes = 51200"), "{template}");
        assert!(template.contains("# max_inline_output_lines = 2000"), "{template}");
        assert!(parse_profile("r", &template).is_ok());

        let text = "# keep\nprovider = \"Alpha\" # note\nmax_inline_output_bytes = 51200 # bytes\n";
        let edited = edit_profile_text(
            text,
            &ProfileChanges {
                max_inline_output_bytes: Some(Some(640)),
                max_inline_output_lines: Some(Some(12)),
                ..ProfileChanges::default()
            },
        );
        assert!(edited.contains("# keep"), "{edited}");
        assert!(edited.contains("max_inline_output_bytes = 640 # bytes"), "{edited}");
        let parsed = parse_profile("x", &edited).unwrap();
        assert_eq!(parsed.max_inline_output_bytes, Some(640));
        assert_eq!(parsed.max_inline_output_lines, Some(12));
        let cleared = edit_profile_text(
            &edited,
            &ProfileChanges {
                max_inline_output_bytes: Some(None),
                max_inline_output_lines: Some(None),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("x", &cleared).unwrap();
        assert_eq!(parsed.max_inline_output_bytes, None);
        assert_eq!(parsed.max_inline_output_lines, None);
        assert!(!cleared.contains("max_inline_output_bytes ="), "{cleared}");

        // Hard safety bounds themselves are accepted; one past is rejected.
        assert!(parse_profile(
            "x",
            &format!(
                "max_inline_output_bytes = {HARD_MAX_INLINE_OUTPUT_BYTES}\nmax_inline_output_lines = {HARD_MAX_INLINE_OUTPUT_LINES}\n"
            )
        )
        .is_ok());
    }

    #[test]
    fn inline_output_invalid_values_reject_explicitly() {
        let invalid = [
            ("max_inline_output_bytes", "0"),
            ("max_inline_output_bytes", "-1"),
            ("max_inline_output_bytes", "\"51200\""),
            ("max_inline_output_bytes", "51200.5"),
            ("max_inline_output_bytes", "true"),
            (
                "max_inline_output_bytes",
                &(HARD_MAX_INLINE_OUTPUT_BYTES + 1).to_string(),
            ),
            ("max_inline_output_lines", "0"),
            ("max_inline_output_lines", "-1"),
            ("max_inline_output_lines", "\"2000\""),
            ("max_inline_output_lines", "1.5"),
            ("max_inline_output_lines", "false"),
            (
                "max_inline_output_lines",
                &(HARD_MAX_INLINE_OUTPUT_LINES + 1).to_string(),
            ),
        ];
        for (key, value) in invalid {
            let err = parse_profile("x", &format!("{key} = {value}\n")).unwrap_err();
            let text = err.to_string();
            assert!(text.contains(key), "{key} = {value}: {text}");
            assert!(
                text.contains("malformed") && text.contains("positive integer")
                    || text.contains("greater than 0")
                    || text.contains("hard safety limit"),
                "{key} = {value}: {text}"
            );
        }
    }

    #[test]
    fn parallel_shell_limit_defaults_range_and_strict_validation() {
        let slice = AiSlice::default();
        let providers = providers();
        let builtin = resolve_profile_config(&providers, &slice, &Profile::builtin_default())
            .unwrap();
        assert_eq!(
            builtin.max_parallel_shell_calls,
            DEFAULT_MAX_PARALLEL_SHELL_CALLS
        );
        assert_eq!(DEFAULT_MAX_PARALLEL_SHELL_CALLS, 10);
        assert_eq!(HARD_MAX_PARALLEL_SHELL_CALLS, 32);
        for text in ["", "provider = \"Alpha\"\n"] {
            let profile = parse_profile("r", text).unwrap();
            assert_eq!(profile.max_parallel_shell_calls, None);
            let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
            assert_eq!(cfg.max_parallel_shell_calls, 10);
        }
        for value in [1usize, 10, 32] {
            let text = format!("provider = \"Alpha\"\nmax_parallel_shell_calls = {value}\n");
            let profile = parse_profile("r", &text).unwrap();
            assert_eq!(profile.max_parallel_shell_calls, Some(value));
            let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
            assert_eq!(cfg.max_parallel_shell_calls, value);
            let rendered = render_profile(&profile, None);
            assert!(rendered.contains(&format!("max_parallel_shell_calls = {value}")), "{rendered}");
            assert_eq!(parse_profile("r", &rendered).unwrap(), profile);
            let capture = render_capture(&profile, None);
            assert!(capture.contains(&format!("max_parallel_shell_calls = {value}")), "{capture}");
        }
        let default_capture = render_capture(&Profile::builtin_default(), None);
        assert!(default_capture.contains("max_parallel_shell_calls = 10"), "{default_capture}");
        let template = profile_template("r");
        assert!(template.contains("# max_parallel_shell_calls = 10"), "{template}");
        assert!(parse_profile("r", &template).is_ok());

        let edited = edit_profile_text(
            "provider = \"Alpha\" # keep\n",
            &ProfileChanges {
                max_parallel_shell_calls: Some(Some(4)),
                ..ProfileChanges::default()
            },
        );
        assert!(edited.contains("# keep"), "{edited}");
        assert!(edited.contains("max_parallel_shell_calls = 4"), "{edited}");
        let parsed = parse_profile("r", &edited).unwrap();
        assert_eq!(parsed.max_parallel_shell_calls, Some(4));
        let cleared = edit_profile_text(
            &edited,
            &ProfileChanges {
                max_parallel_shell_calls: Some(None),
                ..ProfileChanges::default()
            },
        );
        assert!(!cleared.contains("max_parallel_shell_calls ="), "{cleared}");
        assert_eq!(parse_profile("r", &cleared).unwrap().max_parallel_shell_calls, None);

        for invalid in [
            "0", "-1", "\"10\"", "10.5", "true", "false", "33", "64", "999999999999999999999",
        ] {
            let err = parse_profile(
                "x",
                &format!("provider = \"Alpha\"\nmax_parallel_shell_calls = {invalid}\n"),
            )
            .unwrap_err();
            let text = err.to_string();
            assert!(text.contains("max_parallel_shell_calls"), "{invalid}: {text}");
            assert!(text.contains("malformed"), "{invalid}: {text}");
        }
    }

    #[test]
    fn context_window_resolution_follows_profile_model_override() {
        let providers = AiProviders::from_toml_str_checked(concat!(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n",
            "[[providers]]\nname = \"Beta\"\nbase_url = \"http://b/v1\"\nmodel = \"b-1\"\nauth = \"none\"\n\n",
            "[[models]]\nprovider = \"Alpha\"\nmodel = \"a-1\"\ncontext_window = 1000\n\n",
            "[[models]]\nprovider = \"Alpha\"\nmodel = \"a-2\"\ncontext_window = 2000\n\n",
            "[[models]]\nprovider = \"Beta\"\nmodel = \"b-1\"\ncontext_window = 3000\n",
        ))
        .unwrap();
        let slice = AiSlice::default();
        let default_cfg =
            resolve_profile_config(&providers, &slice, &Profile::builtin_default()).unwrap();
        assert_eq!(default_cfg.context_window, Some(1000));

        let profile = Profile {
            name: "work".to_string(),
            provider: Some("Alpha".to_string()),
            model: Some("a-2".to_string()),
            ..Profile::default()
        };
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert_eq!(cfg.model, "a-2");
        assert_eq!(cfg.context_window, Some(2000));

        // An invocation-local model override changes which entry matches.
        let same_provider =
            apply_profile_overrides(&providers, &slice, &profile, &cfg, Some("Alpha"), Some("a-1"))
                .unwrap();
        assert_eq!(same_provider.context_window, Some(1000));
        let other_provider =
            apply_profile_overrides(&providers, &slice, &profile, &cfg, Some("Beta"), None)
                .unwrap();
        assert_eq!(other_provider.context_window, Some(3000));

        // A pair with no declaration resolves to no known window.
        let unknown =
            apply_profile_overrides(&providers, &slice, &profile, &cfg, Some("Alpha"), Some("a-9"))
                .unwrap();
        assert_eq!(unknown.context_window, None);
    }

    #[test]
    fn named_profile_resolution_carries_global_sfx() {
        let providers = AiProviders::from_toml_str(concat!(
            "sfx = \"on\"\n",
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n",
            "[[providers]]\nname = \"Beta\"\nbase_url = \"http://b/v1\"\nmodel = \"b-1\"\nauth = \"none\"\n",
        ));
        let slice = AiSlice::default();
        let builtin = resolve_profile_config(&providers, &slice, &Profile::builtin_default())
            .unwrap();
        assert!(builtin.sfx, "default profile carries global sfx");
        let profile = Profile {
            name: "work".to_string(),
            provider: Some("Alpha".to_string()),
            ..Profile::default()
        };
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert!(cfg.sfx, "named profile resolution copies global sfx");
        let switched =
            apply_profile_overrides(&providers, &slice, &profile, &cfg, Some("Beta"), None)
                .unwrap();
        assert!(switched.sfx, "named profile provider override copies global sfx");
    }

    #[test]
    fn context_management_profile_settings_defaults_validation_render_and_edit() {
        let slice = AiSlice::default();
        let providers = providers();
        let builtin = resolve_profile_config(&providers, &slice, &Profile::builtin_default())
            .unwrap();
        assert_eq!(builtin.checkpoint_activation_percent, 7);
        assert_eq!(builtin.checkpoint_interval_rounds, 5);
        assert_eq!(builtin.collapse_trigger_percent, 50);
        assert_eq!(builtin.collapse_target_percent, 40);
        let omitted = parse_profile("r", "provider = \"Alpha\"\n").unwrap();
        assert_eq!(omitted.checkpoint_activation_percent, None);
        assert_eq!(omitted.checkpoint_interval_rounds, None);
        assert_eq!(omitted.collapse_trigger_percent, None);
        assert_eq!(omitted.collapse_target_percent, None);
        let resolved = resolve_profile_config(&providers, &slice, &omitted).unwrap();
        assert_eq!(resolved.checkpoint_activation_percent, 7);
        assert_eq!(resolved.checkpoint_interval_rounds, 5);
        assert_eq!(resolved.collapse_trigger_percent, 50);
        assert_eq!(resolved.collapse_target_percent, 40);

        let text = "provider = \"Alpha\"\ncheckpoint_activation_percent = 12\ncheckpoint_interval_rounds = 3\ncollapse_trigger_percent = 60\ncollapse_target_percent = 45\n";
        let profile = parse_profile("r", text).unwrap();
        assert_eq!(profile.checkpoint_activation_percent, Some(12));
        assert_eq!(profile.checkpoint_interval_rounds, Some(3));
        assert_eq!(profile.collapse_trigger_percent, Some(60));
        assert_eq!(profile.collapse_target_percent, Some(45));
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert_eq!(cfg.checkpoint_activation_percent, 12);
        assert_eq!(cfg.checkpoint_interval_rounds, 3);
        assert_eq!(cfg.collapse_trigger_percent, 60);
        assert_eq!(cfg.collapse_target_percent, 45);
        let rendered = render_profile(&profile, None);
        for expected in [
            "checkpoint_activation_percent = 12",
            "checkpoint_interval_rounds = 3",
            "collapse_trigger_percent = 60",
            "collapse_target_percent = 45",
        ] {
            assert!(rendered.contains(expected), "{rendered}");
        }
        assert_eq!(parse_profile("r", &rendered).unwrap(), profile);
        let capture = render_capture(&Profile::builtin_default(), None);
        for expected in [
            "checkpoint_activation_percent = 7",
            "checkpoint_interval_rounds = 5",
            "collapse_trigger_percent = 50",
            "collapse_target_percent = 40",
        ] {
            assert!(capture.contains(expected), "{capture}");
        }
        let template = profile_template("r");
        for expected in [
            "# checkpoint_activation_percent = 7",
            "# checkpoint_interval_rounds = 5",
            "# collapse_trigger_percent = 50",
            "# collapse_target_percent = 40",
        ] {
            assert!(template.contains(expected), "{template}");
        }
        assert!(parse_profile("r", &template).is_ok());

        let edited = edit_profile_text(
            "provider = \"Alpha\" # keep\n",
            &ProfileChanges {
                checkpoint_activation_percent: Some(Some(20)),
                checkpoint_interval_rounds: Some(Some(2)),
                collapse_trigger_percent: Some(Some(70)),
                collapse_target_percent: Some(Some(30)),
                ..ProfileChanges::default()
            },
        );
        assert!(edited.contains("# keep"), "{edited}");
        let parsed = parse_profile("r", &edited).unwrap();
        assert_eq!(parsed.checkpoint_activation_percent, Some(20));
        assert_eq!(parsed.checkpoint_interval_rounds, Some(2));
        assert_eq!(parsed.collapse_trigger_percent, Some(70));
        assert_eq!(parsed.collapse_target_percent, Some(30));
        let cleared = edit_profile_text(
            &edited,
            &ProfileChanges {
                checkpoint_activation_percent: Some(None),
                checkpoint_interval_rounds: Some(None),
                collapse_trigger_percent: Some(None),
                collapse_target_percent: Some(None),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("r", &cleared).unwrap();
        assert_eq!(parsed.checkpoint_activation_percent, None);
        assert_eq!(parsed.checkpoint_interval_rounds, None);
        assert_eq!(parsed.collapse_trigger_percent, None);
        assert_eq!(parsed.collapse_target_percent, None);

        for key in [
            "checkpoint_activation_percent",
            "collapse_trigger_percent",
            "collapse_target_percent",
        ] {
            for invalid in ["0", "100", "-1", "\"7\"", "7.5", "true", "999999999999999999999"] {
                let err = parse_profile("x", &format!("{key} = {invalid}\n")).unwrap_err();
                let text = err.to_string();
                assert!(text.contains(key), "{key}={invalid}: {text}");
                assert!(text.contains("1..=99") || text.contains("malformed"), "{text}");
            }
        }
        for invalid in ["0", "-1", "\"5\"", "5.5", "true", "999999999999999999999"] {
            let err = parse_profile(
                "x",
                &format!("checkpoint_interval_rounds = {invalid}\n"),
            )
            .unwrap_err();
            let text = err.to_string();
            assert!(text.contains("checkpoint_interval_rounds"), "{invalid}: {text}");
            assert!(text.contains("positive integer") || text.contains("malformed"), "{text}");
        }
        for (text, target, trigger) in [
            (
                "collapse_target_percent = 50\ncollapse_trigger_percent = 50\n",
                "collapse_target_percent",
                "collapse_trigger_percent",
            ),
            (
                "collapse_target_percent = 60\ncollapse_trigger_percent = 40\n",
                "collapse_target_percent",
                "collapse_trigger_percent",
            ),
            (
                "collapse_target_percent = 60\n",
                "collapse_target_percent",
                "collapse_trigger_percent",
            ),
            (
                "collapse_trigger_percent = 30\n",
                "collapse_target_percent",
                "collapse_trigger_percent",
            ),
        ] {
            let err = parse_profile("x", text).unwrap_err().to_string();
            assert!(err.contains(target), "{text}: {err}");
            assert!(err.contains(trigger), "{text}: {err}");
        }
    }

    #[test]
    fn textual_tool_calls_profile_setting_validates_and_resolves() {
        let profile = parse_profile(
            "t",
            "provider = \"Alpha\"\ntextual_tool_calls = \"execute\"\n",
        )
        .unwrap();
        assert_eq!(profile.textual_tool_calls, Some(true));
        let rendered = render_profile(&profile, None);
        assert!(rendered.contains("textual_tool_calls = \"execute\""), "{rendered}");
        let err = parse_profile("t", "provider = \"Alpha\"\ntextual_tool_calls = \"yes\"\n")
            .unwrap_err()
            .to_string();
        assert!(err.contains("textual_tool_calls"), "{err}");
    }

    #[test]
    fn reasoning_lines_profile_setting_validates_and_resolves() {
        let slice = AiSlice::default();
        let providers = providers();
        let builtin =
            resolve_profile_config(&providers, &slice, &Profile::builtin_default()).unwrap();
        assert_eq!(builtin.reasoning_lines, 0);
        for value in [0u64, 3, 11] {
            let text = format!("provider = \"Alpha\"\nreasoning_lines = {value}\n");
            let profile = parse_profile("r", &text).unwrap();
            assert_eq!(profile.reasoning_lines, Some(value));
            let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
            assert_eq!(cfg.reasoning_lines, value);
            let rendered = render_profile(&profile, None);
            assert!(rendered.contains(&format!("reasoning_lines = {value}")), "{rendered}");
            assert_eq!(parse_profile("r", &rendered).unwrap(), profile);
        }
        for invalid in ["-1", "12", "\"3\"", "1.5", "true"] {
            let text = format!("provider = \"Alpha\"\nreasoning_lines = {invalid}\n");
            let err = parse_profile("r", &text).unwrap_err().to_string();
            assert!(err.contains("reasoning_lines"), "{text}: {err}");
        }
        let template = profile_template("r");
        assert!(template.contains("# reasoning_lines = 0"), "{template}");
        assert!(parse_profile("r", &template).is_ok());
    }

    #[test]
    fn session_timing_profile_settings_validate_resolve_render_and_edit() {
        let slice = AiSlice::default();
        let providers = providers();
        let builtin =
            resolve_profile_config(&providers, &slice, &Profile::builtin_default()).unwrap();
        // Both timing settings are off by default, both intervals mean
        // "every round".
        assert!(!builtin.session_active_time);
        assert_eq!(builtin.session_active_time_rounds, 1);
        assert!(!builtin.wall_clock_timestamp);
        assert_eq!(builtin.wall_clock_timestamp_rounds, 1);

        let omitted = parse_profile("r", "provider = \"Alpha\"\n").unwrap();
        assert_eq!(omitted.session_active_time, None);
        assert_eq!(omitted.session_active_time_rounds, None);
        assert_eq!(omitted.wall_clock_timestamp, None);
        assert_eq!(omitted.wall_clock_timestamp_rounds, None);

        let text = "provider = \"Alpha\"\nsession_active_time = \"on\"\nsession_active_time_rounds = 3\nwall_clock_timestamp = \"off\"\nwall_clock_timestamp_rounds = 7\n";
        let profile = parse_profile("r", text).unwrap();
        assert_eq!(profile.session_active_time, Some(true));
        assert_eq!(profile.session_active_time_rounds, Some(3));
        assert_eq!(profile.wall_clock_timestamp, Some(false));
        assert_eq!(profile.wall_clock_timestamp_rounds, Some(7));
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert!(cfg.session_active_time);
        assert_eq!(cfg.session_active_time_rounds, 3);
        assert!(!cfg.wall_clock_timestamp);
        assert_eq!(cfg.wall_clock_timestamp_rounds, 7);
        let rendered = render_profile(&profile, None);
        for expected in [
            "session_active_time = \"on\"",
            "session_active_time_rounds = 3",
            "wall_clock_timestamp = \"off\"",
            "wall_clock_timestamp_rounds = 7",
        ] {
            assert!(rendered.contains(expected), "{rendered}");
        }
        assert_eq!(parse_profile("r", &rendered).unwrap(), profile);

        // Intervals must be positive integers.
        for invalid in ["0", "-1", "\"3\"", "1.5", "true"] {
            for key in ["session_active_time_rounds", "wall_clock_timestamp_rounds"] {
                let text = format!("provider = \"Alpha\"\n{key} = {invalid}\n");
                let err = parse_profile("r", &text).unwrap_err().to_string();
                assert!(err.contains(key), "{text}: {err}");
            }
        }
        for key in ["session_active_time", "wall_clock_timestamp"] {
            let text = format!("provider = \"Alpha\"\n{key} = \"yes\"\n");
            let err = parse_profile("r", &text).unwrap_err().to_string();
            assert!(err.contains(key), "{text}: {err}");
        }

        let template = profile_template("r");
        for expected in [
            "# session_active_time = \"off\"",
            "# session_active_time_rounds = 1",
            "# wall_clock_timestamp = \"off\"",
            "# wall_clock_timestamp_rounds = 1",
        ] {
            assert!(template.contains(expected), "{template}");
        }
        assert!(parse_profile("r", &template).is_ok());

        let edited = edit_profile_text(
            "provider = \"Alpha\" # keep\n",
            &ProfileChanges {
                session_active_time: Some(Some(true)),
                session_active_time_rounds: Some(Some(4)),
                wall_clock_timestamp: Some(Some(true)),
                wall_clock_timestamp_rounds: Some(None),
                ..ProfileChanges::default()
            },
        );
        assert!(edited.contains("# keep"), "{edited}");
        let parsed = parse_profile("r", &edited).unwrap();
        assert_eq!(parsed.session_active_time, Some(true));
        assert_eq!(parsed.session_active_time_rounds, Some(4));
        assert_eq!(parsed.wall_clock_timestamp, Some(true));
        assert_eq!(parsed.wall_clock_timestamp_rounds, None);
        // The capture round-trips both pairs at their effective defaults.
        let capture = render_capture(&Profile::builtin_default(), None);
        for expected in [
            "session_active_time = \"off\"",
            "session_active_time_rounds = 1",
            "wall_clock_timestamp = \"off\"",
            "wall_clock_timestamp_rounds = 1",
        ] {
            assert!(capture.contains(expected), "{capture}");
        }
    }

    #[test]
    fn collapse_protect_recent_segments_profile_setting_validates_resolves_renders_and_edits() {
        let slice = AiSlice::default();
        let providers = providers();
        let builtin =
            resolve_profile_config(&providers, &slice, &Profile::builtin_default()).unwrap();
        assert_eq!(builtin.collapse_protect_recent_segments, 1);
        let omitted = parse_profile("r", "provider = \"Alpha\"\n").unwrap();
        assert_eq!(omitted.collapse_protect_recent_segments, None);
        let resolved = resolve_profile_config(&providers, &slice, &omitted).unwrap();
        assert_eq!(resolved.collapse_protect_recent_segments, 1);

        for value in [0u64, 3, 99] {
            let text = format!(
                "provider = \"Alpha\"\ncollapse_protect_recent_segments = {value}\n"
            );
            let profile = parse_profile("r", &text).unwrap();
            assert_eq!(profile.collapse_protect_recent_segments, Some(value));
            let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
            assert_eq!(cfg.collapse_protect_recent_segments, value);
            let rendered = render_profile(&profile, None);
            assert!(
                rendered.contains(&format!("collapse_protect_recent_segments = {value}")),
                "{rendered}"
            );
            assert_eq!(parse_profile("r", &rendered).unwrap(), profile);
            let mut manual = AiConfig::default();
            profile.apply_limits(&mut manual);
            assert_eq!(manual.collapse_protect_recent_segments, value);
        }
        let capture = render_capture(&Profile::builtin_default(), None);
        assert!(
            capture.contains("collapse_protect_recent_segments = 1"),
            "{capture}"
        );
        let template = profile_template("r");
        assert!(
            template.contains("# collapse_protect_recent_segments = 1"),
            "{template}"
        );
        assert!(parse_profile("r", &template).is_ok());

        let edited = edit_profile_text(
            "provider = \"Alpha\" # keep\n",
            &ProfileChanges {
                collapse_protect_recent_segments: Some(Some(5)),
                ..ProfileChanges::default()
            },
        );
        assert!(edited.contains("# keep"), "{edited}");
        let parsed = parse_profile("r", &edited).unwrap();
        assert_eq!(parsed.collapse_protect_recent_segments, Some(5));
        let cleared = edit_profile_text(
            &edited,
            &ProfileChanges {
                collapse_protect_recent_segments: Some(None),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("r", &cleared).unwrap();
        assert_eq!(parsed.collapse_protect_recent_segments, None);

        for invalid in ["-1", "\"1\"", "1.5", "true"] {
            let err = parse_profile(
                "x",
                &format!("collapse_protect_recent_segments = {invalid}\n"),
            )
            .unwrap_err()
            .to_string();
            assert!(err.contains("collapse_protect_recent_segments"), "{invalid}: {err}");
            assert!(err.contains("non-negative integer"), "{invalid}: {err}");
        }
    }

    #[test]
    fn context_management_profile_setting_validates_resolves_renders_and_edits() {
        let slice = AiSlice::default();
        let providers = providers();
        let builtin = resolve_profile_config(&providers, &slice, &Profile::builtin_default())
            .unwrap();
        assert_eq!(builtin.context_management, ContextManagement::Checkpoint);
        let omitted = parse_profile("r", "provider = \"Alpha\"\n").unwrap();
        assert_eq!(omitted.context_management, None);
        let resolved = resolve_profile_config(&providers, &slice, &omitted).unwrap();
        assert_eq!(resolved.context_management, ContextManagement::Checkpoint);

        let text = "provider = \"Alpha\"\ncontext_management = \"off\"\n";
        let profile = parse_profile("r", text).unwrap();
        assert_eq!(profile.context_management, Some(ContextManagement::Off));
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert_eq!(cfg.context_management, ContextManagement::Off);
        let switched =
            apply_profile_overrides(&providers, &slice, &profile, &cfg, Some("Beta"), None)
                .unwrap();
        assert_eq!(switched.context_management, ContextManagement::Off);
        let rendered = render_profile(&profile, None);
        assert!(
            rendered.contains("context_management = \"off\""),
            "{rendered}"
        );
        assert_eq!(parse_profile("r", &rendered).unwrap(), profile);
        let capture = render_capture(&Profile::builtin_default(), None);
        assert!(
            capture.contains("context_management = \"checkpoint\""),
            "{capture}"
        );
        let template = profile_template("r");
        assert!(
            template.contains("# context_management = \"checkpoint\""),
            "{template}"
        );
        assert!(parse_profile("r", &template).is_ok());

        for invalid in [
            "context_management = \"on\"\n",
            "context_management = \"disabled\"\n",
            "context_management = \"CHECKPOINT\"\n",
            "context_management = \"checkpoint \"\n",
            "context_management = \"\"\n",
            "context_management = 7\n",
            "context_management = true\n",
        ] {
            let err = parse_profile("x", invalid).unwrap_err().to_string();
            assert!(err.contains("context_management"), "{invalid}: {err}");
        }

        let edited = edit_profile_text(
            "provider = \"Alpha\" # keep\n",
            &ProfileChanges {
                context_management: Some(Some(ContextManagement::Off)),
                ..ProfileChanges::default()
            },
        );
        assert!(edited.contains("# keep"), "{edited}");
        let parsed = parse_profile("r", &edited).unwrap();
        assert_eq!(parsed.context_management, Some(ContextManagement::Off));
        let cleared = edit_profile_text(
            &edited,
            &ProfileChanges {
                context_management: Some(None),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("r", &cleared).unwrap();
        assert_eq!(parsed.context_management, None);
        assert_eq!(
            resolve_profile_config(&providers, &slice, &parsed)
                .unwrap()
                .context_management,
            ContextManagement::Checkpoint
        );
    }

    #[test]
    fn intelligent_tool_result_trim_profile_settings_validate_resolve_render_and_edit() {
        let slice = AiSlice::default();
        let providers = providers();
        let builtin = resolve_profile_config(&providers, &slice, &Profile::builtin_default())
            .unwrap();
        assert_eq!(
            builtin.intelligent_tool_result_trim,
            IntelligentToolResultTrim::On
        );
        assert_eq!(builtin.intelligent_tool_result_trim_threshold_bytes, 8192);
        let omitted = parse_profile("r", "provider = \"Alpha\"\n").unwrap();
        assert_eq!(omitted.intelligent_tool_result_trim, None);
        assert_eq!(omitted.intelligent_tool_result_trim_threshold_bytes, None);
        let resolved = resolve_profile_config(&providers, &slice, &omitted).unwrap();
        assert_eq!(
            resolved.intelligent_tool_result_trim,
            IntelligentToolResultTrim::On
        );
        assert_eq!(resolved.intelligent_tool_result_trim_threshold_bytes, 8192);

        let text = "provider = \"Alpha\"\nintelligent_tool_result_trim = \"off\"\nintelligent_tool_result_trim_threshold_bytes = 1234\n";
        let profile = parse_profile("r", text).unwrap();
        assert_eq!(
            profile.intelligent_tool_result_trim,
            Some(IntelligentToolResultTrim::Off)
        );
        assert_eq!(profile.intelligent_tool_result_trim_threshold_bytes, Some(1234));
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert_eq!(cfg.intelligent_tool_result_trim, IntelligentToolResultTrim::Off);
        assert_eq!(cfg.intelligent_tool_result_trim_threshold_bytes, 1234);
        let switched =
            apply_profile_overrides(&providers, &slice, &profile, &cfg, Some("Beta"), None)
                .unwrap();
        assert_eq!(switched.intelligent_tool_result_trim, IntelligentToolResultTrim::Off);
        assert_eq!(switched.intelligent_tool_result_trim_threshold_bytes, 1234);
        let rendered = render_profile(&profile, None);
        assert!(
            rendered.contains("intelligent_tool_result_trim = \"off\""),
            "{rendered}"
        );
        assert!(
            rendered.contains("intelligent_tool_result_trim_threshold_bytes = 1234"),
            "{rendered}"
        );
        assert_eq!(parse_profile("r", &rendered).unwrap(), profile);
        let capture = render_capture(&Profile::builtin_default(), None);
        assert!(
            capture.contains("intelligent_tool_result_trim = \"on\""),
            "{capture}"
        );
        assert!(
            capture.contains("intelligent_tool_result_trim_threshold_bytes = 8192"),
            "{capture}"
        );
        let template = profile_template("r");
        assert!(
            template.contains("# intelligent_tool_result_trim = \"on\""),
            "{template}"
        );
        assert!(
            template.contains("# intelligent_tool_result_trim_threshold_bytes = 8192"),
            "{template}"
        );
        assert!(parse_profile("r", &template).is_ok());

        for invalid in [
            "intelligent_tool_result_trim = \"checkpoint\"\n",
            "intelligent_tool_result_trim = \"disabled\"\n",
            "intelligent_tool_result_trim = \"ON\"\n",
            "intelligent_tool_result_trim = \"on \"\n",
            "intelligent_tool_result_trim = \"\"\n",
            "intelligent_tool_result_trim = 7\n",
            "intelligent_tool_result_trim = true\n",
        ] {
            let err = parse_profile("x", invalid).unwrap_err().to_string();
            assert!(err.contains("intelligent_tool_result_trim"), "{invalid}: {err}");
        }
        for invalid in ["0", "-1", "\"5\"", "5.5", "true", "999999999999999999999"] {
            let err = parse_profile(
                "x",
                &format!("intelligent_tool_result_trim_threshold_bytes = {invalid}\n"),
            )
            .unwrap_err()
            .to_string();
            assert!(
                err.contains("intelligent_tool_result_trim_threshold_bytes"),
                "{invalid}: {err}"
            );
            assert!(err.contains("positive integer") || err.contains("malformed"), "{err}");
        }

        let edited = edit_profile_text(
            "provider = \"Alpha\" # keep\n",
            &ProfileChanges {
                intelligent_tool_result_trim: Some(Some(IntelligentToolResultTrim::Off)),
                intelligent_tool_result_trim_threshold_bytes: Some(Some(99)),
                ..ProfileChanges::default()
            },
        );
        assert!(edited.contains("# keep"), "{edited}");
        let parsed = parse_profile("r", &edited).unwrap();
        assert_eq!(
            parsed.intelligent_tool_result_trim,
            Some(IntelligentToolResultTrim::Off)
        );
        assert_eq!(parsed.intelligent_tool_result_trim_threshold_bytes, Some(99));
        let cleared = edit_profile_text(
            &edited,
            &ProfileChanges {
                intelligent_tool_result_trim: Some(None),
                intelligent_tool_result_trim_threshold_bytes: Some(None),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("r", &cleared).unwrap();
        assert_eq!(parsed.intelligent_tool_result_trim, None);
        assert_eq!(parsed.intelligent_tool_result_trim_threshold_bytes, None);
        let resolved = resolve_profile_config(&providers, &slice, &parsed).unwrap();
        assert_eq!(
            resolved.intelligent_tool_result_trim,
            IntelligentToolResultTrim::On
        );
        assert_eq!(resolved.intelligent_tool_result_trim_threshold_bytes, 8192);
    }

    #[test]
    fn intelligent_tool_result_trim_bypass_lists_validate_resolve_render_and_edit() {
        let slice = AiSlice::default();
        let providers = providers();
        let builtin =
            resolve_profile_config(&providers, &slice, &Profile::builtin_default()).unwrap();
        assert!(builtin.intelligent_tool_result_trim_bypass_extensions.is_empty());
        assert!(builtin.intelligent_tool_result_trim_bypass_paths.is_empty());
        let omitted = parse_profile("r", "provider = \"Alpha\"\n").unwrap();
        assert_eq!(omitted.intelligent_tool_result_trim_bypass_extensions, None);
        assert_eq!(omitted.intelligent_tool_result_trim_bypass_paths, None);
        let resolved = resolve_profile_config(&providers, &slice, &omitted).unwrap();
        assert!(resolved.intelligent_tool_result_trim_bypass_extensions.is_empty());
        assert!(resolved.intelligent_tool_result_trim_bypass_paths.is_empty());
        let explicit_empty = parse_profile(
            "r",
            "provider = \"Alpha\"\nintelligent_tool_result_trim_bypass_extensions = \"\"\nintelligent_tool_result_trim_bypass_paths = \"  \"\n",
        )
        .unwrap();
        assert_eq!(
            explicit_empty.intelligent_tool_result_trim_bypass_extensions,
            Some(Vec::new())
        );
        assert_eq!(
            explicit_empty.intelligent_tool_result_trim_bypass_paths,
            Some(Vec::new())
        );

        let text = "provider = \"Alpha\"\n\
                    intelligent_tool_result_trim_bypass_extensions = \".MD, .toml\"\n\
                    intelligent_tool_result_trim_bypass_paths = 'docs\\A9-PLAN.md, ./AGENTS.md'\n";
        let profile = parse_profile("r", text).unwrap();
        assert_eq!(
            profile.intelligent_tool_result_trim_bypass_extensions,
            Some(vec![".MD".to_string(), ".toml".to_string()])
        );
        assert_eq!(
            profile.intelligent_tool_result_trim_bypass_paths,
            Some(vec!["docs/A9-PLAN.md".to_string(), "AGENTS.md".to_string()])
        );
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert_eq!(
            cfg.intelligent_tool_result_trim_bypass_extensions,
            vec![".MD".to_string(), ".toml".to_string()]
        );
        assert_eq!(
            cfg.intelligent_tool_result_trim_bypass_paths,
            vec!["docs/A9-PLAN.md".to_string(), "AGENTS.md".to_string()]
        );
        let switched =
            apply_profile_overrides(&providers, &slice, &profile, &cfg, Some("Beta"), None)
                .unwrap();
        assert_eq!(
            switched.intelligent_tool_result_trim_bypass_extensions,
            vec![".MD".to_string(), ".toml".to_string()]
        );
        assert_eq!(
            switched.intelligent_tool_result_trim_bypass_paths,
            vec!["docs/A9-PLAN.md".to_string(), "AGENTS.md".to_string()]
        );
        let mut applied = AiConfig::default();
        profile.apply_limits(&mut applied);
        assert_eq!(
            applied.intelligent_tool_result_trim_bypass_extensions,
            vec![".MD".to_string(), ".toml".to_string()]
        );
        assert_eq!(
            applied.intelligent_tool_result_trim_bypass_paths,
            vec!["docs/A9-PLAN.md".to_string(), "AGENTS.md".to_string()]
        );

        let rendered = render_profile(&profile, None);
        assert!(
            rendered.contains("intelligent_tool_result_trim_bypass_extensions = \".MD,.toml\""),
            "{rendered}"
        );
        assert!(
            rendered.contains(
                "intelligent_tool_result_trim_bypass_paths = \"docs/A9-PLAN.md,AGENTS.md\""
            ),
            "{rendered}"
        );
        assert_eq!(parse_profile("r", &rendered).unwrap(), profile);
        let capture = render_capture(&Profile::builtin_default(), None);
        assert!(
            capture.contains("intelligent_tool_result_trim_bypass_extensions = \"\""),
            "{capture}"
        );
        assert!(
            capture.contains("intelligent_tool_result_trim_bypass_paths = \"\""),
            "{capture}"
        );
        let template = profile_template("r");
        assert!(
            template.contains("# intelligent_tool_result_trim_bypass_extensions = \"\""),
            "{template}"
        );
        assert!(
            template.contains("# intelligent_tool_result_trim_bypass_paths = \"\""),
            "{template}"
        );
        assert!(parse_profile("r", &template).is_ok());

        for invalid in [
            "intelligent_tool_result_trim_bypass_extensions = \"md\"\n",
            "intelligent_tool_result_trim_bypass_extensions = \".md,.m/d\"\n",
            "intelligent_tool_result_trim_bypass_extensions = '.md,.m\\d'\n",
            "intelligent_tool_result_trim_bypass_extensions = 7\n",
            "intelligent_tool_result_trim_bypass_extensions = \".md,\"\n",
        ] {
            let err = parse_profile("x", invalid).unwrap_err().to_string();
            assert!(
                err.contains("intelligent_tool_result_trim_bypass_extensions"),
                "{invalid}: {err}"
            );
        }
        for invalid in [
            "intelligent_tool_result_trim_bypass_paths = \"/docs/A9-PLAN.md\"\n",
            "intelligent_tool_result_trim_bypass_paths = '\\docs\\A9-PLAN.md'\n",
            "intelligent_tool_result_trim_bypass_paths = 'C:\\repo\\docs\\A9-PLAN.md'\n",
            "intelligent_tool_result_trim_bypass_paths = \"C:/repo/docs/A9-PLAN.md\"\n",
            "intelligent_tool_result_trim_bypass_paths = \"../docs/A9-PLAN.md\"\n",
            "intelligent_tool_result_trim_bypass_paths = \"docs/../A9-PLAN.md\"\n",
            "intelligent_tool_result_trim_bypass_paths = 7\n",
            "intelligent_tool_result_trim_bypass_paths = \"docs/A9-PLAN.md,\"\n",
        ] {
            let err = parse_profile("x", invalid).unwrap_err().to_string();
            assert!(
                err.contains("intelligent_tool_result_trim_bypass_paths"),
                "{invalid}: {err}"
            );
        }
        let dir = crate::temp::TestDir::new("trim-bypass-profile-load");
        let profiles = dir.path().join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        for (field, body) in [
            (
                "intelligent_tool_result_trim_bypass_extensions",
                "provider = \"Alpha\"\nintelligent_tool_result_trim_bypass_extensions = \"md\"\n",
            ),
            (
                "intelligent_tool_result_trim_bypass_paths",
                "provider = \"Alpha\"\nintelligent_tool_result_trim_bypass_paths = \"/docs/A9-PLAN.md\"\n",
            ),
        ] {
            std::fs::write(profiles.join("bad.toml"), body).unwrap();
            let err = load_profile(&profiles, "bad").unwrap_err().to_string();
            assert!(err.contains(field), "{body}: {err}");
        }

        let edited = edit_profile_text(
            "provider = \"Alpha\" # keep\n",
            &ProfileChanges {
                intelligent_tool_result_trim_bypass_extensions: Some(Some(vec![
                    ".md".to_string(),
                    ".toml".to_string(),
                ])),
                intelligent_tool_result_trim_bypass_paths: Some(Some(vec![
                    "docs/A9-PLAN.md".to_string(),
                ])),
                ..ProfileChanges::default()
            },
        );
        assert!(edited.contains("# keep"), "{edited}");
        let parsed = parse_profile("r", &edited).unwrap();
        assert_eq!(
            parsed.intelligent_tool_result_trim_bypass_extensions,
            Some(vec![".md".to_string(), ".toml".to_string()])
        );
        assert_eq!(
            parsed.intelligent_tool_result_trim_bypass_paths,
            Some(vec!["docs/A9-PLAN.md".to_string()])
        );
        let cleared = edit_profile_text(
            &edited,
            &ProfileChanges {
                intelligent_tool_result_trim_bypass_extensions: Some(None),
                intelligent_tool_result_trim_bypass_paths: Some(None),
                ..ProfileChanges::default()
            },
        );
        let parsed = parse_profile("r", &cleared).unwrap();
        assert_eq!(parsed.intelligent_tool_result_trim_bypass_extensions, None);
        assert_eq!(parsed.intelligent_tool_result_trim_bypass_paths, None);
    }

    #[test]
    fn runtime_settings_resolve_and_apply_to_config() {
        let parsed = parse_profile(
            "r",
            "provider = \"Alpha\"\nshell_timeout_seconds = 12\nturn_timeout_s = 45\nrecording = \"off\"\ntemperature = 0.7\nmarkdown = \"off\"\nquiet = \"on\"\n",
        )
        .unwrap();
        assert_eq!(parsed.shell_timeout_seconds, Some(12));
        assert_eq!(parsed.turn_timeout_s, Some(45));
        assert_eq!(parsed.recording, Some(false));
        assert_eq!(parsed.temperature, Some(0.7));
        assert_eq!(parsed.markdown, Some(false));
        assert_eq!(parsed.quiet, Some(true));
        let slice = AiSlice::default();
        let base = resolve_profile_config(&providers(), &slice, &parsed).unwrap();
        assert_eq!(base.shell_timeout_seconds, 12);
        assert_eq!(base.turn_timeout_s, 45);
        assert!(!base.recording);
        assert_eq!(base.temperature, Some(0.7));
        assert!(!base.markdown);
        assert!(base.quiet);
        let rendered = render_profile(&parsed, None);
        assert!(rendered.contains("shell_timeout_seconds = 12"), "{rendered}");
        assert!(rendered.contains("turn_timeout_s = 45"), "{rendered}");
        assert!(rendered.contains("recording = \"off\""), "{rendered}");
        assert!(rendered.contains("temperature = 0.7"), "{rendered}");
        assert!(rendered.contains("markdown = \"off\""), "{rendered}");
        assert!(rendered.contains("quiet = \"on\""), "{rendered}");
        let edited = edit_profile_text(
            &rendered,
            &ProfileChanges {
                shell_timeout_seconds: Some(Some(9)),
                turn_timeout_s: Some(Some(9)),
                recording: Some(Some(true)),
                temperature: Some(None),
                markdown: Some(Some(true)),
                quiet: Some(None),
                ..ProfileChanges::default()
            },
        );
        let reparsed = parse_profile("r", &edited).unwrap();
        assert_eq!(reparsed.shell_timeout_seconds, Some(9));
        assert_eq!(reparsed.turn_timeout_s, Some(9));
        assert_eq!(reparsed.recording, Some(true));
        assert_eq!(reparsed.temperature, None);
        assert_eq!(reparsed.markdown, Some(true));
        assert_eq!(reparsed.quiet, None);
        for bad in [
            "shell_timeout_seconds = 0\n",
            "shell_timeout_seconds = 86401\n",
            "turn_timeout_s = -1\n",
            "turn_timeout_s = \"300\"\n",
            "recording = \"maybe\"\n",
            "markdown = true\n",
            "temperature = 2.5\n",
            "temperature = \"hot\"\n",
        ] {
            assert!(parse_profile("r", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn shell_env_allow_parses_renders_edits_and_applies_to_config() {
        let parsed = parse_profile(
            "work",
            "shell_env_allow = [\"GITHUB_TOKEN\", \"NPM_TOKEN\"]\n",
        )
        .unwrap();
        assert_eq!(
            parsed.shell_env_allow,
            Some(vec!["GITHUB_TOKEN".to_string(), "NPM_TOKEN".to_string()])
        );
        let comma = parse_profile("work", "shell_env_allow = \"GITHUB_TOKEN, NPM_TOKEN\"\n").unwrap();
        assert_eq!(comma.shell_env_allow, parsed.shell_env_allow);
        assert!(parse_profile("work", "shell_env_allow = [\"\"]\n").is_err());
        assert!(parse_profile("work", "shell_env_allow = [42]\n").is_err());

        let rendered = render_profile(&parsed, None);
        assert!(rendered.contains("shell_env_allow = \"GITHUB_TOKEN,NPM_TOKEN\""), "{rendered}");
        assert_eq!(parse_profile("work", &rendered).unwrap().shell_env_allow, parsed.shell_env_allow);
        let capture = render_capture(&parsed, None);
        assert!(capture.contains("shell_env_allow = \"GITHUB_TOKEN,NPM_TOKEN\""), "{capture}");
        let template = profile_template("work");
        assert!(template.contains("# shell_env_allow = \"\""), "{template}");
        assert!(parse_profile("work", &template).is_ok());

        let edited = edit_profile_text(
            "provider = \"Alpha\"\n",
            &ProfileChanges {
                shell_env_allow: Some(Some(vec!["GITHUB_TOKEN".to_string()])),
                ..ProfileChanges::default()
            },
        );
        assert!(edited.contains("shell_env_allow = \"GITHUB_TOKEN\""), "{edited}");
        let reparsed = parse_profile("work", &edited).unwrap();
        assert_eq!(reparsed.shell_env_allow, Some(vec!["GITHUB_TOKEN".to_string()]));
        let cleared = edit_profile_text(
            &edited,
            &ProfileChanges {
                shell_env_allow: Some(None),
                ..ProfileChanges::default()
            },
        );
        assert!(!cleared.contains("shell_env_allow"), "{cleared}");

        let cfg = resolve_profile_config(
            &providers(),
            &AiSlice::default(),
            &parsed,
        )
        .unwrap();
        assert_eq!(cfg.shell_env_allow, vec!["GITHUB_TOKEN".to_string(), "NPM_TOKEN".to_string()]);
    }

}
