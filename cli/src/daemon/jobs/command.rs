use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

use gev_ai::client::AiConfig;
use gev_ai::exec::ExecScope;
use gev_ai::schedule::{
    ScheduleAction, ScheduleError, ScheduleReceipt, ScheduleRequest, ScheduleSubmitter,
    ScheduleTrigger,
};
use serde_json::Value;

use super::{agent::REPORT_DIR, AgentJob, Envelope, Payload, Reply, Request, ShellJob};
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
    let schedule = match parse_add(args) {
        Ok(schedule) => schedule,
        Err(reason) => {
            eprintln!("gev: {reason}");
            return usage();
        }
    };
    let result = (|| {
        let path = config_path().map_err(ClientError::Transport)?;
        let root = path
            .parent()
            .ok_or_else(|| ClientError::Refused("no AI configuration root".into()))?;
        let (trigger, action) = schedule.into_parts();
        let payload = match action {
            ScheduleAction::Tada => Payload::Tada,
            ScheduleAction::Command(command) => {
                Payload::Shell(ShellJob::direct(root, command).map_err(ClientError::Refused)?)
            }
            ScheduleAction::Prompt(_) => {
                return Err(ClientError::Refused(
                    "agent jobs are submitted through the schedule tool".into(),
                ))
            }
        };
        submit(&path, trigger, payload, None, None)
    })();
    match result {
        Ok(receipt) => {
            println!("gev: {receipt}");
            0
        }
        Err(error) => error.report(),
    }
}

pub(crate) fn submitter(
    ai_path: &Path,
    config: &AiConfig,
    scope: Option<&ExecScope>,
) -> ScheduleSubmitter {
    let path = config_root(ai_path).map(|root| root.join("ai.toml"));
    let shell_context = scope
        .filter(|_| config.capabilities.shell)
        .map(|scope| (scope.clone(), config.clone()));
    Arc::new(move |schedule, origin_session_id, cancelled| {
        let path = path
            .as_ref()
            .map_err(|error| io::Error::new(error.kind(), error.to_string()))?
            .clone();
        let (trigger, action) = schedule.into_parts();
        let payload = match (action, &shell_context) {
            (ScheduleAction::Tada, _) => Ok(Payload::Tada),
            (ScheduleAction::Command(command), Some((scope, config))) => Ok(Payload::Shell(
                ShellJob::from_scope(command, scope, config, Some(config.profile_name.clone())),
            )),
            (ScheduleAction::Prompt(prompt), Some((scope, config))) => {
                Ok(Payload::Agent(AgentJob::from_scope(prompt, scope, config)))
            }
            (_, None) => Err(ScheduleError::Failed(
                "scheduling a command or agent turn requires SHELL and a resolved shell".into(),
            )),
        };
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("gev-schedule-submit".into())
            .spawn(move || {
                let result = payload.and_then(|payload| {
                    submit(
                        &path,
                        trigger,
                        payload,
                        origin_session_id.clone(),
                        Some(&cancelled),
                    )
                    .map_err(|error| match error {
                        ClientError::Unconfirmed(reason) => ScheduleError::Unconfirmed(reason),
                        other => ScheduleError::Failed(other.to_string()),
                    })
                });
                let _ = send.send(result);
            })?;
        Ok(receive)
    })
}

fn submit(
    path: &Path,
    trigger: ScheduleTrigger,
    payload: Payload,
    origin_session_id: Option<String>,
    cancelled: Option<&AtomicBool>,
) -> Result<ScheduleReceipt, ClientError> {
    let (delay_seconds, interval_seconds, max_runs) = match trigger {
        ScheduleTrigger::Once { delay } => (Some(delay), None, None),
        ScheduleTrigger::Every { interval, max_runs } => (None, Some(interval), max_runs),
    };
    let (action, shell, agent) = payload.into_parts();
    let job = Request::Submit {
        delay_seconds,
        interval_seconds,
        max_runs,
        action,
        shell,
        agent,
        origin_session_id,
    };
    match send_request(path, job, cancelled)? {
        Reply::Job(job) => Ok(ScheduleReceipt {
            trigger: job.trigger(),
            action: job.action,
            job_id: job.id,
        }),
        Reply::Jobs(_) => Err(ClientError::Unconfirmed("unexpected job response".into())),
    }
}

fn list() -> i32 {
    let path = match config_path() {
        Ok(path) => path,
        Err(error) => return report_error(error),
    };
    let report_dir = path.with_file_name(REPORT_DIR);
    let jobs = match send_request(&path, Request::List {}, None) {
        Ok(Reply::Jobs(jobs)) => jobs,
        Ok(Reply::Job(_)) => return report_error(invalid("unexpected job list response")),
        Err(error) => return error.report(),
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
        let action = job.action;
        let timing = match job.trigger() {
            ScheduleTrigger::Once { delay } => format!("after {delay}s"),
            trigger => trigger.to_string(),
        };
        let error = job
            .error
            .map_or_else(String::new, |reason| format!(" · error {reason}"));
        println!(
            "id {} · {timing} · {action} · {} · created_at_ms {} · due_at_ms {} · fired_at_ms {fired} · finished_at_ms {finished}{error}",
            job.id, job.state.as_str(), job.created_at_ms, job.due_at_ms
        );
        if let Some(repeat) = job.repeat {
            let cancelling = if repeat.cancel_requested && job.state == super::State::Running {
                " · cancellation requested"
            } else {
                ""
            };
            println!("  attempts {}{cancelling}", repeat.runs);
        }
        if let Some(origin) = &job.origin_session_id {
            println!("  origin session {origin}");
        }
        if let Some(run) = job.runs.last() {
            let incomplete = if run.incomplete { " · incomplete" } else { "" };
            println!(
                "  latest session {} · run {} · run state {}{}",
                run.session_id,
                run.run_number,
                run.state.as_str(),
                incomplete
            );
            if let Some(error) = &run.recording_error {
                println!("  recording error {error}");
            }
        } else if let Some(result) = &job.last_run {
            if let (Some(session), Some(number)) = (&result.session_id, result.run_number) {
                let state = super::shell::run_state_for(result);
                println!(
                    "  latest session {session} · run {number} · run state {}",
                    state.as_str()
                );
            }
        }
        if let Some(result) = job.last_run {
            let code = result
                .exit_code
                .map_or_else(String::new, |code| format!(" · exit {code}"));
            let reason = result
                .error
                .filter(|reason| !error.ends_with(reason))
                .map_or_else(String::new, |reason| format!(" · {reason}"));
            println!("  last run {}{code}{reason}", result.outcome);
            if let Some(error) = result.recording_error {
                println!("  recording error {error}");
            }
            if let Some(file) = result.report_file {
                println!("  report {}", report_dir.join(file).display());
            }
            if !result.output.is_empty() {
                let label = if result.truncated {
                    "output tail"
                } else {
                    "output"
                };
                println!("  {label}\n{}", result.output);
            }
        }
    }
    0
}

fn cancel(id: &str) -> i32 {
    match request(Request::Cancel { id: id.into() }) {
        Ok(Reply::Job(job)) => {
            let status = if job.state == super::State::Running {
                "cancellation requested"
            } else {
                "cancelled"
            };
            println!("gev: {status} · id {}", job.id);
            0
        }
        Ok(Reply::Jobs(_)) => report_error(invalid("unexpected job cancel response")),
        Err(exit) => exit,
    }
}

fn usage() -> i32 {
    eprintln!("usage: gev jobs [add (--in <delay> | --every <interval> [--max-runs <count>]) (--sound tada | --run <command>) | cancel <id>]");
    2
}

fn parse_add(args: &[OsString]) -> Result<ScheduleRequest, &'static str> {
    let mut action = None;
    let mut delay = None;
    let mut interval = None;
    let mut max_runs = None;
    let mut pairs = args.chunks_exact(2);
    for pair in &mut pairs {
        let value = pair[1]
            .to_str()
            .ok_or("job arguments must be valid UTF-8")?;
        match pair[0].to_str() {
            Some("--in") if delay.is_none() && interval.is_none() => {
                delay = Some(parse_duration(value)?)
            }
            Some("--every") if delay.is_none() && interval.is_none() => {
                interval = Some(parse_duration(value)?)
            }
            Some("--max-runs") if max_runs.is_none() => {
                max_runs = Some(parse_digits(value).ok_or("invalid --max-runs")?)
            }
            Some("--sound") if action.is_none() && value == "tada" => {
                action = Some(ScheduleAction::Tada)
            }
            Some("--run") if action.is_none() => {
                action = Some(ScheduleAction::Command(value.into()))
            }
            _ => return Err("unexpected or duplicate job argument"),
        }
    }
    if !pairs.remainder().is_empty() {
        return Err("job option requires a value");
    }
    let trigger = match (delay, interval, max_runs) {
        (Some(delay), None, None) => ScheduleTrigger::Once { delay },
        (None, Some(interval), max_runs) => ScheduleTrigger::Every { interval, max_runs },
        _ => {
            return Err("specify exactly one of --in or --every, with --max-runs only for --every")
        }
    };
    ScheduleRequest::with_trigger(trigger, action.ok_or("specify --sound tada or --run")?)
}

fn parse_duration(value: &str) -> Result<u64, &'static str> {
    fn seconds(value: &str) -> Option<u64> {
        let (digits, unit) = value.split_at_checked(value.len().checked_sub(1)?)?;
        let multiplier = match unit {
            "s" => 1,
            "m" => 60,
            "h" => 3_600,
            _ => return None,
        };
        parse_digits(digits)?.checked_mul(multiplier)
    }
    seconds(value).ok_or("expected digits followed by s, m or h, for 1 through 86400 seconds")
}

fn parse_digits(value: &str) -> Option<u64> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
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
