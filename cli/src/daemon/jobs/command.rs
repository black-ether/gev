use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

use gev_ai::schedule::{ScheduleError, ScheduleReceipt, ScheduleRequest, ScheduleSubmitter};
use serde_json::Value;

use super::{Action, Envelope, Reply, Request};
use crate::daemon::{
    config_path, config_root, connect_control_request, endpoint_absent, incompatible_daemon,
    invalid, read_frame, report_error, write_frame, VERSION, VERSION_REFUSAL,
};

pub(crate) fn run(args: &[OsString]) -> i32 {
    match args {
        [] => list(),
        [op, rest @ ..] if op == "add" => add(rest),
        [op, id] if op == "cancel" => match id.to_str().filter(|id| !id.is_empty()) {
            Some(id) => cancel(id),
            None => usage(),
        },
        _ => usage(),
    }
}

fn add(args: &[OsString]) -> i32 {
    let (delay, sound) = match args {
        [a, delay, b, sound] if a == "--in" && b == "--sound" => (delay, sound),
        [a, sound, b, delay] if a == "--sound" && b == "--in" => (delay, sound),
        _ => return usage(),
    };
    let Some(action) = sound.to_str().and_then(|sound| sound.parse().ok()) else {
        return usage();
    };
    let Some(schedule) = delay.to_str().and_then(|delay| parse_delay(delay, action)) else {
        eprintln!("gev: --in expects digits followed by s, m or h, for 1 through 86400 seconds");
        return 2;
    };
    let result = config_path()
        .map_err(ClientError::Transport)
        .and_then(|path| submit(&path, schedule, None));
    match result {
        Ok(receipt) => {
            println!("{}", receipt_line(&receipt));
            0
        }
        Err(error) => error.report(),
    }
}

pub(crate) fn receipt_line(receipt: &ScheduleReceipt) -> String {
    format!(
        "gev: scheduled · tada in {}s · id {}",
        receipt.delay_seconds, receipt.job_id
    )
}

pub(crate) fn submitter(ai_path: &Path) -> ScheduleSubmitter {
    let path = config_root(ai_path).map(|root| root.join("ai.toml"));
    Arc::new(move |schedule, cancelled| {
        let path = path
            .as_ref()
            .map_err(|error| io::Error::new(error.kind(), error.to_string()))?
            .clone();
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("gev-schedule-submit".into())
            .spawn(move || {
                let result =
                    submit(&path, schedule, Some(&cancelled)).map_err(|error| match error {
                        ClientError::Unconfirmed(reason) => ScheduleError::Unconfirmed(reason),
                        other => ScheduleError::Failed(other.to_string()),
                    });
                let _ = send.send(result);
            })?;
        Ok(receive)
    })
}

fn submit(
    path: &Path,
    schedule: ScheduleRequest,
    cancelled: Option<&AtomicBool>,
) -> Result<ScheduleReceipt, ClientError> {
    let job = Request::Submit {
        delay_seconds: schedule.delay_seconds(),
        action: schedule.action(),
    };
    match send_request(path, job, cancelled)? {
        Reply::Job(job) => Ok(ScheduleReceipt {
            job_id: job.id,
            delay_seconds: job.delay_seconds,
        }),
        Reply::Jobs(_) => Err(ClientError::Unconfirmed("unexpected job response".into())),
    }
}

fn list() -> i32 {
    let jobs = match request(Request::List {}) {
        Ok(Reply::Jobs(jobs)) => jobs,
        Ok(Reply::Job(_)) => return report_error(invalid("unexpected job list response")),
        Err(exit) => return exit,
    };
    if jobs.is_empty() {
        println!("gev: no jobs");
    }
    for job in jobs {
        let fired = job
            .fired_at_ms
            .map_or_else(|| "-".into(), |ms| ms.to_string());
        let finished = job
            .finished_at_ms
            .map_or_else(|| "-".into(), |ms| ms.to_string());
        let action = match job.action {
            Action::Tada => "tada",
        };
        let error = job
            .error
            .map_or_else(String::new, |reason| format!(" · error {reason}"));
        println!(
            "id {} · after {}s · {action} · {} · created_at_ms {} · due_at_ms {} · fired_at_ms {fired} · finished_at_ms {finished}{error}",
            job.id, job.delay_seconds, job.state.as_str(), job.created_at_ms, job.due_at_ms
        );
    }
    0
}

fn cancel(id: &str) -> i32 {
    match request(Request::Cancel { id: id.into() }) {
        Ok(Reply::Job(job)) => {
            println!("gev: cancelled · id {}", job.id);
            0
        }
        Ok(Reply::Jobs(_)) => report_error(invalid("unexpected job cancel response")),
        Err(exit) => exit,
    }
}

fn usage() -> i32 {
    eprintln!("usage: gev jobs [add --in <delay> --sound tada | cancel <id>]");
    2
}

fn parse_delay(value: &str, action: Action) -> Option<ScheduleRequest> {
    let (digits, unit) = value.split_at_checked(value.len().checked_sub(1)?)?;
    let multiplier = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3_600,
        _ => return None,
    };
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let seconds = digits.parse::<u64>().ok()?.checked_mul(multiplier)?;
    ScheduleRequest::new(seconds, action).ok()
}

fn request(job: Request) -> Result<Reply, i32> {
    let path = config_path().map_err(report_error)?;
    send_request(&path, job, None).map_err(ClientError::report)
}

enum ClientError {
    Transport(io::Error),
    Refused(String),
    Stopped,
    Cancelled,
    Unconfirmed(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(error) => error.fmt(f),
            Self::Refused(reason) | Self::Unconfirmed(reason) => f.write_str(reason),
            Self::Stopped => f.write_str("AI daemon is not running"),
            Self::Cancelled => f.write_str("scheduling was cancelled before sending"),
        }
    }
}

impl ClientError {
    fn report(self) -> i32 {
        match self {
            Self::Transport(error) => return report_error(error),
            Self::Unconfirmed(reason) => {
                eprintln!("gev: scheduling could not be confirmed ({reason}). Run `gev jobs` to list jobs.");
            }
            other => eprintln!("gev: {other}"),
        }
        1
    }
}

fn send_request(
    path: &Path,
    job: Request,
    cancelled: Option<&AtomicBool>,
) -> Result<Reply, ClientError> {
    let cancelled = || cancelled.is_some_and(|latch| latch.load(Ordering::Acquire));
    if cancelled() {
        return Err(ClientError::Cancelled);
    }
    let submit = matches!(job, Request::Submit { .. });
    let mut stream = match connect_control_request(path, submit) {
        Ok(stream) => stream,
        Err(error) if !submit && endpoint_absent(&error) => {
            return Err(ClientError::Stopped);
        }
        Err(error) => return Err(ClientError::Transport(error)),
    };
    if cancelled() {
        return Err(ClientError::Cancelled);
    }
    let frame = Envelope {
        version: VERSION,
        job,
    };
    let receive_error = |error: io::Error| {
        if submit {
            ClientError::Unconfirmed(error.to_string())
        } else {
            ClientError::Transport(error)
        }
    };
    write_frame(&mut stream, &frame).map_err(receive_error)?;
    let reply: Value = read_frame(&mut stream).map_err(receive_error)?;
    if let Some(reason) = reply.get("error").and_then(Value::as_str) {
        if reason == VERSION_REFUSAL {
            return Err(ClientError::Transport(incompatible_daemon()));
        }
        let reason = if let Some(id) = reply.get("id").and_then(Value::as_str) {
            format!("{reason} (id {id})")
        } else if let Some(state) = reply.get("state").and_then(Value::as_str) {
            format!("{reason} (state {state})")
        } else {
            reason.into()
        };
        if submit && reply.get("code").and_then(Value::as_str) == Some("commit_unconfirmed") {
            return Err(ClientError::Unconfirmed(reason));
        }
        return Err(ClientError::Refused(reason));
    }
    serde_json::from_value(reply).map_err(|error| receive_error(error.into()))
}
