//! On-disk session state and metadata for resumable recorded sessions.
//!
//! The full canonical state lives in `state.json` in the session directory;
//! `meta.json` is the small listing sidecar. Writes are atomic
//! (same-directory temp file + rename) and private, and failures are
//! reported without failing the turn.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{FileChange, Session, TurnSummary};
use crate::client::{
    InvocationId, Message, NativeCall, ReasoningReplay, ToolResult, ToolResultError, ToolStatus,
};
use crate::exec::ArtifactReference;

/// Current on-disk state schema version.
pub const STATE_SCHEMA_VERSION: u32 = 1;

/// Optional job provenance carried by a daemon agent job run session.
/// Serialized flat into both `state.json` and `meta.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PersistedJobMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_error: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub incomplete: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Full persisted session state (`state.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedState {
    pub schema_version: u32,
    pub session_id: String,
    pub title: Option<String>,
    pub created: String,
    pub last_active: String,
    pub turns: u64,
    pub rounds: u64,
    /// The session's cumulative active time in whole milliseconds. Stored as
    /// the accumulated duration only: the monotonic clock reference behind
    /// it is process-local and never persisted.
    #[serde(default)]
    pub active_ms: u64,
    /// Session-wide round count (every provider round started, across turns
    /// and resumes). The round-status cadence counts on it, so a resumed
    /// session keeps the interval phase it had. Absent in state written
    /// before this field existed.
    #[serde(default)]
    pub session_rounds: u64,
    pub history: Vec<PersistedMessage>,
    pub segment_tracker: PersistedSegmentTracker,
    pub trim_tracker: PersistedTrimTracker,
    pub last_turn_summary: Option<TurnSummary>,
    pub last_answer: Option<String>,
    pub last_provider: Option<String>,
    pub last_model: Option<String>,
    /// Profile the last turn resolved under; resume re-selects it.
    /// Absent in state written before this field existed.
    #[serde(default)]
    pub last_profile: Option<String>,
    /// Shell environment allowlist the session started with. Resume reuses
    /// it so later profile edits cannot change the session's environment
    /// rules. Absent in state written before this field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_env_allow: Option<Vec<String>>,
    /// Optional daemon-job provenance, serialized as flat top-level fields.
    #[serde(flatten)]
    pub job: PersistedJobMeta,
}

/// Listing sidecar (`meta.json`) with only the summary fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedMeta {
    pub session_id: String,
    pub title: Option<String>,
    pub rounds: u64,
    pub turns: u64,
    pub created: String,
    pub last_active: String,
    pub last_provider: Option<String>,
    pub last_model: Option<String>,
    /// Optional daemon-job provenance, serialized as flat top-level fields.
    #[serde(flatten)]
    pub job: PersistedJobMeta,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum PersistedMessage {
    System {
        content: String,
    },
    User {
        content: String,
    },
    Assistant {
        text: Option<String>,
        reasoning_replay: Option<PersistedReasoningReplay>,
        calls: Vec<PersistedNativeCall>,
    },
    ToolResults {
        results: Vec<PersistedToolResult>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedReasoningReplay {
    pub reasoning_content: Option<String>,
    pub reasoning: Option<String>,
    pub reasoning_details: Option<Vec<Value>>,
    pub extras: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedNativeCall {
    pub provider_call_id: String,
    pub name: String,
    pub arguments_json: String,
    pub ordinal: usize,
    pub provider_index: usize,
    pub extras: Map<String, Value>,
    pub function_extras: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedToolResult {
    pub provider_call_id: String,
    pub invocation_id: InvocationId,
    pub status: ToolStatus,
    pub error: Option<ToolResultError>,
    pub bounded_text: String,
    pub artifact: Option<ArtifactReference>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedSegmentTracker {
    pub next_round: u64,
    pub segment_start_round: u64,
    pub segments_closed: u64,
    pub activation_pending: bool,
    pub arm: Option<PersistedArmPhase>,
    pub history_start: usize,
    pub commands: Vec<String>,
    pub file_batches: Vec<Vec<FileChange>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct_file_batches: Vec<Vec<FileChange>>,
    pub strip_boundaries: Vec<usize>,
    pub closed: Vec<PersistedClosedSegment>,
    pub usage_anchor: Option<PersistedUsageAnchor>,
    pub collapsed: Vec<u64>,
    pub warned_fileless: Vec<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistedArmPhase {
    First,
    Reask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedUsageAnchor {
    pub prompt_tokens: u64,
    pub request_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedClosedSegment {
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedTrimTracker {
    pub states: BTreeMap<String, PersistedTrimState>,
    pub consumed: BTreeMap<usize, Vec<PersistedSpan>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PersistedTrimState {
    Pending,
    Trimmed {
        summary: String,
        keep: Vec<(usize, usize)>,
        saved: PathBuf,
    },
    KeptAll,
    Declined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedSpan {
    pub start: usize,
    pub end: usize,
}

impl PersistedState {
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        let state: PersistedState =
            serde_json::from_slice(bytes).map_err(|error| format!("invalid state JSON: {error}"))?;
        if state.schema_version != STATE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported session state schema version {} (expected {})",
                state.schema_version, STATE_SCHEMA_VERSION
            ));
        }
        Ok(state)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec_pretty(self).map_err(|error| format!("could not serialize state: {error}"))
    }

    pub fn meta(&self) -> PersistedMeta {
        PersistedMeta {
            session_id: self.session_id.clone(),
            title: self.title.clone(),
            rounds: self.rounds,
            turns: self.turns,
            created: self.created.clone(),
            last_active: self.last_active.clone(),
            last_provider: self.last_provider.clone(),
            last_model: self.last_model.clone(),
            job: self.job.clone(),
        }
    }
}

impl PersistedMeta {
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes).map_err(|error| format!("invalid meta JSON: {error}"))
    }
}

fn scrub_json_value(value: &mut Value, secrets: &[String]) {
    match value {
        Value::String(text) => {
            let (clean, hits) = crate::ailog::redact_with(secrets, text);
            if hits > 0 {
                *text = clean;
            }
        }
        Value::Array(items) => {
            for item in items {
                scrub_json_value(item, secrets);
            }
        }
        Value::Object(fields) => {
            let scrub_key = |key: &str| {
                if secrets.iter().any(|secret| key.contains(secret)) {
                    Some(crate::ailog::redact_with(secrets, key).0)
                } else {
                    None
                }
            };
            let keys: Vec<(String, String)> = fields
                .keys()
                .filter_map(|key| scrub_key(key).map(|clean| (key.clone(), clean)))
                .collect();
            for (old, new) in keys {
                if let Some(value) = fields.remove(&old) {
                    fields.insert(new, value);
                }
            }
            for value in fields.values_mut() {
                scrub_json_value(value, secrets);
            }
        }
        _ => {}
    }
}

fn serialize_scrubbed<T: Serialize>(value: &T, secrets: &[String]) -> Result<Vec<u8>, String> {
    let mut json = serde_json::to_value(value).map_err(|error| error.to_string())?;
    if !secrets.is_empty() {
        scrub_json_value(&mut json, secrets);
    }
    serde_json::to_vec_pretty(&json).map_err(|error| error.to_string())
}

/// Read and validate `state.json` from a session directory or state path.
pub fn read_state(path: &Path) -> Result<PersistedState, String> {
    let path = if path.is_dir() { path.join("state.json") } else { path.to_path_buf() };
    let bytes = fs::read(&path)
        .map_err(|error| format!("could not read {}: {error}", path.display()))?;
    PersistedState::from_json(&bytes)
}

/// Read `meta.json` from a session directory or meta path.
pub fn read_meta(path: &Path) -> Result<PersistedMeta, String> {
    let path = if path.is_dir() { path.join("meta.json") } else { path.to_path_buf() };
    let bytes = fs::read(&path)
        .map_err(|error| format!("could not read {}: {error}", path.display()))?;
    PersistedMeta::from_json(&bytes)
}

fn persist_reasoning(replay: &ReasoningReplay) -> PersistedReasoningReplay {
    PersistedReasoningReplay {
        reasoning_content: replay.reasoning_content.clone(),
        reasoning: replay.reasoning.clone(),
        reasoning_details: replay.reasoning_details.clone(),
        extras: replay.extras.clone(),
    }
}

fn persist_call(call: &NativeCall) -> PersistedNativeCall {
    PersistedNativeCall {
        provider_call_id: call.provider_call_id.clone(),
        name: call.name.clone(),
        arguments_json: call.arguments_json.clone(),
        ordinal: call.ordinal,
        provider_index: call.provider_index,
        extras: call.extras.clone(),
        function_extras: call.function_extras.clone(),
    }
}

fn path_under(path: &Path, dir: &Path) -> bool {
    if path.starts_with(dir) {
        return true;
    }
    match (path.canonicalize(), dir.canonicalize()) {
        (Ok(path), Ok(dir)) => path.starts_with(dir),
        _ => false,
    }
}

fn artifact_candidate_name(base: &str, attempt: u32) -> String {
    if attempt <= 1 {
        return base.to_string();
    }
    let path = Path::new(base);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(base);
    match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) => format!("{stem}-{attempt}.{ext}"),
        None => format!("{stem}-{attempt}"),
    }
}

fn copy_artifact(source: &Path, session_dir: &Path) -> io::Result<PathBuf> {
    let bytes = fs::read(source)?;
    let artifacts = session_dir.join("artifacts");
    crate::temp::create_dir_all_private(&artifacts)?;
    let base_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("artifact");
    for attempt in 1u32.. {
        let candidate = artifacts.join(artifact_candidate_name(base_name, attempt));
        if candidate.exists() {
            if fs::read(&candidate).ok().as_deref() == Some(bytes.as_slice()) {
                return Ok(candidate);
            }
            continue;
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        match crate::temp::private_file_mode(&mut options).open(&candidate) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(&bytes).and_then(|()| file.flush()) {
                    let _ = fs::remove_file(&candidate);
                    return Err(error);
                }
                return Ok(candidate);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!("artifact collision suffixing is unbounded")
}

fn copy_result_artifact(result: &ToolResult, session_dir: &Path) -> (String, Option<ArtifactReference>) {
    let mut bounded_text = result.bounded_text.clone();
    let mut artifact = result.artifact.clone();
    if let Some(reference) = artifact.as_mut() {
        let original = reference.path.clone();
        if !path_under(&original, session_dir) {
            match copy_artifact(&original, session_dir) {
                Ok(copied) => {
                    let old_text = original.to_string_lossy().into_owned();
                    let new_text = copied.to_string_lossy().into_owned();
                    if old_text != new_text {
                        if bounded_text.contains(&old_text) {
                            bounded_text = bounded_text.replace(&old_text, &new_text);
                        }
                        reference.path = copied;
                    }
                }
                Err(error) => {
                    eprintln!(
                        "gev: session state: could not copy artifact {}: {error}",
                        original.display()
                    );
                }
            }
        }
    }
    (bounded_text, artifact)
}

fn persist_message(message: &Message, session_dir: &Path) -> PersistedMessage {
    match message {
        Message::System(content) => PersistedMessage::System { content: content.clone() },
        Message::User(content) => PersistedMessage::User { content: content.clone() },
        Message::Assistant {
            text,
            reasoning_replay,
            calls,
        } => PersistedMessage::Assistant {
            text: text.clone(),
            reasoning_replay: reasoning_replay.as_ref().map(persist_reasoning),
            calls: calls.iter().map(persist_call).collect(),
        },
        Message::ToolResults(results) => PersistedMessage::ToolResults {
            results: results
                .iter()
                .map(|result| {
                    let (bounded_text, artifact) = copy_result_artifact(result, session_dir);
                    PersistedToolResult {
                        provider_call_id: result.provider_call_id.clone(),
                        invocation_id: result.invocation_id,
                        status: result.status,
                        error: result.error,
                        bounded_text,
                        artifact,
                    }
                })
                .collect(),
        },
    }
}

fn rename_replace(temp: &Path, target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut last = None;
        for attempt in 0..8 {
            match fs::rename(temp, target) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    last = Some(error);
                    if attempt < 7 {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
            }
        }
        Err(last.expect("at least one rename attempt"))
    }
    #[cfg(not(windows))]
    {
        fs::rename(temp, target)
    }
}

/// Sidecar holding only the session-wide round counter, written at each
/// round increment. Resume takes the higher of it and `state.json`'s value.
const ROUND_COUNTER_FILE: &str = "round.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedRoundCounter {
    session_rounds: u64,
}

/// The durable round counter in `dir`, when one was written. A missing or
/// unreadable sidecar is simply absent (state.json's value still applies).
fn read_session_round(dir: &Path) -> Option<u64> {
    let bytes = fs::read(dir.join(ROUND_COUNTER_FILE)).ok()?;
    let counter: PersistedRoundCounter = serde_json::from_slice(&bytes).ok()?;
    Some(counter.session_rounds)
}

fn atomic_write_json(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    crate::temp::create_dir_all_private(parent)?;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = OsString::from(".");
    if let Some(file_name) = path.file_name() {
        name.push(file_name);
    }
    name.push(format!(".tmp-{}-{}", std::process::id(), sequence));
    let temp = parent.join(name);
    let result = (|| -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let mut file = crate::temp::private_file_mode(&mut options).open(&temp)?;
        file.write_all(bytes)?;
        file.flush()?;
        drop(file);
        rename_replace(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let adjusted_month = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * adjusted_month + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

/// Parse the exact UTC timestamp format written by `rfc3339_utc`
/// (`YYYY-MM-DDTHH:MM:SS.mmmZ`; fractional digits 1..=9 are accepted).
fn parse_rfc3339_utc(text: &str) -> Result<SystemTime, String> {
    let invalid = || format!("invalid timestamp '{text}'");
    let body = text.strip_suffix('Z').ok_or_else(invalid)?;
    let (date, time) = body.split_once('T').ok_or_else(invalid)?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts
        .next()
        .and_then(|part| part.parse().ok())
        .ok_or_else(invalid)?;
    let month: u32 = date_parts
        .next()
        .and_then(|part| part.parse().ok())
        .ok_or_else(invalid)?;
    let day: u32 = date_parts
        .next()
        .and_then(|part| part.parse().ok())
        .ok_or_else(invalid)?;
    if date_parts.next().is_some()
        || year < 0
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
    {
        return Err(invalid());
    }
    let (clock, fraction) = match time.split_once('.') {
        Some((clock, fraction)) => (clock, Some(fraction)),
        None => (time, None),
    };
    let mut clock_parts = clock.split(':');
    let hour: u32 = clock_parts
        .next()
        .and_then(|part| part.parse().ok())
        .ok_or_else(invalid)?;
    let minute: u32 = clock_parts
        .next()
        .and_then(|part| part.parse().ok())
        .ok_or_else(invalid)?;
    let second: u32 = clock_parts
        .next()
        .and_then(|part| part.parse().ok())
        .ok_or_else(invalid)?;
    if clock_parts.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return Err(invalid());
    }
    let millis = match fraction {
        None => 0u32,
        Some(fraction) => {
            if fraction.is_empty()
                || fraction.len() > 9
                || !fraction.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(invalid());
            }
            let mut digits = [b'0'; 3];
            for (slot, byte) in digits.iter_mut().zip(fraction.bytes().take(3)) {
                *slot = byte;
            }
            std::str::from_utf8(&digits)
                .ok()
                .and_then(|digits| digits.parse().ok())
                .ok_or_else(invalid)?
        }
    };
    let days = days_from_civil(year, month, day);
    if days < 0 {
        return Err(invalid());
    }
    let seconds = days as u64 * 86_400 + u64::from(hour) * 3_600 + u64::from(minute) * 60 + u64::from(second);
    Ok(UNIX_EPOCH + Duration::from_secs(seconds) + Duration::from_millis(u64::from(millis)))
}

fn validate_state(state: &PersistedState) -> Result<(), String> {
    if state.session_id.trim().is_empty() {
        return Err("invalid session state: session id is empty".to_string());
    }
    parse_rfc3339_utc(&state.created)
        .map_err(|error| format!("invalid session state: created: {error}"))?;
    parse_rfc3339_utc(&state.last_active)
        .map_err(|error| format!("invalid session state: last_active: {error}"))?;
    let history_len = state.history.len();
    for segment in &state.segment_tracker.closed {
        if segment.history_start > segment.history_end || segment.history_end > history_len {
            return Err(format!(
                "invalid session state: closed segment {} history range {}..{} exceeds history length {}",
                segment.segment_number,
                segment.history_start,
                segment.history_end,
                history_len
            ));
        }
    }
    Ok(())
}

fn restore_reasoning(replay: PersistedReasoningReplay) -> ReasoningReplay {
    ReasoningReplay {
        reasoning_content: replay.reasoning_content,
        reasoning: replay.reasoning,
        reasoning_details: replay.reasoning_details,
        extras: replay.extras,
    }
}

fn restore_call(call: PersistedNativeCall) -> NativeCall {
    let decoded_arguments =
        crate::client::decode_native_call_arguments(&call.name, &call.arguments_json);
    NativeCall {
        provider_call_id: call.provider_call_id,
        name: call.name,
        arguments_json: call.arguments_json,
        ordinal: call.ordinal,
        provider_index: call.provider_index,
        extras: call.extras,
        function_extras: call.function_extras,
        decoded_arguments,
    }
}

fn restore_message(message: PersistedMessage) -> Message {
    match message {
        PersistedMessage::System { content } => Message::System(content),
        PersistedMessage::User { content } => Message::User(content),
        PersistedMessage::Assistant {
            text,
            reasoning_replay,
            calls,
        } => Message::Assistant {
            text,
            reasoning_replay: reasoning_replay.map(restore_reasoning),
            calls: calls.into_iter().map(restore_call).collect(),
        },
        PersistedMessage::ToolResults { results } => Message::ToolResults(
            results
                .into_iter()
                .map(|result| ToolResult {
                    provider_call_id: result.provider_call_id,
                    invocation_id: result.invocation_id,
                    status: result.status,
                    error: result.error,
                    bounded_text: result.bounded_text,
                    artifact: result.artifact,
                })
                .collect(),
        ),
    }
}

fn acquire_session_lock(session_dir: &Path, session_id: &str) -> Result<std::fs::File, String> {
    let lock_path = session_dir.join("session.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    let lock_file = crate::temp::private_file_mode(&mut options)
        .open(&lock_path)
        .map_err(|error| {
            format!(
                "could not open session lock for {} in {}: {error}",
                session_id,
                session_dir.display()
            )
        })?;
    match lock_file.try_lock() {
        Ok(()) => Ok(lock_file),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "session {session_id} is already open in another session (locked in {})",
            session_dir.display()
        )),
        Err(std::fs::TryLockError::Error(error)) => {
            Err(format!("could not lock session {session_id}: {error}"))
        }
    }
}

/// Probe a session directory's lock without keeping it held. Used by
/// deletion to refuse a session some live Session has open.
pub fn probe_session_lock(session_dir: &Path, session_id: &str) -> Result<(), String> {
    let _lock = acquire_session_lock(session_dir, session_id)?;
    Ok(())
}

impl Session {
    /// Resume a saved session from its directory. Reads and validates
    /// `state.json`, acquires the session's OS file lock, restores the
    /// canonical history, trackers and display fields, pins the directory,
    /// and enables state persistence. The current configuration is not
    /// restored; the host supplies it with [`Session::set_config`].
    pub fn resume(session_dir: &Path) -> Result<Session, String> {
        let dir = session_dir.to_path_buf();
        let state_path = dir.join("state.json");
        if !state_path.is_file() {
            return Err(format!(
                "could not resume session from {}: state.json is missing",
                dir.display()
            ));
        }
        let initial = read_state(&state_path)
            .map_err(|error| format!("could not resume session from {}: {error}", dir.display()))?;
        validate_state(&initial)
            .map_err(|error| format!("could not resume session from {}: {error}", dir.display()))?;

        let lock_file = acquire_session_lock(&dir, &initial.session_id)?;

        let state = read_state(&state_path)
            .map_err(|error| format!("could not resume session from {}: {error}", dir.display()))?;
        validate_state(&state)
            .map_err(|error| format!("could not resume session from {}: {error}", dir.display()))?;
        let created = parse_rfc3339_utc(&state.created)
            .map_err(|error| format!("could not resume session from {}: {error}", dir.display()))?;
        let last_active = parse_rfc3339_utc(&state.last_active)
            .map_err(|error| format!("could not resume session from {}: {error}", dir.display()))?;
        let history = state.history.into_iter().map(restore_message).collect();
        let segments = super::segments::Tracker::from_persisted(state.segment_tracker);
        let tool_trims = super::tool_trims::Tracker::from_persisted(state.trim_tracker);

        let mut session = Session::with_id(state.session_id);
        session.started_at = created;
        session.last_active = last_active;
        session.title = state.title;
        session.turn_seq = state.turns;
        session.history = history;
        session.segments = segments;
        session.tool_trims = tool_trims;
        session.last_turn_summary = state.last_turn_summary;
        // The accumulated active duration survives the closed window; the
        // resumed session itself starts idle, so the resumed gap is never
        // counted.
        session
            .active
            .restore(Duration::from_millis(state.active_ms));
        session.session_round = state.session_rounds.max(read_session_round(&dir).unwrap_or(0));
        session.last_answer = state.last_answer;
        session.last_turn_provider = state.last_provider;
        session.last_turn_model = state.last_model;
        session.last_turn_profile = state.last_profile;
        session.shell_env_allow = state.shell_env_allow;
        session.job = state.job;
        session.pinned_session_dir = Some(dir);
        session.state_persistence = true;
        session._session_lock = Some(lock_file);
        Ok(session)
    }

    /// Enable full session-state persistence for this recorded embedded
    /// session. Hosts that do not record (editor, daemon, unrecorded asks)
    /// never call this.
    pub fn enable_state_persistence(&mut self) {
        self.state_persistence = true;
    }

    pub fn state_persistence_enabled(&self) -> bool {
        self.state_persistence
    }

    pub(crate) fn build_persisted_state(
        &self,
        session_dir: &Path,
        now: SystemTime,
    ) -> PersistedState {
        let segment_snapshot = self.segments.persisted_snapshot();
        let rounds = segment_snapshot.next_round.saturating_sub(1);
        let history = self
            .history
            .iter()
            .map(|message| persist_message(message, session_dir))
            .collect();
        PersistedState {
            schema_version: STATE_SCHEMA_VERSION,
            session_id: self.id.clone(),
            title: self.title.clone(),
            created: crate::ailog::rfc3339_utc(self.started_at),
            last_active: crate::ailog::rfc3339_utc(now),
            turns: self.turn_seq,
            rounds,
            active_ms: self.active_ms(),
            session_rounds: self.session_round,
            history,
            segment_tracker: segment_snapshot,
            trim_tracker: self.tool_trims.persisted_snapshot(),
            last_turn_summary: self.last_turn_summary.clone(),
            last_answer: self.last_answer.clone(),
            last_provider: self.last_turn_provider.clone(),
            last_model: self.last_turn_model.clone(),
            last_profile: self.last_turn_profile.clone(),
            shell_env_allow: self.shell_env_allow.clone(),
            job: self.job.clone(),
        }
    }

    /// Set the job provenance fields persisted into state.json and meta.json.
    pub fn set_job_metadata(&mut self, job: PersistedJobMeta) {
        self.job = job;
    }

    /// Update the job run state and recording completeness fields.
    pub fn set_job_run_state(
        &mut self,
        run_state: &str,
        incomplete: bool,
        recording_error: Option<String>,
    ) {
        self.job.run_state = Some(run_state.to_string());
        self.job.incomplete = incomplete;
        self.job.recording_error = recording_error;
    }

    /// Persist only the session-wide round counter, at the increment that
    /// moves it. The full state is a turn-end/idle save (mid-turn state is
    /// not consistent mid-send), so an interrupted or killed session recovers
    /// its cadence from this small sidecar instead of repeating rounds and
    /// replaying due snapshots on resume.
    pub(crate) fn persist_session_round(&self) {
        if !self.state_persistence {
            return;
        }
        let Ok(dir) = self.session_base_dir() else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec(&PersistedRoundCounter {
            session_rounds: self.session_round,
        }) else {
            return;
        };
        let _ = atomic_write_json(&dir.join(ROUND_COUNTER_FILE), &bytes);
    }

    fn save_state_at(&mut self, now: SystemTime) -> Result<PersistedState, String> {
        let dir = self.session_base_dir()?;
        self.last_active = now;
        let state = self.build_persisted_state(&dir, now);
        let secrets = self.secrets.snapshot();
        let bytes = serialize_scrubbed(&state, &secrets)
            .map_err(|error| format!("could not serialize state: {error}"))?;
        atomic_write_json(&dir.join("state.json"), &bytes)
            .map_err(|error| format!("could not write state.json in {}: {error}", dir.display()))?;
        let meta = state.meta();
        let meta_bytes = serialize_scrubbed(&meta, &secrets)
            .map_err(|error| format!("could not serialize session metadata: {error}"))?;
        atomic_write_json(&dir.join("meta.json"), &meta_bytes)
            .map_err(|error| format!("could not write meta.json in {}: {error}", dir.display()))?;
        Ok(state)
    }

    /// Persist `state.json` and `meta.json`. On failure, warns on stderr and
    /// returns the error; callers never fail a turn for it.
    pub fn save_state(&mut self) -> Result<(), String> {
        match self.save_state_at(SystemTime::now()) {
            Ok(_) => Ok(()),
            Err(error) => {
                eprintln!("gev: session state: {error}");
                Err(error)
            }
        }
    }

    pub(crate) fn save_state_best_effort(&mut self) {
        let _ = self.save_state();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ailog::AiLogger;
    use crate::client::{AiConfig, ContextManagement, SegmentRetention, ShellToolArguments};
    use crate::exec::ArtifactStatus;
    use crate::client::CallArgumentError;
    use crate::session::segments::{ClosedSegment, SegmentClose, SegmentPolicy};
    use crate::session::tool_trims::State as TrimState;
    use crate::session::Outcome;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    fn sample_config(tmp: &crate::temp::TestDir) -> AiConfig {
        let mut cfg = AiConfig::default();
        cfg.base_url = "http://127.0.0.1:1/v1".into();
        cfg.model = "stub/model".into();
        cfg.provider_name = "Stub".into();
        cfg.api_key_env.clear();
        cfg.segment_retention = SegmentRetention::Keep;
        let path = tmp.join("ai.toml");
        std::fs::write(&path, "base_url = \"http://127.0.0.1:1/v1\"\nmodel = \"stub/model\"\napi_key_env = \"\"\n").unwrap();
        cfg
    }

    fn build_full_session(tmp: &crate::temp::TestDir) -> (Session, PathBuf, PathBuf) {
        let logger = AiLogger::create(&tmp.join("logs")).unwrap();
        let cfg = sample_config(tmp);
        let mut session = Session::new();
        session.set_config(cfg);
        session.attach_logger(logger.clone()).unwrap();
        session.enable_state_persistence();
        session.title = Some("Persistent state fixture".into());
        session.turn_seq = 7;
        // Accumulated active time from earlier turns; the resume restores the
        // duration itself, never a clock reference.
        session.active.restore(Duration::from_millis(4_200));
        session.last_turn_provider = Some("Stub".into());
        session.last_turn_model = Some("stub/model".into());
        session.last_answer = Some("The final answer.".into());
        let mut usage = crate::usage::UsageSums::default();
        usage.input = Some(120);
        usage.output = Some(34);
        usage.cache_read = Some(5);
        usage.reasoning = Some(7);
        usage.cost = Some(0.25);
        session.last_turn_summary = Some(TurnSummary {
            usage,
            requests: 3,
            tool_calls: 2,
            tool_failures: 1,
            peak_prompt_tokens: 90,
            trim_count: 1,
            trim_segments: 1,
            trim_bytes: 42,
            duration_ms: 987,
            session_active_ms: 5_400,
            context_note: None,
        });

        // Artifact file outside the session directory.
        let artifact_source = tmp.join("source-output.txt");
        std::fs::write(&artifact_source, b"line one\nline two\nline three\n").unwrap();
        let artifact = ArtifactReference {
            path: artifact_source.clone(),
            status: ArtifactStatus::Available,
            persisted_bytes: 28,
            persisted_lines: 3,
            available_start_line: 1,
            available_end_line: 3,
            last_line_partial: false,
            omitted_start_line: None,
            omitted_end_line: None,
            omitted_bytes: 0,
            omitted_lines: 0,
            total_bytes: 28,
            total_lines: 3,
        };
        let artifact_notice = artifact.inline_notice();
        let bounded = format!("prefix\n{artifact_notice}\n");

        let mut extras = Map::new();
        extras.insert("extra_call_key".into(), Value::String("call value".into()));
        let mut function_extras = Map::new();
        function_extras.insert("extra_fn_key".into(), Value::Number(9.into()));
        let calls = vec![NativeCall {
            provider_call_id: "call_artifact".into(),
            name: "shell".into(),
            arguments_json: r#"{"command":"seq 1 3"}"#.into(),
            ordinal: 0,
            provider_index: 1,
            extras,
            function_extras,
            decoded_arguments: Ok(crate::client::NativeArguments::Shell(ShellToolArguments {
                command: "seq 1 3".into(),
                cwd: None,
                timeout_s: None,
            })),
        }];
        let mut reasoning_details = Vec::new();
        reasoning_details.push(Value::String("reasoning detail".into()));
        let mut replay_extras = Map::new();
        replay_extras.insert("provider_extra".into(), Value::Bool(true));
        let replay = ReasoningReplay {
            reasoning_content: Some("reasoning content".into()),
            reasoning: Some("reasoning".into()),
            reasoning_details: Some(reasoning_details),
            extras: replay_extras,
        };
        session.history = vec![
            Message::System("system fixture".into()),
            Message::User("first question".into()),
            Message::Assistant {
                text: Some("first answer".into()),
                reasoning_replay: Some(replay),
                calls: calls.clone(),
            },
            Message::ToolResults(vec![ToolResult {
                provider_call_id: "call_artifact".into(),
                invocation_id: InvocationId(3),
                status: ToolStatus::Succeeded,
                error: None,
                bounded_text: bounded.clone(),
                artifact: Some(artifact.clone()),
            }]),
            Message::Assistant {
                text: Some("second answer".into()),
                reasoning_replay: None,
                calls: Vec::new(),
            },
        ];

        // Segment tracker: two closed segments, one collapsed, one warned
        // file-less, a pending arm and usage anchor, strip boundary, commands
        // and file batches.
        let mut policy = SegmentPolicy::default();
        policy.management = ContextManagement::Checkpoint;
        policy.interval_rounds = 2;
        session.segments.set_policy(policy);
        assert_eq!(session.segments.begin_dispatch(), 1);
        assert!(session
            .segments
            .on_response("first plain answer", Some(70), Some(1000))
            .is_none());
        assert_eq!(session.segments.begin_dispatch(), 2);
        let first_close = session
            .segments
            .on_response("answer\ncheckpoint\nFirst segment summary.", Some(10), Some(1000))
            .unwrap();
        let content = session.segments.begin_close(first_close, Some(2), 4);
        let index = super::super::segments::index_entry(
            Path::new("/sessions/x/segments/1200_first.md"),
            &content,
        );
        session.segments.record_closed(ClosedSegment {
            segment_number: content.segment_number,
            first_round: content.first_round,
            last_round: content.last_round,
            text: content.text,
            file: Some(PathBuf::from("/sessions/x/segments/1200_first.md")),
            error: None,
            bytes: 120,
            boundary_index: Some(2),
            history_start: 0,
            history_end: 2,
            index_entry: Some(index),
        });
        session.segments.apply_projection(&[1], &[]);
        // Second segment closes mechanically after the re-ask.
        assert_eq!(session.segments.begin_dispatch(), 3);
        assert!(session
            .segments
            .on_response("third plain answer", Some(20), Some(1000))
            .is_none());
        assert_eq!(session.segments.begin_dispatch(), 4);
        assert!(session
            .segments
            .on_response("fourth plain answer", Some(20), Some(1000))
            .is_none());
        assert_eq!(session.segments.begin_dispatch(), 5);
        let second_close = session
            .segments
            .on_response("fifth plain answer", Some(20), Some(1000))
            .unwrap();
        let content2 = session.segments.begin_close(second_close, None, 5);
        session.segments.record_closed(ClosedSegment {
            segment_number: content2.segment_number,
            first_round: content2.first_round,
            last_round: content2.last_round,
            text: content2.text,
            file: None,
            error: Some("write failed".into()),
            bytes: 0,
            boundary_index: None,
            history_start: 2,
            history_end: 5,
            index_entry: None,
        });
        session.segments.apply_projection(&[], &[2]);
        session.segments.observe_usage(Some(88), Some(400));
        session.segments.record_command("git status".into());
        session.segments.record_file_changes(crate::session::FileChangeSource::ObservedWorktree, vec![crate::session::FileChange {
            path: "src/lib.rs".into(),
            classification: crate::session::FileChangeClassification::Modified,
            added_lines: 4,
            removed_lines: 2,
            binary: false,
        }]);
        let observed = session.segments.persisted_snapshot().file_batches[0].clone();
        session.segments.record_file_changes(crate::session::FileChangeSource::DirectEdit, observed);
        // Leave a pending arm for the next request.
        assert_eq!(session.segments.begin_dispatch(), 6);
        assert_eq!(session.segments.begin_dispatch(), 7);

        // Trim tracker: all states plus consumed spans.
        let trimmed_saved = logger.session_dir().join("trimmed-results/call_trim.txt");
        session.tool_trims.set_state("call_pending", TrimState::Pending);
        session.tool_trims.set_state(
            "call_trimmed",
            TrimState::Trimmed {
                summary: "Trimmed summary.".into(),
                keep: vec![(1, 2), (4, 5)],
                saved: trimmed_saved,
            },
        );
        session.tool_trims.set_state("call_kept", TrimState::KeptAll);
        session.tool_trims.set_state("call_declined", TrimState::Declined);
        session.tool_trims.record_consumed(2, vec![3..9, 12..18]);

        (session, logger.session_dir().to_path_buf(), artifact_source)
    }

    #[test]
    fn state_round_trips_every_persisted_field_and_meta_matches() {
        let tmp = crate::temp::TestDir::new("state-round-trip");
        let (mut session, session_dir, artifact_source) = build_full_session(&tmp);
        let now = SystemTime::now() + Duration::from_millis(123);
        let expected = session.save_state_at(now).unwrap();
        let state_path = session_dir.join("state.json");
        let meta_path = session_dir.join("meta.json");
        assert!(state_path.is_file());
        assert!(meta_path.is_file());

        let bytes = std::fs::read(&state_path).unwrap();
        let loaded = PersistedState::from_json(&bytes).unwrap();
        assert_eq!(loaded, expected);
        assert_eq!(loaded.schema_version, STATE_SCHEMA_VERSION);
        assert_eq!(loaded.session_id, session.id());
        assert_eq!(loaded.title.as_deref(), session.title());
        assert_eq!(loaded.turns, 7);
        assert_eq!(loaded.rounds, 7);
        assert_eq!(loaded.active_ms, 4_200);
        assert_eq!(loaded.last_answer.as_deref(), Some("The final answer."));
        assert_eq!(loaded.last_provider.as_deref(), Some("Stub"));
        assert_eq!(loaded.last_model.as_deref(), Some("stub/model"));
        assert_eq!(loaded.history.len(), 5);
        match &loaded.history[2] {
            PersistedMessage::Assistant {
                text,
                reasoning_replay,
                calls,
            } => {
                assert_eq!(text.as_deref(), Some("first answer"));
                let replay = reasoning_replay.as_ref().unwrap();
                assert_eq!(replay.reasoning_content.as_deref(), Some("reasoning content"));
                assert_eq!(replay.reasoning.as_deref(), Some("reasoning"));
                assert_eq!(replay.extras["provider_extra"], Value::Bool(true));
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].provider_call_id, "call_artifact");
                assert_eq!(calls[0].extras["extra_call_key"], "call value");
                assert_eq!(calls[0].function_extras["extra_fn_key"], 9);
            }
            other => panic!("unexpected message: {other:?}"),
        }
        match &loaded.history[3] {
            PersistedMessage::ToolResults { results } => {
                assert_eq!(results.len(), 1);
                assert_eq!(results[0].invocation_id, InvocationId(3));
                assert_eq!(results[0].status, ToolStatus::Succeeded);
                let artifact = results[0].artifact.as_ref().unwrap();
                assert_eq!(artifact.status, ArtifactStatus::Available);
                assert_eq!(artifact.omitted_lines, 0);
            }
            other => panic!("unexpected message: {other:?}"),
        }
        assert_eq!(loaded.segment_tracker.closed.len(), 2);
        assert_eq!(loaded.segment_tracker.closed[0].segment_number, 1);
        assert_eq!(loaded.segment_tracker.closed[0].history_start, 0);
        assert_eq!(loaded.segment_tracker.closed[0].history_end, 2);
        assert!(loaded.segment_tracker.closed[0].index_entry.is_some());
        assert_eq!(loaded.segment_tracker.closed[1].segment_number, 2);
        assert_eq!(loaded.segment_tracker.closed[1].error.as_deref(), Some("write failed"));
        assert_eq!(loaded.segment_tracker.collapsed, vec![1]);
        assert_eq!(loaded.segment_tracker.warned_fileless, vec![2]);
        assert_eq!(loaded.segment_tracker.next_round, 8);
        assert_eq!(loaded.segment_tracker.segment_start_round, 6);
        assert!(!loaded.segment_tracker.activation_pending);
        assert_eq!(loaded.segment_tracker.arm, Some(PersistedArmPhase::First));
        assert_eq!(loaded.segment_tracker.strip_boundaries, vec![2]);
        assert_eq!(
            loaded.segment_tracker.usage_anchor,
            Some(PersistedUsageAnchor {
                prompt_tokens: 88,
                request_bytes: 400
            })
        );
        assert_eq!(loaded.segment_tracker.commands, vec!["git status"]);
        assert_eq!(loaded.segment_tracker.file_batches.len(), 1);
        assert_eq!(loaded.segment_tracker.direct_file_batches, loaded.segment_tracker.file_batches);
        let mut legacy = serde_json::to_value(&loaded.segment_tracker).unwrap();
        legacy.as_object_mut().unwrap().remove("direct_file_batches");
        let legacy: PersistedSegmentTracker = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.file_batches, loaded.segment_tracker.file_batches);
        assert!(legacy.direct_file_batches.is_empty());
        assert_eq!(loaded.trim_tracker.states.len(), 4);
        assert_eq!(loaded.trim_tracker.states["call_pending"], PersistedTrimState::Pending);
        assert!(matches!(
            loaded.trim_tracker.states["call_trimmed"],
            PersistedTrimState::Trimmed { .. }
        ));
        assert_eq!(loaded.trim_tracker.states["call_kept"], PersistedTrimState::KeptAll);
        assert_eq!(loaded.trim_tracker.states["call_declined"], PersistedTrimState::Declined);
        assert_eq!(
            loaded.trim_tracker.consumed.get(&2).unwrap(),
            &vec![
                PersistedSpan { start: 3, end: 9 },
                PersistedSpan { start: 12, end: 18 }
            ]
        );
        assert_eq!(loaded.last_turn_summary, session.last_turn_summary);

        // Artifact copy: saved state points into <session>/artifacts and the
        // copied bytes equal the source; live history is not mutated.
        let saved_artifact = loaded
            .history
            .iter()
            .find_map(|message| match message {
                PersistedMessage::ToolResults { results } => results[0].artifact.as_ref(),
                _ => None,
            })
            .unwrap();
        assert_eq!(saved_artifact.path.parent().unwrap(), session_dir.join("artifacts"));
        assert_eq!(std::fs::read(&saved_artifact.path).unwrap(), std::fs::read(&artifact_source).unwrap());
        let saved_text = match &loaded.history[3] {
            PersistedMessage::ToolResults { results } => &results[0].bounded_text,
            _ => unreachable!(),
        };
        assert!(saved_text.contains(&saved_artifact.path.to_string_lossy().to_string()));
        assert!(!saved_text.contains(&artifact_source.to_string_lossy().to_string()));
        match &session.history[3] {
            Message::ToolResults(results) => {
                assert_eq!(results[0].artifact.as_ref().unwrap().path, artifact_source);
                assert!(results[0].bounded_text.contains(&artifact_source.to_string_lossy().to_string()));
            }
            _ => unreachable!(),
        }

        // Meta sidecar contains only the summary fields.
        let meta_bytes = std::fs::read(&meta_path).unwrap();
        let meta = PersistedMeta::from_json(&meta_bytes).unwrap();
        assert_eq!(meta, expected.meta());
        assert_eq!(meta.title.as_deref(), Some("Persistent state fixture"));
        assert_eq!(meta.turns, 7);
        assert_eq!(meta.rounds, 7);
        let raw: Value = serde_json::from_slice(&meta_bytes).unwrap();
        let keys: Vec<&str> = raw.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec![
                "created",
                "last_active",
                "last_model",
                "last_provider",
                "rounds",
                "session_id",
                "title",
                "turns"
            ]
        );
    }

    #[test]
    fn artifact_already_under_session_dir_is_not_copied_again() {
        let tmp = crate::temp::TestDir::new("state-artifact-skip");
        let logger = AiLogger::create(&tmp.join("logs")).unwrap();
        let mut cfg = sample_config(&tmp);
        cfg.segment_retention = SegmentRetention::Keep;
        let mut session = Session::new();
        session.set_config(cfg);
        session.attach_logger(logger.clone()).unwrap();
        session.enable_state_persistence();
        let existing_dir = logger.session_dir().join("artifacts");
        std::fs::create_dir_all(&existing_dir).unwrap();
        let existing = existing_dir.join("existing.txt");
        std::fs::write(&existing, b"already here").unwrap();
        let artifact = ArtifactReference {
            path: existing.clone(),
            status: ArtifactStatus::Available,
            persisted_bytes: 12,
            persisted_lines: 1,
            available_start_line: 1,
            available_end_line: 1,
            last_line_partial: false,
            omitted_start_line: None,
            omitted_end_line: None,
            omitted_bytes: 0,
            omitted_lines: 0,
            total_bytes: 12,
            total_lines: 1,
        };
        let bounded = format!("[output artifact: {}; available lines: 1-1; omitted lines: none]", existing.display());
        session.history.push(Message::tool_results(vec![ToolResult {
            provider_call_id: "call_existing".into(),
            invocation_id: InvocationId(1),
            status: ToolStatus::Succeeded,
            error: None,
            bounded_text: bounded.clone(),
            artifact: Some(artifact),
        }]));
        session.save_state().unwrap();
        let state = read_state(logger.session_dir()).unwrap();
        match &state.history[0] {
            PersistedMessage::ToolResults { results } => {
                assert_eq!(results[0].artifact.as_ref().unwrap().path, existing);
                assert_eq!(results[0].bounded_text, bounded);
            }
            _ => unreachable!(),
        }
        assert_eq!(std::fs::read_dir(&existing_dir).unwrap().count(), 1);
    }

    #[test]
    fn artifact_copy_failure_keeps_original_path_and_save_succeeds() {
        let tmp = crate::temp::TestDir::new("state-artifact-failure");
        let logger = AiLogger::create(&tmp.join("logs")).unwrap();
        let cfg = sample_config(&tmp);
        let mut session = Session::new();
        session.set_config(cfg);
        session.attach_logger(logger.clone()).unwrap();
        session.enable_state_persistence();
        let missing = tmp.join("does-not-exist.txt");
        let artifact = ArtifactReference {
            path: missing.clone(),
            status: ArtifactStatus::Available,
            persisted_bytes: 1,
            persisted_lines: 1,
            available_start_line: 1,
            available_end_line: 1,
            last_line_partial: false,
            omitted_start_line: None,
            omitted_end_line: None,
            omitted_bytes: 0,
            omitted_lines: 0,
            total_bytes: 1,
            total_lines: 1,
        };
        let bounded = format!("[output artifact: {}; available lines: 1-1; omitted lines: none]", missing.display());
        session.history.push(Message::tool_results(vec![ToolResult {
            provider_call_id: "call_missing".into(),
            invocation_id: InvocationId(1),
            status: ToolStatus::Succeeded,
            error: None,
            bounded_text: bounded.clone(),
            artifact: Some(artifact),
        }]));
        session.save_state().unwrap();
        let state = read_state(logger.session_dir()).unwrap();
        match &state.history[0] {
            PersistedMessage::ToolResults { results } => {
                assert_eq!(results[0].artifact.as_ref().unwrap().path, missing);
                assert_eq!(results[0].bounded_text, bounded);
            }
            _ => unreachable!(),
        }
    }
    fn resume_error(dir: &Path) -> String {
        match Session::resume(dir) {
            Ok(_) => panic!("resume unexpectedly succeeded for {}", dir.display()),
            Err(error) => error,
        }
    }

    fn shell_call(call_id: &str, command: &str) -> NativeCall {
        let arguments_json = format!("{{\"command\":\"{command}\"}}");
        let decoded_arguments = crate::client::decode_native_call_arguments("shell", &arguments_json);
        NativeCall {
            provider_call_id: call_id.to_string(),
            name: "shell".to_string(),
            arguments_json,
            ordinal: 0,
            provider_index: 0,
            extras: Map::new(),
            function_extras: Map::new(),
            decoded_arguments,
        }
    }

    fn build_projection_fixture(tmp: &crate::temp::TestDir) -> (Session, PathBuf, AiConfig) {
        let logger = AiLogger::create(&tmp.join("logs-projection")).unwrap();
        let dir = logger.session_dir().to_path_buf();
        let mut cfg = sample_config(tmp);
        cfg.capabilities.shell = true;
        cfg.context_window = Some(1000);
        cfg.intelligent_tool_result_trim_threshold_bytes = 32;
        let mut session = Session::new();
        session.set_config(cfg.clone());
        session.attach_logger(logger.clone()).unwrap();
        session.enable_state_persistence();
        session.title = Some("Projection fixture".into());
        session.turn_seq = 3;
        session.last_turn_provider = Some("Stub".into());
        session.last_turn_model = Some("stub/model".into());
        session.last_turn_profile = Some("quiet".into());
        session.last_answer = Some("third answer".into());
        let mut usage = crate::usage::UsageSums::default();
        usage.input = Some(42);
        usage.output = Some(7);
        session.last_turn_summary = Some(TurnSummary {
            usage,
            requests: 2,
            tool_calls: 1,
            tool_failures: 0,
            peak_prompt_tokens: 42,
            trim_count: 1,
            trim_segments: 1,
            trim_bytes: 9,
            duration_ms: 55,
            session_active_ms: 5_400,
            context_note: None,
        });

        // Segment 1: closed at round 2 with a checkpoint, collapsed, and a
        // pending First arm after reaching the cadence boundary again.
        let mut policy = SegmentPolicy::default();
        policy.management = ContextManagement::Checkpoint;
        policy.interval_rounds = 5;
        session.segments.set_policy(policy);
        assert_eq!(session.segments.begin_dispatch(), 1);
        assert!(session
            .segments
            .on_response("plain", Some(70), Some(1000))
            .is_none());
        assert_eq!(session.segments.begin_dispatch(), 2);
        let close = session
            .segments
            .on_response(
                "boundary\ncheckpoint\nFirst segment summary.",
                Some(10),
                Some(1000),
            )
            .unwrap();
        let content = session.segments.begin_close(close, Some(3), 4);
        let segment_file = dir.join("segments").join("0000_first.md");
        std::fs::create_dir_all(segment_file.parent().unwrap()).unwrap();
        std::fs::write(&segment_file, b"segment file").unwrap();
        let index = super::super::segments::index_entry(&segment_file, &content);
        session.segments.record_closed(ClosedSegment {
            segment_number: content.segment_number,
            first_round: content.first_round,
            last_round: content.last_round,
            text: content.text,
            file: Some(segment_file),
            error: None,
            bytes: 12,
            boundary_index: Some(3),
            history_start: 0,
            history_end: 4,
            index_entry: Some(index),
        });
        session.segments.apply_projection(&[1], &[]);
        for _ in 0..5 {
            let round = session.segments.begin_dispatch();
            assert!(round >= 3);
            session.segments.fail_dispatch();
        }

        let saved_trim = dir.join("trimmed-results").join("call_trimmed.txt");
        std::fs::create_dir_all(saved_trim.parent().unwrap()).unwrap();
        std::fs::write(&saved_trim, b"full trimmed output").unwrap();
        let long_trimmed = (1..=12)
            .map(|line| format!("trimmed line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let long_pending = (1..=12)
            .map(|line| format!("pending line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let pinned_text = (1..=6)
            .map(|line| format!("pinned line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let marker = "CONSUMED_BLOCK_MARKER";
        let consumed_text = format!("Before marker.\n{marker}\nAfter marker.");
        let consumed_start = consumed_text.find(marker).unwrap();
        let consumed_end = consumed_start + marker.len();
        session.history = vec![
            Message::User("first question".into()),
            Message::Assistant {
                text: Some("pinned call".into()),
                reasoning_replay: None,
                calls: vec![shell_call("call_pinned", "echo pinned")],
            },
            Message::ToolResults(vec![ToolResult {
                provider_call_id: "call_pinned".into(),
                invocation_id: InvocationId(1),
                status: ToolStatus::Succeeded,
                error: None,
                bounded_text: pinned_text,
                artifact: None,
            }]),
            Message::Assistant {
                text: Some("first final answer".into()),
                reasoning_replay: None,
                calls: Vec::new(),
            },
            Message::User("second question".into()),
            Message::Assistant {
                text: Some("trimmed call".into()),
                reasoning_replay: None,
                calls: vec![shell_call("call_trimmed", "echo trimmed")],
            },
            Message::ToolResults(vec![ToolResult {
                provider_call_id: "call_trimmed".into(),
                invocation_id: InvocationId(2),
                status: ToolStatus::Succeeded,
                error: None,
                bounded_text: long_trimmed,
                artifact: None,
            }]),
            Message::Assistant {
                text: Some(consumed_text),
                reasoning_replay: None,
                calls: Vec::new(),
            },
            Message::User("third question".into()),
            Message::Assistant {
                text: Some("pending call".into()),
                reasoning_replay: None,
                calls: vec![shell_call("call_pending", "echo pending")],
            },
            Message::ToolResults(vec![ToolResult {
                provider_call_id: "call_pending".into(),
                invocation_id: InvocationId(3),
                status: ToolStatus::Succeeded,
                error: None,
                bounded_text: long_pending,
                artifact: None,
            }]),
        ];
        session.tool_trims.set_state(
            "call_trimmed",
            TrimState::Trimmed {
                summary: "Trimmed summary.".into(),
                keep: vec![(1, 2)],
                saved: saved_trim,
            },
        );
        session.tool_trims.set_state("call_pending", TrimState::Pending);
        session.tool_trims
            .record_consumed(7, vec![consumed_start..consumed_end]);
        (session, dir, cfg)
    }

    #[test]
    fn resume_restores_trackers_and_projection_byte_identically() {
        let tmp = crate::temp::TestDir::new("state-resume-projection");
        let (mut session, dir, cfg) = build_projection_fixture(&tmp);
        let outbound_before = session
            .build_outbound(
                &cfg,
                session.tools_available(&cfg),
                [],
                super::super::native::ProjectionMode::Normal,
            )
            .unwrap();
        session.save_state_at(SystemTime::now()).unwrap();
        drop(session);
        let saved = read_state(&dir).unwrap();

        let mut resumed = Session::resume(&dir).unwrap();
        assert!(resumed.config().is_none());
        assert!(resumed.logger().is_none());
        assert!(resumed.state_persistence_enabled());
        assert_eq!(resumed.id(), saved.session_id);
        assert_eq!(resumed.title(), saved.title.as_deref());
        assert_eq!(resumed.turn_seq(), saved.turns);
        assert_eq!(resumed.last_answer, saved.last_answer);
        assert_eq!(resumed.last_turn_summary, saved.last_turn_summary);
        assert_eq!(resumed.last_turn_provider, saved.last_provider);
        // Active time resumes from the persisted duration and does not count
        // the closed-to-resumed gap: a resumed session starts idle.
        assert_eq!(resumed.active_ms(), saved.active_ms);
        let restored = resumed.active_ms();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(resumed.active_ms(), restored);
        assert_eq!(resumed.last_turn_model, saved.last_model);
        assert_eq!(resumed.last_profile(), Some("quiet"));
        assert_eq!(crate::ailog::rfc3339_utc(resumed.started_at), saved.created);
        assert_eq!(crate::ailog::rfc3339_utc(resumed.last_active), saved.last_active);
        assert_eq!(resumed.segments.persisted_snapshot(), saved.segment_tracker);
        assert_eq!(resumed.tool_trims.persisted_snapshot(), saved.trim_tracker);
        assert!(resumed.tool_trims.take_presented().is_none());

        resumed.set_config(cfg.clone());
        let outbound_after = resumed
            .build_outbound(
                &cfg,
                resumed.tools_available(&cfg),
                [],
                super::super::native::ProjectionMode::Normal,
            )
            .unwrap();
        assert_eq!(outbound_after.body, outbound_before.body);
        assert_eq!(outbound_after.typed, outbound_before.typed);
        assert_eq!(outbound_after.trim.notice(), outbound_before.trim.notice());
        assert_eq!(outbound_after.collapses, outbound_before.collapses);
        assert_eq!(
            outbound_after.fileless_warnings,
            outbound_before.fileless_warnings
        );
        let joined = outbound_before.typed["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|message| message["content"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("First segment summary."));
        assert!(joined.contains("pinned line 1"));
        assert!(joined.contains("Trimmed summary."));
        assert!(joined.contains(&dir.join("trimmed-results").join("call_trimmed.txt").display().to_string()));
        assert!(joined.contains("[tool result: call_pending]\n"));
        assert!(joined.contains(super::super::segments::SOLICITATION_NOTE));
        assert!(joined.contains("trim_1 ("));
        assert!(joined.contains("<tool_result_sum call=\"trim_1\">...</tool_result_sum>"));
        assert!(!joined.contains("CONSUMED_BLOCK_MARKER"));
    }

    #[test]
    fn resumed_session_keeps_its_starting_shell_env_allowlist() {
        let tmp = crate::temp::TestDir::new("state-shell-env-rules");
        let logger = AiLogger::create(&tmp.join("logs-rules")).unwrap();
        let mut started = sample_config(&tmp);
        started.shell_env_allow = vec!["GITHUB_TOKEN".to_string()];
        let mut session = Session::new();
        session.set_config(started);
        session.attach_logger(logger).unwrap();
        session.enable_state_persistence();
        session.save_state().unwrap();
        drop(session);

        let dir = tmp.join("logs-rules");
        let session_dir = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| path.join("state.json").is_file())
            .expect("recorded session directory");
        let saved = read_state(&session_dir).unwrap();
        assert_eq!(
            saved.shell_env_allow,
            Some(vec!["GITHUB_TOKEN".to_string()])
        );

        let mut resumed = Session::resume(&session_dir).unwrap();
        assert_eq!(
            resumed.shell_env_allow(),
            Some(&["GITHUB_TOKEN".to_string()][..])
        );
        let mut changed = sample_config(&tmp);
        changed.shell_env_allow = vec!["OTHER_TOKEN".to_string()];
        resumed.set_config(changed);
        assert_eq!(
            resumed.shell_env_allow(),
            Some(&["GITHUB_TOKEN".to_string()][..]),
            "later profile edits do not replace the started rules"
        );
    }

    #[test]
    fn resume_re_derives_shell_and_schedule_arguments_and_keeps_error_variants() {
        let tmp = crate::temp::TestDir::new("state-resume-decode");
        let logger = AiLogger::create(&tmp.join("logs-decode")).unwrap();
        let cfg = sample_config(&tmp);
        let mut session = Session::new();
        session.set_config(cfg);
        session.attach_logger(logger.clone()).unwrap();
        session.enable_state_persistence();
        let valid_json = r#"{"command":"echo hi","cwd":"work","timeout_s":5}"#;
        let invalid_json = r#"{"command":"echo","extra":true}"#;
        let schedule_json = r#"{"delay":10,"action":"tada"}"#;
        let replay = ReasoningReplay {
            reasoning_content: Some("reasoning content".into()),
            reasoning: Some("reasoning".into()),
            reasoning_details: Some(vec![Value::String("detail".into())]),
            extras: {
                let mut extras = Map::new();
                extras.insert("k".into(), Value::Bool(true));
                extras
            },
        };
        let calls = vec![
            NativeCall {
                provider_call_id: "valid".into(),
                name: "shell".into(),
                arguments_json: valid_json.into(),
                ordinal: 0,
                provider_index: 0,
                extras: Map::new(),
                function_extras: Map::new(),
                decoded_arguments: Ok(crate::client::NativeArguments::Shell(ShellToolArguments {
                    command: "echo hi".into(),
                    cwd: Some("work".into()),
                    timeout_s: Some(5),
                })),
            },
            NativeCall {
                provider_call_id: "invalid".into(),
                name: "shell".into(),
                arguments_json: invalid_json.into(),
                ordinal: 1,
                provider_index: 1,
                extras: Map::new(),
                function_extras: Map::new(),
                decoded_arguments: Err(CallArgumentError::InvalidArguments("fixture".into())),
            },
            NativeCall {
                provider_call_id: "unknown".into(),
                name: "other".into(),
                arguments_json: "{}".into(),
                ordinal: 2,
                provider_index: 2,
                extras: Map::new(),
                function_extras: Map::new(),
                decoded_arguments: Err(CallArgumentError::UnknownTool("other".into())),
            },
            NativeCall {
                provider_call_id: "scheduled".into(),
                name: "schedule".into(),
                arguments_json: schedule_json.into(),
                ordinal: 3,
                provider_index: 3,
                extras: Map::new(),
                function_extras: Map::new(),
                decoded_arguments: crate::client::decode_native_call_arguments(
                    "schedule",
                    schedule_json,
                ),
            },
        ];
        session.history = vec![Message::Assistant {
            text: Some("calls".into()),
            reasoning_replay: Some(replay),
            calls,
        }];
        session.save_state().unwrap();
        let dir = logger.session_dir().to_path_buf();
        drop(session);
        let resumed = Session::resume(&dir).unwrap();
        match &resumed.history[0] {
            Message::Assistant {
                reasoning_replay,
                calls,
                ..
            } => {
                assert_eq!(reasoning_replay.as_ref().unwrap().reasoning_content.as_deref(), Some("reasoning content"));
                assert_eq!(reasoning_replay.as_ref().unwrap().extras["k"], Value::Bool(true));
                assert_eq!(calls.len(), 4);
                assert_eq!(
                    calls[0].decoded_arguments,
                    crate::client::decode_native_call_arguments("shell", valid_json)
                );
                assert_eq!(
                    calls[1].decoded_arguments,
                    crate::client::decode_native_call_arguments("shell", invalid_json)
                );
                assert!(matches!(
                    &calls[1].decoded_arguments,
                    Err(CallArgumentError::InvalidArguments(_))
                ));
                assert_eq!(
                    calls[2].decoded_arguments,
                    crate::client::decode_native_call_arguments("other", "{}")
                );
                assert!(matches!(
                    &calls[2].decoded_arguments,
                    Err(CallArgumentError::UnknownTool(name)) if name == "other"
                ));
                assert_eq!(calls[3].arguments_json, schedule_json);
                assert!(matches!(
                    calls[3].decoded_arguments,
                    Ok(crate::client::NativeArguments::Schedule(ref args)) if args.delay_seconds() == 10
                ));
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[test]
    fn resume_refuses_missing_corrupt_and_unsupported_state() {
        let tmp = crate::temp::TestDir::new("state-resume-refusals");
        let missing = tmp.join("missing-session");
        std::fs::create_dir_all(&missing).unwrap();
        let error = resume_error(&missing);
        assert!(error.contains("state.json") && error.contains("missing"), "{error}");
        assert!(!missing.join("session.lock").exists());

        let corrupt = tmp.join("corrupt-session");
        std::fs::create_dir_all(&corrupt).unwrap();
        std::fs::write(corrupt.join("state.json"), b"{ not valid json").unwrap();
        let error = resume_error(&corrupt);
        assert!(error.contains("invalid state JSON"), "{error}");
        assert!(!corrupt.join("session.lock").exists());

        let (mut session, dir, _) = build_full_session(&tmp);
        session.save_state().unwrap();
        drop(session);
        let bytes = std::fs::read(dir.join("state.json")).unwrap();
        let mut value: Value = serde_json::from_slice(&bytes).unwrap();
        value["schema_version"] = Value::from(2);
        let schema = tmp.join("schema-session");
        std::fs::create_dir_all(&schema).unwrap();
        std::fs::write(
            schema.join("state.json"),
            serde_json::to_vec_pretty(&value).unwrap(),
        )
        .unwrap();
        let error = resume_error(&schema);
        assert!(
            error.contains("unsupported session state schema version 2"),
            "{error}"
        );
        assert!(!schema.join("session.lock").exists());
    }

    #[test]
    fn resume_lock_refuses_second_and_releases_on_drop() {
        let tmp = crate::temp::TestDir::new("state-resume-lock");
        let (mut session, dir, _) = build_full_session(&tmp);
        session.save_state().unwrap();
        let id = session.id().to_string();
        drop(session);
        let first = Session::resume(&dir).unwrap();
        assert_eq!(first.id(), id);
        let error = resume_error(&dir);
        assert!(error.contains(&id), "lock error names session: {error}");
        assert!(error.contains("already open"), "{error}");
        drop(first);
        let second = Session::resume(&dir).unwrap();
        assert_eq!(second.id(), id);
    }

    #[test]
    fn resumed_session_pins_all_writes_to_its_directory() {
        let tmp = crate::temp::TestDir::new("state-resume-pinned");
        let logger = AiLogger::create(&tmp.join("logs-pinned")).unwrap();
        let cfg = sample_config(&tmp);
        let mut original = Session::new();
        original.set_config(cfg.clone());
        original.attach_logger(logger.clone()).unwrap();
        original.enable_state_persistence();
        original.save_state().unwrap();
        let dir = logger.session_dir().to_path_buf();
        drop(original);

        let other_log_dir = tmp.join("other-logs");
        let mut resumed = Session::resume(&dir).unwrap();
        let mut pinned_cfg = cfg.clone();
        pinned_cfg.log_dir = Some(other_log_dir.display().to_string());
        resumed.set_config(pinned_cfg);

        resumed.save_state().unwrap();
        assert!(dir.join("state.json").is_file());
        assert!(!other_log_dir.exists());

        let mut outcomes = Vec::new();
        resumed.finish_segment_close(
            SegmentClose {
                first_round: 1,
                last_round: 1,
                text: Some("Pinned segment.".into()),
            },
            None,
            &mut outcomes,
        );
        let segment_files: Vec<PathBuf> = std::fs::read_dir(dir.join("segments"))
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        assert_eq!(segment_files.len(), 1);
        assert!(!other_log_dir.exists());

        let call_id = "call_pinned_trim";
        let bounded = (1..=50)
            .map(|line| format!("pinned line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        resumed.history.push(Message::Assistant {
            text: None,
            reasoning_replay: None,
            calls: vec![shell_call(call_id, "echo long")],
        });
        resumed.history.push(Message::tool_results(vec![ToolResult {
            provider_call_id: call_id.into(),
            invocation_id: InvocationId(1),
            status: ToolStatus::Succeeded,
            error: None,
            bounded_text: bounded,
            artifact: None,
        }]));
        resumed
            .tool_trims
            .begin_dispatch(vec![call_id.to_string()], Vec::new());
        let mut trim_outcomes = Vec::new();
        let trim_response =
            format!("<tool_result_sum call=\"{call_id}\" keep=\"1-2\">Pinned trim summary.</tool_result_sum>");
        resumed.resolve_tool_result_trims(&trim_response, Some(1), &mut trim_outcomes);
        let trim_path = trim_outcomes
            .iter()
            .find_map(|outcome| match outcome {
                Outcome::ToolResultTrim { path, .. } => Some(path.clone()),
                _ => None,
            })
            .expect("trimmed result written");
        assert!(trim_path.starts_with(dir.join("trimmed-results")));
        assert!(trim_path.is_file());
        assert!(!other_log_dir.exists());

        let source = tmp.join("pinned-artifact-source.txt");
        std::fs::write(&source, b"artifact bytes").unwrap();
        let artifact = ArtifactReference {
            path: source.clone(),
            status: ArtifactStatus::Available,
            persisted_bytes: 14,
            persisted_lines: 1,
            available_start_line: 1,
            available_end_line: 1,
            last_line_partial: false,
            omitted_start_line: None,
            omitted_end_line: None,
            omitted_bytes: 0,
            omitted_lines: 0,
            total_bytes: 14,
            total_lines: 1,
        };
        resumed.history.push(Message::tool_results(vec![ToolResult {
            provider_call_id: "call_pinned_artifact".into(),
            invocation_id: InvocationId(2),
            status: ToolStatus::Succeeded,
            error: None,
            bounded_text: format!(
                "[output artifact: {}; available lines: 1-1; omitted lines: none]",
                source.display()
            ),
            artifact: Some(artifact),
        }]));
        resumed.save_state().unwrap();
        let copied = dir.join("artifacts").join("pinned-artifact-source.txt");
        assert_eq!(std::fs::read(&copied).unwrap(), b"artifact bytes");
        let state = read_state(&dir).unwrap();
        let saved_path = state
            .history
            .iter()
            .find_map(|message| match message {
                PersistedMessage::ToolResults { results } => results
                    .iter()
                    .find(|result| result.provider_call_id == "call_pinned_artifact")
                    .and_then(|result| result.artifact.as_ref())
                    .map(|artifact| artifact.path.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(saved_path.parent().unwrap(), dir.join("artifacts"));
        assert!(!other_log_dir.exists());
    }

    #[test]
    fn job_metadata_is_flat_in_state_and_meta_and_secrets_are_scrubbed() {
        let tmp = crate::temp::TestDir::new("state-job-meta");
        let logger = AiLogger::create(&tmp.join("logs")).unwrap();
        let cfg = sample_config(&tmp);
        let mut session = Session::new();
        session.set_config(cfg);
        session.attach_logger(logger.clone()).unwrap();
        session.enable_state_persistence();
        session.add_secret(Some("sk-state-job-canary"));
        session.history.push(Message::user("question sk-state-job-canary"));
        session.last_answer = Some("answer sk-state-job-canary".into());
        session.set_job_metadata(PersistedJobMeta {
            job_id: Some("job-123".into()),
            run_number: Some(2),
            trigger: Some("every 2s · up to 3 runs".into()),
            profile: Some("default".into()),
            cwd: Some("C:\\work".into()),
            origin_session_id: Some("0123456789abcdef".into()),
            run_state: Some("running".into()),
            recording_error: None,
            incomplete: true,
        });
        session.save_state().unwrap();
        let dir = logger.session_dir();
        let state_text = std::fs::read_to_string(dir.join("state.json")).unwrap();
        let meta_text = std::fs::read_to_string(dir.join("meta.json")).unwrap();
        for text in [&state_text, &meta_text] {
            assert!(!text.contains("sk-state-job-canary"), "secret leaked: {text}");
        }
        assert!(state_text.contains("[redacted]"), "state scrub mark missing: {state_text}");
        for bytes in [state_text.as_bytes(), meta_text.as_bytes()] {
            let value: Value = serde_json::from_slice(bytes).unwrap();
            assert_eq!(value["job_id"], "job-123");
            assert_eq!(value["run_number"], 2);
            assert_eq!(value["trigger"], "every 2s · up to 3 runs");
            assert_eq!(value["profile"], "default");
            assert_eq!(value["cwd"], "C:\\work");
            assert_eq!(value["origin_session_id"], "0123456789abcdef");
            assert_eq!(value["run_state"], "running");
            assert_eq!(value["incomplete"], true);
        }
    }

    #[test]
    fn cancelled_turn_preserves_previous_display_data_in_saved_state() {
        let tmp = crate::temp::TestDir::new("state-resume-cancel-preserve");
        let logger = AiLogger::create(&tmp.join("logs-cancel")).unwrap();
        let cfg = sample_config(&tmp);
        let mut session = Session::new();
        session.set_config(cfg);
        session.attach_logger(logger.clone()).unwrap();
        session.enable_state_persistence();
        let summary = TurnSummary {
            usage: crate::usage::UsageSums::default(),
            requests: 1,
            tool_calls: 0,
            tool_failures: 0,
            peak_prompt_tokens: 10,
            trim_count: 0,
            trim_segments: 0,
            trim_bytes: 0,
            duration_ms: 123,
            session_active_ms: 123,
            context_note: None,
        };
        session.history = vec![
            Message::User("done".into()),
            Message::assistant(Some("completed answer".into()), None, Vec::new()),
        ];
        session.turn_seq = 1;
        session.last_answer = Some("completed answer".into());
        session.last_turn_summary = Some(summary.clone());
        session.last_turn_provider = Some("Stub".into());
        session.last_turn_model = Some("stub/model".into());

        session.begin_turn_summary();
        session.turn_seq = 2;
        session.active_turn = Some(2);
        session.history.push(Message::user("cancelled question"));
        let (_tx, rx) = std::sync::mpsc::channel();
        session.rx = Some(rx);
        let cancel = Arc::new(AtomicBool::new(false));
        session.cancel = Some(cancel.clone());
        let _ = session.cancel();
        assert!(cancel.load(Ordering::SeqCst));
        session.save_state().unwrap();

        let state = read_state(logger.session_dir()).unwrap();
        assert_eq!(state.last_answer.as_deref(), Some("completed answer"));
        assert_eq!(state.last_turn_summary, Some(summary));
        assert_eq!(state.turns, 2);
    }

}
