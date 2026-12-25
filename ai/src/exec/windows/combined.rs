//! One running decision, one stream and independent resource proofs.
use super::super::{StreamCaptureReport, StreamStop};
use super::*;
use reader::{Evidence, Stop, Turn};
use windows_sys::Win32::System::Threading::WaitForMultipleObjects;

pub(super) struct Capture<'a> {
    collector: BoundedCollector,
    progress: &'a mut dyn FnMut(&BoundedCollector),
}

impl<'a> Capture<'a> {
    pub(super) fn new(
        limits: OutputLimits,
        secrets: &[String],
        progress: &'a mut dyn FnMut(&BoundedCollector),
    ) -> Self {
        Self::new_with_spill(limits, secrets, None, progress)
    }

    pub(super) fn new_with_spill(
        limits: OutputLimits,
        secrets: &[String],
        spill: Option<crate::exec::spool::SpillHandle>,
        progress: &'a mut dyn FnMut(&BoundedCollector),
    ) -> Self {
        Self {
            collector: BoundedCollector::with_redaction_and_spill(limits, secrets, spill),
            progress,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        self.collector.push(bytes);
        // The facade checks both thresholds before allocating a snapshot.
        (self.progress)(&self.collector);
    }

    pub(super) fn finish(self) -> (OutputExcerpt, usize) {
        self.collector.finish_with_redactions()
    }
}

pub(super) fn stream_report(e: Evidence) -> StreamCaptureReport {
    let incomplete = e.unobserved_remaining_possible();
    StreamCaptureReport {
        drain_handed_bytes: e.handed_to_consumer,
        drain_discarded_observed_bytes: e.discarded_observed,
        eof_reached: e.eof_reached,
        stop: match e.stop {
            Some(Stop::Eof) => StreamStop::Eof,
            Some(Stop::Cap) => StreamStop::Cap,
            Some(Stop::Deadline) => StreamStop::Deadline,
            Some(Stop::ReadError | Stop::Cancelled) | None => StreamStop::ReadError,
        },
        unobserved_remaining_possible: incomplete,
        complete: !incomplete,
    }
}

// Save the observation itself across the reader turn. Re-probing later could
// replace a cancellation with an exit that happened after the decision.
enum Decision {
    Signalled,
    WaitFailed(u32),
    Cancelled,
    Expired,
}

fn decision(
    signal: Result<bool, u32>,
    control: &ExecControl,
    deadline: Instant,
) -> Option<Decision> {
    match signal {
        Ok(true) => Some(Decision::Signalled),
        Err(error) => Some(Decision::WaitFailed(error)),
        Ok(false) if control.is_cancelled() => Some(Decision::Cancelled),
        Ok(false) if Instant::now() >= deadline => Some(Decision::Expired),
        Ok(false) => None,
    }
}

fn terminal(lease: &mut WindowsLease, process: HANDLE, winner: Decision) -> TerminalCause {
    match winner {
        Decision::Signalled => {
            lease.leader_exit_known = true;
            match exit_code_of_process(process) {
                Ok(code) => {
                    lease.leader_exit_code = Some(code);
                    TerminalCause::Natural(code)
                }
                Err(ERROR_INVALID_HANDLE) => {
                    lease.mark_process_lost();
                    TerminalCause::Uncertain(
                        "leader process handle lost while reading exit code".into(),
                    )
                }
                Err(code) => {
                    lease.last_error =
                        Some(format!("leader exit code unavailable (Win32 error {code})"));
                    TerminalCause::Uncertain(format!(
                        "leader signaled but exit code unavailable (Win32 error {code})"
                    ))
                }
            }
        }
        Decision::WaitFailed(code) => {
            if code == ERROR_INVALID_HANDLE {
                lease.mark_process_lost();
            }
            let reason = format!("leader wait failed during supervision (Win32 error {code})");
            lease.last_error = Some(reason.clone());
            TerminalCause::Uncertain(reason)
        }
        Decision::Cancelled => TerminalCause::Cancelled,
        Decision::Expired => TerminalCause::TimedOut,
    }
}

pub(super) fn supervise_running_leader(
    lease: &mut WindowsLease,
    control: &ExecControl,
    deadline: Instant,
    capture: &mut Capture<'_>,
) -> TerminalCause {
    let Some(process) = lease.process_raw() else {
        lease.mark_process_lost();
        return TerminalCause::Uncertain("leader process handle lost during supervision".into());
    };
    let probe = || decision(wait_process_handle(process, 0), control, deadline);
    loop {
        if let Some(winner) = probe() {
            return terminal(lease, process, winner);
        }
        if let Some(reader) = &mut lease.reader {
            let mut winner = None;
            let turn = reader.running_turn(
                || {
                    winner = probe();
                    winner.is_some()
                },
                |bytes| capture.push(bytes),
            );
            #[cfg(test)]
            tests::stability::control(control, reader);
            if let Some(winner) = winner {
                return terminal(lease, process, winner);
            }
            if reader.evidence().capture_failed {
                let reason = match reader.take_diagnostic() {
                    Some(code) => format!("output capture failed (Win32 error {code})"),
                    None => "output capture failed".into(),
                };
                return TerminalCause::Uncertain(reason);
            }
            if turn == Turn::Yield {
                continue;
            }
        }

        // A wake with IO_INCOMPLETE is paced by the leader alone until
        // the next nonwaiting query. Never reset a pending operation.
        let slice = deadline
            .saturating_duration_since(Instant::now())
            .min(SUPERVISOR_POLL_SLICE);
        let ms = slice.as_millis() as u32;
        if ms == 0 {
            std::thread::sleep(slice);
            continue;
        }
        if let Some(event) = lease.reader.as_ref().and_then(ReaderLease::wait_event) {
            let handles = [process, event];
            // SAFETY: both handles remain owned across this finite wait.
            // Wait-any selects the leader first if both are signalled.
            match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, ms) } {
                WAIT_OBJECT_0 => return terminal(lease, process, Decision::Signalled),
                WAIT_TIMEOUT => {}
                value if value == WAIT_OBJECT_0 + 1 => lease.reader.as_mut().unwrap().note_signal(),
                _ => {
                    let code = unsafe { GetLastError() };
                    lease.reader.as_mut().unwrap().wait_failed(code);
                    // A joint wait failure doesn't identify a lost process.
                    // The process cleanup path checks that identity separately.
                    return TerminalCause::Uncertain(format!(
                        "combined output and leader wait failed (Win32 error {code})"
                    ));
                }
            }
        } else if let Some(winner) = decision(wait_process_handle(process, ms), control, deadline) {
            return terminal(lease, process, winner);
        }
    }
}

pub(super) const INLINE_BOUND: Duration = TERMINATION_SETTLEMENT_BOUND
    .saturating_add(reader::DRAIN_BOUND)
    .saturating_add(reader::REAP_BOUND);

/// Recovery gets no consumer and can only cancel/observe the existing
/// operation. Even a lost leader or failed process disposal reaches here.
pub(super) fn finish_reader(
    lease: &mut WindowsLease,
    outer: Instant,
    capture: Option<&mut Capture<'_>>,
    attempt: &mut BackendAttempt,
) {
    let Some(reader) = &mut lease.reader else {
        return;
    };
    if let Some(capture) = capture {
        #[cfg(test)]
        tests::stability::stamp("drain");
        reader.drain_owned(outer, |bytes| capture.push(bytes));
    }
    if !reader.io_settled() {
        let until = *lease
            .reap_cutoff
            .get_or_insert_with(|| outer.min(Instant::now() + reader::REAP_BOUND));
        reader.cancel_and_reap(until);
    }
    #[cfg(test)]
    if reader.io_settled() {
        tests::stability::stamp("completion");
    }
    reader.dispose();
    let reason = if !reader.io_settled() {
        "Windows reader operation unresolved"
    } else if reader.residual() {
        "Windows reader disposal incomplete"
    } else {
        return;
    };
    if attempt.disposition == BackendDisposition::Reclaimed {
        attempt.disposition = BackendDisposition::Unresolved;
    }
    attempt.residual_ownership = true;
    attempt.last_error = Some(match attempt.last_error.take() {
        None => reason.into(),
        Some(previous) => format!("{previous}; {reason}"),
    });
}

#[test]
fn capture_sanitizes_split_controls_and_invalid_utf8_at_both_limits() {
    use crate::exec::CaptureStatus;
    for (max_bytes, extra, capture) in [
        (64, "", CaptureStatus::Complete),
        (64, "x", CaptureStatus::Truncated),
        (128, "\ne", CaptureStatus::Truncated),
    ] {
        let mut progress = |c: &BoundedCollector| {
            let snapshot = c.progress_snapshot();
            assert!(snapshot.boundary_safe_redaction);
            assert!(!snapshot.text.contains("secret") && !snapshot.text.contains('\x1b'));
        };
        let limits = OutputLimits {
            max_bytes,
            max_lines: 4,
        };
        let mut c = Capture::new(limits, &["secret".into()], &mut progress);
        c.push(b"\xff\x1b[");
        c.push(b"31msec");
        c.push(b"ret\nb\nc\n");
        // 3 replacement bytes, 10 for [redacted], 5 for the newlines
        // and letters, then the fourth line.
        c.push(&[b'd'; 46]);
        c.push(extra.as_bytes());
        let (excerpt, count) = c.finish();
        assert_eq!(count, 1);
        assert_eq!(excerpt.capture, capture);
        assert!(excerpt.text.starts_with("�[redacted]"));
        assert!(excerpt.retained_bytes <= max_bytes && excerpt.retained_lines <= 4);
    }
}

#[test]
fn simultaneous_observations_prioritize_signal_then_cancel_then_expiry() {
    let control = ExecControl::new();
    let expired = Instant::now();
    assert!(matches!(
        decision(Ok(false), &control, expired),
        Some(Decision::Expired)
    ));
    control.cancel();
    assert!(matches!(
        decision(Ok(false), &control, expired),
        Some(Decision::Cancelled)
    ));
    assert!(matches!(
        decision(Ok(true), &control, expired),
        Some(Decision::Signalled)
    ));
}
