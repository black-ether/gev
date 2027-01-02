//! Shared settings registry and store for profiles and `ai.toml`.
//!
//! The registry is the one definition of every user-facing setting:
//! its key, label, group, kind, scope, description and default.
//! Hosts render and validate from it rather than maintaining their own
//! field lists. The store reads fresh file contents on every call and
//! writes one key at a time through the locked span-edit transactions
//! (profiles through `profile::update_profile`'s machinery; global
//! settings through the same comment-preserving top-level scalar editor).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::client::{
    self, AiProviders, AuthMethod, ContextManagement, ContextPolicy,
    EditDiff, IntelligentToolResultTrim, ModelInfo, SegmentRetention,
    DEFAULT_AGENTS_MD, DEFAULT_CHECKPOINT_ACTIVATION_PERCENT,
    DEFAULT_CHECKPOINT_INTERVAL_ROUNDS, DEFAULT_EDIT_DIFF,
    DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS, DEFAULT_COLLAPSE_TARGET_PERCENT,
    DEFAULT_COLLAPSE_TRIGGER_PERCENT, DEFAULT_CONTEXT_MANAGEMENT,
    DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM,
    DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES, DEFAULT_MARKDOWN,
    DEFAULT_MAX_INLINE_OUTPUT_BYTES, DEFAULT_MAX_INLINE_OUTPUT_LINES,
    DEFAULT_MAX_PARALLEL_SHELL_CALLS, DEFAULT_QUIET, DEFAULT_REASONING_KEEP,
    DEFAULT_REASONING_LINES, DEFAULT_RECORDING, DEFAULT_SHELL_TIMEOUT_SECONDS,
    DEFAULT_SESSION_ACTIVE_TIME, DEFAULT_SESSION_ACTIVE_TIME_ROUNDS,
    DEFAULT_TURN_SUMMARY, DEFAULT_TURN_TIMEOUT_S, DEFAULT_WALL_CLOCK_TIMESTAMP,
    DEFAULT_WALL_CLOCK_TIMESTAMP_ROUNDS,
    HARD_MAX_INLINE_OUTPUT_BYTES, HARD_MAX_INLINE_OUTPUT_LINES,
    HARD_MAX_PARALLEL_SHELL_CALLS, MAX_REASONING_LINES, MAX_SHELL_TIMEOUT_SECONDS,
    MIN_SHELL_TIMEOUT_SECONDS,
};
use crate::persist::{self, TransactOpts};
use crate::profile::{self, Profile, ProfileChanges, ProfileError, DEFAULT_PROFILE};

/// The settings groups, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Model,
    Shell,
    Display,
    Context,
    Limits,
    Global,
}

impl Group {
    pub fn as_str(&self) -> &'static str {
        match self {
            Group::Model => "Model",
            Group::Shell => "Shell",
            Group::Display => "Display",
            Group::Context => "Context",
            Group::Limits => "Limits",
            Group::Global => "Global",
        }
    }
}

impl std::fmt::Display for Group {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where a setting is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Profile,
    Global,
    /// A profile-facing setting stored against the profile's current
    /// provider+model pair in `ai.toml` (the `[[models]]` table).
    Model,
}

impl Scope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Scope::Profile => "profile",
            Scope::Global => "global",
            Scope::Model => "model",
        }
    }
}

/// The value domain of a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pick(&'static [&'static str]),
    Bool,
    Int { min: u64, max: u64 },
    Text,
    LongText,
    List,
    Provider,
    Model,
    Retention,
    /// A validated decimal number carried as canonical text, keeping
    /// `SettingValue` equality simple (temperature is the first user).
    Float,
}

pub const RETENTION_CHOICES: &[&str] = &["keep", "with-session", "days:<number>"];

impl Kind {
    /// The fixed choices for pick-style kinds. Retention's dynamic
    /// `days:<number>` choice is described by the slice and its number is
    /// available through `SettingValue::retention_days`.
    pub fn choices(&self) -> Option<&'static [&'static str]> {
        match self {
            Kind::Pick(choices) => Some(choices),
            Kind::Retention => Some(RETENTION_CHOICES),
            _ => None,
        }
    }
}

/// One registry entry: the single definition of a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingDef {
    pub key: &'static str,
    pub label: &'static str,
    pub group: Group,
    pub kind: Kind,
    pub scope: Scope,
    pub description: &'static str,
}

const TEXTUAL_TOOL_CALL_CHOICES: &[&str] = &["off", "execute"];
const EDIT_DIFF_CHOICES: &[&str] = &["off", "summary", "full"];
const CONTEXT_MANAGEMENT_CHOICES: &[&str] = &["checkpoint", "off"];
const TRIM_CHOICES: &[&str] = &["on", "off"];
const SFX_CHOICES: &[&str] = &["off", "on"];
const ON_OFF_CHOICES: &[&str] = &["on", "off"];

static REGISTRY: &[SettingDef] = &[
    // Model
    SettingDef {
        key: "provider",
        label: "Provider",
        group: Group::Model,
        kind: Kind::Provider,
        scope: Scope::Profile,
        description: "Provider this profile sends to",
    },
    SettingDef {
        key: "model",
        label: "Model",
        group: Group::Model,
        kind: Kind::Model,
        scope: Scope::Profile,
        description: "Model override bound to the profile's provider",
    },
    SettingDef {
        key: "context_window",
        label: "Context window",
        group: Group::Model,
        kind: Kind::Int { min: 1024, max: u64::MAX },
        scope: Scope::Model,
        description: "Declared or lazily detected context window for this profile's provider+model pair",
    },
    SettingDef {
        key: "temperature",
        label: "Temperature",
        group: Group::Model,
        kind: Kind::Float,
        scope: Scope::Profile,
        description: "Sampling temperature sent with chat requests (0–2; unset omits it)",
    },
    SettingDef {
        key: "system_prompt_extra",
        label: "System prompt",
        group: Group::Model,
        kind: Kind::LongText,
        scope: Scope::Profile,
        description: "Extra system-prompt layer for this profile",
    },
    SettingDef {
        key: "agents_md",
        label: "AGENTS.md instructions",
        group: Group::Model,
        kind: Kind::Pick(ON_OFF_CHOICES),
        scope: Scope::Profile,
        description: "Load AGENTS.md project instructions in pro sessions",
    },
    // Shell
    SettingDef {
        key: "capabilities.shell",
        label: "Shell execution",
        group: Group::Shell,
        kind: Kind::Bool,
        scope: Scope::Profile,
        description: "Allow the model to execute shell commands",
    },
    SettingDef {
        key: "schedule_tool",
        label: "Schedule Tool",
        group: Group::Shell,
        kind: Kind::Bool,
        scope: Scope::Profile,
        description: "Allow the model to schedule a sound in one-shot gev asks",
    },
    SettingDef {
        key: "edit_tool",
        label: "Exact file editing",
        group: Group::Shell,
        kind: Kind::Bool,
        scope: Scope::Profile,
        description: "Allow the model to edit existing files in embedded CLI asks",
    },
    SettingDef {
        key: "textual_tool_calls",
        label: "Textual tool calls",
        group: Group::Shell,
        kind: Kind::Pick(TEXTUAL_TOOL_CALL_CHOICES),
        scope: Scope::Profile,
        description: "Legacy shell execution from exact JSON text where the host permits it",
    },
    SettingDef {
        key: "max_parallel_shell_calls",
        label: "Parallel shell calls",
        group: Group::Shell,
        kind: Kind::Int {
            min: 1,
            max: HARD_MAX_PARALLEL_SHELL_CALLS as u64,
        },
        scope: Scope::Profile,
        description: "Maximum concurrent shell calls in one batch",
    },
    SettingDef {
        key: "shell_env_allow",
        label: "Shell env allowlist",
        group: Group::Shell,
        kind: Kind::List,
        scope: Scope::Profile,
        description: "Exact environment names exempt from shell secret-name filtering",
    },
    // Display
    SettingDef {
        key: "shell_timeout_seconds",
        label: "Shell timeout",
        group: Group::Shell,
        kind: Kind::Int {
            min: MIN_SHELL_TIMEOUT_SECONDS,
            max: MAX_SHELL_TIMEOUT_SECONDS,
        },
        scope: Scope::Profile,
        description: "Shell execution timeout in seconds",
    },
    SettingDef {
        key: "reasoning_lines",
        label: "Reasoning lines",
        group: Group::Display,
        kind: Kind::Int {
            min: 0,
            max: MAX_REASONING_LINES,
        },
        scope: Scope::Profile,
        description: "Live reasoning lines shown while streaming (0 off, 11 uncapped)",
    },
    SettingDef {
        key: "reasoning_keep",
        label: "Keep reasoning",
        group: Group::Display,
        kind: Kind::Pick(ON_OFF_CHOICES),
        scope: Scope::Profile,
        description: "Commit reasoning text to scrollback when a round finishes",
    },
    SettingDef {
        key: "turn_summary",
        label: "Turn summary",
        group: Group::Display,
        kind: Kind::Pick(ON_OFF_CHOICES),
        scope: Scope::Profile,
        description: "Show the turn summary block after a turn",
    },
    SettingDef {
        key: "session_active_time",
        label: "Session active time",
        group: Group::Display,
        kind: Kind::Pick(ON_OFF_CHOICES),
        scope: Scope::Profile,
        description: "Report the session's cumulative active time in the round status",
    },
    SettingDef {
        key: "session_active_time_rounds",
        label: "Active time every",
        group: Group::Display,
        kind: Kind::Int {
            min: 1,
            max: u64::MAX,
        },
        scope: Scope::Profile,
        description: "Rounds between session active-time status updates (1 = every round)",
    },
    SettingDef {
        key: "wall_clock_timestamp",
        label: "Wall-clock timestamp",
        group: Group::Display,
        kind: Kind::Pick(ON_OFF_CHOICES),
        scope: Scope::Profile,
        description: "Report the local wall-clock timestamp in the round status",
    },
    SettingDef {
        key: "wall_clock_timestamp_rounds",
        label: "Timestamp every",
        group: Group::Display,
        kind: Kind::Int {
            min: 1,
            max: u64::MAX,
        },
        scope: Scope::Profile,
        description: "Rounds between wall-clock status updates (1 = every round)",
    },
    SettingDef {
        key: "recording",
        label: "Recording",
        group: Group::Display,
        kind: Kind::Pick(ON_OFF_CHOICES),
        scope: Scope::Profile,
        description: "Write session research logs",
    },
    SettingDef {
        key: "edit_diff",
        label: "Direct edit diff",
        group: Group::Display,
        kind: Kind::Pick(EDIT_DIFF_CHOICES),
        scope: Scope::Profile,
        description: "Show direct-edit diffs in CLI live display: off, summary or full",
    },
    SettingDef {
        key: "markdown",
        label: "Markdown",
        group: Group::Display,
        kind: Kind::Pick(ON_OFF_CHOICES),
        scope: Scope::Profile,
        description: "Render answers as markdown on a terminal",
    },
    SettingDef {
        key: "quiet",
        label: "Quiet output",
        group: Group::Display,
        kind: Kind::Pick(ON_OFF_CHOICES),
        scope: Scope::Profile,
        description: "Answer only with one receipt line on stderr",
    },
    SettingDef {
        key: "sfx",
        label: "Sound effects",
        group: Group::Display,
        kind: Kind::Pick(SFX_CHOICES),
        scope: Scope::Global,
        description: "Play terminal sound effects",
    },
    // Context
    SettingDef {
        key: "context_management",
        label: "Context management",
        group: Group::Context,
        kind: Kind::Pick(CONTEXT_MANAGEMENT_CHOICES),
        scope: Scope::Profile,
        description: "Context checkpointing and collapse mode",
    },
    SettingDef {
        key: "checkpoint_activation_percent",
        label: "Checkpoint starts at",
        group: Group::Context,
        kind: Kind::Int { min: 1, max: 99 },
        scope: Scope::Profile,
        description: "Prompt-usage percent that activates checkpointing",
    },
    SettingDef {
        key: "checkpoint_interval_rounds",
        label: "Checkpoint every",
        group: Group::Context,
        kind: Kind::Int {
            min: 1,
            max: u64::MAX,
        },
        scope: Scope::Profile,
        description: "Rounds between checkpoints once active",
    },
    SettingDef {
        key: "collapse_trigger_percent",
        label: "Collapse starts at",
        group: Group::Context,
        kind: Kind::Int { min: 1, max: 99 },
        scope: Scope::Profile,
        description: "Prompt-usage percent that triggers proactive collapse",
    },
    SettingDef {
        key: "collapse_target_percent",
        label: "Collapse down to",
        group: Group::Context,
        kind: Kind::Int { min: 1, max: 99 },
        scope: Scope::Profile,
        description: "Prompt-usage percent collapse aims down to",
    },
    SettingDef {
        key: "collapse_protect_recent_segments",
        label: "Protect recent segments",
        group: Group::Context,
        kind: Kind::Int {
            min: 0,
            max: u64::MAX,
        },
        scope: Scope::Profile,
        description: "Newest closed segments proactively protected from collapse",
    },
    SettingDef {
        key: "intelligent_tool_result_trim",
        label: "Trim long results",
        group: Group::Context,
        kind: Kind::Pick(TRIM_CHOICES),
        scope: Scope::Profile,
        description: "Let the model trim long shell results",
    },
    SettingDef {
        key: "intelligent_tool_result_trim_threshold_bytes",
        label: "Trim threshold",
        group: Group::Context,
        kind: Kind::Int {
            min: 1,
            max: u64::MAX,
        },
        scope: Scope::Profile,
        description: "Minimum tool-result bytes eligible for trimming",
    },
    SettingDef {
        key: "intelligent_tool_result_trim_bypass_extensions",
        label: "Trim bypass extensions",
        group: Group::Context,
        kind: Kind::List,
        scope: Scope::Profile,
        description: "Comma-separated extensions exempt from trimming",
    },
    SettingDef {
        key: "intelligent_tool_result_trim_bypass_paths",
        label: "Trim bypass paths",
        group: Group::Context,
        kind: Kind::List,
        scope: Scope::Profile,
        description: "Comma-separated repo-relative paths exempt from trimming",
    },
    // Limits
    SettingDef {
        key: "turn_timeout_s",
        label: "Turn timeout",
        group: Group::Limits,
        kind: Kind::Int {
            min: 0,
            max: u64::MAX,
        },
        scope: Scope::Profile,
        description: "Non-execution time cap per turn in seconds (0 = no cap)",
    },
    SettingDef {
        key: "max_inline_output_bytes",
        label: "Inline output bytes",
        group: Group::Limits,
        kind: Kind::Int {
            min: 1,
            max: HARD_MAX_INLINE_OUTPUT_BYTES as u64,
        },
        scope: Scope::Profile,
        description: "Maximum inline shell output bytes",
    },
    SettingDef {
        key: "max_inline_output_lines",
        label: "Inline output lines",
        group: Group::Limits,
        kind: Kind::Int {
            min: 1,
            max: HARD_MAX_INLINE_OUTPUT_LINES as u64,
        },
        scope: Scope::Profile,
        description: "Maximum inline shell output lines",
    },
    // Global
    SettingDef {
        key: "daemon_provider_keys",
        label: "Daemon provider keys",
        group: Group::Global,
        kind: Kind::Bool,
        scope: Scope::Global,
        description: "Allow agent jobs with max_runs to use stored provider keys",
    },
    SettingDef {
        key: "segment_retention",
        label: "Segment retention",
        group: Group::Global,
        kind: Kind::Retention,
        scope: Scope::Global,
        description: "Segment-file retention policy",
    },
];

/// The one registry every consumer reads.
pub fn registry() -> &'static [SettingDef] {
    REGISTRY
}

/// Look up one setting definition by its TOML key.
pub fn setting_def(key: &str) -> Option<&'static SettingDef> {
    registry().iter().find(|def| def.key == key)
}

/// The profile-scope setting keys, in registry order.
pub fn profile_keys() -> Vec<&'static str> {
    registry()
        .iter()
        .filter(|def| def.scope == Scope::Profile)
        .map(|def| def.key)
        .collect()
}

/// The value of one setting as data. `Unset` is the tri-state shell's
/// omitted state (and is accepted by `set` as a reset).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    Pick(String),
    Bool(bool),
    Int(u64),
    Text(String),
    List(Vec<String>),
    Unset,
}

impl SettingValue {
    /// The parsed retention policy when this value is a retention choice.
    pub fn as_retention(&self) -> Option<SegmentRetention> {
        match self {
            SettingValue::Pick(value) => SegmentRetention::parse(value).ok(),
            _ => None,
        }
    }

    /// The numeric value of a float-kind setting.
    pub fn as_float(&self) -> Option<f64> {
        match self {
            SettingValue::Text(text) => text.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    /// The day count for a `days:N` retention choice, when present.
    pub fn retention_days(&self) -> Option<u64> {
        match self.as_retention()? {
            SegmentRetention::Days(days) => Some(days),
            _ => None,
        }
    }
}

/// A `days:N` retention choice string.
pub fn retention_days_choice(days: u64) -> String {
    format!("days:{days}")
}

/// Parse a retention choice and return its day count when it is `days:N`.
pub fn parse_retention_days(value: &str) -> Result<u64, String> {
    match SegmentRetention::parse(value)? {
        SegmentRetention::Days(days) => Ok(days),
        _ => Err(format!(
            "'segment_retention' value '{value}' does not specify a number of days"
        )),
    }
}

/// Where the effective value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Profile,
    Default,
    Global,
    Declared,
    Detected,
    NotDeclared,
}

impl Source {
    pub fn as_str(&self) -> &'static str {
        match self {
            Source::Profile => "profile",
            Source::Default => "default",
            Source::Global => "global",
            Source::Declared => "declared",
            Source::Detected => "detected",
            Source::NotDeclared => "not declared",
        }
    }
}

/// Context-window activity of a setting. Settings that depend on a
/// declared model context window are active, inactive (with the reason),
/// or unknown when the model cannot be determined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingStatus {
    Active,
    Inactive(String),
    Unknown(String),
}

impl SettingStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SettingStatus::Active => "active",
            SettingStatus::Inactive(_) => "inactive",
            SettingStatus::Unknown(_) => "unknown",
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            SettingStatus::Active => None,
            SettingStatus::Inactive(reason) | SettingStatus::Unknown(reason) => Some(reason),
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, SettingStatus::Active)
    }
}

/// Compatibility alias: the context-window status carried by a state.
pub type ContextStatus = SettingStatus;
pub type ContextWindowStatus = SettingStatus;

impl std::fmt::Display for SettingStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SettingStatus::Active => f.write_str("active"),
            SettingStatus::Inactive(reason) => write!(f, "inactive: {reason}"),
            SettingStatus::Unknown(reason) => write!(f, "unknown: {reason}"),
        }
    }
}

/// One rendered setting state: the definition, its effective value,
/// source, core-formatted display and context-window status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingState {
    pub def: &'static SettingDef,
    pub value: SettingValue,
    pub source: Source,
    pub display: String,
    pub status: SettingStatus,
}

impl SettingState {
    pub fn key(&self) -> &'static str {
        self.def.key
    }

    pub fn is_status_relevant(&self) -> bool {
        self.def.uses_context_window()
    }

    /// The context-window status carried by this state.
    pub fn context_status(&self) -> &SettingStatus {
        &self.status
    }

    /// A one-line preview for a long-text setting: `(empty)`, or the
    /// first line plus a ` · N lines` suffix when the text has more than
    /// one line. Returns `None` for other kinds.
    pub fn long_text_preview(&self) -> Option<(String, Option<String>)> {
        if !matches!(self.def.kind, Kind::LongText) {
            return None;
        }
        match &self.value {
            SettingValue::Text(text) if text.is_empty() => {
                Some(("(empty)".to_string(), None))
            }
            SettingValue::Text(text) => {
                let first = text.split('\n').next().unwrap_or("").to_string();
                let lines = text.split('\n').count();
                let suffix = (lines > 1).then(|| format!(" · {lines} lines"));
                Some((first, suffix))
            }
            SettingValue::Unset => Some(("(empty)".to_string(), None)),
            _ => Some(("(empty)".to_string(), None)),
        }
    }

    /// Up to `max_lines` lines of a long-text setting for the selected-row
    /// preview. Empty or non-long-text states have no preview lines.
    pub fn long_text_excerpt(&self, max_lines: usize) -> Vec<String> {
        if !matches!(self.def.kind, Kind::LongText) {
            return Vec::new();
        }
        match &self.value {
            SettingValue::Text(text) if !text.is_empty() => text
                .lines()
                .take(max_lines)
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        }
    }

}

/// The one group-level status note a frontend should render once for a
/// group instead of repeating it on every row (the six Context rows share
/// one context-window status). Rows stay clean.
pub fn group_status_note(states: &[SettingState], group: Group) -> Option<SettingStatus> {
    states
        .iter()
        .filter(|state| state.def.group == group && state.def.uses_context_window())
        .find_map(|state| (!state.status.is_active()).then(|| state.status.clone()))
}

/// One selectable option for a picker, with its display label and the
/// typed value handed back to [`SettingsStore::set`]. Keeping the labels
/// here makes the frontends render core wording rather than defining
/// choices or formatting of their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingOption {
    pub label: String,
    pub value: SettingValue,
}

/// One provider choice for a frontend picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderChoice {
    pub name: String,
    pub model: String,
    pub default_model: String,
}

impl ProviderChoice {
    pub fn default_model(&self) -> &str {
        &self.default_model
    }
}

impl SettingDef {
    /// Whether this setting's behavior depends on the declared
    /// provider/model `context_window`.
    pub fn uses_context_window(&self) -> bool {
        matches!(
            self.key,
            "context_management"
                | "checkpoint_activation_percent"
                | "checkpoint_interval_rounds"
                | "collapse_trigger_percent"
                | "collapse_target_percent"
                | "collapse_protect_recent_segments"
        )
    }

    /// The intrinsic default value. The tri-state shell's omitted state is
    /// `Unset`; provider/model defaults are dynamic and also `Unset` here.
    pub fn default_value(&self) -> SettingValue {
        match self.key {
            "provider" | "model" | "capabilities.shell" | "context_window" | "temperature" => {
                SettingValue::Unset
            }
            "system_prompt_extra" => SettingValue::Text(String::new()),
            "schedule_tool" => SettingValue::Bool(crate::schedule::DEFAULT_SCHEDULE_TOOL),
            "edit_tool" => SettingValue::Bool(true),
            "edit_diff" => SettingValue::Pick(DEFAULT_EDIT_DIFF.as_str().to_string()),
            "daemon_provider_keys" => SettingValue::Bool(crate::client::DEFAULT_DAEMON_PROVIDER_KEYS),
            "textual_tool_calls" => SettingValue::Pick("off".to_string()),
            "max_parallel_shell_calls" => {
                SettingValue::Int(DEFAULT_MAX_PARALLEL_SHELL_CALLS as u64)
            }
            "reasoning_lines" => SettingValue::Int(DEFAULT_REASONING_LINES),
            "reasoning_keep" => SettingValue::Pick(
                if DEFAULT_REASONING_KEEP { "on" } else { "off" }.to_string(),
            ),
            "turn_summary" => SettingValue::Pick(
                if DEFAULT_TURN_SUMMARY { "on" } else { "off" }.to_string(),
            ),
            "session_active_time" => SettingValue::Pick(
                if DEFAULT_SESSION_ACTIVE_TIME { "on" } else { "off" }.to_string(),
            ),
            "session_active_time_rounds" => {
                SettingValue::Int(DEFAULT_SESSION_ACTIVE_TIME_ROUNDS)
            }
            "wall_clock_timestamp" => SettingValue::Pick(
                if DEFAULT_WALL_CLOCK_TIMESTAMP { "on" } else { "off" }.to_string(),
            ),
            "wall_clock_timestamp_rounds" => {
                SettingValue::Int(DEFAULT_WALL_CLOCK_TIMESTAMP_ROUNDS)
            }
            "shell_timeout_seconds" => SettingValue::Int(DEFAULT_SHELL_TIMEOUT_SECONDS),
            "turn_timeout_s" => SettingValue::Int(DEFAULT_TURN_TIMEOUT_S),
            "recording" => SettingValue::Pick(
                if DEFAULT_RECORDING { "on" } else { "off" }.to_string(),
            ),
            "markdown" => SettingValue::Pick(
                if DEFAULT_MARKDOWN { "on" } else { "off" }.to_string(),
            ),
            "quiet" => SettingValue::Pick(
                if DEFAULT_QUIET { "on" } else { "off" }.to_string(),
            ),
            "agents_md" => SettingValue::Pick(
                if DEFAULT_AGENTS_MD { "on" } else { "off" }.to_string(),
            ),
            "sfx" => SettingValue::Pick("off".to_string()),
            "context_management" => SettingValue::Pick(
                DEFAULT_CONTEXT_MANAGEMENT.as_str().to_string(),
            ),
            "checkpoint_activation_percent" => {
                SettingValue::Int(DEFAULT_CHECKPOINT_ACTIVATION_PERCENT)
            }
            "checkpoint_interval_rounds" => {
                SettingValue::Int(DEFAULT_CHECKPOINT_INTERVAL_ROUNDS)
            }
            "collapse_trigger_percent" => {
                SettingValue::Int(DEFAULT_COLLAPSE_TRIGGER_PERCENT)
            }
            "collapse_target_percent" => {
                SettingValue::Int(DEFAULT_COLLAPSE_TARGET_PERCENT)
            }
            "collapse_protect_recent_segments" => {
                SettingValue::Int(DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS)
            }
            "intelligent_tool_result_trim" => SettingValue::Pick(
                DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM.as_str().to_string(),
            ),
            "intelligent_tool_result_trim_threshold_bytes" => {
                SettingValue::Int(DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES as u64)
            }
            "intelligent_tool_result_trim_bypass_extensions"
            | "intelligent_tool_result_trim_bypass_paths"
            | "shell_env_allow" => SettingValue::List(Vec::new()),
            "max_inline_output_bytes" => {
                SettingValue::Int(DEFAULT_MAX_INLINE_OUTPUT_BYTES as u64)
            }
            "max_inline_output_lines" => {
                SettingValue::Int(DEFAULT_MAX_INLINE_OUTPUT_LINES as u64)
            }
            "segment_retention" => SettingValue::Pick("keep".to_string()),
            _ => SettingValue::Unset,
        }
    }

    /// The intrinsic default as user-facing display text.
    pub fn default_display(&self) -> String {
        if self.key == "capabilities.shell" {
            return "on (default)".to_string();
        }
        format_value(self, &self.default_value())
    }

    /// Selectable options for picker-style kinds (`Pick`, `Bool`,
    /// `Retention`). The labels are the core's own display strings; values
    /// are handed straight to [`SettingsStore::set`]. Other kinds are
    /// edited as text.
    pub fn options(&self, state: &SettingState) -> Option<Vec<SettingOption>> {
        match self.kind {
            Kind::Pick(choices) => Some(
                choices
                    .iter()
                    .map(|choice| SettingOption {
                        label: (*choice).to_string(),
                        value: SettingValue::Pick((*choice).to_string()),
                    })
                    .collect(),
            ),
            Kind::Retention => {
                let mut labels = vec!["keep".to_string(), "with-session".to_string()];
                if let Some(days) = state.value.retention_days() {
                    labels.push(retention_days_choice(days));
                }
                labels.push("days:<number>".to_string());
                Some(
                    labels
                        .into_iter()
                        .map(|label| SettingOption {
                            value: SettingValue::Pick(label.clone()),
                            label,
                        })
                        .collect(),
                )
            }
            Kind::Bool => {
                let off_label = if self.key == "capabilities.shell" {
                    "off (standing opt-out)"
                } else {
                    "off"
                };
                Some(vec![
                    SettingOption {
                        label: "on".to_string(),
                        value: SettingValue::Bool(true),
                    },
                    SettingOption {
                        label: off_label.to_string(),
                        value: SettingValue::Bool(false),
                    },
                    SettingOption {
                        label: self.default_display(),
                        value: SettingValue::Unset,
                    },
                ])
            }
            _ => None,
        }
    }

    /// Valid identifier of the dynamic retention-days option label.
    pub fn is_retention_days_placeholder(&self, label: &str) -> bool {
        matches!(self.kind, Kind::Retention) && label == "days:<number>"
    }

    /// Validate and canonicalize a typed value for this definition.
    pub fn validate(&self, value: &SettingValue) -> Result<SettingValue, String> {
        let key = self.key;
        match self.kind {
            Kind::Int { min, max } => match value {
                SettingValue::Int(_) => {
                    // `u64` to TOML integer is bounded by i64::MAX in the
                    // underlying writer/parser.
                    let cap = max.min(i64::MAX as u64);
                    let SettingValue::Int(n) = value else {
                        unreachable!()
                    };
                    if *n < min || *n > cap {
                        return Err(format!(
                            "'{key}' must be an integer in {min}..={cap} (got {n})"
                        ));
                    }
                    Ok(SettingValue::Int(*n))
                }
                _ => Err(format!("'{key}' must be an integer")),
            },
            Kind::Pick(choices) => match value {
                SettingValue::Pick(raw) => {
                    let candidate = raw.trim();
                    if choices.contains(&candidate) {
                        Ok(SettingValue::Pick(candidate.to_string()))
                    } else {
                        Err(format!(
                            "'{key}' value '{raw}' is not recognized — use {}",
                            choices
                                .iter()
                                .map(|c| format!("\"{c}\""))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))
                    }
                }
                _ => Err(format!(
                    "'{key}' must be one of {}",
                    choices
                        .iter()
                        .map(|c| format!("\"{c}\""))
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            },
            Kind::Bool => match value {
                SettingValue::Bool(b) => Ok(SettingValue::Bool(*b)),
                _ => Err(format!("'{key}' must be true or false")),
            },
            Kind::Text | Kind::LongText => match value {
                SettingValue::Text(text) => Ok(SettingValue::Text(text.clone())),
                _ => Err(format!("'{key}' must be text")),
            },
            Kind::Float => match value {
                SettingValue::Text(text) => {
                    let n = text.trim().parse::<f64>().map_err(|_| {
                        format!("'{key}' must be a number from 0 to 2 (got '{text}')")
                    })?;
                    if !n.is_finite() || !(0.0..=2.0).contains(&n) {
                        return Err(format!(
                            "'{key}' must be a number from 0 to 2 (got {n})"
                        ));
                    }
                    Ok(SettingValue::Text(canonical_float(n)))
                }
                _ => Err(format!("'{key}' must be a number from 0 to 2")),
            },
            Kind::List => match value {
                SettingValue::List(entries) => {
                    validate_list(key, entries).map(SettingValue::List)
                }
                _ => Err(format!("'{key}' must be a list of entries")),
            },
            Kind::Provider => match value {
                SettingValue::Text(text) => {
                    let text = text.trim();
                    if text.is_empty() {
                        Err(format!("'{key}' must name a provider"))
                    } else {
                        Ok(SettingValue::Text(text.to_string()))
                    }
                }
                _ => Err(format!("'{key}' must name a provider")),
            },
            Kind::Model => match value {
                SettingValue::Text(text) => {
                    let text = text.trim();
                    if text.is_empty() {
                        Err(format!("'{key}' must name a model"))
                    } else {
                        Ok(SettingValue::Text(text.to_string()))
                    }
                }
                _ => Err(format!("'{key}' must name a model")),
            },
            Kind::Retention => match value {
                SettingValue::Pick(raw) => {
                    let parsed = SegmentRetention::parse(raw)
                        .map_err(|reason| format!("'{key}': {reason}"))?;
                    Ok(SettingValue::Pick(retention_to_string(parsed)))
                }
                _ => Err(format!(
                    "'{key}' must be a retention choice: \"keep\", \"with-session\", or \"days:N\" where N is a positive integer"
                )),
            },
        }
    }

    /// Parse a CLI-style text value into a typed value, validating it
    /// against this definition.
    pub fn parse_input(&self, raw: &str) -> Result<SettingValue, String> {
        let key = self.key;
        match self.kind {
            Kind::Int { .. } => {
                let text = raw.trim();
                let n = text
                    .parse::<u64>()
                    .map_err(|_| format!("'{key}' must be a non-negative integer (got '{raw}')"))?;
                self.validate(&SettingValue::Int(n))
            }
            Kind::Float => self.validate(&SettingValue::Text(raw.to_string())),
            Kind::Bool => match raw.trim().to_ascii_lowercase().as_str() {
                "true" | "on" | "yes" => Ok(SettingValue::Bool(true)),
                "false" | "off" | "no" => Ok(SettingValue::Bool(false)),
                _ => Err(format!(
                    "'{key}' must be a boolean (true/false or on/off; got '{raw}')"
                )),
            },
            Kind::List => {
                let entries: Vec<String> = if raw.trim().is_empty() {
                    Vec::new()
                } else {
                    raw.split(',').map(|part| part.trim().to_string()).collect()
                };
                self.validate(&SettingValue::List(entries))
            }
            Kind::Provider | Kind::Model => {
                self.validate(&SettingValue::Text(raw.to_string()))
            }
            Kind::Text | Kind::LongText => {
                self.validate(&SettingValue::Text(raw.to_string()))
            }
            Kind::Pick(_) | Kind::Retention => {
                self.validate(&SettingValue::Pick(raw.to_string()))
            }
        }
    }

    /// The day count when this setting's value is a `days:N` retention
    /// choice (Part 2 asks for the number separately from the pick).
    pub fn retention_days(&self, value: &SettingValue) -> Option<u64> {
        value.retention_days()
    }

    /// The commented example value used by the generated profile template.
    pub(crate) fn template_literal(&self) -> String {
        match self.key {
            "provider" => "\"OpenRouter\"".to_string(),
            "model" => "\"\"".to_string(),
            "system_prompt_extra" => "\"\"".to_string(),
            "textual_tool_calls" => "\"off\"".to_string(),
            "context_management" => "\"checkpoint\"".to_string(),
            "intelligent_tool_result_trim" => "\"on\"".to_string(),
            "intelligent_tool_result_trim_bypass_extensions"
            | "intelligent_tool_result_trim_bypass_paths"
            | "shell_env_allow" => "\"\"".to_string(),
            "max_inline_output_bytes" => DEFAULT_MAX_INLINE_OUTPUT_BYTES.to_string(),
            "max_inline_output_lines" => DEFAULT_MAX_INLINE_OUTPUT_LINES.to_string(),
            "max_parallel_shell_calls" => DEFAULT_MAX_PARALLEL_SHELL_CALLS.to_string(),
            "reasoning_lines" => DEFAULT_REASONING_LINES.to_string(),
            "reasoning_keep" => format!("\"{}\"", if DEFAULT_REASONING_KEEP { "on" } else { "off" }),
            "turn_summary" => format!("\"{}\"", if DEFAULT_TURN_SUMMARY { "on" } else { "off" }),
            "session_active_time" => format!(
                "\"{}\"",
                if DEFAULT_SESSION_ACTIVE_TIME { "on" } else { "off" }
            ),
            "session_active_time_rounds" => DEFAULT_SESSION_ACTIVE_TIME_ROUNDS.to_string(),
            "wall_clock_timestamp" => format!(
                "\"{}\"",
                if DEFAULT_WALL_CLOCK_TIMESTAMP { "on" } else { "off" }
            ),
            "wall_clock_timestamp_rounds" => DEFAULT_WALL_CLOCK_TIMESTAMP_ROUNDS.to_string(),
            "schedule_tool" => crate::schedule::DEFAULT_SCHEDULE_TOOL.to_string(),
            "edit_tool" => true.to_string(),
            "edit_diff" => format!("\"{}\"", DEFAULT_EDIT_DIFF.as_str()),
            "shell_timeout_seconds" => DEFAULT_SHELL_TIMEOUT_SECONDS.to_string(),
            "turn_timeout_s" => DEFAULT_TURN_TIMEOUT_S.to_string(),
            "recording" => format!("\"{}\"", if DEFAULT_RECORDING { "on" } else { "off" }),
            "temperature" => "0.7".to_string(),
            "markdown" => format!("\"{}\"", if DEFAULT_MARKDOWN { "on" } else { "off" }),
            "quiet" => format!("\"{}\"", if DEFAULT_QUIET { "on" } else { "off" }),
            "agents_md" => format!("\"{}\"", if DEFAULT_AGENTS_MD { "on" } else { "off" }),
            "context_window" => "128000".to_string(),
            "checkpoint_activation_percent" => {
                DEFAULT_CHECKPOINT_ACTIVATION_PERCENT.to_string()
            }
            "checkpoint_interval_rounds" => {
                DEFAULT_CHECKPOINT_INTERVAL_ROUNDS.to_string()
            }
            "collapse_trigger_percent" => DEFAULT_COLLAPSE_TRIGGER_PERCENT.to_string(),
            "collapse_target_percent" => DEFAULT_COLLAPSE_TARGET_PERCENT.to_string(),
            "collapse_protect_recent_segments" => {
                DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS.to_string()
            }
            "intelligent_tool_result_trim_threshold_bytes" => {
                DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES.to_string()
            }
            _ => match self.default_value() {
                SettingValue::Int(n) => n.to_string(),
                SettingValue::Pick(s) => format!("\"{s}\""),
                SettingValue::Bool(b) => b.to_string(),
                SettingValue::List(_) => "\"\"".to_string(),
                SettingValue::Text(s) => format!(
                    "\"{}\"",
                    crate::statefile::basic_string(&s).trim_matches('"')
                ),
                SettingValue::Unset => "\"\"".to_string(),
            },
        }
    }
}

fn validate_list(key: &str, entries: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(entries.len());
    match key {
        "intelligent_tool_result_trim_bypass_extensions" => {
            for raw in entries {
                let entry = raw.trim();
                if entry.is_empty() {
                    return Err(format!("'{key}' contains an empty entry"));
                }
                if entry.contains(',') {
                    return Err(format!("'{key}' entry '{entry}' must not contain a comma"));
                }
                if !entry.starts_with('.') {
                    return Err(format!(
                        "'{key}' entry '{entry}' must start with '.'"
                    ));
                }
                if entry.contains('/') || entry.contains('\\') {
                    return Err(format!(
                        "'{key}' entry '{entry}' must not contain a path separator"
                    ));
                }
                out.push(entry.to_string());
            }
        }
        "intelligent_tool_result_trim_bypass_paths" => {
            for raw in entries {
                let entry = raw.trim();
                if entry.is_empty() {
                    return Err(format!("'{key}' contains an empty entry"));
                }
                if entry.contains(',') {
                    return Err(format!("'{key}' entry '{entry}' must not contain a comma"));
                }
                let normalized = entry.replace('\\', "/");
                let bytes = normalized.as_bytes();
                if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                    return Err(format!(
                        "'{key}' entry '{entry}' must be relative (no drive letter)"
                    ));
                }
                if normalized.starts_with('/') {
                    return Err(format!(
                        "'{key}' entry '{entry}' must be relative (no leading '/' or '\\')"
                    ));
                }
                let mut stripped = normalized.as_str();
                while let Some(rest) = stripped.strip_prefix("./") {
                    stripped = rest;
                }
                if stripped.is_empty() {
                    return Err(format!("'{key}' entry '{entry}' must name a file"));
                }
                if stripped.split('/').any(|component| component == "..") {
                    return Err(format!(
                        "'{key}' entry '{entry}' must not contain a '..' component"
                    ));
                }
                out.push(stripped.to_string());
            }
        }
        "shell_env_allow" => {
            for raw in entries {
                let entry = raw.trim();
                if entry.is_empty() {
                    return Err(format!("'{key}' contains an empty entry"));
                }
                if entry.contains('=') || entry.contains('\0') {
                    return Err(format!(
                        "'{key}' entry '{entry}' is not a valid environment variable name"
                    ));
                }
                if !out.iter().any(|existing| existing == entry) {
                    out.push(entry.to_string());
                }
            }
        }
        _ => {
            for raw in entries {
                let entry = raw.trim();
                if entry.is_empty() {
                    return Err(format!("'{key}' contains an empty entry"));
                }
                out.push(entry.to_string());
            }
        }
    }
    Ok(out)
}

fn parse_on_off(raw: &str, key: &str) -> Result<bool, String> {
    match raw.trim() {
        "on" => Ok(true),
        "off" => Ok(false),
        other => Err(format!("'{key}' value '{other}' is not recognized — use \"on\" or \"off\"")),
    }
}

fn retention_to_string(retention: SegmentRetention) -> String {
    match retention {
        SegmentRetention::Keep => "keep".to_string(),
        SegmentRetention::WithSession => "with-session".to_string(),
        SegmentRetention::Days(days) => retention_days_choice(days),
    }
}

pub(crate) fn canonical_float(value: f64) -> String {
    let mut text = format!("{value}");
    if !text.contains('.') && !text.contains('e') && !text.contains('E') {
        text.push_str(".0");
    }
    text
}

fn format_value(def: &SettingDef, value: &SettingValue) -> String {
    match def.kind {
        Kind::Bool => match value {
            SettingValue::Bool(true) => "on".to_string(),
            SettingValue::Bool(false) => "off".to_string(),
            SettingValue::Unset => def.default_display(),
            _ => String::new(),
        },
        Kind::LongText => match value {
            SettingValue::Text(text) if text.is_empty() => "(empty)".to_string(),
            SettingValue::Text(text) => format!("{} chars", text.chars().count()),
            SettingValue::Unset => "(empty)".to_string(),
            _ => String::new(),
        },
        Kind::List => match value {
            SettingValue::List(entries) if entries.is_empty() => "(empty)".to_string(),
            SettingValue::List(entries) => entries.join(","),
            SettingValue::Unset => "(empty)".to_string(),
            _ => String::new(),
        },
        Kind::Text | Kind::Provider | Kind::Model => match value {
            SettingValue::Text(text) => text.clone(),
            SettingValue::Pick(text) => text.clone(),
            SettingValue::Unset => "(empty)".to_string(),
            _ => String::new(),
        },
        Kind::Int { .. } => match value {
            SettingValue::Int(n) => n.to_string(),
            SettingValue::Unset => "(unset)".to_string(),
            _ => String::new(),
        },
        Kind::Float => match value {
            SettingValue::Text(text) if text.is_empty() => "(unset)".to_string(),
            SettingValue::Text(text) => text.clone(),
            SettingValue::Unset => "(unset)".to_string(),
            _ => String::new(),
        },
        Kind::Pick(_) | Kind::Retention => match value {
            SettingValue::Pick(text) => text.clone(),
            SettingValue::Text(text) => text.clone(),
            SettingValue::Unset => "(unset)".to_string(),
            _ => String::new(),
        },
    }
}

struct AiSnapshot {
    providers: AiProviders,
    raw: Option<toml::Value>,
}

/// The shared settings store: profiles directory plus the `ai.toml` path.
/// It keeps no cache; every operation reads the files afresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsStore {
    pub profiles_dir: PathBuf,
    pub ai_path: PathBuf,
}

impl SettingsStore {
    pub fn new(profiles_dir: impl Into<PathBuf>, ai_path: impl Into<PathBuf>) -> Self {
        SettingsStore {
            profiles_dir: profiles_dir.into(),
            ai_path: ai_path.into(),
        }
    }

    /// Build a store from the `ai.toml` location alone; profiles live in
    /// the sibling `profiles/` directory.
    pub fn from_ai_path(ai_path: impl Into<PathBuf>) -> Self {
        let ai_path = ai_path.into();
        let profiles_dir = ai_path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join("profiles");
        SettingsStore {
            profiles_dir,
            ai_path,
        }
    }

    /// Load the effective profile (the built-in default when no
    /// `profiles/default.toml` has been materialised yet).
    pub fn load_profile(&self, profile: &str) -> Result<Profile, ProfileError> {
        profile::load_profile_for_settings(&self.profiles_dir, profile)
    }

    fn ai_snapshot(&self) -> Result<AiSnapshot, ProfileError> {
        let text = match std::fs::read_to_string(&self.ai_path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(ProfileError::Io(format!(
                    "ai.toml at {}: {e}",
                    self.ai_path.display()
                )))
            }
        };
        let Some(text) = text else {
            return Ok(AiSnapshot {
                providers: AiProviders::default(),
                raw: None,
            });
        };
        let providers = AiProviders::from_toml_str_checked(&text).map_err(|reason| {
            ProfileError::Io(format!(
                "ai.toml at {} is invalid: {reason}",
                self.ai_path.display()
            ))
        })?;
        let raw = toml::from_str::<toml::Value>(&text).map_err(|reason| {
            ProfileError::Io(format!(
                "ai.toml at {} is invalid: {reason}",
                self.ai_path.display()
            ))
        })?;
        Ok(AiSnapshot {
            providers,
            raw: Some(raw),
        })
    }

    fn context_status(
        profile: &Profile,
        providers: &AiProviders,
        effective_provider: Option<&str>,
        effective_model: Option<&str>,
    ) -> SettingStatus {
        let provider = effective_provider.map(str::to_string).or_else(|| {
            profile
                .provider
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
        let model = effective_model.map(str::to_string).or_else(|| {
            profile
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
        match (provider.as_deref(), model.as_deref()) {
            (Some(provider), Some(model)) => {
                if providers.context_window_for(provider, model).is_some() {
                    SettingStatus::Active
                } else {
                    SettingStatus::Inactive(format!(
                        "no declared context_window for provider '{provider}' and model '{model}'"
                    ))
                }
            }
            (Some(provider), None) => SettingStatus::Unknown(format!(
                "the model for provider '{provider}' cannot be determined, so context_window status is unknown"
            )),
            _ => SettingStatus::Unknown(
                "the model cannot be determined, so context_window status is unknown".to_string(),
            ),
        }
    }

    fn effective_provider_model(
        profile: &Profile,
        providers: &AiProviders,
    ) -> (Option<String>, Option<String>) {
        let provider = match profile
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(name) => Some(name.to_string()),
            None => providers.list.first().map(|p| p.name.clone()),
        };
        let model = match profile
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(model) => Some(model.to_string()),
            None => provider
                .as_deref()
                .and_then(|name| providers.provider_named(name))
                .map(|provider| provider.model.trim().to_string())
                .filter(|model| !model.is_empty()),
        };
        (provider, model)
    }

    fn profile_state(
        &self,
        def: &'static SettingDef,
        profile: &Profile,
        providers: &AiProviders,
        effective_provider: Option<&str>,
        effective_model: Option<&str>,
        status: &SettingStatus,
    ) -> SettingState {
        let (value, source, display) = match def.key {
            "capabilities.shell" => {
                if profile.shell_explicit {
                    let on = profile.capabilities.shell;
                    let display = if on {
                        "on".to_string()
                    } else {
                        "off (standing opt-out)".to_string()
                    };
                    (SettingValue::Bool(on), Source::Profile, display)
                } else {
                    (
                        SettingValue::Unset,
                        Source::Default,
                        "on (default)".to_string(),
                    )
                }
            }
            "schedule_tool" => {
                let on = profile
                    .schedule_tool
                    .unwrap_or(crate::schedule::DEFAULT_SCHEDULE_TOOL);
                let source = if profile.schedule_tool.is_some() {
                    Source::Profile
                } else {
                    Source::Default
                };
                (
                    SettingValue::Bool(on),
                    source,
                    if on { "on" } else { "off" }.into(),
                )
            }
            "edit_tool" => {
                let on = profile.edit_tool.unwrap_or(true);
                let source = if profile.edit_tool.is_some() {
                    Source::Profile
                } else {
                    Source::Default
                };
                (
                    SettingValue::Bool(on),
                    source,
                    if on { "on" } else { "off" }.into(),
                )
            }
            "edit_diff" => match profile.edit_diff {
                Some(mode) => (
                    SettingValue::Pick(mode.as_str().to_string()),
                    Source::Profile,
                    mode.as_str().to_string(),
                ),
                None => default_state(def),
            },
            "provider" => {
                if let Some(provider) = profile.provider.as_deref() {
                    (
                        SettingValue::Text(provider.to_string()),
                        Source::Profile,
                        provider.to_string(),
                    )
                } else if let Some(provider) = effective_provider {
                    (
                        SettingValue::Text(provider.to_string()),
                        Source::Default,
                        provider.to_string(),
                    )
                } else {
                    (
                        SettingValue::Unset,
                        Source::Default,
                        "(first defined provider)".to_string(),
                    )
                }
            }
            "model" => {
                if let Some(model) = profile.model.as_deref() {
                    (
                        SettingValue::Text(model.to_string()),
                        Source::Profile,
                        model.to_string(),
                    )
                } else if let Some(model) = effective_model {
                    (
                        SettingValue::Text(model.to_string()),
                        Source::Default,
                        model.to_string(),
                    )
                } else {
                    (
                        SettingValue::Unset,
                        Source::Default,
                        "(the provider's own default)".to_string(),
                    )
                }
            }
            "system_prompt_extra" => match &profile.system_prompt_extra {
                Some(text) => (
                    SettingValue::Text(text.clone()),
                    Source::Profile,
                    format_value(def, &SettingValue::Text(text.clone())),
                ),
                None => {
                    let value = SettingValue::Text(String::new());
                    (
                        value.clone(),
                        Source::Default,
                        format_value(def, &value),
                    )
                }
            },
            "textual_tool_calls" => match profile.textual_tool_calls {
                Some(execute) => {
                    let text = if execute { "execute" } else { "off" };
                    (
                        SettingValue::Pick(text.to_string()),
                        Source::Profile,
                        text.to_string(),
                    )
                }
                None => {
                    let value = SettingValue::Pick("off".to_string());
                    (
                        value.clone(),
                        Source::Default,
                        format_value(def, &value),
                    )
                }
            },
            "max_parallel_shell_calls" => {
                numeric_option_state(def, profile.max_parallel_shell_calls.map(|n| n as u64))
            }
            "shell_timeout_seconds" => numeric_option_state(def, profile.shell_timeout_seconds),
            "turn_timeout_s" => numeric_option_state(def, profile.turn_timeout_s),
            "reasoning_keep" => on_off_option_state(def, profile.reasoning_keep),
            "turn_summary" => on_off_option_state(def, profile.turn_summary),
            "session_active_time" => on_off_option_state(def, profile.session_active_time),
            "session_active_time_rounds" => {
                numeric_option_state(def, profile.session_active_time_rounds)
            }
            "wall_clock_timestamp" => on_off_option_state(def, profile.wall_clock_timestamp),
            "wall_clock_timestamp_rounds" => {
                numeric_option_state(def, profile.wall_clock_timestamp_rounds)
            }
            "recording" => on_off_option_state(def, profile.recording),
            "markdown" => on_off_option_state(def, profile.markdown),
            "quiet" => on_off_option_state(def, profile.quiet),
            "agents_md" => on_off_option_state(def, profile.agents_md),
            "temperature" => match profile.temperature {
                Some(value) => (
                    SettingValue::Text(canonical_float(value)),
                    Source::Profile,
                    canonical_float(value),
                ),
                None => default_state(def),
            },
            "context_window" => {
                let pair = effective_provider.zip(effective_model);
                match pair.and_then(|(provider, model)| {
                    providers.model_metadata_for(provider, model)
                }) {
                    Some(metadata) => {
                        let value = SettingValue::Int(metadata.context_window);
                        (
                            value.clone(),
                            if metadata.detected {
                                Source::Detected
                            } else {
                                Source::Declared
                            },
                            format_value(def, &value),
                        )
                    }
                    None => (
                        SettingValue::Unset,
                        Source::NotDeclared,
                        "(not declared)".to_string(),
                    ),
                }
            }
            "reasoning_lines" => numeric_option_state(def, profile.reasoning_lines),
            "context_management" => match profile.context_management {
                Some(mode) => (
                    SettingValue::Pick(mode.as_str().to_string()),
                    Source::Profile,
                    mode.as_str().to_string(),
                ),
                None => default_state(def),
            },
            "checkpoint_activation_percent" => {
                numeric_option_state(def, profile.checkpoint_activation_percent)
            }
            "checkpoint_interval_rounds" => {
                numeric_option_state(def, profile.checkpoint_interval_rounds)
            }
            "collapse_trigger_percent" => {
                numeric_option_state(def, profile.collapse_trigger_percent)
            }
            "collapse_target_percent" => {
                numeric_option_state(def, profile.collapse_target_percent)
            }
            "collapse_protect_recent_segments" => {
                numeric_option_state(def, profile.collapse_protect_recent_segments)
            }
            "intelligent_tool_result_trim" => match profile.intelligent_tool_result_trim {
                Some(mode) => (
                    SettingValue::Pick(mode.as_str().to_string()),
                    Source::Profile,
                    mode.as_str().to_string(),
                ),
                None => default_state(def),
            },
            "intelligent_tool_result_trim_threshold_bytes" => numeric_option_state(
                def,
                profile
                    .intelligent_tool_result_trim_threshold_bytes
                    .map(|n| n as u64),
            ),
            "intelligent_tool_result_trim_bypass_extensions" => list_option_state(
                def,
                profile
                    .intelligent_tool_result_trim_bypass_extensions
                    .as_deref(),
            ),
            "intelligent_tool_result_trim_bypass_paths" => list_option_state(
                def,
                profile
                    .intelligent_tool_result_trim_bypass_paths
                    .as_deref(),
            ),
            "shell_env_allow" => list_option_state(
                def,
                profile.shell_env_allow.as_deref(),
            ),
            "max_inline_output_bytes" => {
                numeric_option_state(def, profile.max_inline_output_bytes.map(|n| n as u64))
            }
            "max_inline_output_lines" => {
                numeric_option_state(def, profile.max_inline_output_lines.map(|n| n as u64))
            }
            _ => default_state(def),
        };
        SettingState {
            def,
            value,
            source,
            display,
            status: if def.uses_context_window() {
                status.clone()
            } else {
                SettingStatus::Active
            },
        }
    }

    fn global_state(
        &self,
        def: &'static SettingDef,
        snapshot: &AiSnapshot,
    ) -> Result<SettingState, ProfileError> {
        let present = snapshot
            .raw
            .as_ref()
            .and_then(|value| value.as_table())
            .is_some_and(|table| table.contains_key(def.key));
        let (value, source) = match def.key {
            "daemon_provider_keys" => (
                SettingValue::Bool(snapshot.providers.daemon_provider_keys),
                if present { Source::Global } else { Source::Default },
            ),
            "sfx" => {
                let choice = if snapshot.providers.sfx { "on" } else { "off" };
                (
                    SettingValue::Pick(choice.to_string()),
                    if present {
                        Source::Global
                    } else {
                        Source::Default
                    },
                )
            }
            "segment_retention" => (
                SettingValue::Pick(retention_to_string(
                    snapshot.providers.segment_retention,
                )),
                if present {
                    Source::Global
                } else {
                    Source::Default
                },
            ),
            _ => {
                return Err(ProfileError::Io(format!(
                    "unknown global setting '{}'",
                    def.key
                )))
            }
        };
        let display = format_value(def, &value);
        Ok(SettingState {
            def,
            value,
            source,
            display,
            status: SettingStatus::Active,
        })
    }

    /// All settings in registry order, read fresh from disk.
    pub fn state(&self, profile: &str) -> Result<Vec<SettingState>, ProfileError> {
        let profile_data = self.load_profile(profile)?;
        let snapshot = self.ai_snapshot()?;
        let (effective_provider, effective_model) =
            Self::effective_provider_model(&profile_data, &snapshot.providers);
        let context_status = Self::context_status(
            &profile_data,
            &snapshot.providers,
            effective_provider.as_deref(),
            effective_model.as_deref(),
        );
        let mut out = Vec::with_capacity(registry().len());
        for def in registry() {
            let state = match def.scope {
                Scope::Profile | Scope::Model => self.profile_state(
                    def,
                    &profile_data,
                    &snapshot.providers,
                    effective_provider.as_deref(),
                    effective_model.as_deref(),
                    &context_status,
                ),
                Scope::Global => self.global_state(def, &snapshot)?,
            };
            out.push(state);
        }
        Ok(out)
    }

    fn state_for_key(&self, profile: &str, key: &str) -> Result<SettingState, ProfileError> {
        let def = setting_def(key).ok_or_else(|| unknown_setting_error(key))?;
        match def.scope {
            Scope::Global => {
                let snapshot = self.ai_snapshot()?;
                self.global_state(def, &snapshot)
            }
            Scope::Profile | Scope::Model => self
                .state(profile)?
                .into_iter()
                .find(|state| state.def.key == key)
                .ok_or_else(|| unknown_setting_error(key)),
        }
    }

    fn set_global(
        &self,
        def: &'static SettingDef,
        value: &SettingValue,
    ) -> Result<(), ProfileError> {
        let rendered = match (def.key, value) {
            ("daemon_provider_keys", SettingValue::Bool(enabled)) => enabled.to_string(),
            ("sfx", SettingValue::Pick(choice)) => {
                crate::statefile::basic_string(choice.trim())
            }
            ("segment_retention", SettingValue::Pick(choice)) => {
                crate::statefile::basic_string(choice.trim())
            }
            _ => {
                return Err(ProfileError::Io(format!(
                    "setting '{}' is not a global setting in ai.toml",
                    def.key
                )))
            }
        };
        self.write_ai_top_level(def.key, Some(rendered))
    }

    fn reset_global(&self, def: &'static SettingDef) -> Result<(), ProfileError> {
        self.write_ai_top_level(def.key, None)
    }

    fn write_ai_top_level(
        &self,
        key: &str,
        rendered: Option<String>,
    ) -> Result<(), ProfileError> {
        let path = &self.ai_path;
        let outcome = persist::transact(
            path,
            &TransactOpts::default(),
            |current: Option<&str>| -> Result<Option<String>, ProfileError> {
                if current.is_none() && rendered.is_none() {
                    return Ok(None);
                }
                let base = current.unwrap_or("");
                if current.is_some() {
                    let _: toml::Value = toml::from_str(base).map_err(|reason| {
                        ProfileError::Io(format!(
                            "ai.toml at {} is invalid: {reason}",
                            path.display()
                        ))
                    })?;
                }
                let edited = profile::edit_top_level_scalar(base, key, rendered.clone());
                if current.is_some() && edited == base {
                    return Ok(None);
                }
                AiProviders::from_toml_str_checked(&edited).map_err(|reason| {
                    ProfileError::Io(format!(
                        "ai.toml at {} is invalid: {reason}",
                        path.display()
                    ))
                })?;
                Ok(Some(edited))
            },
        );
        match outcome {
            Ok(_) => Ok(()),
            Err(persist::PersistError::Aborted(e)) => Err(e),
            Err(e) => Err(ProfileError::Io(format!(
                "ai.toml at {}: {e}",
                path.display()
            ))),
        }
    }

    /// Write one setting immediately through the locked transaction, then
    /// re-read and return its new state. Refusals write nothing.
    pub fn set(
        &self,
        profile: &str,
        key: &str,
        value: SettingValue,
    ) -> Result<SettingState, ProfileError> {
        let def = setting_def(key).ok_or_else(|| unknown_setting_error(key))?;
        value
            .validate_for(def)
            .map_err(|reason| ProfileError::Io(reason))?;
        let canonical = if matches!(value, SettingValue::Unset) {
            SettingValue::Unset
        } else {
            def.validate(&value)
                .map_err(|reason| ProfileError::Io(reason))?
        };
        if matches!(canonical, SettingValue::Unset) {
            return self.reset(profile, key);
        }
        match def.scope {
            Scope::Global => {
                self.set_global(def, &canonical)?;
                self.state_for_key(profile, key)
            }
            Scope::Profile => {
                let changes = profile_changes_for_set(def, &canonical)
                    .map_err(ProfileError::Io)?;
                profile::apply_profile_changes_for_settings(
                    &self.profiles_dir,
                    profile,
                    &changes,
                    true,
                )?;
                self.state_for_key(profile, key)
            }
            Scope::Model => {
                self.set_context_window(profile, &canonical)?;
                self.state_for_key(profile, key)
            }
        }
    }

    /// Remove one setting key, returning it to its intrinsic default.
    /// Resetting an already-unset key is a no-op success.
    pub fn reset(
        &self,
        profile: &str,
        key: &str,
    ) -> Result<SettingState, ProfileError> {
        let def = setting_def(key).ok_or_else(|| unknown_setting_error(key))?;
        match def.scope {
            Scope::Global => {
                self.reset_global(def)?;
                self.state_for_key(profile, key)
            }
            Scope::Profile => {
                let changes = profile_changes_for_reset(def);
                profile::apply_profile_changes_for_settings(
                    &self.profiles_dir,
                    profile,
                    &changes,
                    false,
                )?;
                self.state_for_key(profile, key)
            }
            Scope::Model => {
                self.reset_context_window(profile)?;
                self.state_for_key(profile, key)
            }
        }
    }

    fn effective_pair(
        &self,
        profile: &str,
    ) -> Result<(Profile, AiSnapshot, String, String), ProfileError> {
        let profile_data = self.load_profile(profile)?;
        let snapshot = self.ai_snapshot()?;
        let (provider, model) =
            Self::effective_provider_model(&profile_data, &snapshot.providers);
        let provider = provider.ok_or_else(|| {
            ProfileError::Io(format!(
                "'context_window' requires a known provider for profile '{profile}'"
            ))
        })?;
        let model = model.ok_or_else(|| {
            ProfileError::Io(format!(
                "'context_window' requires a known model for profile '{profile}' (provider '{provider}')"
            ))
        })?;
        Ok((profile_data, snapshot, provider, model))
    }

    fn set_context_window(
        &self,
        profile: &str,
        value: &SettingValue,
    ) -> Result<(), ProfileError> {
        let SettingValue::Int(window) = value else {
            return Err(ProfileError::Io(
                "'context_window' must be an integer".to_string(),
            ));
        };
        let (_profile_data, _snapshot, provider, model) = self.effective_pair(profile)?;
        self.write_model_metadata(&provider, &model, Some(*window), None)
    }

    fn reset_context_window(&self, profile: &str) -> Result<(), ProfileError> {
        let (_profile_data, _snapshot, provider, model) = self.effective_pair(profile)?;
        self.remove_model_metadata(&provider, &model)
    }

    fn write_model_metadata(
        &self,
        provider: &str,
        model: &str,
        window: Option<u64>,
        detected_comment: Option<&str>,
    ) -> Result<(), ProfileError> {
        let path = &self.ai_path;
        let provider_owned = provider.to_string();
        let model_owned = model.to_string();
        let comment = detected_comment.map(str::to_string);
        let outcome = persist::transact(
            path,
            &TransactOpts::default(),
            |current: Option<&str>| -> Result<Option<String>, ProfileError> {
                let Some(current) = current else {
                    return Err(ProfileError::Io(format!(
                        "ai.toml at {} does not exist",
                        path.display()
                    )));
                };
                let providers = AiProviders::from_toml_str_checked(current).map_err(|reason| {
                    ProfileError::Io(format!(
                        "ai.toml at {} is invalid: {reason}",
                        path.display()
                    ))
                })?;
                match (window, &comment) {
                    (Some(window), Some(_)) => {
                        // Manual entry (or an existing detected entry) always wins.
                        if providers.context_window_for(&provider_owned, &model_owned).is_some() {
                            return Ok(None);
                        }
                        let verdict = crate::spanwrite::upsert_model_metadata(
                            current,
                            &provider_owned,
                            &model_owned,
                            window,
                            comment.as_deref(),
                        );
                        match verdict {
                            crate::spanwrite::SpanVerdict::Applied(edited) => {
                                let after = AiProviders::from_toml_str_checked(&edited)
                                    .map_err(|reason| {
                                        ProfileError::Io(format!(
                                            "ai.toml at {} is invalid: {reason}",
                                            path.display()
                                        ))
                                    })?;
                                if after.context_window_for(&provider_owned, &model_owned)
                                    != Some(window)
                                {
                                    return Err(ProfileError::Io(
                                        "the context_window write could not be verified".into(),
                                    ));
                                }
                                Ok(Some(edited))
                            }
                            crate::spanwrite::SpanVerdict::AlreadyApplied => Ok(None),
                            crate::spanwrite::SpanVerdict::Unmanaged(reason) => {
                                Err(ProfileError::Io(reason))
                            }
                        }
                    }
                    (Some(window), None) => {
                        let verdict = crate::spanwrite::upsert_model_metadata(
                            current,
                            &provider_owned,
                            &model_owned,
                            window,
                            None,
                        );
                        match verdict {
                            crate::spanwrite::SpanVerdict::Applied(edited) => {
                                let after = AiProviders::from_toml_str_checked(&edited)
                                    .map_err(|reason| {
                                        ProfileError::Io(format!(
                                            "ai.toml at {} is invalid: {reason}",
                                            path.display()
                                        ))
                                    })?;
                                if after.context_window_for(&provider_owned, &model_owned)
                                    != Some(window)
                                {
                                    return Err(ProfileError::Io(
                                        "the context_window write could not be verified".into(),
                                    ));
                                }
                                Ok(Some(edited))
                            }
                            crate::spanwrite::SpanVerdict::AlreadyApplied => Ok(None),
                            crate::spanwrite::SpanVerdict::Unmanaged(reason) => {
                                Err(ProfileError::Io(reason))
                            }
                        }
                    }
                    (None, _) => {
                        if providers.context_window_for(&provider_owned, &model_owned).is_none() {
                            return Ok(None);
                        }
                        let verdict = crate::spanwrite::remove_model_metadata(
                            current,
                            &provider_owned,
                            &model_owned,
                        );
                        match verdict {
                            crate::spanwrite::SpanVerdict::Applied(edited) => {
                                AiProviders::from_toml_str_checked(&edited).map_err(|reason| {
                                    ProfileError::Io(format!(
                                        "ai.toml at {} is invalid: {reason}",
                                        path.display()
                                    ))
                                })?;
                                Ok(Some(edited))
                            }
                            crate::spanwrite::SpanVerdict::AlreadyApplied => Ok(None),
                            crate::spanwrite::SpanVerdict::Unmanaged(reason) => {
                                Err(ProfileError::Io(reason))
                            }
                        }
                    }
                }
            },
        );
        match outcome {
            Ok(_) => Ok(()),
            Err(persist::PersistError::Aborted(e)) => Err(e),
            Err(e) => Err(ProfileError::Io(format!(
                "ai.toml at {}: {e}",
                path.display()
            ))),
        }
    }

    fn remove_model_metadata(&self, provider: &str, model: &str) -> Result<(), ProfileError> {
        self.write_model_metadata(provider, model, None, None)
    }

    /// Cache a lazily detected context window in `ai.toml` under the same
    /// locked transaction as `config set`. An existing entry always wins
    /// and is never overwritten.
    pub fn cache_detected_context_window(
        &self,
        provider: &str,
        model: &str,
        window: u64,
    ) -> Result<bool, ProfileError> {
        let now = crate::ailog::rfc3339_utc(SystemTime::now());
        let date = now.split('T').next().unwrap_or(&now).to_string();
        let comment = format!("detected {date}");
        let path = &self.ai_path;
        let provider_owned = provider.to_string();
        let model_owned = model.to_string();
        let outcome = persist::transact(
            path,
            &TransactOpts::default(),
            |current: Option<&str>| -> Result<Option<String>, ProfileError> {
                let Some(current) = current else {
                    return Ok(None);
                };
                let providers = AiProviders::from_toml_str_checked(current).map_err(|reason| {
                    ProfileError::Io(format!(
                        "ai.toml at {} is invalid: {reason}",
                        path.display()
                    ))
                })?;
                if providers.context_window_for(&provider_owned, &model_owned).is_some() {
                    return Ok(None);
                }
                match crate::spanwrite::upsert_model_metadata(
                    current,
                    &provider_owned,
                    &model_owned,
                    window,
                    Some(&comment),
                ) {
                    crate::spanwrite::SpanVerdict::Applied(edited) => {
                        let after = AiProviders::from_toml_str_checked(&edited).map_err(|reason| {
                            ProfileError::Io(format!(
                                "ai.toml at {} is invalid: {reason}",
                                path.display()
                            ))
                        })?;
                        if after.context_window_for(&provider_owned, &model_owned) != Some(window) {
                            return Err(ProfileError::Io(
                                "the detected context_window cache could not be verified".into(),
                            ));
                        }
                        Ok(Some(edited))
                    }
                    crate::spanwrite::SpanVerdict::AlreadyApplied => Ok(None),
                    crate::spanwrite::SpanVerdict::Unmanaged(reason) => {
                        Err(ProfileError::Io(reason))
                    }
                }
            },
        );
        match outcome {
            Ok(persist::TransactOutcome::Written) => Ok(true),
            Ok(persist::TransactOutcome::Unchanged) => Ok(false),
            Err(persist::PersistError::Aborted(e)) => Err(e),
            Err(e) => Err(ProfileError::Io(format!(
                "ai.toml at {}: {e}",
                path.display()
            ))),
        }
    }

    /// Profile names discovered under this store's profiles directory,
    /// built-in `default` first, for a frontend profile picker.
    pub fn profile_names(&self) -> Vec<String> {
        profile::list_profiles(&self.profiles_dir)
            .into_iter()
            .map(|entry| entry.name().to_string())
            .collect()
    }

    /// Provider choices from `ai.toml` for pickers.
    pub fn providers(&self) -> Vec<ProviderChoice> {
        AiProviders::load_from(&self.ai_path)
            .list
            .into_iter()
            .map(|provider| ProviderChoice {
                name: provider.name,
                default_model: provider.model.clone(),
                model: provider.model,
            })
            .collect()
    }

    /// Fetch a provider's `/models` list through the existing client code.
    /// Err when the provider is unknown or discovery is unreachable; callers
    /// fall back to free text.
    pub fn models(&self, provider: &str) -> Result<Vec<ModelInfo>, String> {
        let providers = AiProviders::load_from(&self.ai_path);
        let Some(provider) = providers.provider_named(provider) else {
            return Err(format!("no provider named '{provider}'"));
        };
        let cfg = client::config_for(
            provider,
            None,
            "",
            ContextPolicy::default(),
        );
        let store = crate::gevcard::installed_store(&self.ai_path)
            .map_err(|error| error.to_string())?;
        let key = client::resolve_key_live(&cfg, store.as_deref()).into_key();
        if cfg.auth == AuthMethod::Stored {
            client::list_models_stored(&cfg.base_url, key.as_deref())
        } else {
            client::list_models(&cfg.base_url, key.as_deref())
        }
    }

    /// Alias for [`SettingsStore::models`] with an explicit provider name.
    pub fn models_for(&self, provider: &str) -> Result<Vec<ModelInfo>, String> {
        self.models(provider)
    }
}

impl SettingValue {
    fn validate_for(&self, def: &SettingDef) -> Result<(), String> {
        if matches!(self, SettingValue::Unset) {
            return Ok(());
        }
        def.validate(self).map(|_| ())
    }
}

fn unknown_setting_error(key: &str) -> ProfileError {
    let known = registry()
        .iter()
        .map(|def| def.key)
        .collect::<Vec<_>>()
        .join(", ");
    ProfileError::Io(format!(
        "unknown setting '{key}' — known settings: {known}"
    ))
}

fn default_state(def: &'static SettingDef) -> (SettingValue, Source, String) {
    let value = def.default_value();
    let display = def.default_display();
    (value, Source::Default, display)
}

fn numeric_option_state(
    def: &'static SettingDef,
    value: Option<u64>,
) -> (SettingValue, Source, String) {
    match value {
        Some(value) => {
            let setting = SettingValue::Int(value);
            (
                setting.clone(),
                Source::Profile,
                format_value(def, &setting),
            )
        }
        None => default_state(def),
    }
}

fn on_off_option_state(
    def: &'static SettingDef,
    value: Option<bool>,
) -> (SettingValue, Source, String) {
    match value {
        Some(on) => {
            let setting = SettingValue::Pick(if on { "on" } else { "off" }.to_string());
            (
                setting.clone(),
                Source::Profile,
                format_value(def, &setting),
            )
        }
        None => default_state(def),
    }
}

fn list_option_state(
    def: &'static SettingDef,
    value: Option<&[String]>,
) -> (SettingValue, Source, String) {
    match value {
        Some(entries) => {
            let setting = SettingValue::List(entries.to_vec());
            (
                setting.clone(),
                Source::Profile,
                format_value(def, &setting),
            )
        }
        None => default_state(def),
    }
}

fn profile_changes_for_set(
    def: &SettingDef,
    value: &SettingValue,
) -> Result<ProfileChanges, String> {
    let mut changes = ProfileChanges::default();
    let text = || -> Result<String, String> {
        match value {
            SettingValue::Text(text) | SettingValue::Pick(text) => Ok(text.clone()),
            _ => Err(format!("setting '{}' expects a text value", def.key)),
        }
    };
    let number = || -> Result<u64, String> {
        match value {
            SettingValue::Int(n) => Ok(*n),
            _ => Err(format!("setting '{}' expects an integer", def.key)),
        }
    };
    let boolean = || -> Result<bool, String> {
        match value {
            SettingValue::Bool(b) => Ok(*b),
            _ => Err(format!("setting '{}' expects a boolean", def.key)),
        }
    };
    match def.key {
        "provider" => changes.provider = Some(Some(text()?)),
        "model" => changes.model = Some(Some(text()?)),
        "system_prompt_extra" => changes.system_prompt_extra = Some(Some(text()?)),
        "capabilities.shell" => changes.shell = Some(Some(boolean()?)),
        "schedule_tool" => changes.schedule_tool = Some(Some(boolean()?)),
        "edit_tool" => changes.edit_tool = Some(Some(boolean()?)),
        "edit_diff" => {
            let mode = EditDiff::parse(&text()?)?;
            changes.edit_diff = Some(Some(mode));
        }
        "textual_tool_calls" => {
            let raw = text()?;
            let execute = match raw.as_str() {
                "execute" => true,
                "off" => false,
                other => {
                    return Err(format!(
                        "'textual_tool_calls' value '{other}' is not recognized — use \"off\" or \"execute\""
                    ))
                }
            };
            changes.textual_tool_calls = Some(Some(execute));
        }
        "max_parallel_shell_calls" => {
            changes.max_parallel_shell_calls = Some(Some(number()? as usize))
        }
        "reasoning_lines" => changes.reasoning_lines = Some(Some(number()?)),
        "shell_timeout_seconds" => changes.shell_timeout_seconds = Some(Some(number()?)),
        "turn_timeout_s" => changes.turn_timeout_s = Some(Some(number()?)),
        "reasoning_keep" => {
            changes.reasoning_keep = Some(Some(parse_on_off(&text()?, "reasoning_keep")?))
        }
        "turn_summary" => {
            changes.turn_summary = Some(Some(parse_on_off(&text()?, "turn_summary")?))
        }
        "session_active_time" => {
            changes.session_active_time =
                Some(Some(parse_on_off(&text()?, "session_active_time")?))
        }
        "session_active_time_rounds" => {
            changes.session_active_time_rounds = Some(Some(number()?))
        }
        "wall_clock_timestamp" => {
            changes.wall_clock_timestamp =
                Some(Some(parse_on_off(&text()?, "wall_clock_timestamp")?))
        }
        "wall_clock_timestamp_rounds" => {
            changes.wall_clock_timestamp_rounds = Some(Some(number()?))
        }
        "recording" => changes.recording = Some(Some(parse_on_off(&text()?, "recording")?)),
        "markdown" => changes.markdown = Some(Some(parse_on_off(&text()?, "markdown")?)),
        "quiet" => changes.quiet = Some(Some(parse_on_off(&text()?, "quiet")?)),
        "agents_md" => changes.agents_md = Some(Some(parse_on_off(&text()?, "agents_md")?)),
        "temperature" => {
            let n = value
                .as_float()
                .ok_or_else(|| "'temperature' expects a number".to_string())?;
            changes.temperature = Some(Some(n));
        }
        "context_management" => {
            let mode = ContextManagement::parse(&text()?)?;
            changes.context_management = Some(Some(mode));
        }
        "checkpoint_activation_percent" => {
            changes.checkpoint_activation_percent = Some(Some(number()?))
        }
        "checkpoint_interval_rounds" => {
            changes.checkpoint_interval_rounds = Some(Some(number()?))
        }
        "collapse_trigger_percent" => {
            changes.collapse_trigger_percent = Some(Some(number()?))
        }
        "collapse_target_percent" => {
            changes.collapse_target_percent = Some(Some(number()?))
        }
        "collapse_protect_recent_segments" => {
            changes.collapse_protect_recent_segments = Some(Some(number()?))
        }
        "intelligent_tool_result_trim" => {
            let mode = IntelligentToolResultTrim::parse(&text()?)?;
            changes.intelligent_tool_result_trim = Some(Some(mode));
        }
        "intelligent_tool_result_trim_threshold_bytes" => {
            changes.intelligent_tool_result_trim_threshold_bytes =
                Some(Some(number()? as usize))
        }
        "intelligent_tool_result_trim_bypass_extensions" => match value {
            SettingValue::List(entries) => {
                changes.intelligent_tool_result_trim_bypass_extensions =
                    Some(Some(entries.clone()))
            }
            _ => return Err(format!("'{}' expects a list", def.key)),
        },
        "intelligent_tool_result_trim_bypass_paths" => match value {
            SettingValue::List(entries) => {
                changes.intelligent_tool_result_trim_bypass_paths =
                    Some(Some(entries.clone()))
            }
            _ => return Err(format!("'{}' expects a list", def.key)),
        },
        "shell_env_allow" => match value {
            SettingValue::List(entries) => {
                changes.shell_env_allow = Some(Some(entries.clone()))
            }
            _ => return Err(format!("'{}' expects a list", def.key)),
        },
        "max_inline_output_bytes" => {
            changes.max_inline_output_bytes = Some(Some(number()? as usize))
        }
        "max_inline_output_lines" => {
            changes.max_inline_output_lines = Some(Some(number()? as usize))
        }
        other => {
            return Err(format!(
                "setting '{other}' is not a profile setting"
            ))
        }
    }
    Ok(changes)
}

fn profile_changes_for_reset(def: &SettingDef) -> ProfileChanges {
    let mut changes = ProfileChanges::default();
    match def.key {
        "provider" => changes.provider = Some(None),
        "model" => changes.model = Some(None),
        "system_prompt_extra" => changes.system_prompt_extra = Some(None),
        "capabilities.shell" => changes.shell = Some(None),
        "schedule_tool" => changes.schedule_tool = Some(None),
        "edit_tool" => changes.edit_tool = Some(None),
        "edit_diff" => changes.edit_diff = Some(None),
        "textual_tool_calls" => changes.textual_tool_calls = Some(None),
        "max_parallel_shell_calls" => changes.max_parallel_shell_calls = Some(None),
        "reasoning_lines" => changes.reasoning_lines = Some(None),
        "shell_timeout_seconds" => changes.shell_timeout_seconds = Some(None),
        "turn_timeout_s" => changes.turn_timeout_s = Some(None),
        "shell_env_allow" => changes.shell_env_allow = Some(None),
        "reasoning_keep" => changes.reasoning_keep = Some(None),
        "turn_summary" => changes.turn_summary = Some(None),
        "session_active_time" => changes.session_active_time = Some(None),
        "session_active_time_rounds" => changes.session_active_time_rounds = Some(None),
        "wall_clock_timestamp" => changes.wall_clock_timestamp = Some(None),
        "wall_clock_timestamp_rounds" => changes.wall_clock_timestamp_rounds = Some(None),
        "recording" => changes.recording = Some(None),
        "markdown" => changes.markdown = Some(None),
        "quiet" => changes.quiet = Some(None),
        "agents_md" => changes.agents_md = Some(None),
        "temperature" => changes.temperature = Some(None),
        "context_management" => changes.context_management = Some(None),
        "checkpoint_activation_percent" => {
            changes.checkpoint_activation_percent = Some(None)
        }
        "checkpoint_interval_rounds" => changes.checkpoint_interval_rounds = Some(None),
        "collapse_trigger_percent" => changes.collapse_trigger_percent = Some(None),
        "collapse_target_percent" => changes.collapse_target_percent = Some(None),
        "collapse_protect_recent_segments" => {
            changes.collapse_protect_recent_segments = Some(None)
        }
        "intelligent_tool_result_trim" => {
            changes.intelligent_tool_result_trim = Some(None)
        }
        "intelligent_tool_result_trim_threshold_bytes" => {
            changes.intelligent_tool_result_trim_threshold_bytes = Some(None)
        }
        "intelligent_tool_result_trim_bypass_extensions" => {
            changes.intelligent_tool_result_trim_bypass_extensions = Some(None)
        }
        "intelligent_tool_result_trim_bypass_paths" => {
            changes.intelligent_tool_result_trim_bypass_paths = Some(None)
        }
        "max_inline_output_bytes" => changes.max_inline_output_bytes = Some(None),
        "max_inline_output_lines" => changes.max_inline_output_lines = Some(None),
        _ => {}
    }
    changes
}

/// Persist the CLI `--sfx` / `--no-sfx` choice into `ai.toml` through the
/// core global-setting path.
pub fn persist_sfx(ai_path: &Path, on: bool) -> Result<(), ProfileError> {
    let store = SettingsStore::from_ai_path(ai_path);
    let value = SettingValue::Pick(if on { "on" } else { "off" }.to_string());
    store
        .set(DEFAULT_PROFILE, "sfx", value)
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::AiConfig;

    fn make_store(tag: &str) -> (crate::temp::TestDir, SettingsStore) {
        let dir = crate::temp::TestDir::new(tag);
        let profiles = dir.join("profiles");
        let ai = dir.join("ai.toml");
        (dir, SettingsStore::new(profiles, ai))
    }

    fn write_named(store: &SettingsStore, name: &str, text: &str) {
        std::fs::create_dir_all(&store.profiles_dir).unwrap();
        std::fs::write(profile::profile_path(&store.profiles_dir, name), text).unwrap();
    }

    fn find_state<'a>(states: &'a [SettingState], key: &str) -> &'a SettingState {
        states
            .iter()
            .find(|state| state.def.key == key)
            .unwrap_or_else(|| panic!("missing {key}"))
    }

    #[test]
    fn registry_covers_every_profile_key_and_only_profile_keys() {
        let expected = [
            "provider",
            "model",
            "system_prompt_extra",
            "agents_md",
            "max_inline_output_bytes",
            "max_inline_output_lines",
            "max_parallel_shell_calls",
            "checkpoint_activation_percent",
            "checkpoint_interval_rounds",
            "collapse_trigger_percent",
            "collapse_target_percent",
            "collapse_protect_recent_segments",
            "reasoning_lines",
            "reasoning_keep",
            "turn_summary",
            "session_active_time",
            "session_active_time_rounds",
            "wall_clock_timestamp",
            "wall_clock_timestamp_rounds",
            "shell_timeout_seconds",
            "turn_timeout_s",
            "recording",
            "temperature",
            "markdown",
            "quiet",
            "textual_tool_calls",
            "context_management",
            "intelligent_tool_result_trim",
            "intelligent_tool_result_trim_threshold_bytes",
            "intelligent_tool_result_trim_bypass_extensions",
            "intelligent_tool_result_trim_bypass_paths",
            "shell_env_allow",
            "capabilities.shell",
            "schedule_tool",
            "edit_tool",
            "edit_diff",
        ];
        let profile_defs: Vec<&str> = registry()
            .iter()
            .filter(|def| def.scope == Scope::Profile)
            .map(|def| def.key)
            .collect();
        for key in expected {
            assert!(profile_defs.contains(&key), "missing registry key {key}");
        }
        assert_eq!(profile_defs.len(), expected.len());
        // Every profile-scope def's top-level key is accepted by the parser;
        // capabilities.shell maps to the [capabilities] table.
        for def in registry().iter().filter(|def| def.scope == Scope::Profile) {
            let top = def.key.split('.').next().unwrap();
            assert!(
                expected
                    .iter()
                    .any(|key| key.split('.').next() == Some(top))
                    || top == "capabilities",
                "unexpected top-level key {top}"
            );
        }
        // The parser's unknown-key message lists every profile registry key.
        let err = profile::parse_profile("x", "bogus = 1\n").unwrap_err();
        let message = err.to_string();
        for key in &profile_defs {
            assert!(message.contains(key), "unknown-key message misses {key}: {message}");
        }
    }

    #[test]
    fn registry_defaults_match_apply_profile_limits() {
        let mut cfg = AiConfig::default();
        let builtin = Profile::builtin_default();
        // Scramble the fields apply_limits will set so the comparison is real.
        cfg.max_inline_output_bytes = 1;
        cfg.max_inline_output_lines = 1;
        cfg.max_parallel_shell_calls = 1;
        cfg.checkpoint_activation_percent = 1;
        cfg.checkpoint_interval_rounds = 1;
        cfg.collapse_trigger_percent = 2;
        cfg.collapse_target_percent = 1;
        cfg.collapse_protect_recent_segments = 0;
        cfg.reasoning_lines = 1;
        cfg.turn_timeout_s = 7;
        cfg.reasoning_keep = true;
        cfg.turn_summary = false;
        cfg.textual_tool_calls_execute = true;
        cfg.context_management = ContextManagement::Off;
        cfg.intelligent_tool_result_trim = IntelligentToolResultTrim::Off;
        cfg.intelligent_tool_result_trim_threshold_bytes = 1;
        cfg.intelligent_tool_result_trim_bypass_extensions = vec![".x".to_string()];
        cfg.intelligent_tool_result_trim_bypass_paths = vec!["x".to_string()];
        builtin.apply_limits(&mut cfg);

        assert_eq!(
            setting_def("max_inline_output_bytes").unwrap().default_value(),
            SettingValue::Int(cfg.max_inline_output_bytes as u64)
        );
        assert_eq!(
            setting_def("max_inline_output_lines").unwrap().default_value(),
            SettingValue::Int(cfg.max_inline_output_lines as u64)
        );
        assert_eq!(
            setting_def("max_parallel_shell_calls").unwrap().default_value(),
            SettingValue::Int(cfg.max_parallel_shell_calls as u64)
        );
        assert_eq!(
            setting_def("checkpoint_activation_percent").unwrap().default_value(),
            SettingValue::Int(cfg.checkpoint_activation_percent)
        );
        assert_eq!(
            setting_def("checkpoint_interval_rounds").unwrap().default_value(),
            SettingValue::Int(cfg.checkpoint_interval_rounds)
        );
        assert_eq!(
            setting_def("collapse_trigger_percent").unwrap().default_value(),
            SettingValue::Int(cfg.collapse_trigger_percent)
        );
        assert_eq!(
            setting_def("collapse_target_percent").unwrap().default_value(),
            SettingValue::Int(cfg.collapse_target_percent)
        );
        assert_eq!(
            setting_def("collapse_protect_recent_segments").unwrap().default_value(),
            SettingValue::Int(cfg.collapse_protect_recent_segments)
        );
        assert_eq!(
            setting_def("reasoning_lines").unwrap().default_value(),
            SettingValue::Int(cfg.reasoning_lines)
        );
        assert_eq!(
            setting_def("reasoning_keep").unwrap().default_value(),
            SettingValue::Pick(if cfg.reasoning_keep { "on" } else { "off" }.to_string())
        );
        assert_eq!(
            setting_def("turn_summary").unwrap().default_value(),
            SettingValue::Pick(if cfg.turn_summary { "on" } else { "off" }.to_string())
        );
        assert_eq!(
            setting_def("edit_diff").unwrap().default_value(),
            SettingValue::Pick(cfg.edit_diff.as_str().to_string())
        );
        assert_eq!(
            setting_def("textual_tool_calls").unwrap().default_value(),
            SettingValue::Pick(if cfg.textual_tool_calls_execute {
                "execute".to_string()
            } else {
                "off".to_string()
            })
        );
        assert_eq!(
            setting_def("context_management").unwrap().default_value(),
            SettingValue::Pick(cfg.context_management.as_str().to_string())
        );
        assert_eq!(
            setting_def("intelligent_tool_result_trim").unwrap().default_value(),
            SettingValue::Pick(cfg.intelligent_tool_result_trim.as_str().to_string())
        );
        assert_eq!(
            setting_def("intelligent_tool_result_trim_threshold_bytes")
                .unwrap()
                .default_value(),
            SettingValue::Int(cfg.intelligent_tool_result_trim_threshold_bytes as u64)
        );
        assert_eq!(
            setting_def("intelligent_tool_result_trim_bypass_extensions")
                .unwrap()
                .default_value(),
            SettingValue::List(cfg.intelligent_tool_result_trim_bypass_extensions)
        );
        assert_eq!(
            setting_def("intelligent_tool_result_trim_bypass_paths")
                .unwrap()
                .default_value(),
            SettingValue::List(cfg.intelligent_tool_result_trim_bypass_paths)
        );
        assert_eq!(
            setting_def("shell_timeout_seconds").unwrap().default_value(),
            SettingValue::Int(cfg.shell_timeout_seconds)
        );
        assert_eq!(
            setting_def("turn_timeout_s").unwrap().default_value(),
            SettingValue::Int(cfg.turn_timeout_s)
        );
        assert_eq!(
            setting_def("recording").unwrap().default_value(),
            SettingValue::Pick(if cfg.recording { "on" } else { "off" }.to_string())
        );
        assert_eq!(setting_def("temperature").unwrap().default_value(), SettingValue::Unset);
        assert_eq!(
            setting_def("markdown").unwrap().default_value(),
            SettingValue::Pick(if cfg.markdown { "on" } else { "off" }.to_string())
        );
        assert_eq!(
            setting_def("quiet").unwrap().default_value(),
            SettingValue::Pick(if cfg.quiet { "on" } else { "off" }.to_string())
        );
    }

    #[test]
    fn set_reset_round_trip_per_kind_and_shell_tri_state() {
        let (dir, store) = make_store("gev-settings-roundtrip");
        write_named(&store, "r", "# keep me\nprovider = \"Alpha\"\n");

        // Shell: unset -> explicit false -> reset to unset.
        let shell = find_state(&store.state("r").unwrap(), "capabilities.shell").clone();
        assert_eq!(shell.value, SettingValue::Unset);
        assert_eq!(shell.source, Source::Default);
        assert_eq!(shell.display, "on (default)");
        let shell = store
            .set("r", "capabilities.shell", SettingValue::Bool(false))
            .unwrap();
        assert_eq!(shell.value, SettingValue::Bool(false));
        assert_eq!(shell.source, Source::Profile);
        assert_eq!(shell.display, "off (standing opt-out)");
        assert!(std::fs::read_to_string(store.profiles_dir.join("r.toml"))
            .unwrap()
            .contains("# keep me"));
        let shell = store.reset("r", "capabilities.shell").unwrap();
        assert_eq!(shell.value, SettingValue::Unset);
        assert_eq!(shell.source, Source::Default);
        assert_eq!(shell.display, "on (default)");
        let shell = store
            .set("r", "capabilities.shell", SettingValue::Bool(true))
            .unwrap();
        assert_eq!(shell.value, SettingValue::Bool(true));
        assert_eq!(shell.display, "on");

        // Ints, picks, text, long text and lists.
        let cases: Vec<(&str, SettingValue)> = vec![
            ("max_parallel_shell_calls", SettingValue::Int(3)),
            ("reasoning_lines", SettingValue::Int(11)),
            ("textual_tool_calls", SettingValue::Pick("execute".to_string())),
            ("context_management", SettingValue::Pick("off".to_string())),
            ("intelligent_tool_result_trim", SettingValue::Pick("off".to_string())),
            ("intelligent_tool_result_trim_threshold_bytes", SettingValue::Int(2048)),
            (
                "intelligent_tool_result_trim_bypass_extensions",
                SettingValue::List(vec![".md".to_string(), ".toml".to_string()]),
            ),
            (
                "intelligent_tool_result_trim_bypass_paths",
                SettingValue::List(vec!["docs/a.md".to_string(), "AGENTS.md".to_string()]),
            ),
            ("max_inline_output_bytes", SettingValue::Int(1024)),
            ("max_inline_output_lines", SettingValue::Int(12)),
            ("checkpoint_activation_percent", SettingValue::Int(10)),
            ("checkpoint_interval_rounds", SettingValue::Int(2)),
            ("collapse_trigger_percent", SettingValue::Int(60)),
            ("collapse_target_percent", SettingValue::Int(30)),
            ("collapse_protect_recent_segments", SettingValue::Int(0)),
            (
                "system_prompt_extra",
                SettingValue::Text("line one\nline two".to_string()),
            ),
            ("shell_timeout_seconds", SettingValue::Int(45)),
            ("turn_timeout_s", SettingValue::Int(0)),
            ("reasoning_keep", SettingValue::Pick("on".to_string())),
            ("turn_summary", SettingValue::Pick("off".to_string())),
            ("recording", SettingValue::Pick("off".to_string())),
            ("temperature", SettingValue::Text("0.7".to_string())),
            ("markdown", SettingValue::Pick("off".to_string())),
            ("quiet", SettingValue::Pick("on".to_string())),
        ];
        for (key, value) in cases {
            let set = store.set("r", key, value.clone()).unwrap_or_else(|e| {
                panic!("set {key}: {e}");
            });
            assert_eq!(set.value, value, "{key}");
            assert_eq!(set.source, Source::Profile, "{key}");
            let again = find_state(&store.state("r").unwrap(), key).clone();
            assert_eq!(again.value, value, "re-read {key}");
            let reset = store.reset("r", key).unwrap_or_else(|e| {
                panic!("reset {key}: {e}");
            });
            assert_eq!(reset.source, Source::Default, "reset source {key}");
            assert_eq!(reset.value, setting_def(key).unwrap().default_value(), "reset value {key}");
        }
        // Provider/model round-trip keeps the pair valid at each step.
        let set_provider = store
            .set("r", "provider", SettingValue::Text("Beta".to_string()))
            .unwrap();
        assert_eq!(set_provider.value, SettingValue::Text("Beta".to_string()));
        let set_model = store
            .set("r", "model", SettingValue::Text("b-1".to_string()))
            .unwrap();
        assert_eq!(set_model.value, SettingValue::Text("b-1".to_string()));
        let reset_model = store.reset("r", "model").unwrap();
        assert_eq!(reset_model.source, Source::Default);
        let reset_provider = store.reset("r", "provider").unwrap();
        assert_eq!(reset_provider.source, Source::Default);
        assert_eq!(
            profile::load_profile_for_settings(&store.profiles_dir, "r")
                .unwrap()
                .system_prompt_extra,
            None
        );
        // Resetting an unset key is a no-op success.
        let before = std::fs::read_to_string(store.profiles_dir.join("r.toml")).unwrap();
        let again = store.reset("r", "max_inline_output_bytes").unwrap();
        assert_eq!(again.source, Source::Default);
        let after = std::fs::read_to_string(store.profiles_dir.join("r.toml")).unwrap();
        assert_eq!(before, after);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn list_validation_and_cross_field_refusals_write_nothing() {
        let (dir, store) = make_store("gev-settings-invalid");
        write_named(&store, "r", "provider = \"Alpha\"\n");
        let path = store.profiles_dir.join("r.toml");
        for bad in [
            SettingValue::List(vec!["md".to_string()]),
            SettingValue::List(vec![".md/x".to_string()]),
            SettingValue::List(vec!["".to_string()]),
        ] {
            assert!(store
                .set("r", "intelligent_tool_result_trim_bypass_extensions", bad)
                .is_err());
        }
        for bad in [
            SettingValue::List(vec!["/abs".to_string()]),
            SettingValue::List(vec!["C:/x".to_string()]),
            SettingValue::List(vec!["a/../b".to_string()]),
        ] {
            assert!(store
                .set("r", "intelligent_tool_result_trim_bypass_paths", bad)
                .is_err());
        }
        // Collapse pair refusal.
        let err = store
            .set("r", "collapse_target_percent", SettingValue::Int(60))
            .unwrap_err()
            .to_string();
        assert!(err.contains("collapse_target_percent") && err.contains("collapse_trigger_percent"), "{err}");
        // Model without provider refuses and writes nothing.
        write_named(&store, "empty", "");
        let empty_path = store.profiles_dir.join("empty.toml");
        let err = store
            .set("empty", "model", SettingValue::Text("m".to_string()))
            .unwrap_err()
            .to_string();
        assert!(err.contains("model") && err.contains("provider"), "{err}");
        assert_eq!(std::fs::read_to_string(&empty_path).unwrap(), "");
        // Clearing provider while model stands refuses and writes nothing.
        store
            .set("r", "model", SettingValue::Text("a-1".to_string()))
            .unwrap();
        let before_clear = std::fs::read_to_string(&path).unwrap();
        let err = store.reset("r", "provider").unwrap_err().to_string();
        assert!(err.contains("provider") && err.contains("model"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before_clear);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn retention_validates_and_exposes_days() {
        let (dir, store) = make_store("gev-settings-retention");
        write_named(&store, "r", "provider = \"Alpha\"\n");
        let ai = "# ai comment\nprovider = \"Alpha\"\n\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n";
        std::fs::write(&store.ai_path, ai).unwrap();
        for (raw, expected) in [
            ("keep", "keep"),
            ("with-session", "with-session"),
            ("days:30", "days:30"),
        ] {
            let setting = setting_def("segment_retention").unwrap();
            let value = setting.parse_input(raw).unwrap();
            let state = store.set("r", "segment_retention", value).unwrap();
            assert_eq!(state.value, SettingValue::Pick(expected.to_string()));
            assert_eq!(state.display, expected);
            assert_eq!(state.source, Source::Global);
            let days = state.value.retention_days();
            if expected == "days:30" {
                assert_eq!(days, Some(30));
                assert_eq!(parse_retention_days("days:30"), Ok(30));
            } else {
                assert_eq!(days, None);
            }
            let reread = find_state(&store.state("r").unwrap(), "segment_retention").clone();
            assert_eq!(reread.value, SettingValue::Pick(expected.to_string()));
        }
        let setting = setting_def("segment_retention").unwrap();
        for bad in ["days:N", "days:", "days:abc", "days:0", "forever"] {
            assert!(setting.parse_input(bad).is_err(), "{bad}");
        }
        let text = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(text.contains("# ai comment"), "{text}");
        assert!(text.contains("segment_retention = \"days:30\""), "{text}");
        // reset removes the key but keeps comments.
        let reset = store.reset("r", "segment_retention").unwrap();
        assert_eq!(reset.value, SettingValue::Pick("keep".to_string()));
        assert_eq!(reset.source, Source::Default);
        let text = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(text.contains("# ai comment"), "{text}");
        assert!(!text.contains("segment_retention ="), "{text}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_profile_writes_its_own_file_and_resolves_like_named() {
        let (dir, store) = make_store("gev-settings-default-profile");
        let ai = "# keep\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://b/v1\"\nmodel = \"b-1\"\nauth = \"none\"\n";
        std::fs::write(&store.ai_path, ai).unwrap();
        let default_file = store.profiles_dir.join("default.toml");

        let initial = store.state("default").unwrap();
        assert_eq!(find_state(&initial, "provider").source, Source::Default);
        assert_eq!(
            find_state(&initial, "provider").value,
            SettingValue::Text("Alpha".to_string())
        );
        assert!(!default_file.exists());

        let prompt = store
            .set(
                "default",
                "system_prompt_extra",
                SettingValue::Text("be terse".to_string()),
            )
            .unwrap();
        assert_eq!(prompt.value, SettingValue::Text("be terse".to_string()));
        assert_eq!(prompt.source, Source::Profile);
        let provider = store
            .set("default", "provider", SettingValue::Text("Beta".to_string()))
            .unwrap();
        assert_eq!(provider.value, SettingValue::Text("Beta".to_string()));
        assert_eq!(provider.source, Source::Profile);
        let model = store
            .set("default", "model", SettingValue::Text("b-1".to_string()))
            .unwrap();
        assert_eq!(model.source, Source::Profile);

        let text = std::fs::read_to_string(&default_file).unwrap();
        assert!(text.contains("provider = \"Beta\""), "{text}");
        assert!(text.contains("model = \"b-1\""), "{text}");
        assert!(text.contains("system_prompt_extra = \"be terse\""), "{text}");
        let ai_after = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(ai_after.contains("# keep"), "{ai_after}");
        assert!(!ai_after.contains("system_prompt_extra ="), "{ai_after}");
        assert!(!ai_after.contains("provider ="), "{ai_after}");

        let providers = AiProviders::from_toml_str_checked(&ai_after).unwrap();
        let profile = profile::load_profile_effective(&store.profiles_dir, "default").unwrap();
        let cfg = profile::resolve_profile_config(
            &providers,
            &crate::aistate::AiSlice::default(),
            &profile,
        )
        .unwrap();
        assert_eq!(cfg.system_prompt_extra, "be terse");
        assert_eq!(cfg.provider_name, "Beta");
        assert_eq!(cfg.model, "b-1");

        for key in ["model", "provider", "system_prompt_extra"] {
            let state = store.reset("default", key).unwrap();
            assert_eq!(state.source, Source::Default, "{key}");
        }
        let text = std::fs::read_to_string(&default_file).unwrap();
        assert!(!text.contains("provider ="), "{text}");
        assert!(!text.contains("model ="), "{text}");
        assert!(!text.contains("system_prompt_extra ="), "{text}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn flat_provider_definition_stays_in_ai_toml_and_default_resolves_it() {
        let (dir, store) = make_store("gev-settings-default-model");
        let ai = "base_url = \"http://a/v1\"\nmodel = \"old-model\"\nauth = \"none\"\n";
        std::fs::write(&store.ai_path, ai).unwrap();
        let states = store.state("default").unwrap();
        assert_eq!(
            find_state(&states, "model").value,
            SettingValue::Text("old-model".to_string())
        );
        assert!(!store.profiles_dir.join("default.toml").exists());
        let providers = AiProviders::from_toml_str_checked(ai).unwrap();
        let profile = profile::load_profile_effective(&store.profiles_dir, "default").unwrap();
        let cfg = profile::resolve_profile_config(
            &providers,
            &crate::aistate::AiSlice::default(),
            &profile,
        )
        .unwrap();
        assert_eq!(cfg.model, "old-model");

        // model without provider is refused by the profile schema and writes nothing.
        let before = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(store
            .set("default", "model", SettingValue::Text("new-model".to_string()))
            .is_err());
        assert_eq!(std::fs::read_to_string(&store.ai_path).unwrap(), before);
        assert!(!store.profiles_dir.join("default.toml").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn existing_default_profile_wins_and_conflicting_legacy_keys_are_preserved() {
        let (dir, store) = make_store("gev-settings-default-old");
        write_named(
            &store,
            "default",
            "provider = \"Alpha\"\nsystem_prompt_extra = \"old\"\n",
        );
        let ai = "provider = \"Beta\"\nsystem_prompt_extra = \"root\"\n\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://b/v1\"\nmodel = \"b-1\"\nauth = \"none\"\n";
        std::fs::write(&store.ai_path, ai).unwrap();
        let states = store.state("default").unwrap();
        assert_eq!(
            find_state(&states, "provider").value,
            SettingValue::Text("Alpha".to_string())
        );
        assert_eq!(
            find_state(&states, "system_prompt_extra").value,
            SettingValue::Text("old".to_string())
        );
        assert_eq!(find_state(&states, "provider").source, Source::Profile);
        let ai_after = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(ai_after.contains("provider = \"Beta\""), "{ai_after}");
        assert!(ai_after.contains("system_prompt_extra = \"root\""), "{ai_after}");

        store
            .set("default", "provider", SettingValue::Text("Beta".to_string()))
            .unwrap();
        assert!(!std::fs::read_to_string(&store.profiles_dir.join("default.toml"))
            .unwrap()
            .contains("Alpha"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_materialises_template_header_and_one_key() {
        let (dir, store) = make_store("gev-settings-default");
        let initial = store.state("default").unwrap();
        assert_eq!(
            find_state(&initial, "max_parallel_shell_calls").value,
            SettingValue::Int(10)
        );
        let path = store.profiles_dir.join("default.toml");
        assert!(!path.exists());
        let set = store
            .set(
                "default",
                "max_parallel_shell_calls",
                SettingValue::Int(4),
            )
            .unwrap();
        assert_eq!(set.value, SettingValue::Int(4));
        assert_eq!(set.source, Source::Profile);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# gev profile \"default\"."), "{text}");
        assert!(text.contains("max_parallel_shell_calls = 4"), "{text}");
        assert_eq!(
            text.lines()
                .filter(|line| !line.trim_start().starts_with('#') && !line.trim().is_empty())
                .count(),
            1,
            "materialised file carries the header and one key: {text}"
        );
        // Second write edits the same file, keeping the header.
        store
            .set("default", "reasoning_lines", SettingValue::Int(3))
            .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# gev profile \"default\"."), "{text}");
        assert!(text.contains("max_parallel_shell_calls = 4"), "{text}");
        assert!(text.contains("reasoning_lines = 3"), "{text}");
        // Reset of an unset default key does not materialise a file.
        let (dir2, store2) = make_store("gev-settings-default-reset");
        assert_eq!(
            store2.reset("default", "reasoning_lines").unwrap().source,
            Source::Default
        );
        assert!(!store2.profiles_dir.join("default.toml").exists());
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&dir2).ok();
    }

    #[test]
    fn global_set_reset_preserves_comments_and_external_edits_are_visible() {
        let (dir, store) = make_store("gev-settings-global");
        write_named(&store, "r", "provider = \"Alpha\"\n");
        let ai = "# top comment\nprovider = \"Alpha\" # selector\nsfx = \"off\" # keep this\n\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n";
        std::fs::write(&store.ai_path, ai).unwrap();
        let set = store
            .set("r", "sfx", SettingValue::Pick("on".to_string()))
            .unwrap();
        assert_eq!(set.value, SettingValue::Pick("on".to_string()));
        assert_eq!(set.source, Source::Global);
        let text = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(text.contains("# top comment"), "{text}");
        assert!(text.contains("# keep this"), "{text}");
        assert!(text.contains("sfx = \"on\" # keep this"), "{text}");
        let reset = store.reset("r", "sfx").unwrap();
        assert_eq!(reset.value, SettingValue::Pick("off".to_string()));
        assert_eq!(reset.source, Source::Default);
        let text = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(text.contains("# top comment"), "{text}");
        assert!(text.contains("# keep this"), "{text}");
        assert!(!text.contains("sfx ="), "{text}");

        // External edit is visible on the next state read (no cache).
        let edited = text.replace(
            "provider = \"Alpha\" # selector",
            "provider = \"Alpha\" # selector\nsfx = \"on\"",
        );
        std::fs::write(&store.ai_path, edited).unwrap();
        let states = store.state("r").unwrap();
        assert_eq!(
            find_state(&states, "sfx").value,
            SettingValue::Pick("on".to_string())
        );
        assert_eq!(find_state(&states, "sfx").source, Source::Global);

        // External profile edit too.
        let profile_path = store.profiles_dir.join("r.toml");
        std::fs::write(&profile_path, "provider = \"Alpha\"\nreasoning_lines = 7\n").unwrap();
        let states = store.state("r").unwrap();
        assert_eq!(find_state(&states, "reasoning_lines").value, SettingValue::Int(7));
        assert_eq!(find_state(&states, "reasoning_lines").source, Source::Profile);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn context_window_status_declared_missing_and_unknown() {
        let (dir, store) = make_store("gev-settings-window");
        write_named(&store, "r", "provider = \"Alpha\"\n");
        let stage = |extra: &str| {
            let ai = format!(
                "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n{extra}"
            );
            std::fs::write(&store.ai_path, ai).unwrap();
        };
        // Declared window -> active, stored values unchanged.
        stage("\n[[models]]\nprovider = \"Alpha\"\nmodel = \"a-1\"\ncontext_window = 128000\n");
        store
            .set("r", "checkpoint_activation_percent", SettingValue::Int(12))
            .unwrap();
        let states = store.state("r").unwrap();
        assert_eq!(find_state(&states, "checkpoint_activation_percent").status, SettingStatus::Active);
        assert_eq!(find_state(&states, "checkpoint_interval_rounds").status, SettingStatus::Active);
        assert_eq!(find_state(&states, "collapse_target_percent").status, SettingStatus::Active);
        assert_eq!(
            find_state(&states, "checkpoint_activation_percent").value,
            SettingValue::Int(12)
        );
        // Missing declaration -> inactive with reason, values unchanged.
        stage("");
        let states = store.state("r").unwrap();
        let status = find_state(&states, "checkpoint_activation_percent").status.clone();
        assert!(matches!(status, SettingStatus::Inactive(_)), "{status:?}");
        assert!(status.reason().unwrap().contains("context_window"), "{status:?}");
        assert_eq!(
            find_state(&states, "checkpoint_activation_percent").value,
            SettingValue::Int(12)
        );
        // Unknown model (provider default model empty, profile omits model).
        let ai = "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"\"\nauth = \"none\"\n";
        std::fs::write(&store.ai_path, ai).unwrap();
        let states = store.state("r").unwrap();
        let status = find_state(&states, "checkpoint_activation_percent").status.clone();
        assert!(matches!(status, SettingStatus::Unknown(_)), "{status:?}");
        assert_eq!(find_state(&states, "checkpoint_activation_percent").value, SettingValue::Int(12));

        // Providers and models helpers read ai.toml.
        let providers = store.providers();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].name, "Alpha");
        assert_eq!(providers[0].default_model(), "");
        assert!(store.models("Missing").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn new_profile_settings_validate_round_trip_and_render() {
        let def = setting_def("temperature").unwrap();
        for bad in ["-0.1", "2.1", "NaN", "nope"] {
            assert!(def.parse_input(bad).is_err(), "{bad}");
        }
        assert_eq!(def.parse_input("0.7").unwrap(), SettingValue::Text("0.7".to_string()));
        assert_eq!(def.parse_input("1").unwrap(), SettingValue::Text("1.0".to_string()));
        assert_eq!(
            setting_def("shell_timeout_seconds").unwrap().parse_input("0").is_err(),
            true
        );
        assert_eq!(
            setting_def("shell_timeout_seconds").unwrap().parse_input("86401").is_err(),
            true
        );
        assert_eq!(
            setting_def("turn_timeout_s").unwrap().parse_input("0").unwrap(),
            SettingValue::Int(0)
        );
        assert!(setting_def("turn_timeout_s").unwrap().parse_input("-1").is_err());
        let (_dir, store) = make_store("gev-settings-new-profile");
        write_named(&store, "r", "provider = \"Alpha\"\n");
        for (key, raw) in [
            ("shell_timeout_seconds", "12"),
            ("turn_timeout_s", "300"),
            ("recording", "off"),
            ("temperature", "0.7"),
            ("markdown", "off"),
            ("quiet", "on"),
        ] {
            let value = setting_def(key).unwrap().parse_input(raw).unwrap();
            let set = store.set("r", key, value.clone()).unwrap_or_else(|e| panic!("{key}: {e}"));
            assert_eq!(set.source, Source::Profile, "{key}");
            if key != "temperature" {
                assert_eq!(set.value, value, "{key}");
            }
            let reread = find_state(&store.state("r").unwrap(), key).clone();
            assert_eq!(reread.value, set.value, "re-read {key}");
            let reset = store.reset("r", key).unwrap();
            assert_eq!(reset.source, Source::Default, "reset {key}");
        }
    }

    #[test]
    fn context_window_set_updates_span_detection_cache_and_unset_removes_entry() {
        let (dir, store) = make_store("gev-settings-window-edit");
        write_named(&store, "r", "provider = \"Alpha\"\nmodel = \"a-1\"\n");
        let ai = "# top comment\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n[[models]]\nprovider = \"Alpha\"\nmodel = \"a-2\"\ncontext_window = 4096 # keep this comment\n";
        std::fs::write(&store.ai_path, ai).unwrap();
        let initial = find_state(&store.state("r").unwrap(), "context_window").clone();
        assert_eq!(initial.source, Source::NotDeclared);
        assert_eq!(initial.display, "(not declared)");
        assert_eq!(store.set("r", "context_window", SettingValue::Int(1023)).is_err(), true);
        let set = store
            .set("r", "context_window", SettingValue::Int(64000))
            .unwrap();
        assert_eq!(set.value, SettingValue::Int(64000));
        assert_eq!(set.source, Source::Declared);
        let text = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(text.contains("# top comment"), "{text}");
        assert!(text.contains("# keep this comment"), "{text}");
        assert!(text.contains("context_window = 64000"), "{text}");
        // Updating the same pair replaces the value span and preserves comments.
        let set = store
            .set("r", "context_window", SettingValue::Int(32000))
            .unwrap();
        assert_eq!(set.value, SettingValue::Int(32000));
        let text = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(text.contains("context_window = 32000"), "{text}");
        assert!(text.contains("# keep this comment"), "{text}");
        assert_eq!(text.matches("model = \"a-1\"").count(), 2, "one provider line and one entry line");
        assert_eq!(text.matches("[[models]]").count(), 2);

        // Lazy detection cache on another pair writes a detected comment and
        // is visible as the detected source.
        assert!(store.cache_detected_context_window("Beta", "b-1", 99000).unwrap());
        let text2 = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(text2.contains("# detected "), "{text2}");
        // A manual entry is never overwritten by detection.
        assert!(!store.cache_detected_context_window("Alpha", "a-1", 12345).unwrap());
        assert!(!store.cache_detected_context_window("Beta", "b-1", 12345).unwrap());
        let text3 = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(text3.contains("context_window = 32000"), "{text3}");
        assert!(text3.contains("context_window = 99000"), "{text3}");
        assert!(!text3.contains("12345"), "{text3}");

        // Unset removes only the current profile pair's entry; comments stay.
        let reset = store.reset("r", "context_window").unwrap();
        assert_eq!(reset.source, Source::NotDeclared);
        let text4 = std::fs::read_to_string(&store.ai_path).unwrap();
        assert!(text4.contains("# top comment"), "{text4}");
        assert!(text4.contains("# detected "), "other entry remains: {text4}");
        assert!(!text4.contains("context_window = 32000"), "{text4}");
        let reset_again = store.reset("r", "context_window").unwrap();
        assert_eq!(reset_again.source, Source::NotDeclared);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn edit_diff_setting_resolves_default_override_and_validation() {
        let (dir, store) = make_store("gev-settings-edit-diff");
        std::fs::write(
            &store.ai_path,
            "provider = \"Alpha\"\n\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n",
        )
        .unwrap();
        write_named(&store, "r", "provider = \"Alpha\"\n");
        let def = setting_def("edit_diff").unwrap();
        let labels: Vec<String> = def
            .options(&find_state(&store.state("r").unwrap(), "edit_diff"))
            .unwrap()
            .into_iter()
            .map(|option| option.label)
            .collect();
        assert_eq!(labels, ["off", "summary", "full"]);
        for bad in ["on", "verbose", "SUMMARY"] {
            assert!(def.parse_input(bad).is_err(), "{bad}");
        }

        let state = store.state("r").unwrap();
        let omitted = find_state(&state, "edit_diff");
        assert_eq!(omitted.value, SettingValue::Pick("summary".to_string()));
        assert_eq!(omitted.source, Source::Default);
        assert_eq!(omitted.display, "summary");
        let profile = profile::load_profile_for_settings(&store.profiles_dir, "r").unwrap();
        assert_eq!(profile.edit_diff, None);
        let providers = AiProviders::load_from(&store.ai_path);
        let cfg = profile::resolve_profile_config(
            &providers,
            &crate::aistate::AiSlice::default(),
            &profile,
        )
        .unwrap();
        assert_eq!(cfg.edit_diff, EditDiff::Summary);

        let set = store
            .set("r", "edit_diff", SettingValue::Pick("full".to_string()))
            .unwrap();
        assert_eq!(set.value, SettingValue::Pick("full".to_string()));
        assert_eq!(set.source, Source::Profile);
        assert_eq!(set.display, "full");
        let profile = profile::load_profile_for_settings(&store.profiles_dir, "r").unwrap();
        assert_eq!(profile.edit_diff, Some(EditDiff::Full));
        let cfg = profile::resolve_profile_config(
            &providers,
            &crate::aistate::AiSlice::default(),
            &profile,
        )
        .unwrap();
        assert_eq!(cfg.edit_diff, EditDiff::Full);

        let reset = store.reset("r", "edit_diff").unwrap();
        assert_eq!(reset.value, SettingValue::Pick("summary".to_string()));
        assert_eq!(reset.source, Source::Default);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn picker_options_expose_core_labels_and_profile_names() {
        let (dir, store) = make_store("gev-settings-options");
        write_named(&store, "r", "provider = \"Alpha\"\n");
        let states = store.state("r").unwrap();
        let shell = find_state(&states, "capabilities.shell");
        let options = shell.def.options(shell).unwrap();
        let labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, vec!["on", "off (standing opt-out)", "on (default)"]);
        assert_eq!(options[0].value, SettingValue::Bool(true));
        assert_eq!(options[1].value, SettingValue::Bool(false));
        assert_eq!(options[2].value, SettingValue::Unset);
        let summary = find_state(&states, "turn_summary");
        let labels: Vec<String> = summary
            .def
            .options(summary)
            .unwrap()
            .into_iter()
            .map(|o| o.label)
            .collect();
        assert_eq!(labels, vec!["on", "off"]);
        let retention = find_state(&states, "segment_retention");
        let placeholder = retention.def.options(retention).unwrap();
        assert!(placeholder
            .iter()
            .any(|o| retention.def.is_retention_days_placeholder(&o.label)));
        let names = store.profile_names();
        assert_eq!(names.first().map(String::as_str), Some("default"));
        assert!(names.contains(&"r".to_string()));
        std::fs::remove_dir_all(&dir).ok();
    }

}
