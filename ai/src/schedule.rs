//! The native schedule tool's arguments and host submission contract.

use std::sync::{atomic::AtomicBool, mpsc, Arc};

use serde::{Deserialize, Serialize};

pub const MIN_DELAY_SECONDS: u64 = 1;
pub const MAX_DELAY_SECONDS: u64 = 86_400;
pub const DEFAULT_SCHEDULE_TOOL: bool = true;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", try_from = "String")]
pub enum ScheduleAction {
    Tada,
}

impl TryFrom<String> for ScheduleAction {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl std::str::FromStr for ScheduleAction {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "tada" => Ok(Self::Tada),
            _ => Err("action must be tada"),
        }
    }
}

pub fn validate_delay(seconds: u64) -> Result<u64, &'static str> {
    if (MIN_DELAY_SECONDS..=MAX_DELAY_SECONDS).contains(&seconds) {
        Ok(seconds)
    } else {
        Err("delay must be an integer from 1 through 86400 seconds")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduleRequest {
    delay_seconds: u64,
    action: ScheduleAction,
}

impl ScheduleRequest {
    pub fn new(delay_seconds: u64, action: ScheduleAction) -> Result<Self, &'static str> {
        Ok(Self {
            delay_seconds: validate_delay(delay_seconds)?,
            action,
        })
    }

    pub fn delay_seconds(self) -> u64 {
        self.delay_seconds
    }

    pub fn action(self) -> ScheduleAction {
        self.action
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleReceipt {
    pub job_id: String,
    pub delay_seconds: u64,
}

#[derive(Debug)]
pub enum ScheduleError {
    Failed(String),
    Unconfirmed(String),
}

pub type ScheduleResult = Result<ScheduleReceipt, ScheduleError>;

/// The host starts a bounded submission worker and returns its result receiver.
/// The worker checks the cancellation flag before sending any request.
pub type ScheduleSubmitter = Arc<
    dyn Fn(ScheduleRequest, Arc<AtomicBool>) -> std::io::Result<mpsc::Receiver<ScheduleResult>>
        + Send
        + Sync,
>;
