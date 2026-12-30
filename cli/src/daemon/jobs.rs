use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use gev_ai::ailog::new_session_id;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const CAPACITY: usize = 256;
const MAX_DELAY_SECONDS: u64 = 86_400;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Tada,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Pending,
    Running,
    Done,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Job {
    id: String,
    delay_seconds: u64,
    action: Action,
    state: State,
    created_at_ms: u64,
    due_at_ms: u64,
    fired_at_ms: Option<u64>,
    finished_at_ms: Option<u64>,
    error: Option<&'static str>,
}

// The scheduler will use these transitions. Submit and get leave jobs pending.
#[allow(dead_code)]
enum Transition {
    Claim,
    Complete,
    Cancel,
    Expire(&'static str),
    Fail(&'static str),
}

#[derive(Debug, Serialize)]
struct JobError {
    error: &'static str,
    code: &'static str,
}

impl JobError {
    fn invalid(error: &'static str) -> Self {
        Self {
            error,
            code: "invalid_job",
        }
    }

    fn stopping() -> Self {
        Self {
            error: "the AI daemon is stopping",
            code: "stopping",
        }
    }

    fn not_found() -> Self {
        Self {
            error: "unknown job ID",
            code: "not_found",
        }
    }
}

#[derive(Default)]
pub(super) struct Registry {
    records: HashMap<String, Job>,
    stopping: bool,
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
                .filter_map(|(id, job)| job.finished_at_ms.map(|finished| (finished, id)))
                .min()
                .map(|(_, id)| id.clone())
                .ok_or(JobError {
                    error: "the job registry is full",
                    code: "capacity",
                })?;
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
        self.records.insert(job.id.clone(), job.clone());
        Ok(job)
    }

    fn get(&self, id: &str) -> Result<Job, JobError> {
        self.records
            .get(id)
            .cloned()
            .ok_or_else(JobError::not_found)
    }

    #[allow(dead_code)] // Used by cancellation and the scheduler when those are enabled.
    fn transition(
        &mut self,
        id: &str,
        transition: Transition,
        now_ms: u64,
    ) -> Result<Job, JobError> {
        if self.stopping {
            return Err(JobError::stopping());
        }
        let job = self.records.get_mut(id).ok_or_else(JobError::not_found)?;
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
                job.error = Some(reason);
            }
            _ => return Err(JobError::invalid("invalid job state transition")),
        }
        job.finished_at_ms = Some(now_ms);
        Ok(job.clone())
    }

    pub(super) fn begin_shutdown(&mut self) -> usize {
        self.stopping = true;
        self.records
            .values()
            .filter(|job| job.state == State::Pending)
            .count()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    // The control handler checks compatibility before dispatching.
    #[serde(rename = "version")]
    _version: u16,
    job: Request,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Submit { delay_seconds: u64, action: Action },
    Get { id: String },
}

fn parse_request(raw: &[u8], job: &Value) -> Result<Request, JobError> {
    match job.get("op").and_then(Value::as_str) {
        Some("submit" | "get") => {}
        Some(_) => {
            return Err(JobError {
                error: "unsupported job operation",
                code: "unsupported_operation",
            });
        }
        None => return Err(JobError::invalid("a job operation is required")),
    }
    // Deserialize the original frame to reject both unknown and duplicate fields.
    let envelope: Envelope = serde_json::from_slice(raw)
        .map_err(|_| JobError::invalid("invalid fields for this job operation"))?;
    if matches!(&envelope.job, Request::Get { id } if id.is_empty()) {
        return Err(JobError::invalid("a job ID is required"));
    }
    Ok(envelope.job)
}

fn epoch_ms() -> Result<u64, JobError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .ok_or_else(|| JobError::invalid("job creation time is out of range"))
}

pub(super) fn handle_control(registry: &Mutex<Registry>, raw: &[u8], job: &Value) -> Value {
    let reply = parse_request(raw, job).and_then(|request| {
        let mut registry = registry.lock().unwrap();
        match request {
            Request::Submit {
                delay_seconds,
                action,
            } => registry.submit(delay_seconds, action, epoch_ms()?),
            Request::Get { id } => registry.get(&id),
        }
    });
    match reply {
        Ok(job) => json!({ "job": job }),
        Err(error) => json!(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_job_requests_before_mutating_the_registry() {
        let registry = Mutex::new(Registry::default());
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
        ] {
            let raw =
                serde_json::to_vec(&json!({"version": super::super::VERSION, "job": job})).unwrap();
            let reply = handle_control(&registry, &raw, &job);
            assert_eq!(reply["code"], "invalid_job", "{job}: {reply}");
        }

        let version = super::super::VERSION;
        let duplicate = format!(
            r#"{{"version":{version},"job":{{"op":"submit","delay_seconds":1,"delay_seconds":2,"action":"tada"}}}}"#
        );
        let parsed: Value = serde_json::from_str(&duplicate).unwrap();
        assert_eq!(
            handle_control(&registry, duplicate.as_bytes(), &parsed["job"])["code"],
            "invalid_job"
        );
        let mixed = json!({
            "version": version,
            "daemon_shutdown": true,
            "job": {"op": "submit", "delay_seconds": 1, "action": "tada"}
        });
        assert_eq!(
            handle_control(
                &registry,
                &serde_json::to_vec(&mixed).unwrap(),
                &mixed["job"]
            )["code"],
            "invalid_job"
        );
        for op in ["list", "cancel", "other"] {
            let frame = json!({"version": version, "job": {"op": op}});
            assert_eq!(
                handle_control(
                    &registry,
                    &serde_json::to_vec(&frame).unwrap(),
                    &frame["job"]
                )["code"],
                "unsupported_operation"
            );
        }

        let mut registry = registry.into_inner().unwrap();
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
                pending.error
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
                running.error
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
                done.error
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
                expired.error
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
                cancelled.error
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
                failed.error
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
