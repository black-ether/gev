use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::super::custody::ResourceStatus;
use super::super::super::{
    collector::BoundedCollector, CleanupStatus, CustodyId, CustodyReport, DispatchId, ExecControl,
    ExecOutcome, ExecResult, ExecutionSink, OutputExcerpt, OutputSnapshot, PreparedExecRequest,
    ShellExecutor, ShutdownOutcome,
};
use super::super::resources::{self, WindowsResourcePolicy};
use super::super::{execute_with_output_using_policy, WindowsOwnershipRegistry};
use super::encoding::spec_from_prepared;

/// Minimum interval between coalesced progress snapshots.
pub const SNAPSHOT_MIN_INTERVAL: Duration = Duration::from_millis(100);

/// Minimum new raw bytes before publishing a snapshot.
pub const SNAPSHOT_MIN_NEW_BYTES: usize = 4096;

pub(super) type Mailboxes = Mutex<HashMap<DispatchId, Option<OutputSnapshot>>>;

pub(super) struct ProgressMailbox<'a> {
    slots: &'a Mailboxes,
    dispatch: DispatchId,
    pub(super) last_at: Option<Instant>,
    last_raw: usize,
}

impl<'a> ProgressMailbox<'a> {
    pub(super) fn open(slots: &'a Mailboxes, dispatch: DispatchId) -> Result<Self, String> {
        let mut map = slots.lock().unwrap_or_else(|e| e.into_inner());
        // A malformed direct call cannot replace another worker's slot.
        let std::collections::hash_map::Entry::Vacant(entry) = map.entry(dispatch) else {
            return Err("dispatch already has an active progress mailbox".into());
        };
        entry.insert(None);
        Ok(Self {
            slots,
            dispatch,
            last_at: None,
            last_raw: 0,
        })
    }

    pub(super) fn publish(&mut self, collector: &BoundedCollector) {
        let raw = collector.raw_bytes_observed();
        if raw.saturating_sub(self.last_raw) < SNAPSHOT_MIN_NEW_BYTES
            || self
                .last_at
                .is_some_and(|at| at.elapsed() < SNAPSHOT_MIN_INTERVAL)
        {
            return;
        }
        self.last_raw = raw;
        self.last_at = Some(Instant::now());
        let snapshot = collector.progress_snapshot();
        if let Ok(mut slots) = self.slots.try_lock() {
            if let Some(slot) = slots.get_mut(&self.dispatch) {
                *slot = Some(snapshot);
            }
        }
    }
}

impl Drop for ProgressMailbox<'_> {
    fn drop(&mut self) {
        self.slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.dispatch);
    }
}

/// Native Windows executor. Each instance uses the same process-wide
/// ownership registry. Shutdown permanently closes admission for all
/// instances. Session teardown must only cancel and transfer its worker.
///
/// Session polls single-slot mailboxes. No host progress sink runs on
/// the supervisor thread and no progress thread owns terminal delivery.
/// Host enablement still requires process-wide reverse-inheritance
/// protection, approved resource policy values and host lifecycle wiring.
pub struct WindowsShellExecutor {
    registry: WindowsOwnershipRegistry,
    pub(super) mailboxes: Mailboxes,
    resource_policy: WindowsResourcePolicy,
    in_flight: AtomicUsize,
}

impl WindowsShellExecutor {
    #[cfg(feature = "test-support")]
    pub fn shutdown_probe(&self) -> impl crate::exec::shutdown_probe::Probe {
        self.registry.registry.clone()
    }

    pub fn new() -> Self {
        Self {
            registry: WindowsOwnershipRegistry::new(),
            mailboxes: Mutex::default(),
            resource_policy: resources::configured_policy(),
            in_flight: AtomicUsize::new(0),
        }
    }

    /// Construct the embedded facade over the one process-anchored core,
    /// binding a private clone once. Older/recreated `new()` facades remain
    /// unbound and are refused; a second bind or bind after shutdown fails.
    pub fn for_embedded_host() -> Result<Self, String> {
        Ok(Self {
            registry: WindowsOwnershipRegistry::for_embedded_host()?,
            mailboxes: Mutex::default(),
            resource_policy: resources::configured_policy(),
            in_flight: AtomicUsize::new(0),
        })
    }

    /// All ownership rows, including exceptional diagnostics sharing
    /// a dispatch and charged rows whose barrier report has expired.
    /// Keep a concrete facade for this view when attaching to Session.
    /// An empty outstanding-custody list alone cannot prove reclamation.
    pub fn resources(&self) -> Vec<ResourceStatus> {
        self.registry.resources()
    }

    /// Read-only live deposit-authority fence view for host reporting;
    /// `Err` means accounting is unresolved and must not be treated as zero.
    pub fn pending_deposit_authorities(&self) -> Result<usize, String> {
        self.registry.pending_deposit_authorities()
    }
}

impl Default for WindowsShellExecutor {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellExecutor for WindowsShellExecutor {
    fn execute(
        &self,
        req: PreparedExecRequest,
        control: ExecControl,
        _sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        struct InFlight<'a>(&'a AtomicUsize);
        impl Drop for InFlight<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        let _in_flight = InFlight(&self.in_flight);
        run_prepared(
            &self.registry,
            &self.mailboxes,
            &self.resource_policy,
            &req,
            control,
        )
    }

    fn custody_status(&self, id: CustodyId) -> Option<CustodyReport> {
        self.registry.status(id)
    }

    fn custody_status_for_dispatch(&self, dispatch: DispatchId) -> Option<CustodyReport> {
        self.registry.status_for_dispatch(dispatch)
    }

    fn outstanding_custody(&self) -> Vec<CustodyReport> {
        self.registry.outstanding()
    }

    fn shutdown(&self, deadline: Duration) -> ShutdownOutcome {
        self.registry.shutdown(deadline)
    }

    fn abandon_custody(&self, id: CustodyId) -> Option<CustodyReport> {
        self.registry.abandon(id)
    }

    fn acknowledge_custody(&self, id: CustodyId) {
        self.registry.acknowledge(id);
    }

    fn admission_status(&self) -> crate::exec::AdmissionStatus {
        self.registry.admission_status()
    }

    fn admission_status_with_pending(&self, pending: usize) -> crate::exec::AdmissionStatus {
        let pending = pending.saturating_sub(self.in_flight.load(Ordering::SeqCst));
        self.registry.admission_status_with_pending(pending)
    }

    fn take_progress(&self, dispatch: DispatchId) -> Option<OutputSnapshot> {
        self.mailboxes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&dispatch)?
            .take()
    }
}

/// Execute one prepared request through the accepted Windows supervisor
/// using a fresh spec per attempt. Translation/recheck/capacity failures
/// return `SpawnFailed` before any reserve or acquisition; once the
/// supervisor creates a process its own outcome/cleanup taxonomy applies
/// unchanged. No retry or second shell is attempted.
fn run_prepared(
    registry: &WindowsOwnershipRegistry,
    mailboxes: &Mailboxes,
    resource_policy: &WindowsResourcePolicy,
    req: &PreparedExecRequest,
    control: ExecControl,
) -> ExecResult {
    let started = Instant::now();
    let failed = |reason: String| ExecResult {
        execution_id: req.execution_id,
        outcome: ExecOutcome::SpawnFailed(reason),
        duration: started.elapsed(),
        timeout_clamped: req.timeout_clamped,
        output: OutputExcerpt::empty(),
        cleanup: CleanupStatus::Complete,
        custody_id: None,
        stream: None,
    };
    if control.is_cancelled() {
        let mut result = failed(String::new());
        result.outcome = ExecOutcome::Cancelled;
        return result;
    }
    let mut spec = match spec_from_prepared(req) {
        Ok(spec) => spec,
        Err(reason) => return failed(reason),
    };
    let mut mailbox = match ProgressMailbox::open(mailboxes, req.dispatch_id) {
        Ok(mailbox) => mailbox,
        Err(reason) => return failed(reason),
    };
    execute_with_output_using_policy(
        registry,
        req.dispatch_id,
        &mut spec,
        resource_policy,
        control,
        req.output_limits,
        req.spill.clone(),
        &mut |collector| mailbox.publish(collector),
    )
    .result
}

#[cfg(test)]
pub(crate) fn execute_prepared(
    registry: &WindowsOwnershipRegistry,
    dispatch_id: DispatchId,
    req: &PreparedExecRequest,
    control: ExecControl,
) -> ExecResult {
    let mut req = req.clone();
    req.dispatch_id = dispatch_id;
    let policy = resources::configured_policy();
    run_prepared(registry, &Mutex::default(), &policy, &req, control)
}
