//! Scriptable mock executor (SE1, test-gated).
//!
//! Never touches a process. It owns no reader and no child
//! handles; its cleanup reporting is always
//! `CleanupStatus::Complete` for that reason (A9.1's return
//! obligation is honoured trivially).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{
    CleanupStatus, CustodyId, CustodyPhase, CustodyReport, DispatchId, ExecControl, ExecOutcome,
    ExecResult, ExecutionSink, OutputExcerpt, OutputSnapshot, PreparedExecRequest, ShellExecutor,
    ShutdownOutcome,
};

#[derive(Default)]
struct MockInner {
    scripted: Mutex<VecDeque<ExecResult>>,
    progress: Mutex<Vec<OutputSnapshot>>,
    calls: AtomicUsize,
    requests: Mutex<Vec<PreparedExecRequest>>,
    controls: Mutex<Vec<ExecControl>>,
    blocking: AtomicBool,
    cancelled_at_entry: AtomicUsize,
    /// SE2a.3 custody scripting: when `mint_custody_phase` is
    /// set, `execute` returns its result with a fresh custody
    /// token and registers a report in that phase; tests then
    /// drive transitions with `set_custody_phase`.
    custody: Mutex<HashMap<CustodyId, CustodyReport>>,
    dispatch_custody: Mutex<HashMap<DispatchId, CustodyId>>,
    custody_acknowledged: Mutex<HashSet<CustodyId>>,
    custody_seq: AtomicUsize,
    mint_custody_phase: Mutex<Option<CustodyPhase>>,
    shutdown_calls: AtomicUsize,
}

/// A cloneable mock executor; clones share all state so a test
/// keeps a handle while the Session holds the trait object.
#[derive(Clone, Default)]
pub struct MockExecutor {
    inner: Arc<MockInner>,
}

impl MockExecutor {
    pub fn new() -> MockExecutor {
        MockExecutor::default()
    }

    /// Script one canned terminal result. The execution ID and
    /// the clamp flag are filled from the request at call time.
    pub fn script_result(&self, result: ExecResult) {
        self.inner
            .scripted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(result);
    }

    /// Script a canned terminal outcome with empty output and
    /// complete cleanup.
    pub fn script_outcome(&self, outcome: ExecOutcome) {
        self.script_result(ExecResult::new(super::ExecutionId(0), outcome));
    }

    /// Script a terminal result carrying output and cleanup facts.
    pub fn script_result_with(
        &self,
        outcome: ExecOutcome,
        output: OutputExcerpt,
        cleanup: CleanupStatus,
        redactions: usize,
    ) {
        let mut result = ExecResult::new(super::ExecutionId(0), outcome);
        result.output = output;
        result.cleanup = cleanup;
        result.redactions = redactions;
        self.script_result(result);
    }

    /// Script a progress snapshot emitted through the owned sink.
    pub fn script_progress(&self, snapshot: OutputSnapshot) {
        self.inner
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(snapshot);
    }

    /// Block inside `execute` until the execution control is
    /// cancelled (for cancellation and custody-transfer tests).
    pub fn blocking_until_cancelled(self) -> MockExecutor {
        self.inner.blocking.store(true, Ordering::SeqCst);
        self
    }

    pub fn set_blocking_until_cancelled(&self) {
        self.inner.blocking.store(true, Ordering::SeqCst);
    }

    /// Number of `execute` calls entered so far.
    pub fn calls(&self) -> usize {
        self.inner.calls.load(Ordering::SeqCst)
    }

    /// Every request the mock received, in call order.
    pub fn requests(&self) -> Vec<PreparedExecRequest> {
        self.inner
            .requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Every execution control the mock observed, in call order.
    pub fn controls(&self) -> Vec<ExecControl> {
        self.inner
            .controls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// How many calls entered with the control already cancelled.
    pub fn cancelled_at_entry(&self) -> usize {
        self.inner.cancelled_at_entry.load(Ordering::SeqCst)
    }

    /// The mock's cleanup statement: it owns no reader.
    pub const OWNS_NO_READER: &'static str =
        "mock executor owns no reader; cleanup Complete means nothing was left unreclaimed";

    /// SE2a.3: make subsequent `execute` calls mint a custody
    /// token whose report starts in `phase` (e.g. `Unresolved`
    /// for Session barrier tests). The result's cleanup is set
    /// to `Failed` for non-reclaimed phases so the pair
    /// (result, custody token) matches a real executor's
    /// unresolved return.
    pub fn mint_custody_in_phase(&self, phase: CustodyPhase) {
        *self
            .inner
            .mint_custody_phase
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(phase);
    }

    /// The most recently minted custody id, if any (test control).
    pub fn last_custody_id(&self) -> Option<CustodyId> {
        let map = self
            .inner
            .custody
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.keys().max_by_key(|id| id.0).copied()
    }

    /// Drive a minted entry to a new phase (simulating the
    /// reclaimer confirming settlement, a terminal failure, …).
    pub fn set_custody_phase(&self, id: CustodyId, phase: CustodyPhase) {
        let mut map = self
            .inner
            .custody
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(report) = map.get_mut(&id) {
            report.phase = phase;
            if phase == CustodyPhase::Abandoned {
                report.resources_not_reclaimed = true;
            }
        }
    }

    /// Whether the mock has recorded holder acknowledgment for a
    /// barrier-releasing custody report (mirrors the real contract:
    /// early acknowledgment of a non-releasing phase is ignored).
    pub fn custody_acknowledged(&self, id: CustodyId) -> bool {
        self.inner
            .custody_acknowledged
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&id)
    }

    /// Number of `shutdown` calls observed.
    pub fn shutdown_calls(&self) -> usize {
        self.inner.shutdown_calls.load(Ordering::SeqCst)
    }
}

impl ShellExecutor for MockExecutor {
    fn execute(
        &self,
        req: PreparedExecRequest,
        control: ExecControl,
        sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        self.inner.calls.fetch_add(1, Ordering::SeqCst);
        self.inner
            .requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(req.clone());
        self.inner
            .controls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(control.clone());

        let snapshots = self
            .inner
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for snapshot in &snapshots {
            sink.progress(snapshot);
        }

        let start = Instant::now();
        if control.is_cancelled() {
            self.inner
                .cancelled_at_entry
                .fetch_add(1, Ordering::SeqCst);
            let mut result = ExecResult::new(req.execution_id, ExecOutcome::Cancelled);
            result.duration = start.elapsed();
            result.timeout_clamped = req.timeout_clamped;
            return result;
        }

        if self.inner.blocking.load(Ordering::SeqCst) {
            while !control.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            let mut result = ExecResult::new(req.execution_id, ExecOutcome::Cancelled);
            result.duration = start.elapsed();
            result.timeout_clamped = req.timeout_clamped;
            return result;
        }

        let canned = self
            .inner
            .scripted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front();
        let mut result = canned.unwrap_or_else(|| {
            ExecResult::new(req.execution_id, ExecOutcome::Exited(0))
        });
        result.execution_id = req.execution_id;
        result.timeout_clamped = req.timeout_clamped;
        if result.duration.is_zero() {
            result.duration = start.elapsed();
        }
        // SE2a.3 custody scripting: mint a token + report when
        // the test asked for one.
        let mint = *self
            .inner
            .mint_custody_phase
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let needs_evidence = result.custody_id.is_none()
            && result.cleanup != CleanupStatus::Complete;
        let phase_to_mint = mint.or_else(|| {
            if needs_evidence {
                Some(match result.cleanup {
                    CleanupStatus::SurvivorsPossible => CustodyPhase::Reclaimed,
                    CleanupStatus::Failed(_) => CustodyPhase::Failed,
                    CleanupStatus::Complete => CustodyPhase::Reclaimed,
                })
            } else {
                None
            }
        });
        if let Some(phase) = phase_to_mint {
            let seq = self.inner.custody_seq.fetch_add(1, Ordering::SeqCst) as u64 + 1;
            let id = CustodyId(seq);
            let report = CustodyReport {
                custody_id: id,
                execution_id: req.execution_id,
                dispatch_id: req.dispatch_id,
                phase,
                leader_exit_known: true,
                live_members: if phase == CustodyPhase::Unresolved {
                    Some(1)
                } else {
                    Some(0)
                },
                // The mock models one settling attempt for every
                // post-running scripted phase; a Running entry has had
                // no cleanup attempt yet (matching CustodyReport
                // attempt-count semantics).
                attempts: if phase == CustodyPhase::Running { 0 } else { 1 },
                age: Duration::ZERO,
                last_error: if phase.releases_barrier() {
                    None
                } else {
                    Some(
                        result
                            .cleanup
                            .detail()
                            .unwrap_or("mock unresolved custody")
                            .to_string(),
                    )
                },
                resources_not_reclaimed: phase == CustodyPhase::Abandoned,
            };
            self.inner
                .custody
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id, report);
            self.inner
                .dispatch_custody
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(req.dispatch_id, id);
            result.custody_id = Some(id);
            if !phase.releases_barrier() && result.cleanup == CleanupStatus::Complete {
                result.cleanup = CleanupStatus::Failed(super::CleanupFailure::new(
                    "mock unresolved custody",
                ));
            }
        }
        result
    }

    fn custody_status(&self, id: CustodyId) -> Option<CustodyReport> {
        self.inner
            .custody
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned()
    }

    fn custody_status_for_dispatch(&self, dispatch: DispatchId) -> Option<CustodyReport> {
        let custody = self.inner.custody.lock().unwrap_or_else(|e| e.into_inner());
        let dispatch_map = self
            .inner
            .dispatch_custody
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let id = dispatch_map.get(&dispatch)?;
        custody.get(id).cloned()
    }

    fn outstanding_custody(&self) -> Vec<CustodyReport> {
        self.inner
            .custody
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|r| !r.phase.releases_barrier())
            .cloned()
            .collect()
    }

    fn shutdown(&self, _deadline: Duration) -> ShutdownOutcome {
        self.inner.shutdown_calls.fetch_add(1, Ordering::SeqCst);
        let outstanding = self.outstanding_custody();
        if outstanding.is_empty() {
            ShutdownOutcome::Drained
        } else {
            ShutdownOutcome::Outstanding(outstanding)
        }
    }

    fn abandon_custody(&self, id: CustodyId) -> Option<CustodyReport> {
        // Mirror the real contract: already-released entries are
        // returned unchanged; unresolved/failed entries receive one
        // recorded terminal Abandoned transition with the latest
        // failure retained and resources explicitly not reclaimed.
        let current = self.custody_status(id)?;
        if current.phase.releases_barrier() {
            return Some(current);
        }
        let mut map = self
            .inner
            .custody
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(report) = map.get_mut(&id) {
            report.phase = CustodyPhase::Abandoned;
            report.resources_not_reclaimed = true;
            if report.last_error.is_none() {
                report.last_error = Some(
                    "custody abandoned by host; remaining resources not reclaimed".to_string(),
                );
            }
        }
        let report = map.get(&id).cloned();
        report
    }

    fn acknowledge_custody(&self, id: CustodyId) {
        let map = self
            .inner
            .custody
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if map.get(&id).is_some_and(|r| r.phase.releases_barrier()) {
            self.inner
                .custody_acknowledged
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{exec::ExecDialect, exec::ResolvedShell};
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn request(id: u64) -> PreparedExecRequest {
        PreparedExecRequest {
            execution_id: super::super::ExecutionId(id),
            dispatch_id: DispatchId::mint(),
            command: "echo hi".to_string(),
            shell: ResolvedShell {
                dialect: ExecDialect::Bash,
                executable: PathBuf::from("/bin/bash"),
            },
            cwd: PathBuf::from("/tmp"),
            env: Vec::<(OsString, OsString)>::new(),
            timeout: Duration::from_secs(120),
            timeout_clamped: false,
            output_limits: super::super::OutputLimits::default(),
            redaction: super::super::RedactionConfig::default(),
        }
    }

    #[test]
    fn canned_results_calls_and_progress_are_observable() {
        let mock = MockExecutor::new();
        mock.script_outcome(ExecOutcome::Exited(7));
        mock.script_progress(OutputSnapshot {
            text: "working".to_string(),
            observed_bytes: 7,
            observed_lines: 1,
            truncated: false,
            boundary_safe_redaction: false,
        });
        let result = mock.execute(
            request(11),
            ExecControl::new(),
            Arc::new(super::super::NullSink),
        );
        assert_eq!(result.execution_id, super::super::ExecutionId(11));
        assert_eq!(result.outcome, ExecOutcome::Exited(7));
        assert_eq!(result.cleanup, CleanupStatus::Complete);
        assert_eq!(mock.calls(), 1);
        assert_eq!(mock.requests()[0].command, "echo hi");
        assert_eq!(mock.controls().len(), 1);
    }

    #[test]
    fn pre_cancelled_control_returns_cancelled_at_entry() {
        let mock = MockExecutor::new();
        mock.script_outcome(ExecOutcome::Exited(0));
        let control = ExecControl::new();
        control.cancel();
        let result = mock.execute(request(3), control, Arc::new(super::super::NullSink));
        assert_eq!(result.outcome, ExecOutcome::Cancelled);
        assert_eq!(mock.cancelled_at_entry(), 1);
        assert_eq!(mock.calls(), 1);
    }

    #[test]
    fn acknowledgment_is_restricted_to_barrier_releasing_phases() {
        let mock = MockExecutor::new();
        mock.mint_custody_in_phase(CustodyPhase::Unresolved);
        let result = mock.execute(
            request(5),
            ExecControl::new(),
            Arc::new(super::super::NullSink),
        );
        let id = result.custody_id.expect("custody token");
        mock.acknowledge_custody(id);
        assert!(
            !mock.custody_acknowledged(id),
            "early acknowledgment of Unresolved must be ignored"
        );
        mock.set_custody_phase(id, CustodyPhase::Abandoned);
        assert!(
            !mock.custody_acknowledged(id),
            "early acknowledgment must not carry into the terminal report"
        );
        mock.acknowledge_custody(id);
        assert!(
            mock.custody_acknowledged(id),
            "barrier-releasing acknowledgment must be recorded"
        );
    }

    #[test]
    fn blocking_mode_wakes_on_cancellation() {
        let mock = MockExecutor::new().blocking_until_cancelled();
        let control = ExecControl::new();
        let c2 = control.clone();
        let handle = std::thread::spawn({
            let mock = mock.clone();
            move || mock.execute(request(4), c2, Arc::new(super::super::NullSink))
        });
        // Wait until the call is observed, then cancel.
        let deadline = Instant::now() + Duration::from_secs(5);
        while mock.calls() == 0 {
            assert!(Instant::now() < deadline, "mock never entered execute");
            std::thread::sleep(Duration::from_millis(1));
        }
        control.cancel();
        let result = handle.join().unwrap();
        assert_eq!(result.outcome, ExecOutcome::Cancelled);
    }
}
