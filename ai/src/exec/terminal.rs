//! The two join owners share normalization, but only poll consumes the text.
use super::*;
use crate::ailog::{redact_with, SecretSet};
use collector::{count_lines, normalize_excerpt};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub(crate) struct Context {
    pub request: u64,
    pub dialect: ExecDialect,
    pub cwd: PathBuf,
    pub secrets: SecretSet,
}

pub(crate) struct Observation {
    pub text: String,
    pub withheld: bool,
    pub clipped: bool,
    pub revision: u64,
}

pub(crate) struct Evidence<'a> {
    pub dispatch: u64,
    pub request: u64,
    pub result: &'a ExecResult,
    pub observation: &'a Observation,
}

fn fits(s: &str) -> bool {
    let limits = OutputLimits::default();
    s.len() <= limits.max_bytes && count_lines(s) <= limits.max_lines
}

pub(crate) fn bounded_feedback(s: String) -> String {
    if fits(&s) {
        s
    } else {
        String::new()
    }
}

fn scrub(s: &str, keys: &[String], hits: &mut usize) -> String {
    let (s, n) = redact_with(keys, s);
    *hits = hits.saturating_add(n);
    s
}

fn escape(text: &str) -> String {
    text.replace(SHELL_START_MARKER, "&lt;:SHELL_Start:&gt;")
        .replace(SHELL_END_MARKER, "&lt;:SHELL_End:&gt;")
}

fn detail(text: &str, keys: &[String], hits: &mut usize) -> String {
    if text.len() > 4096 {
        return "[detail omitted]".into();
    }
    let clean = scrub(text, keys, hits);
    let safe: String = clean
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let safe = scrub(&escape(&safe), keys, hits);
    if safe.len() > 1024 {
        "[detail omitted]".into()
    } else {
        safe
    }
}

fn withhold(result: &mut ExecResult) {
    let o = &mut result.output;
    o.text.clear();
    o.retained_bytes = 0;
    o.retained_lines = 0;
    o.omitted_bytes = o.sanitised_bytes_produced;
    o.omitted_lines = o.sanitised_lines_produced;
}

fn normalize(
    result: &mut ExecResult,
    context: &Context,
    limits: OutputLimits,
    collected: u64,
) -> Observation {
    let (keys, revision) = context.secrets.snapshot_with_revision();
    let hits = &mut result.redactions;
    if let ExecOutcome::SpawnFailed(reason) | ExecOutcome::Uncertain(reason) = &mut result.outcome {
        *reason = detail(reason, &keys, hits);
    }
    if let CleanupStatus::Failed(failure) = &mut result.cleanup {
        failure.reason = detail(&failure.reason, &keys, hits);
    }
    let cwd = context
        .cwd
        .to_str()
        .map(|s| detail(s, &keys, hits))
        .unwrap_or_else(|| "[cwd omitted]".into());
    let o = &mut result.output;
    normalize_excerpt(o, limits);
    let withheld =
        !keys.is_empty() && o.truncated() && (!o.boundary_safe_redaction || revision != collected);
    if withheld {
        withhold(result);
    } else {
        // Already bounded by the first normalization. Single-character
        // replacements can expand this scratch by at most ten times.
        let clean = scrub(&o.text, &keys, hits);
        let safe: String = clean
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        o.text = scrub(&safe, &keys, hits);
        o.sanitised_bytes_produced = o.omitted_bytes.saturating_add(o.text.len());
        o.sanitised_lines_produced = o.omitted_lines.saturating_add(count_lines(&o.text));
        normalize_excerpt(o, limits);
    }
    let (prefix, suffix) = format_execution_observation(context.dialect, &cwd, result, withheld);
    let escaped = escape(&result.output.text);
    let hits = &mut result.redactions;
    let output = scrub(&escaped, &keys, hits);
    let sep = if output.is_empty() { "" } else { "\n" };
    let mut text = scrub(&format!("{prefix}{sep}{output}{suffix}"), &keys, hits);
    let clipped = !fits(&text);
    if clipped {
        let notice = if output.contains("[redacted]") {
            "\n[observation truncated to presentation limits, includes [redacted] replacements]"
        } else {
            "\n[observation truncated to presentation limits]"
        };
        let frame = format!("{prefix}{notice}{suffix}");
        let limits = OutputLimits::default();
        let available = OutputLimits {
            max_bytes: limits.max_bytes.saturating_sub(frame.len() + 8),
            max_lines: limits.max_lines.saturating_sub(count_lines(&frame) + 3),
        };
        let kept = collector::presentation(&output, available);
        text = scrub(&format!("{prefix}\n{kept}{notice}{suffix}"), &keys, hits);
        if !fits(&text) {
            text = bounded_feedback(scrub(&frame, &keys, hits));
        }
    }
    Observation {
        text,
        clipped,
        withheld,
        revision,
    }
}

/// Custody has already been observed. Keep model rendering independent
/// of recording admission, including a poisoned or unavailable snapshot.
#[allow(clippy::too_many_arguments)]
pub(crate) fn finish(
    result: &mut ExecResult,
    context: Option<&Context>,
    id: ExecutionId,
    dispatch: DispatchId,
    clamped: bool,
    limits: OutputLimits,
    collected: u64,
    logger: Option<&AiLogger>,
    turn: u64,
) -> String {
    result.execution_id = id;
    result.timeout_clamped = clamped;
    let Some(context) = context else {
        // Legacy handles have no observation context or redispatch.
        if catch_unwind(AssertUnwindSafe(|| {
            write_execution_end(logger, turn, result)
        }))
        .is_err()
        {
            if let Some(log) = logger {
                log.terminal_loss();
            }
        }
        return String::new();
    };
    let projected = catch_unwind(AssertUnwindSafe(|| {
        normalize(result, context, limits, collected)
    }));
    let Ok(observation) = projected else {
        withhold(result);
        if let ExecOutcome::SpawnFailed(s) | ExecOutcome::Uncertain(s) = &mut result.outcome {
            s.clear();
        }
        if let CleanupStatus::Failed(f) = &mut result.cleanup {
            f.reason.clear();
        }
        if let Some(log) = logger {
            log.terminal_loss();
        }
        return String::new();
    };
    if let Some(log) = logger {
        if catch_unwind(AssertUnwindSafe(|| {
            log.terminal(
                end_record(turn, result),
                Evidence {
                    dispatch: dispatch.0,
                    request: context.request,
                    result,
                    observation: &observation,
                },
            );
        }))
        .is_err()
        {
            log.terminal_loss();
        }
    }
    observation.text
}

fn format_execution_observation(
    dialect: ExecDialect,
    cwd: &str,
    result: &ExecResult,
    output_omitted_for_redaction: bool,
) -> (String, String) {
    let mut summary = match &result.outcome {
        ExecOutcome::Exited(code) => format!("exited {code}"),
        ExecOutcome::Signalled(sig) => format!("signalled {sig}"),
        ExecOutcome::TimedOut => "timed out".to_string(),
        ExecOutcome::Cancelled => "cancelled".to_string(),
        ExecOutcome::SpawnFailed(reason) => format!("spawn failed: {reason}"),
        ExecOutcome::Uncertain(reason) => format!("uncertain: {reason}"),
    };
    match &result.cleanup {
        CleanupStatus::Complete => summary.push_str(", cleanup complete"),
        CleanupStatus::SurvivorsPossible => summary.push_str(", cleanup survivors possible"),
        CleanupStatus::Failed(failure) => {
            summary.push_str(&format!(", cleanup failed: {}", failure.reason));
        }
    }
    let mut out = format!(
        "[gev executed: {}, cwd {}, {}, {}]",
        dialect.as_str(),
        cwd,
        summary,
        format!("{}ms", result.duration.as_millis())
    );
    // SE2a.3 stream accounting: an incomplete stream capture
    // is stated next to the result, never folded into the
    // retention-truncation line below (the two are different
    // facts). Byte counts are drain-observed lower bounds
    // when unobserved output may remain.
    if let Some(stream) = &result.stream {
        if !stream.complete || stream.unobserved_remaining_possible {
            out.push_str(&format!(
                    "\n[output capture incomplete: final drain stopped at {} ({} bytes handed to the collector during the drain, {} observed bytes discarded after the drain cap, EOF {}); counts are lower bounds]",
                    stream.stop.as_str(),
                    stream.drain_handed_bytes,
                    stream.drain_discarded_observed_bytes,
                    if stream.eof_reached { "reached" } else { "not reached" },
                ));
        }
    }
    if output_omitted_for_redaction {
        out.push_str(
                "\n[output omitted: replacement executor did not provide boundary-safe redaction for registered secrets]",
            );
    }
    let prefix = out;
    let mut out = String::new();
    if result.output.truncated() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        let stream_incomplete = result
            .stream
            .as_ref()
            .is_some_and(|s| !s.complete || s.unobserved_remaining_possible);
        if stream_incomplete {
            out.push_str(&format!(
                    "[output truncated: at least {} raw bytes observed (lower bound; stream capture incomplete); sanitised UTF-8 at least {} bytes produced ({} retained, {} omitted observed); at least {} lines produced ({} retained, {} omitted observed); stream stop {}]",
                    result.output.raw_bytes_observed,
                    result.output.sanitised_bytes_produced,
                    result.output.retained_bytes,
                    result.output.omitted_bytes,
                    result.output.sanitised_lines_produced,
                    result.output.retained_lines,
                    result.output.omitted_lines,
                    result
                        .stream
                        .as_ref()
                        .map(|s| s.stop.as_str())
                        .unwrap_or("unknown")
                ));
        } else {
            out.push_str(&format!(
                    "[output truncated: {} raw bytes observed; sanitised UTF-8 {} bytes produced ({} retained, {} omitted); {} lines produced ({} retained, {} omitted)]",
                    result.output.raw_bytes_observed,
                    result.output.sanitised_bytes_produced,
                    result.output.retained_bytes,
                    result.output.omitted_bytes,
                    result.output.sanitised_lines_produced,
                    result.output.retained_lines,
                    result.output.omitted_lines
                ));
        }
    }
    (prefix, out)
}
