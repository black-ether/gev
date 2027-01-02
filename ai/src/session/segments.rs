//! Context-management segment/checkpoint machinery (Part 1).
//!
//! Tracks session-global provider rounds, activates checkpointing on
//! prompt usage, solicits checkpoints on the configured cadence, extracts
//! checkpoint blocks from armed responses, renders/writes the per-segment
//! reading copy, and decides which closed segments collapse under context
//! pressure. Collapse only changes the outbound projection; canonical
//! history is never modified.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration as StdDuration, SystemTime};
#[cfg(unix)]
use std::time::{Duration, UNIX_EPOCH};

use super::file_tracking::{FileChange, FileChangeSource};
use super::*;
use crate::client::{ContextManagement, IntelligentToolResultTrim};

/// Once activated, a segment closes every five provider rounds.
pub const SEGMENT_ROUNDS: u64 = 5;

/// Prompt-usage threshold that activates checkpointing, as a percentage of
/// the declared context window (integer comparison).
pub const EARLY_TRIGGER_PERCENT: u64 = 7;

/// Proactive collapse engages once a completed round's prompt usage reaches
/// this percentage of the declared context window (integer comparison).
pub const COLLAPSE_TRIGGER_PERCENT: u64 = 50;

/// Proactive collapse spends closed segments until the estimated context
/// size lands at or below this percentage of the declared window.
pub const COLLAPSE_TARGET_PERCENT: u64 = 40;

/// Proactive collapse leaves this many newest closed segments protected by
/// default (reactive recovery ignores tail protection).
pub const COLLAPSE_PROTECT_RECENT_SEGMENTS: u64 = 1;

/// The resolved context-management settings for one turn. The constants
/// above define only the defaults; behavior reads these resolved values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SegmentPolicy {
    pub management: ContextManagement,
    pub activation_percent: u64,
    pub interval_rounds: u64,
    pub collapse_trigger_percent: u64,
    pub collapse_target_percent: u64,
    pub collapse_protect_recent_segments: u64,
    pub tool_result_trim: IntelligentToolResultTrim,
    pub tool_result_trim_threshold_bytes: usize,
    pub tool_result_trim_bypass_extensions: Vec<String>,
    pub tool_result_trim_bypass_paths: Vec<String>,
}

impl Default for SegmentPolicy {
    fn default() -> Self {
        Self {
            management: ContextManagement::Checkpoint,
            activation_percent: EARLY_TRIGGER_PERCENT,
            interval_rounds: SEGMENT_ROUNDS,
            collapse_trigger_percent: COLLAPSE_TRIGGER_PERCENT,
            collapse_target_percent: COLLAPSE_TARGET_PERCENT,
            collapse_protect_recent_segments: COLLAPSE_PROTECT_RECENT_SEGMENTS,
            tool_result_trim: IntelligentToolResultTrim::On,
            tool_result_trim_threshold_bytes:
                crate::client::DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES,
            tool_result_trim_bypass_extensions: Vec::new(),
            tool_result_trim_bypass_paths: Vec::new(),
        }
    }
}

impl SegmentPolicy {
    pub(crate) fn from_config(cfg: &AiConfig) -> Self {
        Self {
            management: cfg.context_management,
            activation_percent: cfg.checkpoint_activation_percent,
            interval_rounds: cfg.checkpoint_interval_rounds.max(1),
            collapse_trigger_percent: cfg.collapse_trigger_percent,
            collapse_target_percent: cfg.collapse_target_percent,
            collapse_protect_recent_segments: cfg.collapse_protect_recent_segments,
            tool_result_trim: cfg.intelligent_tool_result_trim,
            tool_result_trim_threshold_bytes: cfg.intelligent_tool_result_trim_threshold_bytes,
            tool_result_trim_bypass_extensions: cfg
                .intelligent_tool_result_trim_bypass_extensions
                .clone(),
            tool_result_trim_bypass_paths: cfg.intelligent_tool_result_trim_bypass_paths.clone(),
        }
    }

    /// Whether context management runs for a turn under this policy.
    pub(crate) fn enabled(&self) -> bool {
        self.management.is_enabled()
    }

    /// Whether intelligent tool-result trimming runs for a turn. Independent
    /// of context management.
    pub(crate) fn trim_enabled(&self) -> bool {
        self.tool_result_trim.is_enabled()
    }
}

/// The solicitation note, appended verbatim as its own trailing user
/// message in the outbound projection of an armed request.
pub const SOLICITATION_NOTE: &str = "[gev harness note, not from the user] Continue your task as normal. At the end of this reply, add a checkpoint of 1–2 short sentences: progress so far—what has been done or learned, and what you'll do next. Use this format:\ncheckpoint\n<your 1–2 sentences>";

pub(crate) const MARKER: &str = "checkpoint";

/// A closing segment's captured facts, ready to render and record.
pub(crate) struct ClosedContent {
    pub segment_number: u64,
    pub first_round: u64,
    pub last_round: u64,
    pub text: Option<String>,
    pub commands: Vec<String>,
    pub file_batches: Vec<Vec<FileChange>>,
    pub direct_file_batches: Vec<Vec<FileChange>>,
}

/// A retained record of one closed segment. `history_start..history_end`
/// is its canonical-history range; `index_entry` is the header text of a
/// successfully written segment file (the replacement index message when
/// collapsed). A file-less segment has no `index_entry` and is never
/// collapsed.
#[derive(Clone, Debug)]
pub struct ClosedSegment {
    pub segment_number: u64,
    pub first_round: u64,
    pub last_round: u64,
    pub text: Option<String>,
    pub file: Option<PathBuf>,
    pub error: Option<String>,
    pub bytes: usize,
    pub boundary_index: Option<usize>,
    pub history_start: usize,
    pub history_end: usize,
    pub index_entry: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UsageAnchor {
    pub prompt_tokens: u64,
    pub request_bytes: usize,
}

/// A close decision produced when an armed response completes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SegmentClose {
    pub first_round: u64,
    pub last_round: u64,
    pub text: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArmPhase {
    First,
    Reask,
}

#[derive(Clone, Copy)]
struct InFlight {
    round: u64,
    armed: Option<ArmPhase>,
}

/// Session-global cadence and segment metadata.
pub(crate) struct Tracker {
    policy: SegmentPolicy,
    next_round: u64,
    segment_start_round: u64,
    segments_closed: u64,
    activation_pending: bool,
    arm: Option<ArmPhase>,
    in_flight: Option<InFlight>,
    history_start: usize,
    commands: Vec<String>,
    file_batches: Vec<Vec<FileChange>>,
    direct_file_batches: Vec<Vec<FileChange>>,
    strip_boundaries: HashSet<usize>,
    closed: Vec<ClosedSegment>,
    usage_anchor: Option<UsageAnchor>,
    collapsed: HashSet<u64>,
    warned_fileless: HashSet<u64>,
}

impl Tracker {
    pub(crate) fn new() -> Self {
        Self {
            policy: SegmentPolicy::default(),
            next_round: 1,
            segment_start_round: 1,
            segments_closed: 0,
            activation_pending: false,
            arm: None,
            in_flight: None,
            history_start: 0,
            commands: Vec::new(),
            file_batches: Vec::new(),
            direct_file_batches: Vec::new(),
            strip_boundaries: HashSet::new(),
            closed: Vec::new(),
            usage_anchor: None,
            collapsed: HashSet::new(),
            warned_fileless: HashSet::new(),
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn set_policy(&mut self, policy: SegmentPolicy) {
        self.policy = policy;
    }

    pub(crate) fn is_strip_boundary(&self, index: usize) -> bool {
        self.strip_boundaries.contains(&index)
    }

    pub(crate) fn history_start(&self) -> usize {
        self.history_start
    }

    fn cadence_round_armed(&self, round: u64) -> bool {
        self.segments_closed > 0
            && round >= self.segment_start_round
            && round - self.segment_start_round + 1 == self.policy.interval_rounds
    }

    /// Whether the next request to be dispatched carries the note.
    pub(crate) fn next_request_armed(&self) -> bool {
        self.policy.enabled()
            && (self.arm.is_some()
                || (self.segments_closed == 0 && self.activation_pending)
                || self.cadence_round_armed(self.next_round))
    }

    /// Mark a request as actually dispatched. The returned round is its
    /// session-global ordinal. A first or carried arm becomes active even
    /// if the dispatch later fails, so the failed dispatch cannot consume
    /// the arm or a pending re-ask.
    pub(crate) fn begin_dispatch(&mut self) -> u64 {
        if !self.policy.enabled() {
            // Off turns are not context-management rounds: freeze cadence and
            // leave every arm, re-ask and activation bit untouched so a later
            // flip back on resumes the prior segment state exactly.
            self.in_flight = None;
            return self.next_round;
        }
        let round = self.next_round;
        self.next_round = self.next_round.saturating_add(1);
        let armed = if let Some(phase) = self.arm {
            Some(phase)
        } else if self.segments_closed == 0 && self.activation_pending {
            self.arm = Some(ArmPhase::First);
            Some(ArmPhase::First)
        } else if self.cadence_round_armed(round) {
            self.arm = Some(ArmPhase::First);
            Some(ArmPhase::First)
        } else {
            None
        };
        self.in_flight = Some(InFlight { round, armed });
        round
    }

    /// A dispatch ended without any provider response: keep arm/re-ask.
    pub(crate) fn fail_dispatch(&mut self) {
        self.in_flight = None;
    }

    /// Observe a completed provider response's text and usage.
    pub(crate) fn on_response(
        &mut self,
        text: &str,
        prompt_tokens: Option<u64>,
        context_window: Option<u64>,
    ) -> Option<SegmentClose> {
        if !self.policy.enabled() {
            self.in_flight = None;
            return None;
        }
        let Some(in_flight) = self.in_flight.take() else {
            return None;
        };
        // An arm stays set until begin_close so a close decision parked in
        // an uncommitted native batch leaves the arm intact if it is dropped.
        if let Some(phase) = in_flight.armed {
            return match extract_checkpoint(text) {
                Some(model) => Some(SegmentClose {
                    first_round: self.segment_start_round,
                    last_round: in_flight.round,
                    text: Some(model),
                }),
                None => match phase {
                    ArmPhase::First => {
                        self.arm = Some(ArmPhase::Reask);
                        None
                    }
                    ArmPhase::Reask => Some(SegmentClose {
                        first_round: self.segment_start_round,
                        last_round: in_flight.round,
                        text: None,
                    }),
                },
            };
        }
        if self.segments_closed == 0 {
            if let (Some(tokens), Some(window)) = (prompt_tokens, context_window) {
                if window > 0
                    && u128::from(tokens) * 100
                        >= u128::from(window) * u128::from(self.policy.activation_percent)
                {
                    self.activation_pending = true;
                }
            }
        }
        None
    }

    /// A context window became known lazily: apply it to the current
    /// segment's activation threshold using the usage already observed.
    /// This arms checkpoint/collapse from the next round without changing
    /// any already-sent request.
    pub(crate) fn observe_detected_window(&mut self, window: Option<u64>) {
        if !self.policy.enabled() || self.segments_closed > 0 {
            return;
        }
        let (Some(anchor), Some(window)) = (self.usage_anchor, window.filter(|w| *w > 0)) else {
            return;
        };
        if u128::from(anchor.prompt_tokens) * 100
            >= u128::from(window) * u128::from(self.policy.activation_percent)
        {
            self.activation_pending = true;
        }
    }

    pub(crate) fn record_command(&mut self, command: String) {
        if self.policy.enabled() {
            self.commands.push(command);
        }
    }

    pub(crate) fn record_file_changes(&mut self, source: FileChangeSource, files: Vec<FileChange>) {
        if self.policy.enabled() && !files.is_empty() {
            match source {
                FileChangeSource::ObservedWorktree => self.file_batches.push(files),
                FileChangeSource::DirectEdit => self.direct_file_batches.push(files),
            }
        }
    }

    pub(crate) fn begin_close(
        &mut self,
        close: SegmentClose,
        boundary_index: Option<usize>,
        history_len: usize,
    ) -> ClosedContent {
        let segment_number = self.segments_closed.saturating_add(1);
        self.segments_closed = segment_number;
        if close.text.is_some() {
            if let Some(index) = boundary_index {
                self.strip_boundaries.insert(index);
            }
        }
        let content = ClosedContent {
            segment_number,
            first_round: close.first_round,
            last_round: close.last_round,
            text: close.text,
            commands: std::mem::take(&mut self.commands),
            file_batches: std::mem::take(&mut self.file_batches),
            direct_file_batches: std::mem::take(&mut self.direct_file_batches),
        };
        self.segment_start_round = close.last_round.saturating_add(1);
        self.history_start = history_len;
        self.activation_pending = false;
        self.arm = None;
        self.in_flight = None;
        content
    }

    pub(crate) fn record_closed(&mut self, closed: ClosedSegment) {
        self.closed.push(closed);
    }

    pub(crate) fn closed_segments(&self) -> &[ClosedSegment] {
        &self.closed
    }

    /// Record the last provider-reported usage together with the projected
    /// byte size of the request that produced it. The ratio between the two
    /// is the session's own token-per-byte estimate. Usage observation stays
    /// live while the mode is off so flipping back on resumes with the
    /// current pressure estimate without acting on it while off.
    pub(crate) fn observe_usage(&mut self, prompt_tokens: Option<u64>, request_bytes: Option<usize>) {
        if let (Some(prompt_tokens), Some(request_bytes)) = (prompt_tokens, request_bytes) {
            if request_bytes > 0 {
                self.usage_anchor = Some(UsageAnchor {
                    prompt_tokens,
                    request_bytes,
                });
            }
        }
    }

    pub(crate) fn collapse_triggered(&self, window: Option<u64>) -> bool {
        if !self.policy.enabled() {
            return false;
        }
        let Some(window) = window.filter(|&window| window > 0) else {
            return false;
        };
        let Some(anchor) = self.usage_anchor else {
            return false;
        };
        u128::from(anchor.prompt_tokens) * 100
            >= u128::from(window) * u128::from(self.policy.collapse_trigger_percent)
    }

    /// Whether the current usage anchor, reduced by `removed_bytes` at the
    /// anchor's own ratio, lands at or below the collapse target.
    pub(crate) fn collapse_target_met(&self, window: Option<u64>, removed_bytes: usize) -> bool {
        if !self.policy.enabled() {
            return true;
        }
        let Some(window) = window.filter(|&window| window > 0) else {
            return true;
        };
        let Some(anchor) = self.usage_anchor else {
            return true;
        };
        let remaining_bytes = anchor.request_bytes.saturating_sub(removed_bytes) as u128;
        let left = u128::from(anchor.prompt_tokens)
            .saturating_mul(remaining_bytes)
            .saturating_mul(100);
        let right = u128::from(window)
            .saturating_mul(u128::from(self.policy.collapse_target_percent))
            .saturating_mul(anchor.request_bytes as u128);
        left <= right
    }

    pub(crate) fn collapsed_segments(&self) -> &HashSet<u64> {
        &self.collapsed
    }

    pub(crate) fn fileless_warned(&self, segment_number: u64) -> bool {
        self.warned_fileless.contains(&segment_number)
    }

    /// Commit newly collapsed segment numbers and newly warned file-less
    /// segments after a projection has been built successfully.
    pub(crate) fn apply_projection(
        &mut self,
        collapsed_segments: &[u64],
        warned_fileless: &[u64],
    ) {
        self.collapsed.extend(collapsed_segments.iter().copied());
        self.warned_fileless.extend(warned_fileless.iter().copied());
    }

    /// End of the first segment's pinned range in history. The pin attaches
    /// at close: with no closed segment the range is empty, so pre-close
    /// projections leave tool results to the ordinary trimming ladder
    /// (trimming is projection-only; the canonical results reach the
    /// segment file at close regardless).
    pub(crate) fn first_segment_end(&self, history_len: usize) -> usize {
        self.closed
            .first()
            .map(|segment| segment.history_end.min(history_len))
            .unwrap_or(0)
    }

    pub(crate) fn persisted_snapshot(&self) -> super::state::PersistedSegmentTracker {
        use super::state::{
            PersistedArmPhase, PersistedClosedSegment, PersistedSegmentTracker,
            PersistedUsageAnchor,
        };
        let mut strip_boundaries: Vec<usize> = self.strip_boundaries.iter().copied().collect();
        strip_boundaries.sort_unstable();
        let mut collapsed: Vec<u64> = self.collapsed.iter().copied().collect();
        collapsed.sort_unstable();
        let mut warned_fileless: Vec<u64> = self.warned_fileless.iter().copied().collect();
        warned_fileless.sort_unstable();
        PersistedSegmentTracker {
            next_round: self.next_round,
            segment_start_round: self.segment_start_round,
            segments_closed: self.segments_closed,
            activation_pending: self.activation_pending,
            arm: self.arm.map(|phase| match phase {
                ArmPhase::First => PersistedArmPhase::First,
                ArmPhase::Reask => PersistedArmPhase::Reask,
            }),
            history_start: self.history_start,
            commands: self.commands.clone(),
            file_batches: self.file_batches.clone(),
            direct_file_batches: self.direct_file_batches.clone(),
            strip_boundaries,
            closed: self
                .closed
                .iter()
                .map(|segment| PersistedClosedSegment {
                    segment_number: segment.segment_number,
                    first_round: segment.first_round,
                    last_round: segment.last_round,
                    text: segment.text.clone(),
                    file: segment.file.clone(),
                    error: segment.error.clone(),
                    bytes: segment.bytes,
                    boundary_index: segment.boundary_index,
                    history_start: segment.history_start,
                    history_end: segment.history_end,
                    index_entry: segment.index_entry.clone(),
                })
                .collect(),
            usage_anchor: self.usage_anchor.map(|anchor| PersistedUsageAnchor {
                prompt_tokens: anchor.prompt_tokens,
                request_bytes: anchor.request_bytes,
            }),
            collapsed,
            warned_fileless,
        }
    }

    /// Completed rounds recorded in the tracker.
    pub(crate) fn round_count(&self) -> u64 {
        self.next_round.saturating_sub(1)
    }

    /// Rebuild the tracker from a persisted snapshot. The exact inverse of
    /// [`Self::persisted_snapshot`]: policy is not restored (the current
    /// config's policy governs from the next turn) and in-flight state is
    /// empty.
    pub(crate) fn from_persisted(snapshot: super::state::PersistedSegmentTracker) -> Self {
        use super::state::{
            PersistedArmPhase, PersistedClosedSegment, PersistedSegmentTracker,
            PersistedUsageAnchor,
        };
        let PersistedSegmentTracker {
            next_round,
            segment_start_round,
            segments_closed,
            activation_pending,
            arm,
            history_start,
            commands,
            file_batches,
            direct_file_batches,
            strip_boundaries,
            closed,
            usage_anchor,
            collapsed,
            warned_fileless,
        } = snapshot;
        Self {
            policy: SegmentPolicy::default(),
            next_round,
            segment_start_round,
            segments_closed,
            activation_pending,
            arm: arm.map(|phase| match phase {
                PersistedArmPhase::First => ArmPhase::First,
                PersistedArmPhase::Reask => ArmPhase::Reask,
            }),
            in_flight: None,
            history_start,
            commands,
            file_batches,
            direct_file_batches,
            strip_boundaries: strip_boundaries.into_iter().collect(),
            closed: closed
                .into_iter()
                .map(|segment| {
                    let PersistedClosedSegment {
                        segment_number,
                        first_round,
                        last_round,
                        text,
                        file,
                        error,
                        bytes,
                        boundary_index,
                        history_start,
                        history_end,
                        index_entry,
                    } = segment;
                    ClosedSegment {
                        segment_number,
                        first_round,
                        last_round,
                        text,
                        file,
                        error,
                        bytes,
                        boundary_index,
                        history_start,
                        history_end,
                        index_entry,
                    }
                })
                .collect(),
            usage_anchor: usage_anchor.map(|anchor| {
                let PersistedUsageAnchor {
                    prompt_tokens,
                    request_bytes,
                } = anchor;
                UsageAnchor {
                    prompt_tokens,
                    request_bytes,
                }
            }),
            collapsed: collapsed.into_iter().collect(),
            warned_fileless: warned_fileless.into_iter().collect(),
        }
    }
}

/// Session directory names currently live in this process. A sweep never
/// removes segment files belonging to any of them (exemption by session id
/// suffix, matching both logger and recording-off session directories).
fn live_session_ids() -> &'static Mutex<HashMap<String, usize>> {
    static LIVE: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn register_live_session(id: &str) {
    let mut guard = live_session_ids()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    *guard.entry(id.to_string()).or_insert(0) += 1;
}

pub(crate) fn unregister_live_session(id: &str) {
    let mut guard = live_session_ids()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(count) = guard.get_mut(id) {
        if *count <= 1 {
            guard.remove(id);
        } else {
            *count -= 1;
        }
    }
}

fn session_directory_is_live(name: &str) -> bool {
    let guard = live_session_ids()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    guard
        .keys()
        .any(|id| name == id || name.ends_with(&format!("-{id}")))
}

/// Resolve the sessions root for retention: `GEV_AI_LOG_DIR` beats the
/// configured `log_dir`; an explicitly empty `log_dir` falls through to
/// the canonical sessions root, as recording resolution does.
pub fn sessions_root_for_log_dir(log_dir: Option<&str>) -> Option<PathBuf> {
    let get = |name: &str| std::env::var_os(name);
    match ailog::configured_log_dir_with(log_dir, &get) {
        ailog::ConfiguredLogDir::Override(path) => Some(path),
        ailog::ConfiguredLogDir::Disabled | ailog::ConfiguredLogDir::Unspecified => {
            crate::paths::sessions_dir_with(&get)
        }
    }
}

/// Remove only regular segment files directly inside one `segments/`
/// directory; logs, payloads, directories and symlinks are untouched.
pub(crate) fn remove_segment_files_in(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_file() && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Remove segment, trimmed-result and artifact files from session directories
/// under `root` whose own last-modified time is older than `days` relative to
/// `now`, exempting live sessions in this process and resumable sessions that
/// contain `state.json`. Only those files are deleted; logs and payloads
/// survive.
pub fn sweep_old_segment_files(root: &Path, days: u64, now: SystemTime) -> usize {
    let limit = days
        .checked_mul(24 * 60 * 60)
        .map(StdDuration::from_secs)
        .unwrap_or(StdDuration::MAX);
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if session_directory_is_live(name) {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let Ok(inactive) = now.duration_since(modified) else {
            continue;
        };
        if path.join("state.json").is_file() {
            continue;
        }
        if inactive > limit {
            removed = removed.saturating_add(remove_segment_files_in(&path.join("segments")));
            removed = removed.saturating_add(remove_segment_files_in(&path.join("trimmed-results")));
            removed = removed.saturating_add(remove_segment_files_in(&path.join("artifacts")));
        }
    }
    removed
}

/// Shared session-setup entry point: runs the startup sweep only for
/// `days:N`; `keep` and `with-session` perform no startup sweep.
pub fn setup_segment_retention(retention: crate::client::SegmentRetention, log_dir: Option<&str>) {
    if let crate::client::SegmentRetention::Days(days) = retention {
        if let Some(root) = sessions_root_for_log_dir(log_dir) {
            let _ = sweep_old_segment_files(&root, days, SystemTime::now());
        }
    }
}

/// Case-insensitive length-rejection classification over provider error
/// text. Any other error is left to the ordinary error path.
pub(crate) fn is_length_rejection(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    const PHRASES: [&str; 7] = [
        "context_length_exceeded",
        "maximum context length",
        "prompt is too long",
        "too many tokens",
        "input is too long",
        "request too large",
        "reduce the length of the messages",
    ];
    PHRASES.iter().any(|phrase| lower.contains(phrase))
}

/// HTTP status from a provider error string shaped `HTTP {status}: {detail}`.
pub(crate) fn error_http_status(error: &str) -> Option<u16> {
    let rest = error.strip_prefix("HTTP ")?;
    let code = rest.split(':').next()?.trim();
    code.parse().ok()
}

pub(crate) fn fileless_warning(first_round: u64, last_round: u64) -> String {
    format!(
        "segment rounds {first_round}–{last_round} kept in full because its segment file could not be written"
    )
}

/// Last line whose trimmed content equals the marker (case-insensitive).
/// Returns `(line_start_byte, line_end_including_newline_byte)`.
fn last_marker_line(text: &str) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    let mut found = None;
    for line in text.split_inclusive('\n') {
        let without_newline = line.strip_suffix('\n').unwrap_or(line);
        let content = without_newline.strip_suffix('\r').unwrap_or(without_newline);
        if content.trim().eq_ignore_ascii_case(MARKER) {
            found = Some((offset, offset + line.len()));
        }
        offset += line.len();
    }
    found
}

/// Extract the checkpoint text: everything after the last marker line,
/// trimmed. `None` when no marker line exists or nothing follows it.
pub fn extract_checkpoint(text: &str) -> Option<String> {
    let (_, end) = last_marker_line(text)?;
    let tail = text[end..].trim();
    (!tail.is_empty()).then(|| tail.to_string())
}

/// Remove the marker line and the checkpoint text that follows it from a
/// boundary assistant message when projecting later requests.
pub fn strip_checkpoint_block(text: &str) -> String {
    match last_marker_line(text) {
        Some((start, _)) => {
            let prefix = &text[..start];
            prefix
                .trim_end_matches(|c| c == '\n' || c == '\r')
                .to_string()
        }
        None => text.to_string(),
    }
}

/// The checkpoint's first sentence, used for the filename slug.
fn first_sentence(text: &str) -> &str {
    let trimmed = text.trim();
    let mut end = trimmed.len();
    for (index, ch) in trimmed.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let next = index + ch.len_utf8();
            let rest = &trimmed[next..];
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                end = next;
                break;
            }
        }
        if ch == '\n' || ch == '\r' {
            end = index;
            break;
        }
    }
    &trimmed[..end]
}

/// Slug of the checkpoint's first sentence: letters and digits (any
/// script), every other run collapsed to one '-', leading/trailing '-'
/// trimmed, capped at 60 characters (preferring a '-' boundary).
pub fn slug(text: &str) -> String {
    let sentence = first_sentence(text);
    let mut out = String::new();
    let mut separator = false;
    for ch in sentence.chars() {
        if ch.is_alphanumeric() {
            if separator && !out.is_empty() {
                out.push('-');
            }
            separator = false;
            out.push(ch);
        } else {
            separator = true;
        }
    }
    const CAP: usize = 60;
    if out.chars().count() > CAP {
        let prefix: String = out.chars().take(CAP).collect();
        let cut = prefix.rfind('-').filter(|&index| index > 0);
        let kept = cut.map_or(prefix.as_str(), |index| &prefix[..index]);
        out = kept.trim_end_matches('-').to_string();
    }
    out
}

fn fallback_stem(first_round: u64, last_round: u64) -> String {
    format!("rounds-{first_round}-{last_round}")
}

/// Base filename stem (without HHMM prefix or extension suffix).
pub(crate) fn segment_stem(content: &ClosedContent) -> String {
    match content.text.as_deref().map(slug) {
        Some(slug) if !slug.is_empty() => slug,
        _ => fallback_stem(content.first_round, content.last_round),
    }
}

fn candidate_name(hhmm: &str, stem: &str, attempt: u32) -> String {
    if attempt <= 1 {
        format!("{hhmm}_{stem}.md")
    } else {
        format!("{hhmm}_{stem}-{attempt}.md")
    }
}

fn aggregate_files(batches: &[Vec<FileChange>]) -> Vec<(String, u64, u64, bool)> {
    let mut totals: BTreeMap<String, (u64, u64, bool)> = BTreeMap::new();
    for batch in batches {
        for change in batch {
            let entry = totals.entry(change.path.clone()).or_insert((0, 0, false));
            if change.binary {
                entry.2 = true;
            } else {
                entry.0 = entry.0.saturating_add(change.added_lines);
                entry.1 = entry.1.saturating_add(change.removed_lines);
            }
        }
    }
    totals
        .into_iter()
        .map(|(path, (added, removed, binary))| (path, added, removed, binary))
        .collect()
}

/// The segment's index entry (also the header block of its file).
pub(crate) fn index_entry(path: &Path, content: &ClosedContent) -> String {
    let mut entry = format!(
        "[rounds {}–{} · saved at {}]",
        content.first_round,
        content.last_round,
        path.display()
    );
    if let Some(text) = content.text.as_deref() {
        entry.push('\n');
        entry.push_str(text);
    }
    if !content.commands.is_empty() {
        entry.push_str("\ncommands: ");
        const CAP: usize = 8;
        for (index, command) in content.commands.iter().take(CAP).enumerate() {
            if index > 0 {
                entry.push_str(" · ");
            }
            entry.push_str(command);
        }
        if content.commands.len() > CAP {
            entry.push_str(&format!(
                " · … and {} more",
                content.commands.len() - CAP
            ));
        }
    }
    for (label, batches) in [
        ("files", &content.file_batches),
        ("direct edits", &content.direct_file_batches),
    ] {
        let files = aggregate_files(batches);
        if files.is_empty() {
            continue;
        }
        entry.push_str(&format!("\n{label}: "));
        for (index, (path, added, removed, binary)) in files.iter().enumerate() {
            if index > 0 {
                entry.push_str(" · ");
            }
            if *binary {
                entry.push_str(&format!("{path} binary"));
            } else {
                entry.push_str(&format!("{path} +{added} −{removed}"));
            }
        }
    }
    entry
}

fn render_conversation(history: &[Message]) -> String {
    let mut out = String::new();
    for message in history {
        match message {
            Message::User(text) => {
                out.push_str("### user\n");
                out.push_str(text);
                out.push_str("\n\n");
            }
            Message::Assistant { text, .. } => {
                out.push_str("### assistant\n");
                if let Some(text) = text.as_deref() {
                    out.push_str(text);
                }
                out.push_str("\n\n");
            }
            Message::System(_) | Message::ToolResults(_) => {}
        }
    }
    out
}

fn render_executions(history: &[Message]) -> String {
    let mut pending: Vec<(String, String)> = Vec::new();
    let mut executions: Vec<(String, String)> = Vec::new();
    for message in history {
        match message {
            Message::Assistant { calls, .. } => {
                for call in calls {
                    let command = match &call.decoded_arguments {
                        Ok(crate::client::NativeArguments::Shell(args)) => args.command.clone(),
                        Ok(crate::client::NativeArguments::Schedule(_)) => {
                            format!("schedule {}", call.arguments_json)
                        }
                        Ok(crate::client::NativeArguments::Edit(args)) => {
                            format!("edit {}", args.path())
                        }
                        Err(_) => call.arguments_json.clone(),
                    };
                    pending.push((call.provider_call_id.clone(), command));
                }
            }
            Message::ToolResults(results) => {
                for result in results {
                    let command = pending
                        .iter()
                        .position(|(id, _)| id == &result.provider_call_id)
                        .map(|index| pending.remove(index).1)
                        .unwrap_or_default();
                    executions.push((command, result.bounded_text.clone()));
                }
            }
            Message::System(_) | Message::User(_) => {}
        }
    }
    let mut out = String::new();
    for (command, result) in executions {
        if command.is_empty() {
            out.push_str("$ ?\n");
        } else {
            out.push_str(&format!("$ {command}\n"));
        }
        out.push_str(&result);
        out.push_str("\n\n");
    }
    out
}

pub(crate) fn segment_file_contents(index: &str, history: &[Message]) -> String {
    let mut out = String::new();
    out.push_str(index);
    out.push_str("\n\n## Conversation\n\n");
    out.push_str(&render_conversation(history));
    out.push_str("## Executions\n\n");
    out.push_str(&render_executions(history));
    out
}

/// Write the segment reading copy under `dir`, choosing a collision-free
/// name. The directory is created lazily here.
pub(crate) fn write_segment_file(
    dir: &Path,
    hhmm: &str,
    content: &ClosedContent,
    history: &[Message],
) -> Result<(PathBuf, usize), String> {
    crate::temp::create_dir_all_private(dir).map_err(|error| error.to_string())?;
    let stem = segment_stem(content);
    for attempt in 1u32.. {
        let name = candidate_name(hhmm, &stem, attempt);
        let path = dir.join(name);
        let index = index_entry(&path, content);
        let file_contents = segment_file_contents(&index, history);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        match crate::temp::private_file_mode(&mut options).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file
                    .write_all(file_contents.as_bytes())
                    .and_then(|_| file.flush())
                {
                    let _ = std::fs::remove_file(&path);
                    return Err(error.to_string());
                }
                return Ok((path, file_contents.len()));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    unreachable!("collision suffixing is unbounded")
}

/// Local time as HHMM at close.
pub(crate) fn local_hhmm(time: SystemTime) -> String {
    #[cfg(not(unix))]
    let _ = time;
    #[cfg(unix)]
    {
        let seconds = time
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs() as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: localtime_r writes into the provided tm and returns it.
        if !unsafe { libc::localtime_r(&seconds, &mut tm) }.is_null() {
            return format!("{:02}{:02}", tm.tm_hour, tm.tm_min);
        }
        return "0000".to_string();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        let mut system: SYSTEMTIME = unsafe { std::mem::zeroed() };
        // SAFETY: GetLocalTime writes the current local SYSTEMTIME.
        unsafe { GetLocalTime(&mut system) };
        return format!("{:02}{:02}", system.wHour, system.wMinute);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = time;
        "0000".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{decode_shell_arguments, NativeCall, ToolResult, ToolStatus};
    use crate::session::file_tracking::{FileChange, FileChangeClassification};
    use crate::temp::TestDir;

    #[test]
    fn extraction_hit_variants_and_last_marker_wins() {
        assert_eq!(
            extract_checkpoint("progress\ncheckpoint\nDid one. Next two."),
            Some("Did one. Next two.".to_string())
        );
        assert_eq!(
            extract_checkpoint("  CHECKPOINT  \r\n  Case variant. Next.  \r\n"),
            Some("Case variant. Next.".to_string())
        );
        assert_eq!(
            extract_checkpoint(
                "checkpoint\nan earlier prose line\nmore prose\n  CheckPoint\n last marker wins. Next.\n"
            ),
            Some("last marker wins. Next.".to_string())
        );
    }

    #[test]
    fn extraction_misses_without_marker_or_text_after_it() {
        assert_eq!(extract_checkpoint("no marker here"), None);
        assert_eq!(extract_checkpoint("reply\ncheckpoint\n   \n"), None);
        assert_eq!(extract_checkpoint("checkpoint"), None);
    }

    #[test]
    fn only_armed_responses_are_parsed_and_non_armed_prose_is_not_a_boundary() {
        let mut tracker = Tracker::new();
        tracker.begin_dispatch();
        let marked = "ordinary prose\ncheckpoint\nnot a real checkpoint";
        assert!(tracker.on_response(marked, Some(1), None).is_none());
        assert!(!tracker.is_strip_boundary(0));
        assert_eq!(tracker.closed_segments().len(), 0);
    }

    #[test]
    fn strip_removes_marker_and_checkpoint_text_keeping_prose() {
        assert_eq!(
            strip_checkpoint_block("Prose before.\ncheckpoint\nDone. Next."),
            "Prose before."
        );
        assert_eq!(
            strip_checkpoint_block("checkpoint\nDone. Next."),
            ""
        );
        assert_eq!(strip_checkpoint_block("plain prose"), "plain prose");
    }

    #[test]
    fn slug_collapses_punctuation_and_whitespace_and_trims_separators() {
        assert_eq!(slug("  --Hello,   world!!  Next sentence."), "Hello-world");
        assert_eq!(slug("a/b__c d"), "a-b-c-d");
        assert_eq!(slug("---...___"), "");
    }

    #[test]
    fn slug_caps_at_sixty_chars_preferring_a_separator_boundary() {
        let text = "word ".repeat(30);
        let slug = slug(&text);
        assert!(slug.chars().count() <= 60, "{slug}");
        assert!(!slug.ends_with('-'));
        assert!(!slug.contains("--"));
        assert_eq!(slug, "word-word-word-word-word-word-word-word-word-word-word-word");
    }

    #[test]
    fn slug_preserves_non_ascii_letters() {
        assert_eq!(slug("完成 context 检查. Next."), "完成-context-检查");
        assert_eq!(slug("Привет мир — дальше"), "Привет-мир-дальше");
    }

    #[test]
    fn slug_caps_hard_without_separator() {
        let long = "x".repeat(80);
        assert_eq!(slug(&long), "x".repeat(60));
    }

    fn content(text: Option<&str>, first: u64, last: u64) -> ClosedContent {
        ClosedContent {
            segment_number: 1,
            first_round: first,
            last_round: last,
            text: text.map(str::to_string),
            commands: Vec::new(),
            file_batches: Vec::new(),
            direct_file_batches: Vec::new(),
        }
    }

    #[test]
    fn collision_suffixing_and_no_summary_fallback_name() {
        let dir = TestDir::new("segments-collision");
        let history = Vec::new();
        let item = content(Some("Same title. Next step."), 1, 5);
        let (first, _) = write_segment_file(dir.path(), "1234", &item, &history).unwrap();
        let (second, _) = write_segment_file(dir.path(), "1234", &item, &history).unwrap();
        let (third, _) = write_segment_file(dir.path(), "1234", &item, &history).unwrap();
        assert_eq!(first.file_name().unwrap(), "1234_Same-title.md");
        assert_eq!(second.file_name().unwrap(), "1234_Same-title-2.md");
        assert_eq!(third.file_name().unwrap(), "1234_Same-title-3.md");

        let none = content(None, 6, 10);
        let (fallback, _) = write_segment_file(dir.path(), "0042", &none, &history).unwrap();
        assert_eq!(fallback.file_name().unwrap(), "0042_rounds-6-10.md");
    }

    #[test]
    fn segment_file_has_name_header_sections_and_verbatim_history() {
        let dir = TestDir::new("segments-file");
        let args = decode_shell_arguments(r#"{"command":"echo hello"}"#).unwrap();
        let call = NativeCall {
            provider_call_id: "call_1".to_string(),
            name: "shell".to_string(),
            arguments_json: r#"{"command":"echo hello"}"#.to_string(),
            ordinal: 0,
            provider_index: 0,
            extras: Default::default(),
            function_extras: Default::default(),
            decoded_arguments: Ok(crate::client::NativeArguments::Shell(args)),
        };
        let result = ToolResult {
            provider_call_id: "call_1".to_string(),
            invocation_id: InvocationId(1),
            status: ToolStatus::Succeeded,
            error: None,
            bounded_text: "hello\nfrom spool stub".to_string(),
            artifact: None,
        };
        let history = vec![
            Message::user("please run it"),
            Message::assistant(
                Some("run reply\ncheckpoint\nModel sentence one. Next two.".to_string()),
                None,
                vec![call],
            ),
            Message::tool_results(vec![result]),
            Message::assistant(Some("final answer".to_string()), None, Vec::new()),
        ];
        let mut closed = content(Some("Model sentence one. Next two."), 1, 5);
        closed.commands = (1..=10).map(|n| format!("cmd {n}")).collect();
        closed.file_batches = vec![vec![
            FileChange {
                path: "src/main.rs".to_string(),
                classification: FileChangeClassification::Modified,
                added_lines: 4,
                removed_lines: 2,
                binary: false,
            },
            FileChange {
                path: "image.png".to_string(),
                classification: FileChangeClassification::Created,
                added_lines: 0,
                removed_lines: 0,
                binary: true,
            },
        ]];
        closed.direct_file_batches = vec![vec![FileChange {
            path: "src/main.rs".to_string(),
            classification: FileChangeClassification::Modified,
            added_lines: 1,
            removed_lines: 1,
            binary: false,
        }]];
        let (path, bytes) =
            write_segment_file(dir.path(), "0930", &closed, &history).unwrap();
        assert_eq!(path.file_name().unwrap(), "0930_Model-sentence-one.md");
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(bytes, text.len());
        assert!(text.starts_with(&format!(
            "[rounds 1–5 · saved at {}]\nModel sentence one. Next two.\n",
            path.display()
        )));
        assert!(text.contains("commands: cmd 1 · cmd 2 · cmd 3 · cmd 4 · cmd 5 · cmd 6 · cmd 7 · cmd 8 · … and 2 more"));
        assert!(text.contains("files: image.png binary · src/main.rs +4 −2"));
        assert!(text.contains("direct edits: src/main.rs +1 −1"));
        assert!(text.contains("## Conversation\n\n### user\nplease run it\n\n### assistant\nrun reply\ncheckpoint\nModel sentence one. Next two.\n\n### assistant\nfinal answer\n\n## Executions\n\n$ echo hello\nhello\nfrom spool stub\n"));
        assert_eq!(text.matches("## Conversation").count(), 1);
        assert_eq!(text.matches("## Executions").count(), 1);
    }

    #[test]
    fn cadence_light_usage_never_arms_or_activates() {
        let mut tracker = Tracker::new();
        for round in 1..=12 {
            assert!(!tracker.next_request_armed(), "round {round} unarmed");
            tracker.begin_dispatch();
            assert!(tracker
                .on_response("ordinary reply", Some(60), Some(1000))
                .is_none());
            assert!(!tracker.next_request_armed(), "after round {round} unarmed");
        }
        assert_eq!(tracker.segments_closed, 0);
        assert_eq!(tracker.segment_start_round, 1);
    }

    #[test]
    fn cadence_no_window_never_arms_or_activates() {
        let mut tracker = Tracker::new();
        for round in 1..=12 {
            assert!(!tracker.next_request_armed(), "round {round} unarmed");
            tracker.begin_dispatch();
            assert!(tracker
                .on_response("ordinary reply", Some(100_000), None)
                .is_none());
            assert!(!tracker.next_request_armed(), "after round {round} unarmed");
        }
        assert_eq!(tracker.segments_closed, 0);
        assert_eq!(tracker.segment_start_round, 1);
    }

    #[test]
    fn cadence_early_trigger_with_window_at_seven_percent_not_six() {
        let mut tracker = Tracker::new();
        tracker.begin_dispatch();
        assert!(tracker.on_response("r1", Some(60), Some(1000)).is_none());
        assert!(!tracker.next_request_armed(), "6% does not arm");
        tracker.begin_dispatch();
        assert!(tracker.on_response("r2", Some(70), Some(1000)).is_none());
        assert!(tracker.next_request_armed(), "7% arms the next request");
        tracker.begin_dispatch();
        let close = tracker
            .on_response("checkpoint\nEarly. Next.", Some(10), Some(1000))
            .expect("early armed response closes");
        assert_eq!(close.first_round, 1);
        assert_eq!(close.last_round, 3);
        assert_eq!(close.text.as_deref(), Some("Early. Next."));
    }

    #[test]
    fn cadence_late_crossing_at_round_twelve_closes_first_then_five_rounds_later() {
        let mut tracker = Tracker::new();
        for round in 1..=12 {
            assert!(!tracker.next_request_armed(), "round {round} unarmed");
            tracker.begin_dispatch();
            let tokens = if round == 12 { 70 } else { 60 };
            assert!(tracker
                .on_response("ordinary reply", Some(tokens), Some(1000))
                .is_none());
        }
        assert!(tracker.next_request_armed(), "round 12 crossing arms round 13");
        tracker.begin_dispatch();
        let first = tracker
            .on_response(
                "checkpoint\nLate first. Next.",
                Some(10),
                Some(1000),
            )
            .expect("armed round 13 closes the first segment");
        assert_eq!(first.first_round, 1);
        assert_eq!(first.last_round, 13);
        assert_eq!(first.text.as_deref(), Some("Late first. Next."));
        let _ = tracker.begin_close(first, Some(0), 0);

        for round in 14..=17 {
            assert!(!tracker.next_request_armed(), "round {round} unarmed");
            tracker.begin_dispatch();
            assert!(tracker
                .on_response("ordinary reply", Some(60), Some(1000))
                .is_none());
        }
        assert!(
            tracker.next_request_armed(),
            "round 18 is the fifth round after the first segment closed"
        );
        tracker.begin_dispatch();
        let second = tracker
            .on_response(
                "checkpoint\nLate second. Next.",
                Some(10),
                Some(1000),
            )
            .expect("armed round 18 closes the second segment");
        assert_eq!(second.first_round, 14);
        assert_eq!(second.last_round, 18);
        assert_eq!(second.text.as_deref(), Some("Late second. Next."));
    }

    #[test]
    fn cadence_reask_exactly_once_then_mechanical_close() {
        let mut tracker = Tracker::new();
        tracker.begin_dispatch();
        assert!(tracker
            .on_response("first ordinary reply", Some(70), Some(1000))
            .is_none());
        assert!(tracker.next_request_armed(), "activation arms the next request");
        tracker.begin_dispatch();
        assert!(tracker.on_response("no marker here", None, None).is_none());
        assert!(tracker.next_request_armed(), "re-ask armed");
        tracker.begin_dispatch();
        let close = tracker
            .on_response("still no marker", None, None)
            .expect("second miss closes mechanically");
        assert_eq!(close.first_round, 1);
        assert_eq!(close.last_round, 3);
        assert_eq!(close.text, None);
        let _ = tracker.begin_close(close, None, 0);
        assert!(!tracker.next_request_armed());
    }

    #[test]
    fn failed_armed_dispatch_consumes_neither_arm_nor_reask() {
        let mut tracker = Tracker::new();
        tracker.begin_dispatch();
        assert!(tracker
            .on_response("first ordinary reply", Some(70), Some(1000))
            .is_none());
        assert!(tracker.next_request_armed());
        tracker.begin_dispatch();
        tracker.fail_dispatch();
        assert!(tracker.next_request_armed(), "failed activation arm carries");
        tracker.begin_dispatch();
        assert!(tracker.on_response("no marker", None, None).is_none());
        assert!(tracker.next_request_armed(), "first armed response missed -> reask");
        tracker.begin_dispatch();
        tracker.fail_dispatch();
        assert!(tracker.next_request_armed(), "failed re-ask carries");
        tracker.begin_dispatch();
        let close = tracker
            .on_response("still no marker", None, None)
            .expect("re-ask response miss closes");
        assert_eq!(close.first_round, 1);
        assert_eq!(close.last_round, 5);
        assert_eq!(close.text, None);
    }

    #[test]
    fn collapse_trigger_and_target_use_latest_usage_anchor_ratio() {
        let mut tracker = Tracker::new();
        assert!(!tracker.collapse_triggered(Some(1000)));
        tracker.observe_usage(Some(499), Some(1000));
        assert!(!tracker.collapse_triggered(Some(1000)), "49.9% does not trigger");
        tracker.observe_usage(Some(500), Some(1000));
        assert!(tracker.collapse_triggered(Some(1000)), "50% triggers");
        assert!(!tracker.collapse_triggered(None));
        assert!(!tracker.collapse_triggered(Some(0)));

        // Anchor ratio 500 tokens / 1000 bytes; target is 40% of 1000 = 400.
        // Removing 200 bytes estimates 300 tokens (<= target); 199 bytes
        // estimates 400.5 tokens (> target).
        assert!(!tracker.collapse_target_met(Some(1000), 199));
        assert!(tracker.collapse_target_met(Some(1000), 200));
        assert!(tracker.collapse_target_met(Some(1000), 1000));
        assert!(tracker.collapse_target_met(None, 0));
        assert!(!tracker.collapse_target_met(Some(1000), 0));
    }

    #[test]
    fn usage_anchor_requires_both_tokens_and_projected_bytes() {
        let mut tracker = Tracker::new();
        tracker.observe_usage(Some(600), None);
        assert!(!tracker.collapse_triggered(Some(1000)));
        tracker.observe_usage(Some(600), Some(0));
        assert!(!tracker.collapse_triggered(Some(1000)));
        tracker.observe_usage(Some(600), Some(1200));
        assert!(tracker.collapse_triggered(Some(1000)));
        assert_eq!(
            tracker.usage_anchor,
            Some(UsageAnchor {
                prompt_tokens: 600,
                request_bytes: 1200
            })
        );
    }

    #[test]
    fn length_rejection_phrases_are_case_insensitive_and_status_is_parsed() {
        for text in [
            "HTTP 400: context_length_exceeded",
            "HTTP 400: This model's MAXIMUM CONTEXT LENGTH is 8192 tokens",
            "prompt is too long: 9000 tokens > 8000 maximum",
            "HTTP 413: Too Many Tokens in request",
            "HTTP 400: INPUT IS TOO LONG",
            "Request Too Large for model",
            "HTTP 400: reduce the length of the messages and try again",
        ] {
            assert!(is_length_rejection(text), "{text}");
        }
        for text in [
            "HTTP 401: invalid api key",
            "HTTP 429: rate limited",
            "HTTP 500: internal error",
            "request failed: connection reset",
        ] {
            assert!(!is_length_rejection(text), "{text}");
        }
        assert_eq!(error_http_status("HTTP 400: context_length_exceeded"), Some(400));
        assert_eq!(error_http_status("request failed"), None);
    }

}
