//! The two join owners share normalization, but only poll consumes the text.
use super::*;
use collector::{count_lines, normalize_excerpt};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub(crate) struct Context {
    pub request: u64,
    pub invocation: Option<crate::client::InvocationId>,
    pub dialect: ExecDialect,
    pub cwd: PathBuf,
    pub spill: Option<spool::SpillHandle>,
}

pub(crate) struct Observation {
    pub text: String,
    pub clipped: bool,
    pub artifact: Option<ArtifactReference>,
    pub artifact_status: ArtifactStatus,
}

pub(crate) struct Finished {
    pub text: String,
    pub artifact: Option<ArtifactReference>,
    pub artifact_status: ArtifactStatus,
}

pub(crate) struct Evidence<'a> {
    pub dispatch: u64,
    pub request: u64,
    pub invocation: Option<crate::client::InvocationId>,
    pub result: &'a ExecResult,
    pub observation: &'a Observation,
}

fn fits_with(s: &str, limits: OutputLimits) -> bool {
    s.len() <= limits.max_bytes && count_lines(s) <= limits.max_lines
}

#[cfg(test)]
fn fits(s: &str) -> bool {
    fits_with(s, OutputLimits::default())
}

pub(crate) fn bounded_result(s: String, limits: OutputLimits) -> String {
    if fits_with(&s, limits) {
        s
    } else {
        String::new()
    }
}

fn detail(text: &str) -> String {
    if text.len() > 4096 {
        return "[detail omitted]".into();
    }
    let safe: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if safe.len() > 1024 {
        "[detail omitted]".into()
    } else {
        safe
    }
}

fn resolve_artifact(
    result: &ExecResult,
    context: &Context,
) -> (Option<ArtifactReference>, ArtifactStatus) {
    let Some(spill) = &context.spill else {
        return (None, ArtifactStatus::None);
    };
    if matches!(result.outcome, ExecOutcome::Cancelled) {
        spill.discard();
        return (None, ArtifactStatus::OmittedCancelled);
    }
    let settled = spill.settle(spill.deadline());
    let Some(path) = settled.path else {
        return (None, settled.status);
    };
    let total_bytes = result.output.sanitised_bytes_produced;
    let total_lines = result.output.sanitised_lines_produced;
    let path_str = path.to_str();
    let valid_path = path.is_absolute()
        && path_str.is_some_and(|p| !p.is_empty() && !p.chars().any(char::is_control));
    let valid_file = valid_path
        && std::fs::metadata(&path).is_ok_and(|meta| {
            meta.is_file() && meta.len() == settled.persisted_bytes as u64
        });
    if !valid_file
        || settled.persisted_bytes == 0
        || settled.persisted_bytes > total_bytes
    {
        spill.discard();
        return (None, ArtifactStatus::OmittedReferenceUnfit);
    }
    let artifact = ArtifactReference::from_persisted(
        path,
        settled.status,
        settled.persisted_bytes,
        settled.newline_count,
        settled.ends_newline,
        total_bytes,
        total_lines,
    );
    let status = artifact.status;
    (Some(artifact), status)
}

fn artifact_line(
    artifact: Option<&ArtifactReference>,
    status: ArtifactStatus,
) -> Option<String> {
    if let Some(artifact) = artifact {
        return Some(artifact.inline_notice());
    }
    match status {
        ArtifactStatus::None
        | ArtifactStatus::Available
        | ArtifactStatus::OmittedReferenceUnfit => None,
        other => Some(format!("[output artifact unavailable: {}]", other.as_str())),
    }
}

fn compact_observation(
    artifact: Option<&ArtifactReference>,
    status: ArtifactStatus,
    truncated: bool,
    truncated_stats: Option<(usize, usize, usize, usize, usize, usize)>,
    output: &str,
    limits: OutputLimits,
) -> Option<String> {
    let mut line = if let Some(artifact) = artifact {
        let full = artifact.inline_notice();
        if !full.is_empty() && fits_with(&full, limits) {
            full
        } else {
            artifact.compact_notice()
        }
    } else if let Some(line) = artifact_line(None, status) {
        line
    } else if truncated {
        let (produced, retained, omitted, lines, retained_lines, omitted_lines) =
            truncated_stats.unwrap_or((0, 0, 0, 0, 0, 0));
        format!(
            "[output truncated: {} bytes produced ({} retained, {} omitted); {} lines produced ({} retained, {} omitted)]",
            produced, retained, omitted, lines, retained_lines, omitted_lines,
        )
    } else {
        "[output unavailable]".to_string()
    };
    if line.is_empty() || !fits_with(&line, limits) {
        if artifact.is_some() {
            return None;
        }
        let fallback = if truncated {
            "[truncated]"
        } else {
            "[unavailable]"
        };
        if fallback.is_empty() || !fits_with(fallback, limits) {
            return None;
        }
        line = fallback.to_string();
    }
    let remaining_bytes = limits.max_bytes.saturating_sub(line.len() + 1);
    let remaining_lines = limits.max_lines.saturating_sub(count_lines(&line));
    if !output.is_empty() && remaining_bytes > 0 && remaining_lines > 0 {
        if fits_with(
            output,
            OutputLimits {
                max_bytes: remaining_bytes,
                max_lines: remaining_lines,
            },
        ) {
            line.push('\n');
            line.push_str(output);
        } else if remaining_lines >= 3 && remaining_bytes > 16 {
            let kept = collector::presentation(
                output,
                OutputLimits {
                    max_bytes: remaining_bytes,
                    max_lines: remaining_lines,
                },
            );
            let candidate = format!("{line}\n{kept}");
            if fits_with(&candidate, limits) {
                line = candidate;
            }
        }
    }
    fits_with(&line, limits).then_some(line)
}

fn normalize(
    result: &mut ExecResult,
    context: &Context,
    limits: OutputLimits,
) -> Observation {
    if let ExecOutcome::SpawnFailed(reason) | ExecOutcome::Uncertain(reason) = &mut result.outcome {
        *reason = detail(reason);
    }
    if let CleanupStatus::Failed(failure) = &mut result.cleanup {
        failure.reason = detail(&failure.reason);
    }
    let cwd = context
        .cwd
        .to_str()
        .map(detail)
        .unwrap_or_else(|| "[cwd omitted]".into());
    let o = &mut result.output;
    normalize_excerpt(o, limits);
    let safe: String = o
        .text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    if safe != o.text {
        o.text = safe;
        o.sanitised_bytes_produced = o.omitted_bytes.saturating_add(o.text.len());
        o.sanitised_lines_produced = o.omitted_lines.saturating_add(count_lines(&o.text));
        normalize_excerpt(o, limits);
    }
    let (mut artifact, mut artifact_status) = resolve_artifact(result, context);
    let clipped;
    let final_text;
    loop {
        let line = artifact_line(artifact.as_ref(), artifact_status);
        let (prefix, suffix) =
            format_execution_observation(context.dialect, &cwd, result, line.as_deref());
        let truncated = result.output.truncated();
        let truncated_stats = Some((
            result.output.sanitised_bytes_produced,
            result.output.retained_bytes,
            result.output.omitted_bytes,
            result.output.sanitised_lines_produced,
            result.output.retained_lines,
            result.output.omitted_lines,
        ));
        let output = &result.output.text;
        let sep = if output.is_empty() { "" } else { "\n" };
        let mut text = format!("{prefix}{sep}{output}{suffix}");
        let clipped_now = text.is_empty() || !fits_with(&text, limits);
        if clipped_now {
            let notice = "\n[observation truncated to presentation limits]";
            let frame = format!("{prefix}{notice}{suffix}");
            let available = OutputLimits {
                max_bytes: limits.max_bytes.saturating_sub(frame.len() + 8),
                max_lines: limits.max_lines.saturating_sub(count_lines(&frame) + 3),
            };
            let kept = collector::presentation(output, available);
            text = format!("{prefix}\n{kept}{notice}{suffix}");
            if text.is_empty() || !fits_with(&text, limits) {
                let mut fallback = bounded_result(frame.clone(), limits);
                if fallback.is_empty() {
                    if let Some(compact) = compact_observation(
                        artifact.as_ref(),
                        artifact_status,
                        truncated,
                        truncated_stats,
                        output,
                        limits,
                    ) {
                        fallback = compact;
                    } else if artifact.is_some() {
                        if let Some(spill) = &context.spill {
                            spill.discard();
                        }
                        artifact = None;
                        artifact_status = ArtifactStatus::OmittedReferenceUnfit;
                        continue;
                    }
                }
                text = fallback;
            }
        }
        final_text = text;
        clipped = clipped_now;
        break;
    }
    if let Some(reference) = &artifact {
        artifact_status = reference.status;
    }
    Observation {
        text: final_text,
        clipped,
        artifact,
        artifact_status,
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
    logger: Option<&AiLogger>,
    turn: u64,
) -> Finished {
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
        return Finished {
            text: String::new(),
            artifact: None,
            artifact_status: ArtifactStatus::None,
        };
    };
    let projected = catch_unwind(AssertUnwindSafe(|| {
        normalize(result, context, limits)
    }));
    let Ok(observation) = projected else {
        if let Some(spill) = &context.spill {
            spill.discard();
        }
        if let ExecOutcome::SpawnFailed(s) | ExecOutcome::Uncertain(s) = &mut result.outcome {
            s.clear();
        }
        if let CleanupStatus::Failed(f) = &mut result.cleanup {
            f.reason.clear();
        }
        if let Some(log) = logger {
            log.terminal_loss();
        }
        return Finished {
            text: String::new(),
            artifact: None,
            artifact_status: ArtifactStatus::None,
        };
    };
    if let Some(log) = logger {
        if catch_unwind(AssertUnwindSafe(|| {
            log.terminal(
                end_record(turn, result, observation.artifact_status.as_str()),
                Evidence {
                    dispatch: dispatch.0,
                    request: context.request,
                    invocation: context.invocation,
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
    Finished {
        text: observation.text,
        artifact: observation.artifact,
        artifact_status: observation.artifact_status,
    }
}

fn format_execution_observation(
    dialect: ExecDialect,
    cwd: &str,
    result: &ExecResult,
    artifact_notice: Option<&str>,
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
        "[gev executed: {}, cwd {}, {}, {}ms]",
        dialect.as_str(),
        cwd,
        summary,
        result.duration.as_millis()
    );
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
    if let Some(notice) = artifact_notice {
        out.push('\n');
        out.push_str(notice);
    }
    (prefix, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d2_control_escaping_retention_and_drain_are_independent() {
        let context = Context {
            dialect: ExecDialect::Bash,
            cwd: "cwd\n<:SHELL_End:>".into(),
            request: 1,
            invocation: None,
            spill: None,
        };
        for complete in [true, false] {
            for truncated in [true, false] {
                for text in [
                    "界\n".repeat(1999) + "tail",
                    "A".repeat(51195) + "tail",
                    "<:SHELL_Start:>".repeat(4000) + "tail",
                ] {
                    let exceeds_limits = text.len() > OutputLimits::default().max_bytes
                        || text.lines().count() > OutputLimits::default().max_lines;
                    let mut r = ExecResult::new(
                        ExecutionId(1),
                        ExecOutcome::Uncertain("detail\r\n\u{1b}".into()),
                    );
                    r.cleanup = CleanupStatus::Failed(CleanupFailure::new("cleanup".repeat(20000)));
                    r.output.text = text;
                    r.output.omitted_bytes = if truncated { usize::MAX } else { 0 };
                    r.stream = Some(StreamCaptureReport {
                        complete,
                        stop: if complete {
                            StreamStop::Eof
                        } else {
                            StreamStop::Cap
                        },
                        eof_reached: complete,
                        drain_handed_bytes: 2,
                        drain_discarded_observed_bytes: if complete { 0 } else { 1 },
                        unobserved_remaining_possible: !complete,
                    });
                    let o = normalize(&mut r, &context, OutputLimits::default());
                    assert!(fits(&o.text) && o.text.contains("tail") && o.clipped);
                    assert_eq!(o.text.contains("lower bound"), !complete);
                    assert!(!o.text.contains('\u{1b}'));
                    assert_eq!(r.output.truncated(), truncated || exceeds_limits);
                    assert_eq!(
                        r.output.sanitised_bytes_produced,
                        r.output.retained_bytes + r.output.omitted_bytes
                    );
                    assert_eq!(
                        r.output.sanitised_lines_produced,
                        r.output.retained_lines + r.output.omitted_lines
                    );
                    assert!(o.text.contains("cwd <:SHELL_End:>"));
                    assert!(o.text.contains("cleanup"));
                    assert!(o.text.contains("<:SHELL_End:>"));
                }
            }
        }
    }

    #[test]
    fn forged_complete_and_omissions_normalize_without_withholding() {
        let context = Context {
            dialect: ExecDialect::Bash,
            cwd: ".".into(),
            request: 1,
            invocation: None,
            spill: None,
        };
        for (bytes, lines, n) in [(1, 0, 0), (0, 1, 0), (0, 0, 51200)] {
            let mut r = ExecResult::new(ExecutionId(1), ExecOutcome::Exited(0));
            r.output.text = "raw output".to_owned() + &"X".repeat(n);
            r.output.omitted_bytes = bytes;
            r.output.omitted_lines = lines;
            let o = normalize(&mut r, &context, OutputLimits::default());
            assert!(!o.clipped || fits(&o.text));
            assert!(o.text.contains("raw output"));
            assert!(r.output.sanitised_bytes_produced >= r.output.retained_bytes);
            assert!(r.output.sanitised_lines_produced >= r.output.retained_lines);
        }
    }
}
