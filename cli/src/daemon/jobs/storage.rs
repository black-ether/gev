use std::collections::hash_map::Entry as MapEntry;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gev_ai::persist::{acquire_lock_guard, transact_bytes, LockGuard, PersistError, TransactOpts};
use serde::{Deserialize, Serialize};

use super::shell::{RunResult, RunState, OUTPUT_BYTES};
use super::{due_at, Action, Entry, Job, Registry, State, Transition, CAPACITY};

const SCHEMA_VERSION: u64 = 4;
const EXPIRY_MS: u64 = 3_600_000;
const SNAPSHOT: &str = "daemon-jobs.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    schema_version: u64,
    jobs: Vec<Job>,
}

pub(super) struct Storage {
    path: PathBuf,
    _owner: LockGuard,
    #[cfg(test)]
    pub(super) fault: std::sync::Mutex<Option<WriteFault>>,
}

#[cfg(test)]
#[derive(PartialEq, Eq)]
pub(super) enum WriteFault {
    BeforeReplace,
    AfterReplace,
}

impl Storage {
    pub(super) fn open(root: &Path) -> io::Result<Self> {
        let owner = root.join("daemon-jobs.owner");
        let guard = acquire_lock_guard(&owner, TransactOpts::default().deadline)
            .map_err(|error| io::Error::other(format!("{}: {error}", owner.display())))?;
        Ok(Self {
            path: root.join(SNAPSHOT),
            _owner: guard,
            #[cfg(test)]
            fault: std::sync::Mutex::default(),
        })
    }

    pub(super) fn diagnostic(&self, reason: impl std::fmt::Display) -> io::Error {
        io::Error::other(format!("{}: {reason}", self.path.display()))
    }

    pub(super) fn load(
        &self,
        clock: impl FnOnce() -> Result<(u64, Instant), super::JobError>,
    ) -> io::Result<Registry> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Registry::default()),
            Err(error) => return Err(self.diagnostic(error)),
        };
        let saved: Snapshot = serde_json::from_slice(&bytes).map_err(|e| self.diagnostic(e))?;
        if !matches!(saved.schema_version, 1 | 2 | 3 | SCHEMA_VERSION) {
            return Err(self.diagnostic(format!(
                "unsupported job schema version {}",
                saved.schema_version
            )));
        }
        if saved.jobs.len() > CAPACITY {
            return Err(self.diagnostic("job registry exceeds capacity"));
        }

        let (now, instant) = clock().map_err(|error| self.diagnostic(error.error))?;
        let mut registry = Registry::default();
        let mut running = Vec::new();
        let mut expired = Vec::new();
        let mut repaired = false;
        for job in saved.jobs {
            validate(&job, saved.schema_version)
                .map_err(|reason| self.diagnostic(format!("job {:?}: {reason}", job.id)))?;
            let mut job = job;
            let deadline = match job.state {
                State::Pending if job.repeat.is_some() && job.due_at_ms <= now => {
                    job.due_at_ms = due_at(now, job.delay_seconds)
                        .ok_or_else(|| self.diagnostic("repeat due time is out of range"))?;
                    repaired = true;
                    instant.checked_add(Duration::from_secs(job.delay_seconds))
                        .ok_or_else(|| self.diagnostic("repeat deadline is out of range"))?
                }
                State::Pending if now.saturating_sub(job.due_at_ms) >= EXPIRY_MS => {
                    expired.push(job.id.clone());
                    instant
                }
                State::Pending => instant
                    .checked_add(Duration::from_millis(job.due_at_ms.saturating_sub(now)))
                    .ok_or_else(|| {
                        self.diagnostic(format!("job {:?}: deadline is out of range", job.id))
                    })?,
                State::Running => {
                    running.push(job.id.clone());
                    instant
                }
                _ => instant,
            };
            match registry.records.entry(job.id.clone()) {
                MapEntry::Vacant(vacant) => {
                    vacant.insert(Entry { job, deadline });
                }
                MapEntry::Occupied(_) => {
                    return Err(self.diagnostic(format!("duplicate job ID {:?}", job.id)))
                }
            }
        }
        if repaired || !running.is_empty() || !expired.is_empty() {
            for id in expired {
                registry.transition(&id, Transition::Expire("expired while daemon was stopped"), now)
                    .expect("validated pending job recovery transition");
            }
            for id in running {
                let (tada, run) = {
                    let job = &registry.records[&id].job;
                    let run = job
                        .runs
                        .iter()
                        .rev()
                        .find(|run| run.state == RunState::Running)
                        .map(|run| (run.session_id.clone(), run.run_number));
                    (job.action == Action::Tada && job.repeat.is_none(), run)
                };
                if tada {
                    registry.transition(&id, Transition::Fail("interrupted; playback outcome unknown"), now)
                        .expect("validated running job recovery transition");
                } else {
                    let mut failure = RunResult::failure(
                        "interrupted", "interrupted; job outcome unknown",
                    );
                    if let Some((session_id, run_number)) = run {
                        mark_session_incomplete(
                            self.path.parent().unwrap_or_else(|| Path::new(".")),
                            &session_id,
                            "interrupted; job outcome unknown",
                        );
                        failure.session_id = Some(session_id);
                        failure.run_number = Some(run_number);
                        failure.recording_incomplete = true;
                        failure.recording_error =
                            Some("interrupted; job outcome unknown".into());
                    }
                    registry.finish_attempt(&id, failure, now, instant);
                }
            }
            self.write(&registry)
                .map_err(|error| self.diagnostic(error))?;
        }
        Ok(registry)
    }

    pub(super) fn write(&self, registry: &Registry) -> Result<(), PersistError<serde_json::Error>> {
        #[cfg(test)]
        let fault = self.fault.lock().unwrap().take();
        #[cfg(test)]
        if fault == Some(WriteFault::BeforeReplace) {
            return Err(PersistError::PreCommit(io::Error::other(
                "injected pre-commit failure",
            )));
        }
        let opts = TransactOpts::default();
        #[cfg(unix)]
        let opts = opts.with_mode(0o600);
        transact_bytes(&self.path, &opts, |_| {
            serde_json::to_vec(&Snapshot {
                schema_version: SCHEMA_VERSION,
                jobs: registry.list(),
            })
            .map(Some)
        })?;
        #[cfg(test)]
        if fault == Some(WriteFault::AfterReplace) {
            return Err(PersistError::PostCommitDurability(io::Error::other(
                "injected durability failure",
            )));
        }
        Ok(())
    }
}

/// Best-effort update of a crashed run's session sidecars so the on-disk
/// session also names the run incomplete and why.
fn mark_session_incomplete(root: &Path, session_id: &str, error: &str) {
    let configured = gev_ai::client::AiProviders::load_from(&root.join("ai.toml")).log_dir;
    let Some(sessions) = crate::recording::sessions_root_with(configured.as_deref(), &crate::env_get)
    else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&sessions) else {
        return;
    };
    let suffix = format!("-{session_id}");
    for entry in entries.flatten() {
        let dir = entry.path();
        let matches = dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(&suffix));
        if !matches {
            continue;
        }
        for name in ["state.json", "meta.json"] {
            let path = dir.join(name);
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                continue;
            };
            if value.get("session_id").and_then(|v| v.as_str()) != Some(session_id) {
                continue;
            }
            value["run_state"] = serde_json::Value::String("incomplete".into());
            value["incomplete"] = serde_json::Value::Bool(true);
            value["recording_error"] = serde_json::Value::String(error.into());
            let opts = TransactOpts::default();
            let _ = transact_bytes(&path, &opts, |_| {
                serde_json::to_vec_pretty(&value).map(Some)
            });
        }
    }
}

fn valid_report_file(file: &str) -> bool {
    file.strip_suffix(".json").is_some_and(|id| {
        id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn validate_recording_text(value: Option<&str>) -> Result<(), &'static str> {
    if let Some(value) = value {
        if value.is_empty() || value.len() > 1024 {
            return Err("invalid recording error");
        }
    }
    Ok(())
}

fn validate_usage(value: Option<&super::shell::UsageRecord>) -> Result<(), &'static str> {
    if let Some(value) = value {
        if value.cost.is_some_and(|cost| !cost.is_finite() || cost < 0.0) {
            return Err("invalid usage record");
        }
    }
    Ok(())
}

fn validate(job: &Job, version: u64) -> Result<(), &'static str> {
    if job.id.is_empty() {
        return Err("job ID is required");
    }
    if job.trigger().validate().is_err()
        || (job.repeat.is_none() && due_at(job.created_at_ms, job.delay_seconds) != Some(job.due_at_ms))
    {
        return Err("invalid delay or due time");
    }
    if version == 1 && (job.repeat.is_some() || job.action != Action::Tada || job.last_run.is_some()) {
        return Err("snapshot v1 only supports one-shot sound jobs");
    }
    if version < 4
        && (job.origin_session_id.is_some()
            || !job.runs.is_empty()
            || job.usage.is_some()
            || job.recording_incomplete
            || job.recording_error.is_some())
    {
        return Err("snapshot version does not support job sessions or usage");
    }
    match (job.action, &job.shell, &job.agent) {
        (Action::Tada, None, None) => {}
        (Action::Shell, Some(shell), None) => shell.validate()?,
        (Action::Agent, None, Some(agent)) if version >= 3 => agent.validate()?,
        _ => return Err("job action and parameters disagree"),
    }
    if job.origin_session_id.as_deref().is_some_and(|id| {
        id.is_empty() || id.len() > 128 || id.chars().any(char::is_control)
    }) {
        return Err("invalid originating session ID");
    }
    for run in &job.runs {
        if run.run_number == 0
            || run.session_id.len() != 16
            || !run.session_id.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("invalid job run identity");
        }
        if let Some(file) = run.report_file.as_deref() {
            if job.action != Action::Agent || !valid_report_file(file) {
                return Err("invalid agent report filename");
            }
        }
        if run.incomplete
            != matches!(run.state, RunState::Running | RunState::Incomplete)
        {
            return Err("invalid job run completeness");
        }
        match run.state {
            RunState::Running => {
                if run.finished_at_ms.is_some() || run.outcome.is_some() {
                    return Err("invalid running job run state");
                }
            }
            RunState::Completed | RunState::Cancelled | RunState::Failed | RunState::Incomplete => {
                if run.finished_at_ms.is_none() || run.outcome.is_none() {
                    return Err("invalid finished job run state");
                }
            }
        }
        validate_recording_text(run.recording_error.as_deref())?;
    }
    validate_usage(job.usage.as_ref())?;
    validate_recording_text(job.recording_error.as_deref())?;
    if let Some(result) = &job.last_run {
        validate_usage(result.usage.as_ref())?;
        validate_recording_text(result.recording_error.as_deref())?;
    }
    if let Some(repeat) = &job.repeat {
        if (job.state == State::Pending && (repeat.cancel_requested || repeat.exhausted()))
            || (job.state == State::Running && repeat.runs == 0)
            || repeat.max_runs.is_some_and(|limit| repeat.runs > limit)
        {
            return Err("invalid repeat state");
        }
    }
    if job.last_run.as_ref().is_some_and(|result| result.output.len() > OUTPUT_BYTES) {
        return Err("job result output exceeds its limit");
    }
    if let Some(file) = job.last_run.as_ref().and_then(|result| result.report_file.as_deref()) {
        if job.action != Action::Agent || !valid_report_file(file) {
            return Err("invalid agent report filename");
        }
    }
    let fired = job.fired_at_ms.is_some();
    let finished = job.finished_at_ms.is_some();
    let failed = job
        .error
        .as_deref()
        .is_some_and(|reason| !reason.is_empty() && reason.len() <= 256);
    let valid = match job.state {
        State::Pending => !fired && !finished,
        State::Running => fired && !finished,
        State::Done => fired && finished,
        State::Cancelled => finished && (!fired || job.repeat.as_ref().is_some_and(|repeat| repeat.cancel_requested)),
        State::Failed => finished && failed,
    };
    if !valid || (job.state != State::Failed && job.error.is_some()) {
        return Err("invalid state, timestamps or failure reason");
    }
    Ok(())
}
