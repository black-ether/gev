use std::collections::hash_map::Entry as MapEntry;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gev_ai::persist::{acquire_lock_guard, transact_bytes, LockGuard, PersistError, TransactOpts};
use gev_ai::schedule::validate_delay;
use serde::{Deserialize, Serialize};

use super::{due_at, Entry, Job, Registry, State, Transition, CAPACITY};

const SCHEMA_VERSION: u64 = 1;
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
        if saved.schema_version != SCHEMA_VERSION {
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
        let mut repairs = Vec::new();
        for job in saved.jobs {
            validate(&job)
                .map_err(|reason| self.diagnostic(format!("job {:?}: {reason}", job.id)))?;
            let deadline = match job.state {
                State::Pending if now.saturating_sub(job.due_at_ms) >= EXPIRY_MS => {
                    repairs.push((
                        job.id.clone(),
                        Transition::Expire("expired while daemon was stopped"),
                    ));
                    instant
                }
                State::Pending => instant
                    .checked_add(Duration::from_millis(job.due_at_ms.saturating_sub(now)))
                    .ok_or_else(|| {
                        self.diagnostic(format!("job {:?}: deadline is out of range", job.id))
                    })?,
                State::Running => {
                    repairs.push((
                        job.id.clone(),
                        Transition::Fail("interrupted; playback outcome unknown"),
                    ));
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
        if !repairs.is_empty() {
            for (id, transition) in repairs {
                registry
                    .transition(&id, transition, now)
                    .expect("validated job recovery transition");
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
        transact_bytes(&self.path, &TransactOpts::default(), |_| {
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

fn validate(job: &Job) -> Result<(), &'static str> {
    if job.id.is_empty() {
        return Err("job ID is required");
    }
    if validate_delay(job.delay_seconds).is_err()
        || due_at(job.created_at_ms, job.delay_seconds) != Some(job.due_at_ms)
    {
        return Err("invalid delay or due time");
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
        State::Cancelled => !fired && finished,
        State::Failed => finished && failed,
    };
    if !valid || (job.state != State::Failed && job.error.is_some()) {
        return Err("invalid state, timestamps or failure reason");
    }
    Ok(())
}
