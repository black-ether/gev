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
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{FileChange, Session, TurnSummary};
use crate::client::{
    InvocationId, Message, NativeCall, ReasoningReplay, ToolResult, ToolResultError, ToolStatus,
};
use crate::exec::ArtifactReference;

/// Current on-disk state schema version.
pub const STATE_SCHEMA_VERSION: u32 = 1;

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
    pub history: Vec<PersistedMessage>,
    pub segment_tracker: PersistedSegmentTracker,
    pub trim_tracker: PersistedTrimTracker,
    pub last_turn_summary: Option<TurnSummary>,
    pub last_answer: Option<String>,
    pub last_provider: Option<String>,
    pub last_model: Option<String>,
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
        }
    }
}

impl PersistedMeta {
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes).map_err(|error| format!("invalid meta JSON: {error}"))
    }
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

impl Session {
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
            history,
            segment_tracker: segment_snapshot,
            trim_tracker: self.tool_trims.persisted_snapshot(),
            last_turn_summary: self.last_turn_summary.clone(),
            last_answer: self.last_answer.clone(),
            last_provider: self.last_turn_provider.clone(),
            last_model: self.last_turn_model.clone(),
        }
    }

    fn save_state_at(&mut self, now: SystemTime) -> Result<PersistedState, String> {
        let dir = self.session_base_dir()?;
        self.last_active = now;
        let state = self.build_persisted_state(&dir, now);
        let bytes = state.to_json()?;
        atomic_write_json(&dir.join("state.json"), &bytes)
            .map_err(|error| format!("could not write state.json in {}: {error}", dir.display()))?;
        let meta = state.meta();
        let meta_bytes = serde_json::to_vec_pretty(&meta)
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
    use crate::session::segments::{ClosedSegment, SegmentPolicy};
    use crate::session::tool_trims::State as TrimState;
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
            decoded_arguments: Ok(ShellToolArguments {
                command: "seq 1 3".into(),
                cwd: None,
                timeout_s: None,
            }),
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
        session.segments.record_file_changes(vec![crate::session::FileChange {
            path: "src/lib.rs".into(),
            classification: crate::session::FileChangeClassification::Modified,
            added_lines: 4,
            removed_lines: 2,
            binary: false,
        }]);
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
}
