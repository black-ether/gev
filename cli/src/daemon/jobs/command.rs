use std::ffi::OsString;
use std::io;

use serde_json::Value;

use super::{Action, Envelope, Reply, Request, MAX_DELAY_SECONDS};
use crate::daemon::{
    connect_control_request, endpoint_absent, incompatible_daemon, invalid, read_frame,
    report_error, write_frame, VERSION, VERSION_REFUSAL,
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
    let delay_seconds = match args {
        [a, delay, b, sound] if a == "--in" && b == "--sound" && sound == "tada" => delay,
        [a, sound, b, delay] if a == "--sound" && b == "--in" && sound == "tada" => delay,
        _ => return usage(),
    };
    let Some(delay_seconds) = delay_seconds.to_str().and_then(parse_delay) else {
        eprintln!("gev: --in expects digits followed by s, m or h, for 1 through 86400 seconds");
        return 2;
    };
    match request(Request::Submit {
        delay_seconds,
        action: Action::Tada,
    }) {
        Ok(Reply::Job(job)) => {
            println!(
                "gev: scheduled · tada in {}s · id {}",
                job.delay_seconds, job.id
            );
            0
        }
        Ok(Reply::Jobs(_)) => unconfirmed(&"unexpected job response"),
        Err(exit) => exit,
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

fn parse_delay(value: &str) -> Option<u64> {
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
    (1..=MAX_DELAY_SECONDS)
        .contains(&seconds)
        .then_some(seconds)
}

fn request(job: Request) -> Result<Reply, i32> {
    let submit = matches!(job, Request::Submit { .. });
    let mut stream = match connect_control_request(submit) {
        Ok(stream) => stream,
        Err(error) if !submit && endpoint_absent(&error) => {
            eprintln!("gev: AI daemon is not running");
            return Err(1);
        }
        Err(error) => return Err(report_error(error)),
    };
    let frame = Envelope {
        version: VERSION,
        job,
    };
    let result: io::Result<Value> =
        write_frame(&mut stream, &frame).and_then(|()| read_frame(&mut stream));
    let reply = match result {
        Ok(reply) => reply,
        Err(error) if submit => return Err(unconfirmed(&error)),
        Err(error) => return Err(report_error(error)),
    };
    match reply.get("error").and_then(Value::as_str) {
        Some(VERSION_REFUSAL) => return Err(report_error(incompatible_daemon())),
        Some(reason) => {
            if let Some(id) = reply.get("id").and_then(Value::as_str) {
                eprintln!("gev: {reason} (id {id})");
            } else if let Some(state) = reply.get("state").and_then(Value::as_str) {
                eprintln!("gev: {reason} (state {state})");
            } else {
                eprintln!("gev: {reason}");
            }
            return Err(1);
        }
        None => {}
    }
    serde_json::from_value(reply).map_err(|error| {
        if submit {
            unconfirmed(&error)
        } else {
            report_error(error.into())
        }
    })
}

fn unconfirmed(error: &dyn std::fmt::Display) -> i32 {
    eprintln!("gev: scheduling could not be confirmed ({error}). Run `gev jobs` to list jobs.");
    1
}
