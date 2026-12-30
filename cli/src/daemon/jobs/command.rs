use std::ffi::OsString;
use std::io;

use serde_json::Value;

use super::{Action, Envelope, Job, Request, MAX_DELAY_SECONDS};
use crate::daemon::{
    connect_control_request, incompatible_daemon, read_frame, report_error, write_frame, VERSION,
    VERSION_REFUSAL,
};

pub(crate) fn run(args: &[OsString]) -> i32 {
    let Some(("add", args)) = args
        .split_first()
        .and_then(|(op, args)| Some((op.to_str()?, args)))
    else {
        return usage();
    };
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
        Ok(mut reply) => match serde_json::from_value::<Job>(reply["job"].take()) {
            Ok(job) => {
                println!(
                    "gev: scheduled · tada in {}s · id {}",
                    job.delay_seconds, job.id
                );
                0
            }
            Err(error) => unconfirmed(&error),
        },
        Err(exit) => exit,
    }
}

fn usage() -> i32 {
    eprintln!("usage: gev jobs add --in <delay> --sound tada");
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

fn request(job: Request) -> Result<Value, i32> {
    let submit = matches!(job, Request::Submit { .. });
    let mut stream = connect_control_request(submit).map_err(report_error)?;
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
        Some(VERSION_REFUSAL) => Err(report_error(incompatible_daemon())),
        Some(reason) => {
            eprintln!("gev: {reason}");
            Err(1)
        }
        None => Ok(reply),
    }
}

fn unconfirmed(error: &dyn std::fmt::Display) -> i32 {
    eprintln!("gev: scheduling could not be confirmed ({error}). Run `gev jobs` to list jobs.");
    1
}
