use std::borrow::Cow;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gev_ai::ailog::new_session_id;
use gev_ai::exec::ExecControl;
use gev_ai::persist::PersistError;
use gev_ai::schedule::{ScheduleKind as Action, ScheduleTrigger};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{Lifecycle, ShutdownClaim};

mod agent;
pub(super) mod command;
mod shell;
mod storage;
use agent::{AgentJob, AgentRun};
use shell::{run_state_for, JobRun, RunResult, RunState, ShellJob, UsageRecord};
use storage::Storage;

const CAPACITY: usize = 256;

enum Payload {
    Tada,
    Shell(ShellJob),
    Agent(AgentJob),
}

impl Payload {
    fn into_parts(self) -> (Action, Option<ShellJob>, Option<AgentJob>) {
        match self {
            Self::Tada => (Action::Tada, None, None),
            Self::Shell(shell) => (Action::Shell, Some(shell), None),
            Self::Agent(agent) => (Action::Agent, None, Some(agent)),
        }
    }
}

enum Work {
    Shell(ShellJob, ExecControl),
    Agent {
        job: AgentJob,
        bounded_runs: bool,
        run: AgentRun,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct Repeat {
    max_runs: Option<u64>,
    runs: u64,
    cancel_requested: bool,
}

impl Repeat {
    fn exhausted(&self) -> bool {
        self.max_runs.is_some_and(|limit| self.runs >= limit)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", try_from = "String")]
enum State {
    Pending,
    Running,
    Done,
    Cancelled,
    Failed,
}

impl TryFrom<String> for State {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "pending" => Ok(Self::Pending),
            "running" => Ok(Self::Running),
            "done" => Ok(Self::Done),
            "cancelled" => Ok(Self::Cancelled),
            "failed" => Ok(Self::Failed),
            _ => Err("unknown job state"),
        }
    }
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Job {
    id: String,
    delay_seconds: u64,
    action: Action,
    state: State,
    created_at_ms: u64,
    due_at_ms: u64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    fired_at_ms: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    finished_at_ms: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repeat: Option<Repeat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shell: Option<ShellJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<AgentJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_run: Option<RunResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    runs: Vec<JobRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    usage: Option<UsageRecord>,
    #[serde(default, skip_serializing_if = "is_false")]
    recording_incomplete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recording_error: Option<String>,
}

impl Job {
    fn trigger(&self) -> ScheduleTrigger {
        match &self.repeat {
            Some(repeat) => ScheduleTrigger::Every {
                interval: self.delay_seconds,
                max_runs: repeat.max_runs,
            },
            None => ScheduleTrigger::Once { delay: self.delay_seconds },
        }
    }

    fn public(mut self) -> Self {
        self.shell = None;
        self.agent = None;
        self
    }
}

enum Transition<'a> {
    Claim,
    #[cfg(test)]
    Complete,
    Cancel,
    Expire(&'static str),
    Fail(&'a str),
}

#[derive(Debug, Serialize)]
struct JobError {
    error: Cow<'static, str>,
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<State>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
}

impl JobError {
    fn new(code: &'static str, error: impl Into<Cow<'static, str>>) -> Self {
        Self {
            error: error.into(),
            code,
            state: None,
            id: None,
        }
    }

    fn invalid(error: &'static str) -> Self {
        Self::new("invalid_job", error)
    }

    fn stopping() -> Self {
        Self::new("stopping", "the AI daemon is stopping")
    }

    fn not_found() -> Self {
        Self::new("not_found", "unknown job ID")
    }
}

#[derive(Clone, Default)]
struct Registry {
    records: HashMap<String, Entry>,
    stopping: bool,
    playback_active: bool,
    shell_controls: HashMap<String, ExecControl>,
    storage_paused: bool,
}

#[derive(Clone)]
struct Entry {
    job: Job,
    deadline: Instant,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn due_at(now_ms: u64, delay_seconds: u64) -> Option<u64> {
    delay_seconds
        .checked_mul(1_000)
        .and_then(|ms| now_ms.checked_add(ms))
}

impl Registry {
    #[cfg(test)]
    fn submit(&mut self, delay_seconds: u64, action: Action, now_ms: u64) -> Result<Job, JobError> {
        assert_eq!(action, Action::Tada);
        self.submit_job(
            ScheduleTrigger::Once { delay: delay_seconds },
            Payload::Tada,
            None,
            now_ms,
        )
    }

    fn submit_job(
        &mut self,
        trigger: ScheduleTrigger,
        payload: Payload,
        origin_session_id: Option<String>,
        now_ms: u64,
    ) -> Result<Job, JobError> {
        if self.stopping {
            return Err(JobError::stopping());
        }
        trigger.validate().map_err(JobError::invalid)?;
        let delay_seconds = trigger.seconds();
        let repeat = match trigger {
            ScheduleTrigger::Once { .. } => None,
            ScheduleTrigger::Every { max_runs, .. } => Some(Repeat {
                max_runs,
                runs: 0,
                cancel_requested: false,
            }),
        };
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(delay_seconds))
            .ok_or_else(|| JobError::invalid("job deadline is out of range"))?;
        let due_at_ms = due_at(now_ms, delay_seconds)
            .ok_or_else(|| JobError::invalid("job due time is out of range"))?;
        let id = loop {
            let candidate = new_session_id();
            if !self.records.contains_key(&candidate) {
                break candidate;
            }
        };

        if self.records.len() >= CAPACITY {
            let oldest = self
                .records
                .iter()
                .filter_map(|(id, entry)| entry.job.finished_at_ms.map(|finished| (finished, id)))
                .min()
                .map(|(_, id)| id.clone())
                .ok_or_else(|| JobError::new("capacity", "the job registry is full"))?;
            self.records.remove(&oldest);
        }
        let (action, shell, agent) = payload.into_parts();
        let job = Job {
            id,
            delay_seconds,
            action,
            state: State::Pending,
            created_at_ms: now_ms,
            due_at_ms,
            fired_at_ms: None,
            finished_at_ms: None,
            error: None,
            repeat,
            shell,
            agent,
            last_run: None,
            origin_session_id,
            runs: Vec::new(),
            usage: None,
            recording_incomplete: false,
            recording_error: None,
        };
        self.records.insert(
            job.id.clone(),
            Entry {
                job: job.clone(),
                deadline,
            },
        );
        Ok(job)
    }

    fn get(&self, id: &str) -> Result<Job, JobError> {
        self.records
            .get(id)
            .map(|entry| entry.job.clone())
            .ok_or_else(JobError::not_found)
    }

    fn list(&self) -> Vec<Job> {
        let mut jobs: Vec<_> = self
            .records
            .values()
            .map(|entry| entry.job.clone())
            .collect();
        jobs.sort_unstable_by(|a, b| (a.created_at_ms, &a.id).cmp(&(b.created_at_ms, &b.id)));
        jobs
    }

    fn cancel(&mut self, id: &str) -> Result<Job, JobError> {
        if self.stopping {
            return Err(JobError::stopping());
        }
        let job = &mut self.records.get_mut(id).ok_or_else(JobError::not_found)?.job;
        match job.state {
            State::Pending => self.transition(id, Transition::Cancel, epoch_ms()?),
            State::Cancelled => Ok(job.clone()),
            State::Running if job.repeat.is_some() => {
                job.repeat.as_mut().expect("running repeat").cancel_requested = true;
                Ok(job.clone())
            }
            state => Err(JobError {
                state: Some(state),
                ..JobError::new("too_late", "too late to cancel job")
            }),
        }
    }

    fn transition(
        &mut self,
        id: &str,
        transition: Transition<'_>,
        now_ms: u64,
    ) -> Result<Job, JobError> {
        if self.stopping {
            return Err(JobError::stopping());
        }
        let job = &mut self
            .records
            .get_mut(id)
            .ok_or_else(JobError::not_found)?
            .job;
        match (job.state, transition) {
            (State::Pending, Transition::Claim) => {
                job.state = State::Running;
                job.fired_at_ms = Some(now_ms);
                if let Some(repeat) = &mut job.repeat {
                    repeat.runs = repeat.runs.saturating_add(1);
                }
                return Ok(job.clone());
            }
            (State::Pending, Transition::Cancel) => job.state = State::Cancelled,
            #[cfg(test)]
            (State::Running, Transition::Complete) => job.state = State::Done,
            (State::Pending, Transition::Expire(reason))
            | (State::Running, Transition::Fail(reason)) => {
                job.state = State::Failed;
                job.error = Some(reason.into());
            }
            _ => return Err(JobError::invalid("invalid job state transition")),
        }
        job.finished_at_ms = Some(now_ms);
        Ok(job.clone())
    }

    fn start_run(&mut self, id: &str, run_number: u64, session_id: String, started_at_ms: u64) {
        let job = &mut self.records.get_mut(id).expect("running job is retained").job;
        job.runs.push(JobRun {
            run_number,
            session_id,
            state: RunState::Running,
            started_at_ms,
            finished_at_ms: None,
            outcome: None,
            error: None,
            incomplete: true,
            recording_error: None,
            usage: None,
            report_file: None,
        });
    }

    fn finish_attempt(&mut self, id: &str, mut result: RunResult, now_ms: u64, now: Instant) {
        let entry = self.records.get_mut(id).expect("running job is retained");
        let job = &mut entry.job;
        debug_assert_eq!(job.state, State::Running);
        let run_state = run_state_for(&result);
        if let Some(run) = job.runs.iter_mut().rev().find(|run| {
            run.state == RunState::Running
                && result
                    .session_id
                    .as_deref()
                    .is_none_or(|session| run.session_id == session)
                && result
                    .run_number
                    .is_none_or(|number| run.run_number == number)
        }) {
            if result.session_id.is_none() {
                result.session_id = Some(run.session_id.clone());
            }
            if result.run_number.is_none() {
                result.run_number = Some(run.run_number);
            }
            run.state = run_state;
            run.finished_at_ms = Some(now_ms);
            run.outcome = Some(result.outcome.clone());
            run.error = result.error.clone();
            run.incomplete = run_state == RunState::Incomplete;
            run.recording_error = result.recording_error.clone();
            run.usage = result.usage.clone();
            run.report_file = result.report_file.clone();
        }
        if let Some(usage) = &result.usage {
            job.usage
                .get_or_insert_with(UsageRecord::default)
                .absorb(usage);
        }
        job.recording_incomplete = result.recording_incomplete;
        job.recording_error = result.recording_error.clone();
        let repeat = job.repeat.as_ref();
        if repeat.is_some_and(|repeat| repeat.cancel_requested) && result.outcome != "provider_auth" {
            job.state = State::Cancelled;
        } else if repeat.is_some_and(|repeat| !repeat.exhausted()) && !result.stop_repeat {
            match (due_at(now_ms, job.delay_seconds), now.checked_add(Duration::from_secs(job.delay_seconds))) {
                (Some(due), Some(deadline)) => {
                    job.state = State::Pending;
                    job.due_at_ms = due;
                    job.fired_at_ms = None;
                    job.last_run = Some(result);
                    entry.deadline = deadline;
                    return;
                }
                _ => result = RunResult::failure("failed", "repeat deadline is out of range"),
            }
            job.state = State::Failed;
        } else {
            job.state = if result.error.is_some() { State::Failed } else { State::Done };
        }
        job.finished_at_ms = Some(now_ms);
        if job.state == State::Failed {
            job.error.clone_from(&result.error);
        }
        if job.repeat.is_some() || job.action != Action::Tada {
            job.last_run = Some(result);
        }
    }

    fn next_pending(&self, allow_agent: bool) -> Option<&Entry> {
        if self.storage_paused {
            return None;
        }
        self.records
            .values()
            .filter(|entry| {
                entry.job.state == State::Pending && (allow_agent || entry.job.action != Action::Agent)
            })
            .min_by_key(|entry| (entry.deadline, entry.job.due_at_ms, &entry.job.id))
    }

    fn begin_shutdown(&mut self) -> usize {
        self.stopping = true;
        self.records
            .values()
            .filter(|entry| entry.job.state == State::Pending)
            .count()
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    // The control handler checks compatibility before dispatching.
    version: u16,
    job: Request,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Submit {
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        delay_seconds: Option<u64>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        interval_seconds: Option<u64>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        max_runs: Option<u64>,
        action: Action,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        shell: Option<ShellJob>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        agent: Option<AgentJob>,
        #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
        origin_session_id: Option<String>,
    },
    Get { id: String },
    List {},
    Cancel { id: String },
}

fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Reply {
    Job(Job),
    Jobs(Vec<Job>),
}

fn parse_request(raw: &[u8], job: &Value) -> Result<Request, JobError> {
    match job.get("op").and_then(Value::as_str) {
        Some("submit" | "get" | "list" | "cancel") => {}
        Some(_) => {
            return Err(JobError::new(
                "unsupported_operation",
                "unsupported job operation",
            ));
        }
        None => return Err(JobError::invalid("a job operation is required")),
    }
    // Deserialize the original frame to reject both unknown and duplicate fields.
    let envelope: Envelope = serde_json::from_slice(raw)
        .map_err(|_| JobError::invalid("invalid fields for this job operation"))?;
    if matches!(&envelope.job, Request::Get { id } | Request::Cancel { id } if id.is_empty()) {
        return Err(JobError::invalid("a job ID is required"));
    }
    Ok(envelope.job)
}

fn epoch_ms() -> Result<u64, JobError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .ok_or_else(|| JobError::invalid("the current time is out of range"))
}

pub(super) struct Queue {
    storage: Storage,
    root: PathBuf,
    registry: Mutex<Registry>,
    changed: Condvar,
    #[cfg(test)]
    test_root: Option<gev_ai::temp::TestDir>,
}

impl Queue {
    pub(super) fn open(root: &Path) -> io::Result<Self> {
        Self::open_with_clock(root, || Ok((epoch_ms()?, Instant::now())))
    }

    fn open_with_clock(
        root: &Path,
        clock: impl FnOnce() -> Result<(u64, Instant), JobError>,
    ) -> io::Result<Self> {
        let storage = Storage::open(root)?;
        let registry = storage.load(clock)?;
        Ok(Self {
            storage,
            root: root.to_owned(),
            registry: Mutex::new(registry),
            changed: Condvar::new(),
            #[cfg(test)]
            test_root: None,
        })
    }

    // Keep the previous snapshot authoritative until atomic replacement.
    fn commit(&self, registry: &mut Registry, next: Registry, id: &str) -> Result<(), JobError> {
        match self.storage.write(&next) {
            Ok(()) => {
                *registry = next;
                Ok(())
            }
            Err(error) => {
                let unconfirmed = matches!(error, PersistError::PostCommitDurability(_));
                eprintln!(
                    "gev: job {id}: {}; job mutations paused until restart",
                    self.storage.diagnostic(error)
                );
                let mut reply = if unconfirmed {
                    *registry = next;
                    JobError::new(
                        "commit_unconfirmed",
                        "job update committed but durability could not be confirmed",
                    )
                } else {
                    JobError::new("storage_error", "could not persist job update")
                };
                registry.storage_paused = true;
                self.changed.notify_one();
                reply.id = Some(id.into());
                Err(reply)
            }
        }
    }

    /// Install the worker, with startup gated on the daemon publishing its identity.
    pub(super) fn start_jobs(
        self: &Arc<Self>,
        lifecycle: Arc<Lifecycle>,
        executor: super::ProcessExecutor,
    ) -> io::Result<mpsc::Sender<()>> {
        let root = self.root.clone();
        self.start(lifecycle, crate::sfx::play_scheduled_tada, move |work, id| {
            match work {
                Work::Shell(shell, control) => shell.execute(&root, &executor, control),
                Work::Agent { job, bounded_runs, run } => {
                    if run.job_id != id {
                        return RunResult::failure("uncertain", "job worker identity mismatch");
                    }
                    job.execute(&root, &executor, run, bounded_runs)
                }
            }
        })
    }

    fn start(
        self: &Arc<Self>,
        lifecycle: Arc<Lifecycle>,
        play: impl FnMut() -> Result<(), &'static str> + Send + 'static,
        execute: impl Fn(Work, &str) -> RunResult + Send + Sync + 'static,
    ) -> io::Result<mpsc::Sender<()>> {
        let (ready, wait) = mpsc::channel();
        let queue = Arc::clone(self);
        std::thread::Builder::new()
            .name("gev-jobs".into())
            .spawn(move || {
                if wait.recv().is_ok() {
                    queue.run(lifecycle, play, execute);
                }
            })?;
        Ok(ready)
    }

    fn run(
        self: &Arc<Self>,
        lifecycle: Arc<Lifecycle>,
        mut play: impl FnMut() -> Result<(), &'static str>,
        execute: impl Fn(Work, &str) -> RunResult + Send + Sync + 'static,
    ) {
        let execute = Arc::new(execute);
        let mut registry = self.registry.lock().unwrap();
        while !registry.stopping {
            let Some(entry) = registry.next_pending(!lifecycle.execution_active()) else {
                registry = self.changed.wait(registry).unwrap();
                continue;
            };
            let remaining = entry.deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                (registry, _) = self.changed.wait_timeout(registry, remaining).unwrap();
                continue;
            }

            let permit = if entry.job.action == Action::Agent {
                match lifecycle.try_admit() {
                    Some(permit) => Some(permit),
                    None => {
                        // Admission failed after the pending scan saw an idle
                        // permit. Wait for a state change (permit release,
                        // cancellation or shutdown) without holding the
                        // registry lock. Every notifier takes the registry
                        // lock before notifying, so a release between the
                        // failed admission and this wait cannot be lost.
                        registry = self.changed.wait(registry).unwrap();
                        continue;
                    }
                }
            } else {
                None
            };
            let fired_at_ms = epoch_ms().unwrap_or(entry.job.created_at_ms);
            let id = entry.job.id.clone();
            let mut next = registry.clone();
            let job = next
                .transition(&id, Transition::Claim, fired_at_ms)
                .expect("the worker selected a pending job under the registry lock");
            let agent_run = if job.action == Action::Agent {
                let run_number = job.repeat.as_ref().map_or(1, |repeat| repeat.runs);
                let session_id = new_session_id();
                next.start_run(&id, run_number, session_id.clone(), fired_at_ms);
                Some(AgentRun {
                    job_id: id.clone(),
                    run_number,
                    session_id,
                    trigger: job.trigger().to_string(),
                    origin_session_id: job.origin_session_id.clone(),
                })
            } else {
                None
            };
            if self.commit(&mut registry, next, &id).is_err() {
                drop(registry);
                drop(permit);
                registry = self.registry.lock().unwrap();
                continue;
            }
            if job.action == Action::Tada {
                registry.playback_active = true;
                drop(registry);
                let result = match play() {
                    Ok(()) => RunResult::complete(),
                    Err(reason) => RunResult::failure("failed", reason),
                };
                registry = self.registry.lock().unwrap();
                registry.playback_active = false;
                self.record_completion(&mut registry, &id, fired_at_ms, result);
                continue;
            }

            let work = if let Some(shell) = job.shell {
                let control = ExecControl::new();
                registry.shell_controls.insert(id.clone(), control.clone());
                Work::Shell(shell, control)
            } else {
                Work::Agent {
                    job: job.agent.expect("validated agent job"),
                    bounded_runs: job.repeat.is_some_and(|repeat| repeat.max_runs.is_some()),
                    run: agent_run.expect("agent claim created a run context"),
                }
            };
            // A failed spawn drops the permit in this thread. Release the
            // registry lock first so the permit can wake the scheduler.
            drop(registry);
            let queue = Arc::clone(self);
            let worker_id = id.clone();
            let execute = Arc::clone(&execute);
            let spawned = std::thread::Builder::new().name("gev-job-worker".into()).spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(work, &worker_id)))
                    .unwrap_or_else(|_| RunResult::failure("uncertain", "job worker terminated unexpectedly"));
                queue.complete_worker(&worker_id, fired_at_ms, result);
                drop(permit);
            });
            registry = self.registry.lock().unwrap();
            if spawned.is_err() {
                registry.shell_controls.remove(&id);
                self.record_completion(&mut registry, &id, fired_at_ms, RunResult::failure(
                    "spawn_failed", "could not start job worker",
                ));
            }
        }
    }

    pub(super) fn wake_scheduler(&self) {
        let _registry = self.registry.lock().unwrap();
        self.changed.notify_all();
    }

    fn complete_worker(&self, id: &str, fired_at_ms: u64, result: RunResult) {
        let mut registry = self.registry.lock().unwrap();
        registry.shell_controls.remove(id);
        self.record_completion(&mut registry, id, fired_at_ms, result);
        self.changed.notify_all();
    }

    fn record_completion(&self, registry: &mut Registry, id: &str, fired_at_ms: u64, result: RunResult) {
        // Leave an interrupted shutdown claim for restart recovery. A worker
        // with a known result can still commit it during the cleanup window.
        if !registry.storage_paused && !(registry.stopping && result.outcome == "cancelled") {
            let mut next = registry.clone();
            next.finish_attempt(id, result, epoch_ms().unwrap_or(fired_at_ms), Instant::now());
            let _ = self.commit(registry, next, id);
        }
    }

    pub(super) fn claim_shutdown(&self, lifecycle: &Lifecycle) -> (ShutdownClaim, usize) {
        let mut registry = self.registry.lock().unwrap();
        if registry.playback_active {
            return (ShutdownClaim::PlayingSound, 0);
        }
        let claim = lifecycle.claim_shutdown();
        let pending = if matches!(claim, ShutdownClaim::Claimed) {
            let pending = registry.begin_shutdown();
            for control in registry.shell_controls.values() {
                control.cancel();
            }
            self.changed.notify_one();
            pending
        } else {
            0
        };
        (claim, pending)
    }

    pub(super) fn drain_shell_jobs(&self, budget: Duration) {
        let registry = self.registry.lock().unwrap();
        let _ = self.changed.wait_timeout_while(registry, budget, |registry| {
            !registry.shell_controls.is_empty()
        });
    }

    pub(super) fn handle_control(&self, raw: &[u8], job: &Value) -> Value {
        let reply = parse_request(raw, job).and_then(|mut request| {
            if let Request::Submit { action, shell, agent, .. } = &mut request {
                let prepared = match (action, shell, agent) {
                    (Action::Tada, None, None) => Ok(()),
                    (Action::Shell, Some(shell), None) => shell.prepare_to_store(&self.root),
                    (Action::Agent, None, Some(agent)) => agent.prepare_to_store(&self.root),
                    _ => return Err(JobError::invalid("job action and parameters disagree")),
                };
                prepared.map_err(|reason| JobError::new("invalid_job", reason))?;
            }
            let mut registry = self.registry.lock().unwrap();
            if registry.storage_paused
                && matches!(request, Request::Submit { .. } | Request::Cancel { .. })
            {
                return Err(JobError::new(
                    "storage_error",
                    "job mutations are paused until daemon restart",
                ));
            }
            match request {
                Request::Submit {
                    delay_seconds,
                    interval_seconds,
                    max_runs,
                    shell,
                    agent,
                    origin_session_id,
                    action: _,
                } => {
                    if origin_session_id.as_ref().is_some_and(|id| {
                        id.is_empty()
                            || id.len() > 128
                            || id.chars().any(char::is_control)
                    }) {
                        return Err(JobError::invalid("invalid originating session ID"));
                    }
                    let trigger = match (delay_seconds, interval_seconds, max_runs) {
                        (Some(delay), None, None) => ScheduleTrigger::Once { delay },
                        (None, Some(interval), max_runs) => ScheduleTrigger::Every { interval, max_runs },
                        _ => return Err(JobError::invalid("expected one trigger, with max_runs only for repeats")),
                    };
                    let mut next = registry.clone();
                    let payload = match (shell, agent) {
                        (Some(shell), _) => Payload::Shell(shell),
                        (_, Some(agent)) => Payload::Agent(agent),
                        _ => Payload::Tada,
                    };
                    let job = next.submit_job(
                        trigger,
                        payload,
                        origin_session_id,
                        epoch_ms()?,
                    )?;
                    self.commit(&mut registry, next, &job.id)?;
                    self.changed.notify_one();
                    Ok(Reply::Job(job.public()))
                }
                Request::Get { id } => registry.get(&id).map(|job| Reply::Job(job.public())),
                Request::List {} => Ok(Reply::Jobs(registry.list().into_iter().map(Job::public).collect())),
                Request::Cancel { id } => {
                    let mut next = registry.clone();
                    let job = next.cancel(&id)?;
                    if next.records[&id].job != registry.records[&id].job {
                        self.commit(&mut registry, next, &id)?;
                        self.changed.notify_one();
                    }
                    Ok(Reply::Job(job.public()))
                }
            }
        });
        match reply {
            Ok(reply) => json!(reply),
            Err(error) => json!(error),
        }
    }
}

#[cfg(test)]
impl Default for Queue {
    fn default() -> Self {
        let root = gev_ai::temp::TestDir::new("gev-jobs");
        let mut queue = Self::open(root.as_ref()).unwrap();
        queue.test_root = Some(root);
        queue
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use gev_ai::schedule::MAX_DELAY_SECONDS;
    use storage::WriteFault;

    fn control(queue: &Queue, job: Value) -> Value {
        let raw =
            serde_json::to_vec(&json!({"version": super::super::VERSION, "job": job})).unwrap();
        queue.handle_control(&raw, &job)
    }

    fn stub_worker(
        queue: &Arc<Queue>,
    ) -> (
        mpsc::Sender<()>,
        mpsc::Receiver<Action>,
        mpsc::Sender<Result<(), &'static str>>,
    ) {
        let (playing, started) = mpsc::channel();
        let (finish, playback) = mpsc::channel();
        let ready = queue
            .start(Arc::new(Lifecycle::new()), move || {
                playing.send(Action::Tada).map_err(|_| "stub observer closed")?;
                playback
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap_or(Err("stub timed out"))
            }, |_, _| panic!("unexpected shell action"))
            .unwrap();
        (ready, started, finish)
    }

    fn await_job(queue: &Queue, id: &str, expected: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let reply = control(queue, json!({"op": "get", "id": id}));
            if reply["job"]["state"] == expected {
                return reply["job"].clone();
            }
            assert!(
                Instant::now() < deadline,
                "expected {expected}, got {reply}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn due_agent_race(
        queue: &Arc<Queue>,
        lifecycle: &Arc<Lifecycle>,
    ) -> (String, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        lifecycle.set_admission_hook(move || {
            let _ = entered_tx.send(());
            let _ = resume_rx.recv_timeout(Duration::from_secs(5));
        });
        let cwd_path = std::env::current_dir().unwrap();
        let cwd = super::super::encode_environment_os(cwd_path.as_os_str());
        let agent = serde_json::from_value::<AgentJob>(json!({
            "prompt": "test agent prompt",
            "profile": "default",
            "cwd": cwd,
            "environment": {"entries": []},
        }))
        .unwrap();
        let id = {
            let mut registry = queue.registry.lock().unwrap();
            let job = registry
                .submit_job(
                    ScheduleTrigger::Once { delay: 1 },
                    Payload::Agent(agent),
                    None,
                    epoch_ms().unwrap(),
                )
                .unwrap();
            let id = job.id.clone();
            registry.records.get_mut(&id).unwrap().deadline = Instant::now();
            id
        };
        let ready = queue
            .start(Arc::clone(lifecycle), || Ok(()), |_, _| RunResult::complete())
            .unwrap();
        ready.send(()).unwrap();
        (id, entered_rx, resume_tx)
    }

    fn wait_for_admission_settle(
        queue: &Arc<Queue>,
        lifecycle: &Arc<Lifecycle>,
    ) -> (bool, usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let attempts = lifecycle.admission_attempts();
            if attempts > 2 {
                return (false, attempts);
            }
            if attempts == 2 && queue.registry.try_lock().is_ok() {
                return (true, attempts);
            }
            if Instant::now() >= deadline {
                return (false, lifecycle.admission_attempts());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn spawn_control(
        queue: &Arc<Queue>,
        job: Value,
    ) -> (mpsc::Receiver<Value>, std::thread::JoinHandle<()>) {
        let queue = Arc::clone(queue);
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let _ = tx.send(control(&queue, job));
        });
        (rx, handle)
    }

    fn stop_test_queue(queue: &Arc<Queue>, lifecycle: &Arc<Lifecycle>) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match queue.claim_shutdown(lifecycle) {
                (ShutdownClaim::Claimed, _) | (ShutdownClaim::Already, _) => return,
                (ShutdownClaim::Busy, _) | (ShutdownClaim::PlayingSound, _) => {
                    assert!(Instant::now() < deadline, "test scheduler did not settle");
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }

    #[test]
    fn agent_scheduler_waits_for_permit_release_without_busy_retry() {
        let queue = Arc::new(Queue::default());
        let lifecycle = Arc::new(Lifecycle::with_jobs(&queue));
        let (id, entered, resume) = due_agent_race(&queue, &lifecycle);
        entered
            .recv_timeout(Duration::from_secs(5))
            .expect("scheduler reached admission");
        let permit = lifecycle.try_admit().expect("client takes the permit");
        resume.send(()).unwrap();

        let (waited, attempts) = wait_for_admission_settle(&queue, &lifecycle);
        let checks_before = lifecycle.execution_checks();
        let stable_before = lifecycle.admission_attempts();
        if waited {
            std::thread::sleep(Duration::from_millis(100));
        }
        let checks_after = lifecycle.execution_checks();
        let stable_after = lifecycle.admission_attempts();
        drop(permit);
        let _ = control(&queue, json!({"op": "cancel", "id": id}));
        stop_test_queue(&queue, &lifecycle);
        assert!(
            waited
                && attempts == 2
                && stable_before == 2
                && stable_after == 2
                && checks_before == 1
                && checks_after == 1,
            "scheduler did not wait for permit release: waited={waited}, attempts={attempts}, later={stable_before}->{stable_after}, checks={checks_before}->{checks_after}"
        );
    }

    #[test]
    fn agent_scheduler_wait_does_not_block_list_cancel_or_stop() {
        let queue = Arc::new(Queue::default());
        let lifecycle = Arc::new(Lifecycle::with_jobs(&queue));
        let (id, entered, resume) = due_agent_race(&queue, &lifecycle);
        entered
            .recv_timeout(Duration::from_secs(5))
            .expect("scheduler reached admission");
        let (retry_tx, retry_rx) = mpsc::channel();
        let (retry_resume_tx, retry_resume_rx) = mpsc::channel::<()>();
        lifecycle.set_execution_check_hook(move || {
            let _ = retry_tx.send(());
            let _ = retry_resume_rx.recv_timeout(Duration::from_secs(5));
        });
        let permit = lifecycle.try_admit().expect("client takes the permit");
        resume.send(()).unwrap();

        let mut failure = None;
        let (list_rx, list_thread) = spawn_control(&queue, json!({"op": "list"}));
        let list_reply = list_rx.recv_timeout(Duration::from_secs(1));
        let mut cancel_thread = None;
        let mut cancel_rx = None;
        let mut stop_thread = None;
        let mut stop_rx = None;
        match list_reply {
            Err(_) => {
                failure = Some("list did not respond while the client held the permit".into());
            }
            Ok(reply) => {
                if retry_rx.try_recv().is_ok() {
                    failure =
                        Some("scheduler rechecked admission while the permit was held".into());
                }
                lifecycle.clear_execution_check_hook();
                let jobs = reply["jobs"].as_array().cloned().unwrap_or_default();
                if failure.is_none() {
                    if jobs.iter().any(|job| job["id"] == id.as_str()) {
                        let (rx, handle) =
                            spawn_control(&queue, json!({"op": "cancel", "id": id}));
                        cancel_rx = Some(rx);
                        cancel_thread = Some(handle);
                    } else {
                        failure = Some(format!("list omitted the pending job: {reply}"));
                    }
                }
            }
        }
        if let Some(rx) = cancel_rx {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(reply) if reply["job"]["state"] == "cancelled" => {}
                Ok(reply) => {
                    failure = Some(format!("cancel returned unexpected reply: {reply}"));
                }
                Err(_) => {
                    failure = Some("cancel did not respond while the client held the permit".into());
                }
            }
        }
        if failure.is_none() {
            let (tx, rx) = mpsc::channel();
            let stop_queue = Arc::clone(&queue);
            let stop_lifecycle = Arc::clone(&lifecycle);
            let handle = std::thread::spawn(move || {
                let _ = tx.send(stop_queue.claim_shutdown(&stop_lifecycle));
            });
            stop_rx = Some(rx);
            stop_thread = Some(handle);
        }
        if let Some(rx) = stop_rx {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok((ShutdownClaim::Busy, 0)) => {}
                Ok(_) => failure = Some("stop claim did not refuse the active permit".into()),
                Err(_) => {
                    failure = Some("stop did not respond while the client held the permit".into());
                }
            }
        }

        if retry_rx.try_recv().is_ok() && failure.is_none() {
            failure = Some("scheduler rechecked admission while the permit was held".into());
        }
        let _ = retry_resume_tx.send(());
        drop(permit);
        let _ = list_thread.join();
        if let Some(handle) = cancel_thread {
            let _ = handle.join();
        }
        if let Some(handle) = stop_thread {
            let _ = handle.join();
        }
        stop_test_queue(&queue, &lifecycle);
        if let Some(failure) = failure {
            panic!("{failure}");
        }
    }

    #[test]
    fn recovery_marks_the_interrupted_agent_run_incomplete_and_rearms_the_repeat() {
        let root = gev_ai::temp::TestDir::new("gev-agent-run-recovery");
        let now = 10_000_000;
        let instant = Instant::now();
        let mut saved = Registry::default();
        let cwd_path = std::env::current_dir().unwrap();
        let cwd = super::super::encode_environment_os(cwd_path.as_os_str());
        let agent = serde_json::from_value::<AgentJob>(json!({
            "prompt": "test agent prompt",
            "profile": "default",
            "cwd": cwd,
            "environment": {"entries": []},
        }))
        .unwrap();
        let job = saved
            .submit_job(
                ScheduleTrigger::Every { interval: 3, max_runs: Some(2) },
                Payload::Agent(agent),
                Some("0123456789abcdef".into()),
                now - 1_000,
            )
            .unwrap();
        saved.transition(&job.id, Transition::Claim, now - 500).unwrap();
        saved.start_run(&job.id, 1, "fedcba9876543210".into(), now - 500);
        Storage::open(root.path()).unwrap().write(&saved).unwrap();

        let restored = Storage::open(root.path())
            .unwrap()
            .load(|| Ok((now, instant)))
            .unwrap();
        let state = restored.get(&job.id).unwrap();
        assert_eq!(state.state, State::Pending);
        assert_eq!(state.origin_session_id.as_deref(), Some("0123456789abcdef"));
        assert_eq!(state.runs.len(), 1);
        assert_eq!(state.runs[0].state, RunState::Incomplete);
        assert_eq!(state.runs[0].incomplete, true);
        assert_eq!(state.runs[0].session_id, "fedcba9876543210");
        assert_eq!(state.runs[0].outcome.as_deref(), Some("interrupted"));
        assert!(state.runs[0]
            .recording_error
            .as_deref()
            .is_some_and(|error| error.contains("interrupted")));
        let last = state.last_run.unwrap();
        assert_eq!(last.session_id.as_deref(), Some("fedcba9876543210"));
        assert_eq!(last.run_number, Some(1));
        assert_eq!(last.outcome, "interrupted");
        assert!(last.recording_incomplete);
    }

    #[test]
    fn recovery_repairs_expiry_and_interrupted_attempts_before_worker_starts() {
        let root = gev_ai::temp::TestDir::new("gev-jobs-recovery");
        let now = 10_000_000;
        let instant = Instant::now();
        let mut saved = Registry::default();
        let expired = saved.submit(1, Action::Tada, now - 3_601_000).unwrap();
        let overdue = saved.submit(1, Action::Tada, now - 3_600_999).unwrap();
        let due = saved.submit(1, Action::Tada, now - 1000).unwrap();
        let future = saved.submit(60, Action::Tada, now).unwrap();
        let running = saved.submit(1, Action::Tada, now - 1001).unwrap();
        saved
            .transition(&running.id, Transition::Claim, now + 5)
            .unwrap();
        let terminal = saved.submit(1, Action::Tada, now - 2000).unwrap();
        let terminal = saved
            .transition(&terminal.id, Transition::Cancel, now - 1800)
            .unwrap();
        Storage::open(root.path()).unwrap().write(&saved).unwrap();

        let queue = Arc::new(Queue::open_with_clock(root.path(), || Ok((now, instant))).unwrap());
        {
            let restored = queue.registry.lock().unwrap();
            let failed = restored.get(&expired.id).unwrap();
            assert_eq!(
                (failed.state, failed.fired_at_ms, failed.finished_at_ms),
                (State::Failed, None, Some(now))
            );
            assert_eq!(
                failed.error.as_deref(),
                Some("expired while daemon was stopped")
            );
            let interrupted = restored.get(&running.id).unwrap();
            assert_eq!(
                (
                    interrupted.state,
                    interrupted.fired_at_ms,
                    interrupted.finished_at_ms
                ),
                (State::Failed, Some(now + 5), Some(now))
            );
            assert_eq!(
                interrupted.error.as_deref(),
                Some("interrupted; playback outcome unknown")
            );
            assert_eq!(restored.get(&terminal.id).unwrap(), terminal);
            assert_eq!(restored.records[&overdue.id].deadline, instant);
            assert_eq!(restored.records[&due.id].deadline, instant);
            assert_eq!(
                restored.records[&future.id].deadline,
                instant + Duration::from_secs(60)
            );
            let repaired = queue.storage.load(|| Ok((now, instant))).unwrap();
            assert_eq!(restored.list(), repaired.list());
        }

        let (ready, playing, finish) = stub_worker(&queue);
        ready.send(()).unwrap();
        for id in [&overdue.id, &due.id] {
            assert_eq!(
                playing.recv_timeout(Duration::from_secs(5)).unwrap(),
                Action::Tada
            );
            await_job(&queue, id, "running");
            finish.send(Ok(())).unwrap();
            await_job(&queue, id, "done");
        }
        assert!(matches!(
            queue.claim_shutdown(&Lifecycle::new()),
            (ShutdownClaim::Claimed, 1)
        ));
    }

    #[test]
    fn storage_failure_keeps_the_committed_snapshot_and_pauses_writes() {
        for (fault, code, committed) in [
            (WriteFault::BeforeReplace, "storage_error", false),
            (WriteFault::AfterReplace, "commit_unconfirmed", true),
        ] {
            let root = gev_ai::temp::TestDir::new("gev-jobs-storage-fault");
            let queue = Queue::open(root.path()).unwrap();
            let submit = || json!({"op": "submit", "delay_seconds": 60, "action": "tada"});
            let first = control(&queue, submit());
            assert!(first["job"]["id"].is_string());
            *queue.storage.fault.lock().unwrap() = Some(fault);
            let failed = control(&queue, submit());
            assert_eq!(failed["code"], code);
            let id = failed["id"].as_str().unwrap();
            let snapshot = control(&queue, json!({"op": "list"}));
            assert_eq!(
                snapshot["jobs"].as_array().unwrap().len(),
                if committed { 2 } else { 1 }
            );
            assert_eq!(
                control(&queue, json!({"op": "get", "id": id}))["job"].is_object(),
                committed
            );
            assert_eq!(control(&queue, submit())["code"], "storage_error");
            assert_eq!(
                control(&queue, json!({"op": "cancel", "id": first["job"]["id"]}))["code"],
                "storage_error"
            );
            drop(queue);
            let reloaded = Queue::open(root.path()).unwrap();
            assert_eq!(control(&reloaded, json!({"op": "list"})), snapshot);
        }
    }

    fn await_paused(queue: &Queue) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !queue.registry.lock().unwrap().storage_paused {
            assert!(
                Instant::now() < deadline,
                "storage errors should pause the worker"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn scheduler_requires_durable_claim_and_allows_stop_after_failed_completion() {
        let queue = Arc::new(Queue::default());
        let (ready, playing, _) = stub_worker(&queue);
        let submitted = control(
            &queue,
            json!({"op": "submit", "delay_seconds": 1, "action": "tada"}),
        );
        let id = submitted["job"]["id"].as_str().unwrap();
        *queue.storage.fault.lock().unwrap() = Some(WriteFault::AfterReplace);
        ready.send(()).unwrap();
        await_paused(&queue);
        assert!(playing.try_recv().is_err());
        await_job(&queue, id, "running");
        assert!(matches!(
            queue.claim_shutdown(&Lifecycle::new()),
            (ShutdownClaim::Claimed, 0)
        ));

        let queue = Arc::new(Queue::default());
        let (ready, playing, finish) = stub_worker(&queue);
        let submitted = control(
            &queue,
            json!({"op": "submit", "delay_seconds": 1, "action": "tada"}),
        );
        let id = submitted["job"]["id"].as_str().unwrap();
        ready.send(()).unwrap();
        assert_eq!(
            playing.recv_timeout(Duration::from_secs(5)).unwrap(),
            Action::Tada
        );
        let path = queue.test_root.as_ref().unwrap().join("daemon-jobs.json");
        let disk: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(disk["jobs"][0]["id"], id);
        assert_eq!(disk["jobs"][0]["state"], "running");
        *queue.storage.fault.lock().unwrap() = Some(WriteFault::BeforeReplace);
        finish.send(Ok(())).unwrap();
        await_paused(&queue);
        await_job(&queue, id, "running");
        assert!(matches!(
            queue.claim_shutdown(&Lifecycle::new()),
            (ShutdownClaim::Claimed, 0)
        ));
    }

    #[test]
    fn scheduler_plays_due_jobs_and_records_success_and_failure() {
        let queue = Arc::new(Queue::default());
        let (ready, playing, finish) = stub_worker(&queue);
        let later = control(
            &queue,
            json!({"op": "submit", "delay_seconds": 60, "action": "tada"}),
        );
        let first = control(
            &queue,
            json!({"op": "submit", "delay_seconds": 1, "action": "tada"}),
        );
        let second = control(
            &queue,
            json!({"op": "submit", "delay_seconds": 1, "action": "tada"}),
        );
        let first_id = first["job"]["id"].as_str().unwrap();
        let second_id = second["job"]["id"].as_str().unwrap();
        assert!(playing.recv_timeout(Duration::from_millis(1100)).is_err());
        ready.send(()).unwrap();

        assert_eq!(
            playing.recv_timeout(Duration::from_secs(5)).unwrap(),
            Action::Tada
        );
        let running = await_job(&queue, first_id, "running");
        assert!(running["fired_at_ms"].is_u64());
        assert!(running["finished_at_ms"].is_null());
        finish.send(Ok(())).unwrap();
        let done = await_job(&queue, first_id, "done");
        assert_eq!(done["fired_at_ms"], running["fired_at_ms"]);
        assert!(done["finished_at_ms"].is_u64());
        assert!(done["error"].is_null());

        assert_eq!(
            playing.recv_timeout(Duration::from_secs(5)).unwrap(),
            Action::Tada
        );
        finish.send(Err("stub playback failed")).unwrap();
        let failed = await_job(&queue, second_id, "failed");
        assert!(failed["fired_at_ms"].is_u64());
        assert!(failed["finished_at_ms"].is_u64());
        assert_eq!(failed["error"], "stub playback failed");
        let refused = control(&queue, json!({"op": "cancel", "id": second_id}));
        assert_eq!(
            (refused["code"].as_str(), refused["state"].as_str()),
            (Some("too_late"), Some("failed"))
        );

        let later_id = later["job"]["id"].as_str().unwrap();
        assert_eq!(control(&queue, json!({"op": "get", "id": later_id})), later);
        assert!(matches!(
            queue.claim_shutdown(&Lifecycle::new()),
            (ShutdownClaim::Claimed, 1)
        ));
    }

    #[test]
    fn a_running_repeat_can_be_cancelled_without_interrupting_its_attempt() {
        let queue = Arc::new(Queue::default());
        let (ready, playing, finish) = stub_worker(&queue);
        let submitted = control(&queue, json!({
            "op": "submit", "interval_seconds": 1, "max_runs": 4, "action": "tada"
        }));
        let id = submitted["job"]["id"].as_str().unwrap();
        ready.send(()).unwrap();
        playing.recv_timeout(Duration::from_secs(5)).unwrap();
        finish.send(Err("stub failed")).unwrap();
        let pending = await_job(&queue, id, "pending");
        assert_eq!(pending["repeat"]["runs"], 1);
        assert_eq!(pending["last_run"]["error"], "stub failed");

        playing.recv_timeout(Duration::from_secs(5)).unwrap();
        let cancel = control(&queue, json!({"op": "cancel", "id": id}));
        assert_eq!(cancel["job"]["state"], "running");
        assert_eq!(cancel["job"]["repeat"]["cancel_requested"], true);
        let snapshot: Value = serde_json::from_slice(
            &std::fs::read(queue.root.join("daemon-jobs.json")).unwrap(),
        ).unwrap();
        assert_eq!(snapshot["jobs"][0]["repeat"]["cancel_requested"], true);
        finish.send(Ok(())).unwrap();
        let cancelled = await_job(&queue, id, "cancelled");
        assert_eq!(cancelled["repeat"]["runs"], 2);
        assert_eq!(cancelled["last_run"]["outcome"], "completed");
        queue.claim_shutdown(&Lifecycle::new());
    }

    #[test]
    fn repeat_recovery_rearms_from_restart_and_reads_legacy_sound_records() {
        let root = gev_ai::temp::TestDir::new("gev-repeat-recovery");
        let now = 100_000;
        let instant = Instant::now();
        let mut saved = Registry::default();
        let legacy = saved.submit(60, Action::Tada, now).unwrap();
        let snapshot = root.path().join("daemon-jobs.json");
        std::fs::write(&snapshot, serde_json::to_vec(&json!({
            "schema_version": 1, "jobs": [&legacy],
        })).unwrap()).unwrap();
        let clock = || Ok((now, instant));
        let storage = Storage::open(root.path()).unwrap();
        assert_eq!(storage.load(clock).unwrap().get(&legacy.id).unwrap(), legacy);

        let repeat = |max_runs| ScheduleTrigger::Every { interval: 3, max_runs };
        let missed = saved.submit_job(repeat(None), Payload::Tada, None, now - 10_000).unwrap();
        let interrupted = saved.submit_job(repeat(Some(2)), Payload::Tada, None, now - 10_000).unwrap();
        let exhausted = saved.submit_job(repeat(Some(1)), Payload::Tada, None, now - 10_000).unwrap();
        for id in [&interrupted.id, &exhausted.id] {
            saved.transition(id, Transition::Claim, now - 7000).unwrap();
        }
        storage.write(&saved).unwrap();
        let restored = storage.load(clock).unwrap();
        assert_eq!(restored.get(&legacy.id).unwrap(), legacy);
        for id in [&missed.id, &interrupted.id] {
            let job = restored.get(id).unwrap();
            assert_eq!((job.state, job.due_at_ms), (State::Pending, now + 3000));
            assert_eq!(restored.records[id].deadline, instant + Duration::from_secs(3));
        }
        let recovered = restored.get(&interrupted.id).unwrap();
        assert_eq!(recovered.repeat.unwrap().runs, 1);
        assert_eq!(recovered.last_run.unwrap().outcome, "interrupted");
        assert_eq!(restored.get(&exhausted.id).unwrap().state, State::Failed);
        assert_eq!(storage.load(clock).unwrap().list(), restored.list());
    }

    #[test]
    fn scheduler_and_cancel_serialize_claims_and_refuse_stop_during_playback() {
        let queue = Arc::new(Queue::default());
        let lifecycle = Arc::new(Lifecycle::new());
        let (ready, playing, finish) = stub_worker(&queue);
        let before = control(
            &queue,
            json!({"op": "submit", "delay_seconds": 1, "action": "tada"}),
        );
        let before_id = before["job"]["id"].as_str().unwrap();
        let cancelled = control(&queue, json!({"op": "cancel", "id": before_id}));
        assert_eq!(cancelled["job"]["state"], "cancelled");
        assert!(cancelled["job"]["fired_at_ms"].is_null());
        assert!(cancelled["job"]["finished_at_ms"].is_u64());
        assert_eq!(
            control(&queue, json!({"op": "cancel", "id": before_id})),
            cancelled
        );

        let after = control(
            &queue,
            json!({"op": "submit", "delay_seconds": 1, "action": "tada"}),
        );
        let after_id = after["job"]["id"].as_str().unwrap();
        ready.send(()).unwrap();
        assert_eq!(
            playing.recv_timeout(Duration::from_secs(5)).unwrap(),
            Action::Tada
        );
        let running = control(&queue, json!({"op": "get", "id": after_id}));
        assert_eq!(running["job"]["state"], "running");
        let list = control(&queue, json!({"op": "list"}));
        let listed = list["jobs"].as_array().unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed.contains(&cancelled["job"]));
        assert!(listed.contains(&running["job"]));
        let refused = control(&queue, json!({"op": "cancel", "id": after_id}));
        assert_eq!(
            (refused["code"].as_str(), refused["state"].as_str()),
            (Some("too_late"), Some("running"))
        );
        assert!(matches!(
            queue.claim_shutdown(&lifecycle),
            (ShutdownClaim::PlayingSound, 0)
        ));
        drop(
            lifecycle
                .try_admit()
                .expect("playback leaves the AI permit available"),
        );

        finish.send(Ok(())).unwrap();
        await_job(&queue, after_id, "done");
        let refused = control(&queue, json!({"op": "cancel", "id": after_id}));
        assert_eq!(
            (refused["code"].as_str(), refused["state"].as_str()),
            (Some("too_late"), Some("done"))
        );
        assert!(matches!(
            queue.claim_shutdown(&lifecycle),
            (ShutdownClaim::Claimed, 0)
        ));
        assert_eq!(
            control(&queue, json!({"op": "cancel", "id": before_id}))["code"],
            "stopping"
        );
        assert_eq!(
            control(&queue, json!({"op": "list"}))["jobs"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn list_orders_by_created_time_then_id_without_pruning() {
        let mut registry = Registry::default();
        let late = registry.submit(60, Action::Tada, 2).unwrap();
        let first = registry.submit(60, Action::Tada, 1).unwrap();
        let second = registry.submit(60, Action::Tada, 1).unwrap();
        let first = registry.cancel(&first.id).unwrap();
        let mut early = vec![first, second];
        early.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        early.push(late);
        assert_eq!(registry.list(), early);
        assert_eq!(registry.list(), early);
    }

    #[test]
    fn rejects_invalid_job_requests_before_mutating_the_registry() {
        let queue = Queue::default();
        for job in [
            Value::Null,
            json!({"op": 1}),
            json!({"op": "submit", "delay_seconds": 1}),
            json!({"op": "submit", "delay_seconds": 0, "action": "tada"}),
            json!({"op": "submit", "delay_seconds": -1, "action": "tada"}),
            json!({"op": "submit", "delay_seconds": 1.0, "action": "tada"}),
            json!({"op": "submit", "delay_seconds": "1", "action": "tada"}),
            json!({"op": "submit", "delay_seconds": 86401, "action": "tada"}),
            json!({"op": "submit", "delay_seconds": 1, "action": "Tada"}),
            json!({"op": "submit", "delay_seconds": 1, "action": "tada", "id": "extra"}),
            json!({"op": "get"}),
            json!({"op": "get", "id": ""}),
            json!({"op": "get", "id": 1}),
            json!({"op": "get", "id": "unknown", "delay_seconds": 5}),
            json!({"op": "list", "id": "extra"}),
            json!({"op": "cancel"}),
            json!({"op": "cancel", "id": ""}),
            json!({"op": "cancel", "id": 1}),
            json!({"op": "cancel", "id": "example", "state": "pending"}),
        ] {
            let reply = control(&queue, job.clone());
            assert_eq!(reply["code"], "invalid_job", "{job}: {reply}");
        }

        let version = super::super::VERSION;
        let duplicate = format!(
            r#"{{"version":{version},"job":{{"op":"submit","delay_seconds":1,"delay_seconds":2,"action":"tada"}}}}"#
        );
        let parsed: Value = serde_json::from_str(&duplicate).unwrap();
        assert_eq!(
            queue.handle_control(duplicate.as_bytes(), &parsed["job"])["code"],
            "invalid_job"
        );
        let mixed = json!({
            "version": version,
            "daemon_shutdown": true,
            "job": {"op": "submit", "delay_seconds": 1, "action": "tada"}
        });
        assert_eq!(
            queue.handle_control(&serde_json::to_vec(&mixed).unwrap(), &mixed["job"])["code"],
            "invalid_job"
        );
        assert_eq!(
            control(&queue, json!({"op": "other"}))["code"],
            "unsupported_operation"
        );
        assert_eq!(control(&queue, json!({"op": "list"})), json!({"jobs": []}));
        assert_eq!(
            control(&queue, json!({"op": "cancel", "id": "example"}))["code"],
            "not_found"
        );

        let mut registry = queue.registry.into_inner().unwrap();
        assert_eq!(
            registry.submit(1, Action::Tada, u64::MAX).unwrap_err().code,
            "invalid_job"
        );
        assert!(registry.records.is_empty());
        let max = registry.submit(MAX_DELAY_SECONDS, Action::Tada, 0).unwrap();
        assert_eq!(max.due_at_ms, 86_400_000);
    }

    #[test]
    fn refuses_live_capacity_and_evicts_only_the_oldest_terminal_job() {
        let mut registry = Registry::default();
        let mut ids = (0..CAPACITY)
            .map(|_| registry.submit(1, Action::Tada, 0).unwrap().id)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        registry
            .transition(&ids[0], Transition::Claim, 1000)
            .unwrap();
        assert_eq!(
            registry.submit(1, Action::Tada, 1001).unwrap_err().code,
            "capacity"
        );
        assert_eq!(registry.records.len(), CAPACITY);

        // A later terminal record with the lowest ID loses to the oldest timestamp.
        registry
            .transition(&ids[0], Transition::Complete, 1002)
            .unwrap();
        for id in [&ids[2], &ids[1]] {
            registry.transition(id, Transition::Cancel, 1001).unwrap();
        }
        assert!(registry.get(&ids[1]).is_ok());
        assert_eq!(
            registry.submit(0, Action::Tada, 1003).unwrap_err().code,
            "invalid_job"
        );
        assert!(registry.get(&ids[1]).is_ok());
        let accepted = registry.submit(1, Action::Tada, 1003).unwrap();
        assert_eq!(registry.get(&ids[1]).unwrap_err().code, "not_found");
        assert_eq!(registry.get(&ids[0]).unwrap().state, State::Done);
        assert_eq!(registry.get(&ids[2]).unwrap().state, State::Cancelled);
        assert_eq!(registry.get(&accepted.id).unwrap(), accepted);
        assert_eq!(registry.records.len(), CAPACITY);
    }

    #[test]
    fn records_legal_transitions_and_refuses_changes_after_shutdown() {
        let mut registry = Registry::default();
        let pending = registry.submit(1, Action::Tada, 10).unwrap();
        assert_eq!((pending.created_at_ms, pending.due_at_ms), (10, 1010));
        assert_eq!(
            (
                pending.state,
                pending.fired_at_ms,
                pending.finished_at_ms,
                pending.error.as_deref()
            ),
            (State::Pending, None, None, None)
        );
        assert_eq!(
            registry.get(&pending.id[..8]).unwrap_err().code,
            "not_found"
        );
        for change in [Transition::Complete, Transition::Fail("playback failed")] {
            assert_eq!(
                registry
                    .transition(&pending.id, change, 1010)
                    .unwrap_err()
                    .code,
                "invalid_job"
            );
        }
        assert_eq!(registry.get(&pending.id).unwrap(), pending);

        let running = registry
            .transition(&pending.id, Transition::Claim, 1010)
            .unwrap();
        assert_eq!(
            (
                running.state,
                running.fired_at_ms,
                running.finished_at_ms,
                running.error.as_deref()
            ),
            (State::Running, Some(1010), None, None)
        );
        for change in [
            Transition::Claim,
            Transition::Cancel,
            Transition::Expire("expired"),
        ] {
            assert_eq!(
                registry
                    .transition(&pending.id, change, 1011)
                    .unwrap_err()
                    .code,
                "invalid_job"
            );
        }
        assert_eq!(registry.get(&pending.id).unwrap(), running);
        let done = registry
            .transition(&pending.id, Transition::Complete, 1012)
            .unwrap();
        assert_eq!(
            (
                done.state,
                done.fired_at_ms,
                done.finished_at_ms,
                done.error.as_deref()
            ),
            (State::Done, Some(1010), Some(1012), None)
        );

        let expired = registry.submit(1, Action::Tada, 10).unwrap();
        let expired = registry
            .transition(&expired.id, Transition::Expire("expired"), 1013)
            .unwrap();
        assert_eq!(
            (
                expired.state,
                expired.fired_at_ms,
                expired.finished_at_ms,
                expired.error.as_deref()
            ),
            (State::Failed, None, Some(1013), Some("expired"))
        );

        let cancelled = registry.submit(1, Action::Tada, 10).unwrap();
        let cancelled = registry
            .transition(&cancelled.id, Transition::Cancel, 100)
            .unwrap();
        assert_eq!(
            (
                cancelled.state,
                cancelled.fired_at_ms,
                cancelled.finished_at_ms,
                cancelled.error.as_deref()
            ),
            (State::Cancelled, None, Some(100), None)
        );

        let failed = registry.submit(1, Action::Tada, 10).unwrap();
        registry
            .transition(&failed.id, Transition::Claim, 1014)
            .unwrap();
        let failed = registry
            .transition(&failed.id, Transition::Fail("playback failed"), 1015)
            .unwrap();
        assert_eq!(
            (
                failed.state,
                failed.fired_at_ms,
                failed.finished_at_ms,
                failed.error.as_deref()
            ),
            (
                State::Failed,
                Some(1014),
                Some(1015),
                Some("playback failed")
            )
        );

        for terminal in [done, expired, cancelled, failed] {
            for change in [
                Transition::Claim,
                Transition::Complete,
                Transition::Cancel,
                Transition::Expire("expired"),
                Transition::Fail("playback failed"),
            ] {
                assert_eq!(
                    registry
                        .transition(&terminal.id, change, 1020)
                        .unwrap_err()
                        .code,
                    "invalid_job"
                );
                assert_eq!(registry.get(&terminal.id).unwrap(), terminal);
            }
        }

        let pending = registry.submit(1, Action::Tada, 10).unwrap();
        assert_eq!(registry.begin_shutdown(), 1);
        assert_eq!(
            registry.submit(1, Action::Tada, 1016).unwrap_err().code,
            "stopping"
        );
        for change in [Transition::Claim, Transition::Cancel] {
            assert_eq!(
                registry
                    .transition(&pending.id, change, 1016)
                    .unwrap_err()
                    .code,
                "stopping"
            );
        }
        assert_eq!(registry.get(&pending.id).unwrap(), pending);
    }
}
