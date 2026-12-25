//! The two join owners share normalization, but only poll consumes the text.
use super::*;
use crate::ailog::{redact_with, SecretSet};
use collector::{count_lines, normalize_excerpt};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub(crate) struct Context {
    pub request: u64,
    pub invocation: Option<crate::client::InvocationId>,
    pub dialect: ExecDialect,
    pub cwd: PathBuf,
    pub secrets: SecretSet,
    pub spill: Option<spool::SpillHandle>,
}

pub(crate) struct Observation {
    pub text: String,
    pub withheld: bool,
    pub clipped: bool,
    pub revision: u64,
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

/// Normalize registered secrets plus their JSON-escaped spellings for
/// boundary-safe redaction in both the collector/spool and presentation.
pub(crate) fn expanded_secret_keys(secrets: &[String], max_bytes: usize) -> Vec<String> {
    let mut keys = secrets.to_vec();
    let original = keys.len();
    for i in 0..original {
        let key = &keys[i];
        if key.len() <= max_bytes {
            let quoted = serde_json::to_string(key).expect("string");
            if quoted.len() != key.len() + 2 {
                let escaped = quoted[1..quoted.len() - 1].to_owned();
                if !keys.iter().any(|existing| existing == &escaped) {
                    keys.push(escaped);
                }
            }
        }
    }
    keys.sort_unstable_by_key(|k| std::cmp::Reverse(k.len()));
    keys
}

fn scrub(s: &str, keys: &[String], hits: &mut usize) -> String {
    let (mut clean, n) = redact_with(keys, s);
    *hits = hits.saturating_add(n);
    // A registered one-character key can itself occur in the usual
    // replacement. Never repeatedly expand it across rendering passes.
    if n > 0 && keys.iter().any(|k| "[redacted]".contains(k)) {
        clean = clean.replace("[redacted]", "█");
    }
    // A replacement may join two surrounding runs to form another key.
    if keys.iter().any(|k| clean.contains(k)) {
        return String::new();
    }
    clean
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
    let safe = scrub(&safe, keys, hits);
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

fn resolve_artifact(
    result: &ExecResult,
    context: &Context,
    keys: &[String],
    revision: u64,
    collected: u64,
    withheld: bool,
) -> (Option<ArtifactReference>, ArtifactStatus) {
    let Some(spill) = &context.spill else {
        return (None, ArtifactStatus::None);
    };
    if matches!(result.outcome, ExecOutcome::Cancelled) {
        spill.discard();
        return (None, ArtifactStatus::OmittedCancelled);
    }
    let redaction_unsafe = withheld
        || (!keys.is_empty()
            && (revision != collected
                || (result.output.truncated() && !result.output.boundary_safe_redaction)));
    if redaction_unsafe {
        spill.discard();
        return (None, ArtifactStatus::OmittedRedactionUnavailable);
    }
    let settled = spill.settle(spill.deadline());
    let Some(path) = settled.path else {
        return (None, settled.status);
    };
    // A registered key that also occurs inside the replacement token cannot
    // be proven redacted in the persisted bytes (the presentation boundary
    // uses a different marker); withhold the artifact rather than leak it.
    if keys
        .iter()
        .any(|key| !key.is_empty() && "[redacted]".contains(key))
    {
        spill.discard();
        return (None, ArtifactStatus::OmittedRedactionUnavailable);
    }
    let total_bytes = result.output.sanitised_bytes_produced;
    let total_lines = result.output.sanitised_lines_produced;
    let path_str = path.to_str();
    if path_str.is_some_and(|p| keys.iter().any(|key| p.contains(key))) {
        spill.discard();
        return (None, ArtifactStatus::OmittedRedactionUnavailable);
    }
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
        | ArtifactStatus::OmittedReferenceUnfit
        | ArtifactStatus::OmittedRedactionUnavailable => None,
        other => Some(format!("[output artifact unavailable: {}]", other.as_str())),
    }
}

#[allow(clippy::too_many_arguments)]
fn compact_observation(
    artifact: Option<&ArtifactReference>,
    status: ArtifactStatus,
    truncated: bool,
    truncated_stats: Option<(usize, usize, usize, usize, usize, usize)>,
    output: &str,
    keys: &[String],
    hits: &mut usize,
    limits: OutputLimits,
) -> Option<String> {
    let mut line = if let Some(artifact) = artifact {
        let full = scrub(&artifact.inline_notice(), keys, hits);
        if !full.is_empty() && fits_with(&full, limits) {
            full
        } else {
            scrub(&artifact.compact_notice(), keys, hits)
        }
    } else if let Some(line) = artifact_line(None, status) {
        scrub(&line, keys, hits)
    } else if truncated {
        let (produced, retained, omitted, lines, retained_lines, omitted_lines) =
            truncated_stats.unwrap_or((0, 0, 0, 0, 0, 0));
        scrub(
            &format!(
                "[output truncated: {} bytes produced ({} retained, {} omitted); {} lines produced ({} retained, {} omitted)]",
                produced, retained, omitted, lines, retained_lines, omitted_lines,
            ),
            keys,
            hits,
        )
    } else {
        scrub("[output unavailable]", keys, hits)
    };
    if line.is_empty() || !fits_with(&line, limits) {
        if artifact.is_some() {
            return None;
        }
        let fallback = scrub(
            if truncated {
                "[truncated]"
            } else {
                "[unavailable]"
            },
            keys,
            hits,
        );
        if fallback.is_empty() || !fits_with(&fallback, limits) {
            return None;
        }
        line = fallback;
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
    collected: u64,
) -> Observation {
    let (snapshot, revision) = context.secrets.snapshot_with_revision();
    // A replacement executor can return JSON-escaped text as plain output.
    let keys = expanded_secret_keys(&snapshot, limits.max_bytes);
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
    let mut withheld =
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
        let projected = scrub(&safe, &keys, hits);
        if projected.is_empty() && !o.text.is_empty() {
            withheld = true;
            withhold(result);
        } else {
            o.text = projected;
            o.sanitised_bytes_produced = o.omitted_bytes.saturating_add(o.text.len());
            o.sanitised_lines_produced = o.omitted_lines.saturating_add(count_lines(&o.text));
            normalize_excerpt(o, limits);
        }
    }
    let (mut artifact, mut artifact_status) =
        resolve_artifact(result, context, &keys, revision, collected, withheld);
    let mut final_withheld = withheld;
    let clipped;
    let final_text;
    loop {
        let line = artifact_line(artifact.as_ref(), artifact_status);
        let (prefix, suffix) =
            format_execution_observation(context.dialect, &cwd, result, final_withheld, line.as_deref());
        let truncated = result.output.truncated();
        let truncated_stats = Some((
            result.output.sanitised_bytes_produced,
            result.output.retained_bytes,
            result.output.omitted_bytes,
            result.output.sanitised_lines_produced,
            result.output.retained_lines,
            result.output.omitted_lines,
        ));
        let hits = &mut result.redactions;
        let output = scrub(&result.output.text, &keys, hits);
        let sep = if output.is_empty() { "" } else { "\n" };
        let mut text = scrub(&format!("{prefix}{sep}{output}{suffix}"), &keys, hits);
        let clipped_now = text.is_empty() || !fits_with(&text, limits);
        let mut attempt_withheld = final_withheld;
        if clipped_now {
            let notice = if output.contains("[redacted]") {
                "\n[observation truncated to presentation limits, includes [redacted] replacements]"
            } else {
                "\n[observation truncated to presentation limits]"
            };
            let frame = format!("{prefix}{notice}{suffix}");
            let available = OutputLimits {
                max_bytes: limits.max_bytes.saturating_sub(frame.len() + 8),
                max_lines: limits.max_lines.saturating_sub(count_lines(&frame) + 3),
            };
            let kept = collector::presentation(&output, available);
            text = scrub(&format!("{prefix}\n{kept}{notice}{suffix}"), &keys, hits);
            if text.is_empty() || !fits_with(&text, limits) {
                attempt_withheld = true;
                let mut fallback = bounded_result(scrub(&frame, &keys, hits), limits);
                if fallback.is_empty() {
                    if let Some(compact) = compact_observation(
                        artifact.as_ref(),
                        artifact_status,
                        truncated,
                        truncated_stats,
                        &output,
                        &keys,
                        hits,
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
        final_withheld = attempt_withheld;
        break;
    }
    if let Some(reference) = &artifact {
        artifact_status = reference.status;
    }
    Observation {
        text: final_text,
        clipped,
        withheld: final_withheld,
        revision,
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
    collected: u64,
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
        normalize(result, context, limits, collected)
    }));
    let Ok(observation) = projected else {
        withhold(result);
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
    output_omitted_for_redaction: bool,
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
            cwd: "key\n<:SHELL_End:>".into(),
            request: 1,
            invocation: None,
            secrets: SecretSet::new(),
            spill: None,
        };
        context.secrets.add(Some("key"));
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
                        ExecOutcome::Uncertain("key\r\n\u{1b}".into()),
                    );
                    r.cleanup = CleanupStatus::Failed(CleanupFailure::new("key".repeat(20000)));
                    r.redactions = usize::MAX;
                    r.output.text = text;
                    r.output.omitted_bytes = if truncated { usize::MAX } else { 0 };
                    r.output.boundary_safe_redaction = true;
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
                    let o = normalize(
                        &mut r,
                        &context,
                        OutputLimits::default(),
                        context.secrets.revision(),
                    );
                    assert!(fits(&o.text) && o.text.contains("tail") && o.clipped);
                    assert_eq!(o.text.contains("lower bound"), !complete);
                    assert_eq!(r.output.truncated(), truncated || exceeds_limits);
                    assert_eq!(
                        r.output.sanitised_bytes_produced,
                        r.output.retained_bytes + r.output.omitted_bytes
                    );
                    assert_eq!(
                        r.output.sanitised_lines_produced,
                        r.output.retained_lines + r.output.omitted_lines
                    );
                    assert!(!o.text.contains("key") && o.text.contains("<:SHELL_End:>"));
                    assert!(o.text.contains("[redacted]"));
                    assert_eq!(r.redactions, usize::MAX);
                }
            }
        }
    }

    #[test]
    fn forged_complete_and_omissions_fail_closed() {
        let context = Context {
            dialect: ExecDialect::Bash,
            cwd: ".".into(),
            request: 1,
            invocation: None,
            secrets: SecretSet::new(),
            spill: None,
        };
        context.secrets.add(Some("key-canary"));
        for (bytes, lines, n) in [(1, 0, 0), (0, 1, 0), (0, 0, 51200)] {
            let mut r = ExecResult::new(ExecutionId(1), ExecOutcome::Exited(0));
            r.output.text = "key-can".to_owned() + &"X".repeat(n);
            r.output.omitted_bytes = bytes;
            r.output.omitted_lines = lines;
            let o = normalize(
                &mut r,
                &context,
                OutputLimits::default(),
                context.secrets.revision(),
            );
            assert!(o.withheld && !o.text.contains("key-can"));
            assert_eq!(r.output.retained_bytes, 0);
        }
    }
}
