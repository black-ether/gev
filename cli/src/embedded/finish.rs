use super::health::{Health, Snapshot};
use super::*;
use crate::diagnostics::FlushWindow;

const BUDGET: Duration = Duration::from_secs(3);

pub(super) trait Clock {
    fn elapsed(&self) -> Duration;
    fn pause(&self, time: Duration);
    fn remaining(&self) -> Duration {
        BUDGET.saturating_sub(self.elapsed())
    }
}

impl Clock for Instant {
    fn elapsed(&self) -> Duration {
        Instant::elapsed(self)
    }
    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct Completion {
    pub original: i32,
    pub answer: Option<String>,
    pub commands: Vec<RetirementSummary>,
    pub health: Health,
    pub interrupted: bool,
    pub registry: Duration,
    pub retirement: Duration,
    pub flush: Duration,
    pub acknowledged: bool,
    pub recording: Option<gev_ai::ailog::RecordingStatus>,
    pub quiet_line: Option<String>,
    pub session_id: Option<String>,
    pub sfx: crate::sfx::Sfx,
    #[cfg(test)]
    pub recording_wait: Duration,
}

impl Completion {
    /// Consume the only delivery opportunity, including on a short write
    /// followed by failure. Neither the answer nor the original outcome
    /// depends on whether a warning reached stderr.
    pub fn deliver(mut self, output: impl Write, interrupt: &AtomicBool, raw: bool) -> i32 {
        let code = super::deliver(
            self.answer.as_deref(), self.original != 0, self.health.clean(),
            self.interrupted, interrupt, output, raw,
        );
        if let Some(line) = &self.quiet_line {
            eprintln!("{line}");
        }
        self.sfx.finish(code == 0, self.interrupted, true);
        crate::recording::print_resume_hint(self.session_id.as_deref());
        code
    }
}

impl EmbeddedOwner {
    fn snapshot(&mut self) -> Snapshot {
        let mut hold = self.driver.hold();
        // Terminal publication may race the watch's refresh and status
        // reads. Recheck a tokenless terminal once after that publication.
        if matches!(
            hold.as_ref().map(|h| h.stage),
            Some(gev_ai::session::HoldStage::Unconfirmed)
        ) {
            hold = self.driver.hold();
        }
        let reports = self.driver.reports();
        let failures = self.failures();
        // Read publishers before rows. A rolled-back reservation can still
        // acquire a charged row until its final deposit authority is gone.
        let pending = self.pending_deposit_authorities();
        let resources = self.resources();
        Snapshot {
            hold,
            reports,
            failures,
            pending,
            resources,
        }
    }

    pub(super) fn finish(mut self, interrupt: &AtomicBool, clock: impl Clock) -> Completion {
        let answered = self.turn.captured.answer.committed().is_some();
        let original = if self.turn.interrupted && !answered {
            130
        } else if self.turn.failed || !answered {
            1
        } else {
            0
        };
        let mut health = Health::default();
        // A cancellation callback can have invalidated the epoch already.
        // Never reset history or cancel a committed answer here.
        let retired = catch_unwind(AssertUnwindSafe(|| {
            if self.retiring {
                self.driver.cancel();
            } else {
                self.retire(false);
            }
        }));
        health.uncertain = retired.is_err() || self.driver.active_turn();
        let before = clock.elapsed();
        let shutdown = catch_unwind(AssertUnwindSafe(|| {
            if self.attached && self.executor.is_some() {
                if let Some(outcome) = self.driver.shutdown(clock.remaining()) {
                    return outcome;
                }
                // None proves no delegation, but contradicts installation.
                health.uncertain = true;
            }
            match &self.executor {
                Some(executor) => executor.shutdown(clock.remaining()),
                None => gev_ai::exec::ShutdownOutcome::Drained,
            }
        }));
        let registry = clock.elapsed().saturating_sub(before);
        match shutdown {
            Ok(decision) => health.record(decision),
            Err(_) => health.uncertain = true, // delegation uncertain: never try again
        }

        loop {
            let Ok(view) = catch_unwind(AssertUnwindSafe(|| self.snapshot())) else {
                health.uncertain = true;
                break;
            };
            let wait = clock.remaining().min(Duration::from_millis(5));
            if !view.progressing() || wait.is_zero() {
                health.reconcile(view);
                break;
            }
            clock.pause(wait);
        }
        if let Some(last) = self.driver.terminal() {
            if !self
                .turn
                .captured.commands
                .iter()
                .any(|r| r.dispatch_id == last.dispatch_id)
            {
                if self.report && self.live.is_none() {
                    if let Some(sink) = &self.diagnostics {
                        sink.shell_result(&last);
                    }
                }
                self.turn.captured.commands.push(last);
            }
        }
        if let Some(live) = self.live.take() {
            live.finish();
        }
        let retirement = clock.elapsed().saturating_sub(registry);
        let summary = health.warning();
        let window = FlushWindow(Instant::now());
        if let Some(log) = self.driver.recording_logger() {
            health.record_shutdown(log, original);
        }
        let session_id = self.driver.recorded_session_id();
        let final_io = self
            .driver
            .finish_recording(self.diagnostics.take(), summary, window);
        Completion {
            answer: self.turn.captured.answer.committed().map(str::to_owned),
            commands: self.turn.captured.commands,
            original,
            interrupted: self.turn.interrupted || interrupt.load(Ordering::SeqCst),
            health,
            registry,
            retirement,
            flush: final_io.elapsed,
            acknowledged: final_io.diagnostics,
            recording: final_io.recording,
            quiet_line: self.quiet.then(|| {
                self.quiet_display
                    .receipt_line(original == 0, std::time::SystemTime::now())
            }),
            session_id,
            sfx: std::mem::replace(&mut self.turn.sfx, crate::sfx::Sfx::new(false)),
            #[cfg(test)]
            recording_wait: final_io.recording_wait,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[derive(Default)]
    struct Broken {
        bytes: Vec<u8>,
        writes: usize,
        flush_failure: bool,
    }
    impl Write for Broken {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            if self.flush_failure {
                return self.bytes.write(b);
            }
            if self.writes == 1 {
                return self.bytes.write(&b[..2]);
            }
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
    #[test]
    fn answer_bytes_once_even_on_partial_write_flush_or_higher_status() {
        for (unresolved, interrupted, expected) in [
            (false, false, 1),
            (false, true, 130),
            (true, false, 3),
            (true, true, 3),
        ] {
            let make = || Completion {
                original: 0,
                answer: Some("answer\n".into()),
                commands: vec![],
                health: Health {
                    shutdown: Some(gev_ai::exec::ShutdownOutcome::Drained),
                    pending: Some(Ok(0)),
                    uncertain: unresolved,
                    ..Default::default()
                },
                interrupted,
                registry: Duration::ZERO,
                retirement: Duration::ZERO,
                flush: Duration::ZERO,
                acknowledged: false,
                recording: None,
                quiet_line: None,
                session_id: None,
                recording_wait: Duration::ZERO,
                sfx: crate::sfx::Sfx::new(false),
            };
            let mut partial = Broken::default();
            let latch = AtomicBool::new(false);
            assert_eq!(make().deliver(&mut partial, &latch, true), expected);
            assert_eq!(partial.writes, 2);
            assert_eq!(partial.bytes, b"an");
            let mut flush = Broken {
                flush_failure: true,
                ..Default::default()
            };
            assert_eq!(make().deliver(&mut flush, &latch, true), expected);
            assert_eq!(flush.bytes, b"answer\n");
            let mut ok = vec![];
            assert_eq!(
                make().deliver(&mut ok, &latch, true),
                if expected == 1 { 0 } else { expected }
            );
            assert_eq!(ok, b"answer\n");
        }
    }

    #[test]
    fn interruption_during_delivery_wins_over_a_broken_pipe() {
        struct InterruptOnWrite<'a>(&'a AtomicBool);
        impl Write for InterruptOnWrite<'_> {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                self.0.store(true, Ordering::SeqCst);
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                unreachable!()
            }
        }
        let latch = AtomicBool::new(false);
        let completion = Completion {
            original: 0,
            answer: Some("answer".into()),
            commands: vec![],
            health: Health {
                shutdown: Some(gev_ai::exec::ShutdownOutcome::Drained),
                pending: Some(Ok(0)),
                ..Default::default()
            },
            interrupted: false,
            registry: Duration::ZERO,
            retirement: Duration::ZERO,
            flush: Duration::ZERO,
            acknowledged: false,
            recording: None,
            quiet_line: None,
            session_id: None,
            recording_wait: Duration::ZERO,
                sfx: crate::sfx::Sfx::new(false),
        };
        assert_eq!(completion.deliver(InterruptOnWrite(&latch), &latch, true), 130);
    }
}
