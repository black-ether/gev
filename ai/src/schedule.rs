//! The native schedule tool's arguments and host submission contract.

use std::sync::{atomic::AtomicBool, mpsc, Arc};

use serde::{Deserialize, Serialize};

pub const MIN_DELAY_SECONDS: u64 = 1;
pub const MAX_DELAY_SECONDS: u64 = 86_400;
pub const MAX_RUNS: u64 = 1_000;
pub const MAX_COMMAND_BYTES: usize = 8 * 1024;
pub const MAX_PROMPT_BYTES: usize = 32 * 1024;
pub const DEFAULT_SCHEDULE_TOOL: bool = true;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleAction {
    Tada,
    Command(String),
    Prompt(String),
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", try_from = "String")]
pub enum ScheduleKind {
    Tada,
    Shell,
    Agent,
}

impl TryFrom<String> for ScheduleKind {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "tada" => Ok(Self::Tada),
            "shell" => Ok(Self::Shell),
            "agent" => Ok(Self::Agent),
            _ => Err("unknown job action"),
        }
    }
}

impl std::fmt::Display for ScheduleKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Tada => "tada",
            Self::Shell => "shell",
            Self::Agent => "agent",
        })
    }
}

pub fn validate_command(command: &str) -> Result<(), &'static str> {
    if command.trim().is_empty() || command.contains('\0') || command.len() > MAX_COMMAND_BYTES {
        return Err("command must contain text, contain no NUL, and fit in 8192 UTF-8 bytes");
    }
    Ok(())
}

pub fn validate_prompt(prompt: &str) -> Result<(), &'static str> {
    if prompt.trim().is_empty() || prompt.contains('\0') || prompt.len() > MAX_PROMPT_BYTES {
        return Err("prompt must contain text, contain no NUL, and fit in 32768 UTF-8 bytes");
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScheduleTrigger {
    Once { delay: u64 },
    Every { interval: u64, max_runs: Option<u64> },
}

impl ScheduleTrigger {
    pub fn seconds(self) -> u64 {
        match self {
            Self::Once { delay } => delay,
            Self::Every { interval, .. } => interval,
        }
    }

    pub fn validate(self) -> Result<(), &'static str> {
        validate_delay(self.seconds())?;
        if let Self::Every { max_runs: Some(limit), .. } = self {
            if !(1..=MAX_RUNS).contains(&limit) {
                return Err("max_runs must be an integer from 1 through 1000");
            }
        }
        Ok(())
    }
}

impl std::fmt::Display for ScheduleTrigger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Once { delay } => write!(f, "in {delay}s"),
            Self::Every { interval, max_runs } => {
                write!(f, "every {interval}s")?;
                if let Some(limit) = max_runs {
                    write!(f, " · up to {limit} runs")?;
                }
                Ok(())
            }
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleRequest {
    trigger: ScheduleTrigger,
    action: ScheduleAction,
}

impl ScheduleRequest {
    pub fn new(delay_seconds: u64, action: ScheduleAction) -> Result<Self, &'static str> {
        Self::with_trigger(ScheduleTrigger::Once { delay: delay_seconds }, action)
    }

    pub fn with_trigger(trigger: ScheduleTrigger, action: ScheduleAction) -> Result<Self, &'static str> {
        trigger.validate()?;
        match &action {
            ScheduleAction::Tada => {}
            ScheduleAction::Command(command) => validate_command(command)?,
            ScheduleAction::Prompt(prompt) => validate_prompt(prompt)?,
        }
        Ok(Self { trigger, action })
    }

    pub fn delay_seconds(&self) -> u64 {
        self.trigger.seconds()
    }

    pub(crate) fn requires_shell(&self) -> bool {
        !matches!(self.action, ScheduleAction::Tada)
    }

    pub fn into_parts(self) -> (ScheduleTrigger, ScheduleAction) {
        (self.trigger, self.action)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleReceipt {
    pub job_id: String,
    pub trigger: ScheduleTrigger,
    pub action: ScheduleKind,
}

impl std::fmt::Display for ScheduleReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "scheduled · {} {} · id {}", self.action, self.trigger, self.job_id)
    }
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
    dyn Fn(ScheduleRequest, Option<String>, Arc<AtomicBool>) -> std::io::Result<mpsc::Receiver<ScheduleResult>>
        + Send
        + Sync,
>;
