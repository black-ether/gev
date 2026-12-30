use std::collections::HashMap;
use std::io;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gev_ai::ailog::new_session_id;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{Lifecycle, ShutdownClaim};

pub(super) mod command;

const CAPACITY: usize = 256;
const MAX_DELAY_SECONDS: u64 = 86_400;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    Tada,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Pending,
    Running,
    Done,
    Cancelled,
    Failed,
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

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
struct Job {
    id: String,
    delay_seconds: u64,
    action: Action,
    state: State,
    created_at_ms: u64,
    due_at_ms: u64,
    fired_at_ms: Option<u64>,
    finished_at_ms: Option<u64>,
    error: Option<String>,
}

enum Transition {
    Claim,
    Complete,
    Cancel,
    #[allow(dead_code)] // Used by deadline recovery.
    Expire(&'static str),
    Fail(&'static str),
}

#[derive(Debug, Serialize)]
struct JobError {
    error: &'static str,
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<State>,
}

impl JobError {
    fn new(code: &'static str, error: &'static str) -> Self {
        Self {
            error,
            code,
            state: None,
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

#[derive(Default)]
struct Registry {
    records: HashMap<String, Entry>,
    stopping: bool,
    playback_active: bool,
}

struct Entry {
    job: Job,
    deadline: Instant,
}

impl Registry {
    fn submit(&mut self, delay_seconds: u64, action: Action, now_ms: u64) -> Result<Job, JobError> {
        if self.stopping {
            return Err(JobError::stopping());
        }
        if !(1..=MAX_DELAY_SECONDS).contains(&delay_seconds) {
            return Err(JobError::invalid(
                "delay_seconds must be an integer from 1 through 86400",
            ));
        }
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(delay_seconds))
            .ok_or_else(|| JobError::invalid("job deadline is out of range"))?;
        let due_at_ms = delay_seconds
            .checked_mul(1_000)
            .and_then(|delay_ms| now_ms.checked_add(delay_ms))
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
        let job = &self.records.get(id).ok_or_else(JobError::not_found)?.job;
        match job.state {
            State::Pending => self.transition(id, Transition::Cancel, epoch_ms()?),
            State::Cancelled => Ok(job.clone()),
            state => Err(JobError {
                state: Some(state),
                ..JobError::new("too_late", "too late to cancel job")
            }),
        }
    }

    fn transition(
        &mut self,
        id: &str,
        transition: Transition,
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
                return Ok(job.clone());
            }
            (State::Pending, Transition::Cancel) => job.state = State::Cancelled,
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

    fn next_pending(&self) -> Option<&Entry> {
        self.records
            .values()
            .filter(|entry| entry.job.state == State::Pending)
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
    Submit { delay_seconds: u64, action: Action },
    Get { id: String },
    List {},
    Cancel { id: String },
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

#[derive(Default)]
pub(super) struct Queue {
    registry: Mutex<Registry>,
    changed: Condvar,
}

impl Queue {
    /// Install the worker, with startup gated on the daemon publishing its identity.
    pub(super) fn start(
        self: &Arc<Self>,
        play: impl FnMut(Action) -> Result<(), &'static str> + Send + 'static,
    ) -> io::Result<mpsc::Sender<()>> {
        let (ready, wait) = mpsc::channel();
        let queue = Arc::clone(self);
        std::thread::Builder::new()
            .name("gev-jobs".into())
            .spawn(move || {
                if wait.recv().is_ok() {
                    queue.run(play);
                }
            })?;
        Ok(ready)
    }

    fn run(&self, mut play: impl FnMut(Action) -> Result<(), &'static str>) {
        let mut registry = self.registry.lock().unwrap();
        while !registry.stopping {
            let Some(entry) = registry.next_pending() else {
                registry = self.changed.wait(registry).unwrap();
                continue;
            };
            let remaining = entry.deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                (registry, _) = self.changed.wait_timeout(registry, remaining).unwrap();
                continue;
            }

            let fired_at_ms = epoch_ms().unwrap_or(entry.job.created_at_ms);
            let id = entry.job.id.clone();
            let job = registry
                .transition(&id, Transition::Claim, fired_at_ms)
                .expect("the worker selected a pending job under the registry lock");
            registry.playback_active = true;
            drop(registry);

            let transition = match play(job.action) {
                Ok(()) => Transition::Complete,
                Err(reason) => Transition::Fail(reason),
            };
            registry = self.registry.lock().unwrap();
            let finished_at_ms = epoch_ms().unwrap_or(fired_at_ms);
            registry
                .transition(&id, transition, finished_at_ms)
                .expect("the running job is retained and prevents shutdown during playback");
            registry.playback_active = false;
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
            self.changed.notify_one();
            pending
        } else {
            0
        };
        (claim, pending)
    }

    pub(super) fn handle_control(&self, raw: &[u8], job: &Value) -> Value {
        let reply = parse_request(raw, job).and_then(|request| {
            let mut registry = self.registry.lock().unwrap();
            match request {
                Request::Submit {
                    delay_seconds,
                    action,
                } => {
                    let job = registry.submit(delay_seconds, action, epoch_ms()?)?;
                    self.changed.notify_one();
                    Ok(Reply::Job(job))
                }
                Request::Get { id } => registry.get(&id).map(Reply::Job),
                Request::List {} => Ok(Reply::Jobs(registry.list())),
                Request::Cancel { id } => {
                    let job = registry.cancel(&id)?;
                    self.changed.notify_one();
                    Ok(Reply::Job(job))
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
mod tests {
    use super::*;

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
            .start(move |action| {
                playing.send(action).map_err(|_| "stub observer closed")?;
                playback
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap_or(Err("stub timed out"))
            })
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
