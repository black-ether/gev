#![cfg_attr(not(unix), allow(dead_code))]

//! Platform-neutral custody registry core and backend boundary (SE2b.0).
//!
//! This module owns the shared custody state machine extracted from the
//! accepted Unix executor: registry entries and dispatch lookup,
//! reservation/admission/rollback, custody phase transitions, lease
//! transfer and quarantine, reclaimer scheduling and lifetime, shutdown
//! and cancellation coordination, report publication and attempt
//! accounting, holder acknowledgment and bounded eviction, and explicit
//! recorded abandonment.
//!
//! Platform ownership, process enumeration, signal delivery, reaping and
//! cleanup proof stay in the platform backend. The backend returns a
//! closed disposition and truthful facts; the shared core chooses the
//! public [`CustodyPhase`], because a backend attempt finishing is not
//! proof of reclamation (Codex §5).
//!
//! Backend ownership contract:
//! - The actual lease is always owned by the registry/core path that is
//!   holding it; every backend hook borrows it and never copies it.
//!   Core-owned lease storage is unwind-safe (`LeaseOwner`): an
//!   unconsumed lease is never dropped through its destructor during an
//!   unexpected unwind, and a protected hook panic leaves the lease with
//!   the caller so recovery can retain the actual resource owner without
//!   invoking the failing hook again.
//! - Every backend hook call is protected by `catch_unwind` **around a
//!   borrowed lease**, not around a closure that already owns the lease
//!   by value. The original panic message is preserved in report errors
//!   or internal terminal-retention diagnostics.
//! - [`CustodyBackend::attempt`] runs one bounded reclamation attempt
//!   outside all registry locks and returns a [`BackendAttempt`]. A
//!   panic is caught by the core and quarantines the same lease.
//! - [`CustodyBackend::observe`] reports already-established facts
//!   without initiating cleanup or blocking. A panic is caught and
//!   quarantines the actual lease with a truthful `Failed` report; the
//!   failing hook is not required again for recovery or publication.
//! - [`CustodyBackend::disarm_drop`] makes destructive destructor
//!   behavior inert before the lease moves into registry custody or a
//!   terminal release. A panic is caught; the actual lease is still
//!   quarantined (or terminal-retained) and recovery never depends on
//!   invoking the panicked hook again. Terminal hooks must be safe even
//!   when `disarm_drop` never completed or completed only partially.
//! - [`CustodyBackend::release_reclaimed`] is the explicit safe release
//!   after confirmed reclamation. It borrows the lease; on success it
//!   must leave the lease safe to drop (no cleanup/waits/I/O), after
//!   which the core drops it. A panic is caught and the actual lease is
//!   retained internally without rewriting terminal evidence or retrying
//!   disposal.
//! - [`CustodyBackend::release_ownership_lost`] releases a lease whose
//!   owned identity was lost without targeting that identity again.
//!   Same borrow/retention contract as `release_reclaimed`.
//! - [`CustodyBackend::dispose_abandoned`] is the separate disposal path
//!   used only after the core records the terminal `Abandoned` phase.
//!   It borrows the lease and must invoke no cleanup attempt; a panic is
//!   caught and the lease is retained without duplicate disposal or
//!   rewriting the recorded terminal report.
//!
//! Disposition semantics:
//! - `Unresolved` permits automatic retry by the single reclaimer.
//! - `OwnershipLost` with `residual_ownership = true` is quarantined and
//!   retained but is **not** automatically retried.
//! - `Quarantined` is retained in quarantine and requires an explicit
//!   recorded abandonment for disposal under the current policy.
//! - A backend may use `Unresolved` for safely recoverable residual
//!   resources while permanently disabling operations against an
//!   independently lost identity (for example a settled process with an
//!   unresolved reader). A retry must never repeat already-settled
//!   process cleanup or retarget a lost process identity.
//!
//! Terminal-hook guarantees and backend obligations:
//! - Catching a panic is not proof of safe resource disposal. The core
//!   guarantees only that a panicking terminal hook cannot reopen a
//!   released barrier, rewrite terminal evidence, trigger duplicate
//!   disposal, or destroy/drop the actual lease. It retains the lease in
//!   an internal non-dropping terminal-retention sink with the original
//!   panic text. Recorded abandonment can also retain an unresolved
//!   allocation explicitly through abandoned_residual.
//! - Terminal hooks must not unwind while holding freed memory in a way
//!   that becomes invalid to merely retain; they must perform any
//!   handle/memory release through unwind-safe ownership and must leave
//!   the borrowed lease safe to drop on success. Pending I/O memory that
//!   is still referenced by an operation must be retained, not freed.
//!   Backend invariants still govern whether disposal itself is valid.
//!
//! `residual_ownership` lets a future lease retain independently
//! unresolved resources (for example a pending reader alongside a
//! process/job) without forcing a process-only interpretation.
//!
//! Registry rules preserved from the accepted Unix implementation:
//! - One entry per dispatch, keyed by a registry-issued opaque
//!   [`CustodyId`] and indexed by the globally unique [`DispatchId`].
//! - Capacity and reclaimer availability are reserved before resource
//!   creation; admission closure and insertion are atomic under the
//!   registry map lock. Failures release entries only for genuine
//!   no-resource outcomes.
//! - Transfer publishes `Cleaning` before waking the reclaimer. Failed
//!   transfer returns/quarantines the actual lease; no hidden cleanup or
//!   untracked reclamation thread is created.
//! - Quarantine ownership transfer and terminal publication are
//!   serialized through entry state with lock order `registry map ->
//!   entry state -> quarantine`; stale publication never overwrites a
//!   barrier-releasing report.
//! - Deposit capabilities are single-consumption handles. A claim is
//!   authorized only from `Active` (running/cleaning) or
//!   `AwaitingDeposit` (failed/abandoned); repeated or invalid claims
//!   never reset, overwrite or release existing ownership. Missing-entry
//!   and duplicate retentions are paired with visible charged entries so
//!   admission and shutdown fail closed; valid reservation paths remain
//!   bounded by capacity.
//! - No cleanup, blocking I/O, waits, signals or external callbacks run
//!   under registry locks.
//! - Terminal reports are retained until the holder acknowledges them;
//!   producer completion never acknowledges, and early acknowledgment is
//!   ignored. Eviction under capacity pressure only removes released,
//!   holder-acknowledged reports; admission refuses at saturating
//!   `2 * capacity`.
//! - One tracked reclaimer per registry. Attempts use a 750 ms budget,
//!   retries a 250 ms interval, rotate the queue for fairness, keep the
//!   registry core alive while unresolved entries remain, and exit after
//!   settlement and loss of external handles. Permanent retention of an
//!   irrecoverable barrier-held failure after all external handles are
//!   dropped remains the documented limitation.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use super::{
    CustodyId, CustodyPhase, CustodyReport, DispatchId, ExecControl, ExecutionId, ShutdownOutcome,
};

/// Concurrent dispatches with a held barrier or an outstanding resource obligation.
pub const CUSTODY_REGISTRY_CAPACITY: usize = 64;
/// Bounded budget for one reclaimer attempt on one entry.
pub(crate) const RECLAIM_ATTEMPT_BUDGET: Duration = Duration::from_millis(750);
/// Delay before a still-unresolved entry is attempted again.
pub(crate) const RECLAIM_RETRY_DELAY: Duration = Duration::from_millis(250);

/// Deterministic registry fault/synchronization seams. Re-exported through
/// the Unix test seam module to preserve existing test paths; inert in
/// production.
pub mod test_seams {
    use std::sync::atomic::{AtomicBool, Ordering};

    /// When set, spawning the custody registry's reclaimer thread fails.
    pub static FAIL_RECLAIMER_START: AtomicBool = AtomicBool::new(false);

    /// When set, the next registered lease transfer simulates a send
    /// failure (receiver gone), so the lease must be quarantined as a
    /// terminal failure with no hidden Drop cleanup or untracked thread.
    pub static FAIL_LEASE_TRANSFER: AtomicBool = AtomicBool::new(false);

    /// When set, the next reclaimer attempt panics inside the attempt's
    /// catch_unwind boundary, simulating a reclaimer failure whose lease
    /// must be quarantined as a queryable terminal failure.
    pub static PANIC_IN_RECLAIM_ATTEMPT: AtomicBool = AtomicBool::new(false);

    /// Deterministic handoff seam for the transferred-lease quarantine
    /// path: when armed, the thread that inserted the lease into the
    /// registry quarantine pauses between that ownership transfer and
    /// terminal report publication. Inert in production.
    static QUARANTINE_BEFORE_PUBLISH_ARMED: AtomicBool = AtomicBool::new(false);
    pub static QUARANTINE_BEFORE_PUBLISH_ENTERED: AtomicBool = AtomicBool::new(false);
    pub static QUARANTINE_BEFORE_PUBLISH_RELEASED: AtomicBool = AtomicBool::new(false);

    pub fn arm_quarantine_before_publish() {
        QUARANTINE_BEFORE_PUBLISH_ENTERED.store(false, Ordering::SeqCst);
        QUARANTINE_BEFORE_PUBLISH_RELEASED.store(false, Ordering::SeqCst);
        QUARANTINE_BEFORE_PUBLISH_ARMED.store(true, Ordering::SeqCst);
    }

    pub fn release_quarantine_before_publish() {
        QUARANTINE_BEFORE_PUBLISH_RELEASED.store(true, Ordering::SeqCst);
    }

    pub(crate) fn maybe_block_quarantine_before_publish() {
        if QUARANTINE_BEFORE_PUBLISH_ARMED.load(Ordering::SeqCst)
            && QUARANTINE_BEFORE_PUBLISH_ARMED.swap(false, Ordering::SeqCst)
        {
            QUARANTINE_BEFORE_PUBLISH_ENTERED.store(true, Ordering::SeqCst);
            while !QUARANTINE_BEFORE_PUBLISH_RELEASED.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
}

/// Closed outcome of one backend reclamation attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackendDisposition {
    /// Confirmed reclamation: the backend proved every residual resource
    /// owned by the actual lease is gone. A sequence merely finishing is
    /// not proof; this disposition is the proof claim.
    Reclaimed,
    /// Ownership remains unresolved and permits automatic retry by the
    /// single reclaimer after the configured retry interval. A backend
    /// may use this for safely recoverable residual resources while
    /// permanently disabling operations against an independently lost
    /// identity; a retry must never repeat already-settled process
    /// cleanup or retarget a lost process identity.
    Unresolved,
    /// Ownership of the owned identity was lost. No later attempt may
    /// target that identity. With `residual_ownership = true` the lease
    /// is quarantined and retained but is not automatically retried;
    /// release under the current policy requires explicit recorded
    /// abandonment.
    OwnershipLost,
    /// Residual ownership exists that cannot safely be retried or
    /// released. It is retained in registry quarantine and requires an
    /// explicit recorded abandonment for disposal under the current
    /// policy.
    #[allow(dead_code)] // neutral boundary variant used by tests/future platform adapters
    Quarantined,
}

/// Truthful facts established by one backend attempt. The shared core,
/// not the backend, chooses the public custody phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackendAttempt {
    pub disposition: BackendDisposition,
    /// Whether the leader's exit was actually observed.
    pub leader_exit_known: bool,
    /// Live owned members if this attempt established a count; `None`
    /// means genuinely unknown, never a guessed zero.
    pub live_members: Option<usize>,
    /// Latest failure detail, content-free of command/environment data.
    pub last_error: Option<String>,
    /// Non-fatal historical cleanup error preserved alongside confirmed
    /// reclamation.
    pub historical_error: Option<String>,
    /// Whether the actual lease still carries unresolved ownership that
    /// must be retained or quarantined rather than released.
    pub residual_ownership: bool,
}

/// State observed from a lease without running cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackendObservedState {
    /// Confirmed reclamation is already established.
    Reclaimed,
    /// Ownership is already lost; the identity must not be targeted.
    OwnershipLost,
    /// Residual ownership is still held by the lease.
    Residual,
}

/// Already-established lease facts observed for settlement or unwind.
/// Observation must be non-panicking, non-blocking and side-effect-free:
/// it never initiates cleanup, waits, I/O or cancellation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackendObservation {
    pub state: BackendObservedState,
    pub leader_exit_known: bool,
    pub live_members: Option<usize>,
    pub last_error: Option<String>,
    pub historical_error: Option<String>,
    /// Whether residual ownership remains with the lease.
    pub residual_ownership: bool,
}

impl BackendObservation {
    /// Observation for an already confirmed reclaimed lease.
    pub(crate) fn reclaimed(historical_error: Option<String>) -> BackendObservation {
        BackendObservation {
            state: BackendObservedState::Reclaimed,
            leader_exit_known: true,
            live_members: Some(0),
            last_error: None,
            historical_error,
            residual_ownership: false,
        }
    }

    /// Observation for an already lost ownership.
    pub(crate) fn ownership_lost(
        leader_exit_known: bool,
        residual_ownership: bool,
    ) -> BackendObservation {
        BackendObservation {
            state: BackendObservedState::OwnershipLost,
            leader_exit_known,
            live_members: None,
            last_error: None,
            historical_error: None,
            residual_ownership,
        }
    }

    /// Observation for a lease that still owns residual resources.
    pub(crate) fn residual(leader_exit_known: bool) -> BackendObservation {
        BackendObservation {
            state: BackendObservedState::Residual,
            leader_exit_known,
            live_members: None,
            last_error: None,
            historical_error: None,
            residual_ownership: true,
        }
    }
}

/// Platform lease ownership and lifecycle boundary.
///
/// Implementations are shared by reference across the registry/reclaimer
/// thread, hence `Send + Sync + 'static`; the lease itself moves across
/// threads, hence `Send + 'static`. Implementations may be zero-sized
/// adapters delegating to static functions.
///
/// All hooks borrow the lease (`&mut` for actions, `&` for observation):
/// the core keeps continuous ownership across every protected call, so a
/// panicking hook cannot consume or drop the actual lease. The core
/// catches every hook panic and retains the same lease without invoking
/// that failing hook again. Unless the backend reports abandoned residuals,
/// terminal success permits drop. Hooks must be safe for leases whose destructor was
/// never disarmed or was only partially disarmed.
pub(crate) trait CustodyBackend: Send + Sync + 'static {
    /// The actual residual resource ownership for one dispatch. It may
    /// hold several independently unresolved resources; the core never
    /// interprets its fields. Its destructor may be destructive while
    /// armed; the core never drops an unconsumed lease on unwind.
    type Lease: Send + 'static;

    /// Run one bounded reclamation attempt against the actual lease.
    /// No registry lock is held across this call. The core increments
    /// the attempt count and catches panics, retaining the same lease.
    fn attempt(&self, lease: &mut Self::Lease, budget: Duration) -> BackendAttempt;

    /// Observe already-established facts without initiating cleanup.
    /// Should not block, wait or perform I/O; the core catches a panic
    /// and quarantines the actual lease with truthful failure evidence.
    fn observe(&self, lease: &Self::Lease) -> BackendObservation;

    /// Disarm any destructive destructor behavior before the lease is
    /// moved into registry custody (transfer, reclaimer or quarantine).
    /// The lease keeps all residual ownership; no cleanup is run. The
    /// core catches a panic and still retains the actual lease.
    fn disarm_drop(&self, lease: &mut Self::Lease);

    /// Explicit safe release after confirmed reclamation. Must not run
    /// cleanup, waits, I/O or cancellation. On success the hook must
    /// leave `lease` safe to drop (all released/closed state settled);
    /// the core then drops it. A panic is caught and the lease is
    /// retained internally without retrying disposal.
    fn release_reclaimed(&self, lease: &mut Self::Lease);

    /// Explicit release after ownership was lost. Must not target the
    /// lost identity or initiate cleanup. Same unwind/retention contract
    /// as [`CustodyBackend::release_reclaimed`].
    fn release_ownership_lost(&self, lease: &mut Self::Lease);

    /// Separate disposal after a recorded `Abandoned` transition. Must
    /// not run a hidden cleanup attempt or untracked reclamation thread,
    /// and must be safe even if prior disarm never completed. On success
    /// it must leave `lease` safe to drop or report abandoned residuals.
    /// A panic retains the lease without duplicate disposal.
    fn dispose_abandoned(&self, lease: &mut Self::Lease);

    /// A backend that can leave unsafe-to-free resources after recorded
    /// abandonment returns their reason here. Called inside the same
    /// protected terminal operation, before the lease can be dropped.
    fn abandoned_residual(&self, _lease: &Self::Lease) -> Option<&'static str> {
        None
    }
}

/// Panic payload text for truthful report/diagnostic preservation.
fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

/// Run one backend hook with `catch_unwind` while the caller retains
/// ownership of the lease outside the closure.
fn catch_hook<T>(hook: impl FnOnce() -> T) -> Result<T, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(hook)) {
        Ok(value) => Ok(value),
        Err(payload) => Err(panic_payload_message(payload.as_ref())),
    }
}

fn merge_error(existing: Option<String>, addition: String) -> String {
    match existing {
        Some(existing) if !existing.is_empty() => format!("{existing}; {addition}"),
        _ => addition,
    }
}

/// Unwind-safe owner for the actual backend lease.
///
/// `LeaseOwner` deliberately never drops its contained lease implicitly:
/// backend lease destructors may perform destructive cleanup while armed
/// (or be only partially disarmed). Every backend hook is called through
/// the owner's borrow while the owner itself remains on the caller's
/// stack, so a hook panic leaves the actual lease here. The core then
/// explicitly transfers it into quarantine/terminal retention, or drops
/// it only after a successful terminal hook left it safe to drop. If an
/// unexpected unwind drops the owner itself, the inner lease is forgotten
/// rather than running a hidden destructive destructor.
struct LeaseOwner<B: CustodyBackend> {
    lease: Option<B::Lease>,
}

impl<B: CustodyBackend> LeaseOwner<B> {
    fn new(lease: B::Lease) -> LeaseOwner<B> {
        LeaseOwner { lease: Some(lease) }
    }

    fn get(&self) -> &B::Lease {
        self.lease
            .as_ref()
            .expect("LeaseOwner always holds its lease until explicit take")
    }

    fn get_mut(&mut self) -> &mut B::Lease {
        self.lease
            .as_mut()
            .expect("LeaseOwner always holds its lease until explicit take")
    }

    /// Explicitly take the lease out for terminal success/retention.
    fn take(mut self) -> Option<B::Lease> {
        self.lease.take()
    }
}

impl<B: CustodyBackend> Drop for LeaseOwner<B> {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            // Never run an unconsumed lease destructor on unwind or on
            // container loss. Expected paths explicitly recover/consume
            // the lease; this is only a defensive no-destructive-drop
            // backstop.
            std::mem::forget(lease);
        }
    }
}

#[allow(dead_code)] // fields are read by regressions/diagnostics
struct TerminalRetention<B: CustodyBackend> {
    id: CustodyId,
    lease: LeaseOwner<B>,
    operation: &'static str,
    panic: String,
    _payload: Option<Box<dyn std::any::Any + Send>>,
}

#[derive(Clone, Copy)]
enum TerminalOperation {
    ReleaseReclaimed,
    ReleaseOwnershipLost,
    DisposeAbandoned,
}

#[derive(Debug, Clone)]
enum DepositClaimRejection {
    MissingEntry,
    EntryMismatch,
    InvalidOwner(ResourceState),
}

#[derive(Clone, Copy)]
enum RetentionKind {
    /// A terminal hook failed for an entry that should still be registered.
    TerminalFailure,
    /// A late deposit arrived after its entry was removed as empty/evicted.
    MissingDeposit,
    /// A repeated/concurrent deposit claim arrived for an existing owner.
    InvalidDeposit,
}

impl TerminalOperation {
    fn name(self) -> &'static str {
        match self {
            TerminalOperation::ReleaseReclaimed => "release_reclaimed",
            TerminalOperation::ReleaseOwnershipLost => "release_ownership_lost",
            TerminalOperation::DisposeAbandoned => "dispose_abandoned",
        }
    }
}

/// Ownership is orthogonal to execution phase. No diagnostic owns a lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResourceState {
    Active,
    Reclaimer,
    Quarantined,
    Disposing,
    /// The reservation relinquished the entry after a post-fork failure
    /// while live deposit handles may still deliver the actual owner.
    AwaitingDeposit,
    /// A deposit claim owns the actual lease and is observing/disposing
    /// it before terminal publication.
    Depositing,
    Retained {
        operation: &'static str,
        reason: String,
        panicked: bool,
    },
    Disposed,
    UnknownAcquisition,
}

#[derive(Debug, Clone)]
pub(crate) struct ResourceStatus {
    pub report: CustodyReport,
    pub owner: ResourceState,
    pub charged: bool,
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub report_evicted: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub acquisition_unknown: bool,
}

#[derive(Clone)]
struct EntryShared {
    state: Arc<Mutex<EntryState>>,
}

impl EntryState {
    fn charged(&self) -> bool {
        !self.phase.releases_barrier()
            || self.acquisition_unknown
            || self.owner != ResourceState::Disposed
    }

    fn resources(&self, id: CustodyId) -> ResourceStatus {
        let owner = match self.owner {
            ResourceState::Disposed if self.acquisition_unknown => {
                ResourceState::UnknownAcquisition
            }
            ResourceState::Active | ResourceState::Reclaimer if self.phase.is_terminal() => {
                ResourceState::Disposing
            }
            ResourceState::Quarantined if self.phase.releases_barrier() => ResourceState::Disposing,
            _ => self.owner.clone(),
        };
        ResourceStatus {
            report: EntryShared::report_locked(id, self),
            owner,
            charged: self.charged(),
            report_evicted: self.report_evicted,
            acquisition_unknown: self.acquisition_unknown,
        }
    }
}

struct EntryState {
    owner: ResourceState,
    report_evicted: bool,
    acquisition_unknown: bool,
    execution_id: ExecutionId,
    dispatch_id: DispatchId,
    phase: CustodyPhase,
    leader_exit_known: bool,
    live_members: Option<usize>,
    attempts: u32,
    started: Instant,
    last_error: Option<String>,
    resources_not_reclaimed: bool,
    abandon_requested: bool,
    control: Option<ExecControl>,
    /// Whether the relevant holder has acknowledged consuming this
    /// terminal report, so its slot may be reclaimed under capacity
    /// pressure. Set only by [`CustodyRegistry::acknowledge`], never
    /// by producer-side completion.
    holder_observed: bool,
    /// Number of live single-use [`CustodyDeposit`] capabilities that could
    /// still deliver a late owner. A handle alone never charges an empty
    /// reservation; it qualifies whether a post-fork relinquished entry
    /// still has a possible deliverer.
    live_deposit_handles: usize,
}

impl EntryShared {
    fn new(execution_id: ExecutionId, dispatch_id: DispatchId, control: ExecControl) -> EntryShared {
        EntryShared {
            state: Arc::new(Mutex::new(EntryState {
                execution_id,
                dispatch_id,
                phase: CustodyPhase::Running,
                leader_exit_known: false,
                live_members: None,
                attempts: 0,
                started: Instant::now(),
                last_error: None,
                resources_not_reclaimed: false,
                abandon_requested: false,
                control: Some(control),
                holder_observed: false,
                owner: ResourceState::Active,
                report_evicted: false,
                acquisition_unknown: false,
                live_deposit_handles: 0,
            })),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, EntryState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn phase(&self) -> CustodyPhase {
        self.lock().phase
    }

    fn report(&self, id: CustodyId) -> CustodyReport {
        let s = self.lock();
        Self::report_locked(id, &s)
    }

    fn report_locked(id: CustodyId, s: &EntryState) -> CustodyReport {
        CustodyReport {
            custody_id: id,
            execution_id: s.execution_id,
            dispatch_id: s.dispatch_id,
            phase: s.phase,
            leader_exit_known: s.leader_exit_known,
            live_members: s.live_members,
            attempts: s.attempts,
            age: s.started.elapsed(),
            last_error: s.last_error.clone(),
            resources_not_reclaimed: s.resources_not_reclaimed,
        }
    }
}

struct RegistryMap {
    entries: HashMap<CustodyId, EntryShared>,
    by_dispatch: HashMap<DispatchId, CustodyId>,
}

impl RegistryMap {
    fn remove(&mut self, id: CustodyId) -> Option<EntryShared> {
        let removed = self.entries.remove(&id);
        if let Some(shared) = &removed {
            let dispatch = shared.lock().dispatch_id;
            if self.by_dispatch.get(&dispatch) == Some(&id) {
                self.by_dispatch.remove(&dispatch);
            }
        }
        removed
    }
}

/// Covers the channel, the retry queue and the worker stack. Even
/// receiver destruction or an unwind outside a backend hook returns
/// ownership to the original entry. No backend calls in this Drop.
struct Delivery<B: CustodyBackend> {
    core: Arc<RegistryInner<B>>,
    id: CustodyId,
    shared: EntryShared,
    owner: Option<LeaseOwner<B>>,
}

impl<B: CustodyBackend> Delivery<B> {
    fn into_owner(mut self) -> LeaseOwner<B> {
        self.owner.take().expect("one delivery")
    }

    fn owner_mut(&mut self) -> &mut LeaseOwner<B> {
        self.owner.as_mut().expect("undelivered lease")
    }
}

impl<B: CustodyBackend> Drop for Delivery<B> {
    fn drop(&mut self) {
        let Some(owner) = self.owner.take() else {
            return;
        };
        let mut s = self.shared.lock();
        if s.phase.releases_barrier() {
            self.core.retain_terminal(
                &mut s,
                self.id,
                owner,
                "interrupted delivery",
                "terminal disposal unconfirmed".to_owned(),
                None,
            );
        } else {
            self.core.quarantine_insert(self.id, owner);
            s.owner = ResourceState::Quarantined;
            s.phase = CustodyPhase::Failed;
            s.control = None;
            s.last_error = Some(merge_error(
                s.last_error.take(),
                "reclaimer interrupted, lease quarantined".to_owned(),
            ));
        }
    }
}

enum ReclaimMsg<B: CustodyBackend> {
    Lease {
        id: CustodyId,
        lease: Delivery<B>,
        shared: EntryShared,
    },
    Abandon {
        id: CustodyId,
    },
}

struct RegistryInner<B: CustodyBackend> {
    anchored: bool,
    backend: B,
    capacity: usize,
    next_id: AtomicU64,
    closed: AtomicBool,
    map: Mutex<RegistryMap>,
    reclaimer_tx: Mutex<Option<mpsc::Sender<ReclaimMsg<B>>>>,
    reclaimer_join: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Leases whose owner cannot safely resume or retry (reclaimer
    /// panic, deposit unwind, transfer failure, observation/disarming
    /// failure, or a backend-reported quarantined residual). Values are
    /// unwind-safe owners; abandonment removes and disposes of them after
    /// recording the terminal transition, and live entries are never
    /// silently lost.
    quarantine: Mutex<HashMap<CustodyId, LeaseOwner<B>>>,
    /// At most one terminal residual per charged entry on valid paths.
    /// Every retained lease is paired with a visible charged entry: a
    /// missing-entry arrival resurrects its original entry, while an
    /// unexpected duplicate claim gets its own charged diagnostic entry
    /// rather than an entryless or hidden retention. Caller-contract
    /// violations can therefore exceed the original reservation capacity,
    /// but admission and shutdown still see every retained lease and fail
    /// closed. The terminal report/barrier state is never rewritten; the
    /// actual lease is retained with the original diagnostic so it is
    /// never silently freed or dropped through a destructive destructor,
    /// and no duplicate terminal disposal is initiated.
    terminal_retained: Mutex<Vec<TerminalRetention<B>>>,
}

impl<B: CustodyBackend> RegistryInner<B> {
    /// Invoke disarm_drop outside all registry locks with the lease still
    /// owned by `lease`. Returns the preserved panic text on failure; the
    /// caller still retains the actual lease.
    fn disarm_protected(&self, lease: &mut LeaseOwner<B>) -> Option<String> {
        match catch_hook(|| self.backend.disarm_drop(lease.get_mut())) {
            Ok(()) => None,
            Err(panic) => Some(format!("disarming lease destructor panicked: {panic}")),
        }
    }

    /// Insert an already-owned lease into quarantine under only the
    /// quarantine lock (no backend hook runs here).
    fn quarantine_insert(&self, id: CustodyId, lease: LeaseOwner<B>) {
        self.quarantine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, lease);
    }

    fn take_quarantine(&self, id: CustodyId) -> Option<LeaseOwner<B>> {
        self.quarantine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id)
    }

    fn shared_for_entry(&self, id: CustodyId) -> Option<EntryShared> {
        self.map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .get(&id)
            .cloned()
    }

    /// Run one terminal hook with the lease borrowed from `lease`.
    ///
    /// On success the hook must have left the lease safe to drop, so the
    /// core explicitly drops the contained lease. On panic the actual
    /// lease is retained intact (no destructor, no retry/duplicate
    /// disposal) with its original panic text; terminal report and
    /// barrier state are not rewritten. A missing destination is
    /// resurrected as a charged retained entry with the shared report
    /// identity, never as an entryless retention. Success never clears an
    /// existing retained ownership. Caller must hold no registry lock.
    fn finish_terminal(
        &self,
        id: CustodyId,
        shared: &EntryShared,
        lease: LeaseOwner<B>,
        operation: TerminalOperation,
    ) {
        let mut lease = lease;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            match operation {
                TerminalOperation::ReleaseReclaimed => {
                    self.backend.release_reclaimed(lease.get_mut())
                }
                TerminalOperation::ReleaseOwnershipLost => {
                    self.backend.release_ownership_lost(lease.get_mut())
                }
                TerminalOperation::DisposeAbandoned => {
                    self.backend.dispose_abandoned(lease.get_mut());
                    return self.backend.abandoned_residual(lease.get());
                }
            }
            None
        }));
        let (reason, payload) = match result {
            Ok(None) => {
                // Release capacity only after disposal. A racing eviction
                // can hide the report but cannot detach a charged entry.
                let _ = catch_hook(|| drop(lease.take()));
                let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
                let mut evicted = false;
                if let Some(entry) = map.entries.get(&id) {
                    if Arc::ptr_eq(&entry.state, &shared.state) {
                        let mut s = shared.lock();
                        // Never release a charge over another retained owner.
                        if !matches!(s.owner, ResourceState::Retained { .. }) {
                            s.owner = ResourceState::Disposed;
                            evicted = s.report_evicted;
                        }
                    }
                }
                if evicted {
                    map.remove(id);
                }
                return;
            }
            Ok(Some(reason)) => (reason.to_owned(), None),
            Err(payload) => (panic_payload_message(payload.as_ref()), Some(payload)),
        };
        self.retain_unexpected_owner(
            id,
            shared,
            lease,
            operation.name(),
            reason,
            payload,
            RetentionKind::TerminalFailure,
        );
    }

    fn retain_terminal(
        &self,
        s: &mut EntryState,
        id: CustodyId,
        lease: LeaseOwner<B>,
        operation: &'static str,
        reason: String,
        payload: Option<Box<dyn std::any::Any + Send>>,
    ) {
        s.owner = ResourceState::Retained {
            operation,
            reason: reason.clone(),
            panicked: payload.is_some(),
        };
        self.push_terminal_retention(id, lease, operation, reason, payload);
    }

    fn push_terminal_retention(
        &self,
        id: CustodyId,
        lease: LeaseOwner<B>,
        operation: &'static str,
        reason: String,
        payload: Option<Box<dyn std::any::Any + Send>>,
    ) {
        let mut retained = self
            .terminal_retained
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        debug_assert!(
            !retained.iter().any(|r| r.id == id),
            "one terminal retention per charged entry"
        );
        retained.push(TerminalRetention {
            id,
            lease,
            operation,
            panic: reason,
            _payload: payload,
        });
    }

    /// Retain an unexpected owner in an existing charged entry when valid,
    /// otherwise in a new visibly charged diagnostic entry. Lock order is
    /// map -> entry -> terminal retention; no backend hook runs here.
    fn retain_unexpected_owner(
        &self,
        source_id: CustodyId,
        source_shared: &EntryShared,
        lease: LeaseOwner<B>,
        operation: &'static str,
        reason: String,
        payload: Option<Box<dyn std::any::Any + Send>>,
        kind: RetentionKind,
    ) {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(kind, RetentionKind::TerminalFailure)
            && map
                .entries
                .get(&source_id)
                .is_some_and(|entry| Arc::ptr_eq(&entry.state, &source_shared.state))
        {
            let mut s = source_shared.lock();
            if !matches!(s.owner, ResourceState::Retained { .. }) {
                self.retain_terminal(&mut s, source_id, lease, operation, reason, payload);
                return;
            }
        }
        if matches!(
            kind,
            RetentionKind::TerminalFailure | RetentionKind::MissingDeposit
        ) && !map.entries.contains_key(&source_id)
        {
            let dispatch_id = {
                let mut s = source_shared.lock();
                let previous_error = s.last_error.take();
                let diagnostic = if matches!(kind, RetentionKind::TerminalFailure) {
                    format!("custody entry missing when terminal publication failed; {reason}")
                } else {
                    reason.clone()
                };
                s.owner = ResourceState::Retained {
                    operation,
                    reason: reason.clone(),
                    panicked: payload.is_some(),
                };
                s.phase = CustodyPhase::Failed;
                s.control = None;
                s.report_evicted = false;
                s.abandon_requested = false;
                s.holder_observed = false;
                s.last_error = Some(merge_error(previous_error, diagnostic));
                s.dispatch_id
            };
            map.entries.insert(source_id, source_shared.clone());
            if !map.by_dispatch.contains_key(&dispatch_id) {
                map.by_dispatch.insert(dispatch_id, source_id);
            }
            self.push_terminal_retention(source_id, lease, operation, reason, payload);
            return;
        }
        let (execution_id, dispatch_id, leader_exit_known, live_members) = {
            let s = source_shared.lock();
            (
                s.execution_id,
                s.dispatch_id,
                s.leader_exit_known,
                s.live_members,
            )
        };
        let synthetic_id = CustodyId(self.next_id.fetch_add(1, Ordering::SeqCst));
        let synthetic = EntryShared::new(execution_id, dispatch_id, ExecControl::new());
        {
            let mut s = synthetic.lock();
            s.owner = ResourceState::Retained {
                operation,
                reason: reason.clone(),
                panicked: payload.is_some(),
            };
            s.phase = CustodyPhase::Failed;
            s.control = None;
            s.leader_exit_known = leader_exit_known;
            s.live_members = live_members;
            s.last_error = Some(format!(
                "unexpected retained ownership for custody {source_id:?}: {reason}"
            ));
        }
        map.entries.insert(synthetic_id, synthetic);
        if !map.by_dispatch.contains_key(&dispatch_id) {
            map.by_dispatch.insert(dispatch_id, synthetic_id);
        }
        self.push_terminal_retention(synthetic_id, lease, operation, reason, payload);
    }

    /// Dispose of a lease removed after its entry already recorded a
    /// barrier-releasing terminal transition through another path.
    /// Never runs cleanup or rewrites evidence; caller must hold no
    /// registry lock.
    fn dispose_after_terminal(
        &self,
        id: CustodyId,
        shared: &EntryShared,
        lease: LeaseOwner<B>,
        phase: CustodyPhase,
    ) {
        debug_assert!(phase.releases_barrier());
        let operation = match phase {
            CustodyPhase::Reclaimed => TerminalOperation::ReleaseReclaimed,
            _ => TerminalOperation::DisposeAbandoned,
        };
        self.finish_terminal(id, shared, lease, operation);
    }

    /// Insert the actual lease into quarantine, then publish the terminal
    /// transition under the entry lock. If the entry already released its
    /// barrier, the stale lease is removed and disposed after all locks
    /// are dropped. Lock order is registry map -> entry state ->
    /// quarantine; backend hooks run before insertion or after all locks
    /// are released. `apply` receives an optional disarm-panic message
    /// (the lease is still quarantined when disarming panicked).
    fn quarantine_with_transition(
        &self,
        id: CustodyId,
        shared: &EntryShared,
        mut lease: LeaseOwner<B>,
        apply: impl FnOnce(&mut EntryState, Option<String>),
    ) {
        let disarm_panic = self.disarm_protected(&mut lease);
        self.quarantine_with_transition_after_disarm(
            id,
            shared,
            lease,
            disarm_panic,
            apply,
        );
    }

    /// Variant used when disarming was already attempted outside locks
    /// (for example a reclaimer retry whose disarm panicked) so recovery
    /// never repeats the failing hook.
    fn quarantine_with_transition_after_disarm(
        &self,
        id: CustodyId,
        shared: &EntryShared,
        lease: LeaseOwner<B>,
        disarm_panic: Option<String>,
        apply: impl FnOnce(&mut EntryState, Option<String>),
    ) {
        let (lease_to_dispose, released_phase) = {
            let mut s = shared.lock();
            self.quarantine_insert(id, lease);
            s.owner = ResourceState::Quarantined;
            if s.phase.releases_barrier() {
                (self.take_quarantine(id), Some(s.phase))
            } else {
                apply(&mut s, disarm_panic);
                (None, None)
            }
        };
        if let Some(lease) = lease_to_dispose {
            self.dispose_after_terminal(id, shared, lease, released_phase.unwrap());
        }
    }
}

/// The executor-owned custody registry. Cloneable: every clone names the
/// same registry, whose state outlives any one executor facade while
/// entries remain.
pub(crate) struct CustodyRegistry<B: CustodyBackend> {
    inner: Arc<RegistryInner<B>>,
}

impl<B: CustodyBackend> Clone for CustodyRegistry<B> {
    fn clone(&self) -> Self {
        CustodyRegistry {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<B: CustodyBackend> CustodyRegistry<B> {
    /// Construct a registry with an explicit backend and default capacity.
    pub fn new_with_backend(backend: B) -> CustodyRegistry<B> {
        CustodyRegistry::with_backend_capacity(backend, CUSTODY_REGISTRY_CAPACITY)
    }

    /// One durable Windows registry is the process lifetime root. The
    /// anchor preserves owners and lookup without pinning an idle worker.
    #[cfg(windows)]
    pub(crate) fn anchored(backend: B) -> Self {
        let mut registry = Self::new_with_backend(backend);
        Arc::get_mut(&mut registry.inner).unwrap().anchored = true;
        registry
    }

    /// Construct a registry with an explicit backend and capacity.
    pub fn with_backend_capacity(backend: B, capacity: usize) -> CustodyRegistry<B> {
        CustodyRegistry {
            inner: Arc::new(RegistryInner {
                anchored: false,
                backend,
                capacity: capacity.max(1),
                next_id: AtomicU64::new(1),
                closed: AtomicBool::new(false),
                map: Mutex::new(RegistryMap {
                    entries: HashMap::new(),
                    by_dispatch: HashMap::new(),
                }),
                reclaimer_tx: Mutex::new(None),
                reclaimer_join: Mutex::new(None),
                quarantine: Mutex::new(HashMap::with_capacity(capacity.max(1))),
                terminal_retained: Mutex::new(Vec::with_capacity(capacity.max(1))),
            }),
        }
    }

    fn map_lock(&self) -> std::sync::MutexGuard<'_, RegistryMap> {
        self.inner.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ensure the single reclaimer thread exists. Called at reserve time
    /// (before resource creation); a startup failure refuses the
    /// execution pre-spawn.
    fn ensure_reclaimer(&self) -> Result<(), String> {
        let mut tx_slot = self
            .inner
            .reclaimer_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if tx_slot.is_some() {
            let join = self
                .inner
                .reclaimer_join
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !join
                .as_ref()
                .is_some_and(std::thread::JoinHandle::is_finished)
            {
                return Ok(());
            }
            // An interrupted worker has quarantined its deliveries. Start
            // a replacement for future reservations, never replay old work.
            *tx_slot = None;
        }
        // Account for the worker before it can escape fixture ownership, and
        // roll the accounting back on startup/spawn failure. The guard lives
        // until after reclaimer_main returns.
        #[cfg(all(test, windows))]
        let test_reclaimer_guard =
            if std::any::type_name::<B>().contains("WindowsBackend") {
                Some(crate::exec::windows::test_fixture_support::ReclaimerGuard::enter())
            } else {
                None
            };
        if test_seams::FAIL_RECLAIMER_START.load(Ordering::SeqCst) {
            return Err(
                "custody reclaimer startup failed (test seam: FAIL_RECLAIMER_START)"
                    .to_string(),
            );
        }
        let (tx, rx) = mpsc::channel::<ReclaimMsg<B>>();
        let core = self.inner.clone();
        let spawned = std::thread::Builder::new()
            .name("gev-exec-reclaimer".to_string())
            .spawn(move || {
                #[cfg(all(test, windows))]
                let guard = test_reclaimer_guard;
                reclaimer_main(rx, core);
                #[cfg(all(test, windows))]
                drop(guard);
            });
        match spawned {
            Ok(handle) => {
                // The reclaimer holds an Arc to the registry core while
                // unresolved custody exists, so the thread is explicitly
                // owned by the registry rather than an untracked detached
                // worker. Its handle is retained for accounting; the thread
                // exits itself once no external handles and no unresolved
                // entries remain.
                *tx_slot = Some(tx);
                *self
                    .inner
                    .reclaimer_join
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(handle);
                Ok(())
            }
            Err(e) => Err(format!("custody reclaimer startup failed: {e}")),
        }
    }

    /// Reserve bounded capacity and reclaimer availability before resource
    /// creation. On success the returned reservation must be settled by
    /// exactly one of: `cancel_no_spawn` (no resource was created), the
    /// registered execution path, or its Drop (which cancels an unsettled
    /// pre-resource reservation).
    pub fn reserve(
        &self,
        dispatch_id: DispatchId,
        execution_id: ExecutionId,
        control: ExecControl,
    ) -> Result<CustodyReservation<B>, String> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(
                "custody registry is shut down; execution refused before spawn".to_string(),
            );
        }
        self.ensure_reclaimer()?;
        // Admission closure and entry insertion are atomic under the
        // registry map lock: shutdown sets `closed` under the same
        // lock before it evaluates outstanding entries.
        let mut map = self.map_lock();
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(
                "custody registry is shut down; execution refused before spawn".to_string(),
            );
        }
        if map.by_dispatch.contains_key(&dispatch_id) {
            return Err(
                "dispatch identity already has a registered custody entry; \
                 execution refused before spawn"
                    .to_string(),
            );
        }
        let active = map.entries.values().filter(|s| s.lock().charged()).count();
        if active >= self.inner.capacity {
            return Err(format!(
                "custody registry capacity exhausted ({active} charged of {}); execution refused before spawn",
                self.inner.capacity
            ));
        }
        // Evict only released, explicitly holder-acknowledged terminal
        // reports so outstanding status and Session observation remain
        // correct. Unacknowledged reports stay bounded by pre-resource
        // admission refusal at 2 * capacity.
        let reports = map
            .entries
            .values()
            .filter(|s| !s.lock().report_evicted)
            .count();
        if reports >= self.inner.capacity.saturating_mul(2) {
            let victim = map
                .entries
                .iter()
                .filter_map(|(id, s)| {
                    let st = s.lock();
                    if !st.report_evicted && st.phase.releases_barrier() && st.holder_observed {
                        Some((*id, st.started))
                    } else {
                        None
                    }
                })
                .min_by_key(|(_, started)| *started)
                .map(|(id, _)| id);
            let Some(id) = victim else {
                return Err(
                    "custody registry report capacity exhausted; execution refused before spawn"
                        .to_owned(),
                );
            };
            let mut st = map.entries[&id].lock();
            if st.charged() {
                st.report_evicted = true;
            } else {
                drop(st);
                map.remove(id);
            }
        }
        let id = CustodyId(self.inner.next_id.fetch_add(1, Ordering::SeqCst));
        let shared = EntryShared::new(execution_id, dispatch_id, control);
        map.entries.insert(id, shared.clone());
        map.by_dispatch.insert(dispatch_id, id);
        Ok(CustodyReservation {
            id,
            shared,
            registry: self.clone(),
            settled: std::cell::Cell::new(false),
            post_fork: std::cell::Cell::new(false),
        })
    }

    /// Ordinary execution report, until holder-authorized eviction.
    pub fn status(&self, id: CustodyId) -> Option<CustodyReport> {
        let shared = self.map_lock().entries.get(&id).cloned()?;
        let s = shared.lock();
        (!s.report_evicted).then(|| EntryShared::report_locked(id, &s))
    }

    /// Includes retained owners even after the ordinary report has expired.
    pub(crate) fn resources(&self) -> Vec<ResourceStatus> {
        let mut rows: Vec<_> = self
            .map_lock()
            .entries
            .iter()
            .map(|(&id, shared)| shared.lock().resources(id))
            .collect();
        rows.sort_by_key(|r| r.report.custody_id);
        rows
    }

    #[cfg(all(test, windows))]
    pub(crate) fn take_quarantined_fixture(&self, id: CustodyId) -> Option<B::Lease> {
        self.inner.take_quarantine(id)?.take()
    }

    /// Test fixtures alone can examine real native owners. Return the
    /// owner outside the lock for explicit fixture cleanup after evidence.
    #[cfg(all(test, windows))]
    pub(crate) fn take_fixture_lease(&self, id: CustodyId) -> Option<B::Lease> {
        let mut retained = self.inner.terminal_retained.lock().unwrap();
        let pos = retained.iter().position(|r| r.id == id)?;
        retained.swap_remove(pos).lease.take()
    }

    #[cfg(windows)]
    pub(crate) fn capacity(&self) -> usize {
        self.inner.capacity
    }

    /// A charged dispatch stays discoverable even after report eviction.
    pub fn status_for_dispatch(&self, dispatch_id: DispatchId) -> Option<CustodyReport> {
        let (id, shared) = {
            let map = self.map_lock();
            let id = *map.by_dispatch.get(&dispatch_id)?;
            let shared = map.entries.get(&id)?.clone();
            (id, shared)
        };
        Some(shared.report(id))
    }

    /// All entries whose phase does not release a barrier (running,
    /// cleaning, unresolved, and the terminal failure/ownership-loss
    /// states a barrier still waits on).
    pub fn outstanding(&self) -> Vec<CustodyReport> {
        let shareds: Vec<(CustodyId, EntryShared)> = self
            .map_lock()
            .entries
            .iter()
            .map(|(id, s)| (*id, s.clone()))
            .collect();
        let mut reports: Vec<CustodyReport> = shareds
            .into_iter()
            .map(|(id, s)| s.report(id))
            .filter(|r| !r.phase.releases_barrier())
            .collect();
        reports.sort_by_key(|r| r.custody_id);
        reports
    }

    /// Bounded shutdown: close admission atomically under the registry
    /// map lock, cancel active work, then wait — without ever blocking
    /// past `deadline` — for custody to drain. Only `Reclaimed` and
    /// recorded `Abandoned` entries release the barrier; `Failed` and
    /// `OwnershipLost` are reported as `Outstanding`, never as `Drained`.
    ///
    /// Shutdown permanently closes admission. For the process-anchored
    /// Windows registry this is process-terminal, not per-session
    /// teardown: a recreated executor facade shares the same registry and
    /// cannot reopen admission.
    pub fn shutdown(&self, deadline: Duration) -> ShutdownOutcome {
        // An unrepresentable deadline permits one snapshot. It cannot
        // turn bounded shutdown into an unlimited wait for native proof.
        let start = Instant::now();
        let until = start.checked_add(deadline).unwrap_or(start);
        let shareds: Vec<EntryShared> = {
            let map = self.map_lock();
            self.inner.closed.store(true, Ordering::SeqCst);
            map.entries.values().cloned().collect()
        };
        for shared in &shareds {
            let s = shared.lock();
            if !s.phase.releases_barrier() {
                if let Some(control) = &s.control {
                    control.cancel();
                }
            }
        }
        loop {
            // outstanding() is the H1 execution barrier view. Shutdown
            // additionally accounts for retained or still-disposing owners.
            let outstanding: Vec<_> = self
                .resources()
                .into_iter()
                .filter(|r| r.charged)
                .map(|r| {
                    let mut report = r.report;
                    if report.phase.releases_barrier() {
                        report.last_error = Some(merge_error(
                            report.last_error.take(),
                            format!("resource obligation: {:?}", r.owner),
                        ));
                    }
                    report
                })
                .collect();
            if outstanding.is_empty() {
                return ShutdownOutcome::Drained;
            }
            // Terminal failure / ownership loss cannot progress under
            // shutdown (only explicit host abandonment releases it):
            // report it immediately rather than idling to the deadline.
            if outstanding.iter().all(|r| r.phase.is_terminal()) {
                return ShutdownOutcome::Outstanding(outstanding);
            }
            let now = Instant::now();
            if now >= until {
                return ShutdownOutcome::Outstanding(outstanding);
            }
            let wait = Duration::from_millis(5).min(until.saturating_duration_since(now));
            std::thread::sleep(wait);
        }
    }

    /// Recorded abandonment: request cancellation if a supervisor still
    /// owns the lease, ask the reclaimer for one final ownership-checked,
    /// budgeted attempt when applicable, and return the entry's report
    /// after the terminal `Abandoned` transition (or truthful
    /// `Reclaimed`). Ownership loss is terminal: it records `Abandoned`
    /// without touching that identity. Failed/quarantined entries
    /// transition without a second cleanup attempt. Still-supervised
    /// entries are cancelled and wait for their settlement/transfer path
    /// to record the transition.
    pub fn abandon(&self, id: CustodyId) -> Option<CustodyReport> {
        let shared = self.map_lock().entries.get(&id).cloned()?;
        let existing = {
            let mut s = shared.lock();
            if s.phase.releases_barrier() {
                Some(EntryShared::report_locked(id, &s))
            } else {
                s.abandon_requested = true;
                if let Some(control) = &s.control {
                    control.cancel();
                }
                None
            }
        };
        if let Some(report) = existing {
            return Some(report);
        }
        if let Some(report) = self.try_direct_abandon(id, &shared) {
            return Some(report);
        }
        let tx = self
            .inner
            .reclaimer_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(tx) = tx {
            let _ = tx.send(ReclaimMsg::Abandon { id });
        }
        // Bounded wait for a supervisor settlement/transfer plus the
        // reclaimer's one budgeted abandonment attempt.
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let phase = shared.phase();
            if phase.releases_barrier() {
                return Some(shared.report(id));
            }
            if matches!(phase, CustodyPhase::Failed | CustodyPhase::OwnershipLost) {
                if let Some(report) = self.try_direct_abandon(id, &shared) {
                    return Some(report);
                }
            }
            if Instant::now() >= until {
                return Some(shared.report(id));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Direct recorded abandonment for entries whose lease is already
    /// quarantined or whose ownership is lost (no further attempt
    /// against the identity is permitted). Returns None if the entry
    /// is still owned by a live supervisor/retry path.
    fn try_direct_abandon(&self, id: CustodyId, shared: &EntryShared) -> Option<CustodyReport> {
        // Remove any quarantined lease and record the abandonment under
        // the same entry lock, then dispose of the inert lease only
        // after both registry locks are released. This serializes with
        // quarantine ownership transfer and stale Failed publication.
        let (report, lease) = {
            let mut s = shared.lock();
            if !matches!(s.phase, CustodyPhase::Failed | CustodyPhase::OwnershipLost) {
                return None;
            }
            let lease = self.inner.take_quarantine(id);
            let was_ownership_lost = s.phase == CustodyPhase::OwnershipLost;
            s.phase = CustodyPhase::Abandoned;
            s.resources_not_reclaimed = true;
            s.abandon_requested = false;
            s.control = None;
            // Holder observation is recorded only by acknowledge(); an
            // abandonment is producer-side completion, not consumption.
            if s.last_error.is_none() {
                s.last_error = Some(if was_ownership_lost {
                    "leader ownership lost; custody abandoned, resources not reclaimed".to_string()
                } else {
                    "custody abandoned; remaining resources not reclaimed".to_string()
                });
            }
            (EntryShared::report_locked(id, &s), lease)
        };
        if let Some(lease) = lease {
            self.inner
                .dispose_after_terminal(id, shared, lease, CustodyPhase::Abandoned);
        }
        Some(report)
    }

    /// Mark a published terminal report holder-observed so its slot
    /// may be reclaimed under capacity pressure. This is the only
    /// transition that sets `holder_observed`, and it applies only to
    /// barrier-releasing phases: an early acknowledgment while custody
    /// is still unresolved/failed is ignored and cannot make the later
    /// terminal report evictable.
    pub fn acknowledge(&self, id: CustodyId) {
        if let Some(shared) = self.map_lock().entries.get(&id).cloned() {
            let mut s = shared.lock();
            if s.phase.releases_barrier() {
                s.holder_observed = true;
            }
        }
    }

    /// Claim the in-flight deposit under the registry map lock before any
    /// backend observation. This serializes with empty rollback (same
    /// map -> entry lock order) and keeps the ownership obligation charged
    /// and visible until the actual lease reaches a terminal transition.
    /// Only an Active or AwaitingDeposit owner authorizes a transfer; every
    /// other owner state rejects a repeated or invalid claim without
    /// mutating the existing ownership.
    fn claim_in_flight_deposit(
        &self,
        id: CustodyId,
        shared: &EntryShared,
    ) -> Result<(), DepositClaimRejection> {
        let map = self.map_lock();
        let Some(entry) = map.entries.get(&id) else {
            return Err(DepositClaimRejection::MissingEntry);
        };
        if !Arc::ptr_eq(&entry.state, &shared.state) {
            return Err(DepositClaimRejection::EntryMismatch);
        }
        let mut s = shared.lock();
        let authorized = match (&s.owner, s.phase) {
            (ResourceState::Active, CustodyPhase::Running | CustodyPhase::Cleaning) => true,
            (ResourceState::AwaitingDeposit, CustodyPhase::Failed | CustodyPhase::Abandoned) => {
                true
            }
            _ => false,
        };
        if authorized {
            s.owner = ResourceState::Depositing;
            Ok(())
        } else {
            Err(DepositClaimRejection::InvalidOwner(s.owner.clone()))
        }
    }

    /// Explicit terminal transition from the post-fork deposit guard
    /// when an unwind skipped explicit settlement. Observation,
    /// disarming and terminal release are all protected while the
    /// actual lease stays in core ownership.
    fn finish_unwound(&self, id: CustodyId, shared: &EntryShared, lease: B::Lease) {
        let mut lease = LeaseOwner::new(lease);
        if let Err(rejection) = self.claim_in_flight_deposit(id, shared) {
            let disarm_panic = self.inner.disarm_protected(&mut lease);
            let (kind, operation, mut reason) = match rejection {
                DepositClaimRejection::MissingEntry => (
                    RetentionKind::MissingDeposit,
                    "late_deposit_unclaimed",
                    "custody entry missing when late deposit arrived after rollback or eviction; actual lease retained".to_string(),
                ),
                DepositClaimRejection::EntryMismatch => (
                    RetentionKind::InvalidDeposit,
                    "duplicate_deposit",
                    format!(
                        "deposit claim rejected: custody {id:?} maps to a different entry; actual lease retained"
                    ),
                ),
                DepositClaimRejection::InvalidOwner(owner) => (
                    RetentionKind::InvalidDeposit,
                    "duplicate_deposit",
                    format!(
                        "deposit claim rejected: custody {id:?} owner is {owner:?}, not Active or AwaitingDeposit; actual lease retained"
                    ),
                ),
            };
            if let Some(disarm) = disarm_panic {
                reason = format!("{reason}; {disarm}");
            }
            self.inner
                .retain_unexpected_owner(id, shared, lease, operation, reason, None, kind);
            return;
        }
        let observation = match catch_hook(|| self.inner.backend.observe(lease.get())) {
            Ok(observation) => observation,
            Err(panic) => {
                let message = format!(
                    "custody settlement interrupted by unwind; observation panicked: {panic};                      lease quarantined, not reclaimed"
                );
                self.inner
                    .quarantine_with_transition(id, shared, lease, |s, disarm_panic| {
                        if !s.phase.releases_barrier() {
                            s.phase = CustodyPhase::Failed;
                            s.control = None;
                            let message = match disarm_panic {
                                Some(disarm) => format!("{message}; {disarm}"),
                                None => message,
                            };
                            s.last_error =
                                Some(merge_error(s.last_error.take(), message));
                        }
                    });
                return;
            }
        };
        match observation.state {
            BackendObservedState::Reclaimed => {
                let disarm_panic = self.inner.disarm_protected(&mut lease);
                let mut error = observation.historical_error;
                if let Some(disarm) = disarm_panic {
                    error = Some(merge_error(error, disarm));
                }
                {
                    let mut s = shared.lock();
                    if !s.phase.releases_barrier() {
                        s.phase = CustodyPhase::Reclaimed;
                        s.leader_exit_known = true;
                        s.live_members = Some(0);
                        s.control = None;
                        if error.is_some() {
                            s.last_error = error;
                        }
                    }
                }
                self.inner
                    .finish_terminal(id, shared, lease, TerminalOperation::ReleaseReclaimed);
            }
            BackendObservedState::OwnershipLost => {
                let leader_exit_known = observation.leader_exit_known;
                if observation.residual_ownership {
                    self.inner
                        .quarantine_with_transition(id, shared, lease, |s, disarm_panic| {
                            if !s.phase.releases_barrier() {
                                s.phase = CustodyPhase::OwnershipLost;
                                s.leader_exit_known = leader_exit_known;
                                s.control = None;
                                if s.last_error.is_none() {
                                    s.last_error = Some(
                                        "leader ownership lost during unwinding; not reclaimed"
                                            .to_string(),
                                    );
                                }
                                if let Some(disarm) = disarm_panic {
                                    s.last_error = Some(merge_error(
                                        s.last_error.take(),
                                        disarm,
                                    ));
                                }
                            }
                        });
                } else {
                    let disarm_panic = self.inner.disarm_protected(&mut lease);
                    {
                        let mut s = shared.lock();
                        if !s.phase.releases_barrier() {
                            s.phase = CustodyPhase::OwnershipLost;
                            s.leader_exit_known = leader_exit_known;
                            s.control = None;
                            if s.last_error.is_none() {
                                s.last_error = Some(
                                    "leader ownership lost during unwinding; not reclaimed"
                                        .to_string(),
                                );
                            }
                            if let Some(disarm) = disarm_panic {
                                s.last_error =
                                    Some(merge_error(s.last_error.take(), disarm));
                            }
                        }
                    }
                    self.inner.finish_terminal(
                        id,
                        shared,
                        lease,
                        TerminalOperation::ReleaseOwnershipLost,
                    );
                }
            }
            BackendObservedState::Residual => {
                let leader_exit_known = observation.leader_exit_known;
                self.inner
                    .quarantine_with_transition(id, shared, lease, |s, disarm_panic| {
                        if !s.phase.releases_barrier() {
                            s.phase = CustodyPhase::Failed;
                            s.leader_exit_known = leader_exit_known;
                            s.control = None;
                            s.abandon_requested = false;
                            s.live_members = observation.live_members.or(s.live_members);
                            let reason = observation.last_error.unwrap_or_else(||
                                "custody settlement interrupted by unwind; lease quarantined, not reclaimed".to_owned());
                            s.last_error = Some(merge_error(s.last_error.take(), reason));
                            if let Some(disarm) = disarm_panic {
                                s.last_error =
                                    Some(merge_error(s.last_error.take(), disarm));
                            }
                        }
                    });
            }
        }
    }
}

/// A pre-resource registry reservation. See [`CustodyRegistry::reserve`].
pub(crate) struct CustodyReservation<B: CustodyBackend> {
    id: CustodyId,
    shared: EntryShared,
    registry: CustodyRegistry<B>,
    settled: std::cell::Cell<bool>,
    post_fork: std::cell::Cell<bool>,
}

impl<B: CustodyBackend> CustodyReservation<B> {
    pub fn id(&self) -> CustodyId {
        self.id
    }

    pub(crate) fn mark_post_fork(&self) {
        self.post_fork.set(true);
    }

    pub(crate) fn deposit_handle(&self) -> CustodyDeposit<B> {
        let deposit = CustodyDeposit {
            registry: self.registry.clone(),
            id: self.id,
            shared: self.shared.clone(),
        };
        deposit.register();
        deposit
    }

    /// Record one cleanup attempt (the inline supervisor or the emergency
    /// path) and publish that cleanup has begun.
    pub(crate) fn begin_cleanup_attempt(&self, leader_exit_known: bool) {
        let mut s = self.shared.lock();
        if s.phase.releases_barrier() {
            return;
        }
        s.attempts = s.attempts.saturating_add(1);
        s.phase = CustodyPhase::Cleaning;
        s.leader_exit_known |= leader_exit_known;
    }

    fn rollback_if_empty(&self) {
        // A setup owner may already have deposited during unwind, before
        // process creation was even armed. Respect that publication.
        let mut map = self.registry.map_lock();
        let empty = {
            let s = self.shared.lock();
            // A deposit claim sets `Depositing` under this same map lock,
            // so rollback can never remove an entry an in-flight deposit
            // is about to publish.
            s.phase == CustodyPhase::Running && s.owner == ResourceState::Active
        };
        if empty {
            map.remove(self.id);
        }
    }

    /// No resource was created: release the entry without any custody
    /// history.
    pub fn cancel_no_spawn(self) {
        self.settled.set(true);
        self.rollback_if_empty();
    }

    /// Keep uncertainty independent of any known setup residual.
    #[cfg(windows)]
    pub(crate) fn note_unknown_acquisition(&self) {
        let mut s = self.shared.lock();
        s.acquisition_unknown = true;
        s.last_error = Some("process acquisition outcome unknown during unwind".to_owned());
    }

    /// Publish a terminal `Failed` without a lease after an unwind that
    /// may have created a resource whose ownership could not be
    /// established (for example a Windows creation call whose returned
    /// outcome was never confirmed and whose undefined output fields
    /// must not be adopted). Unlike `cancel_no_spawn`, the entry and
    /// dispatch lookup are retained; no lease is invented or closed, and
    /// explicit recorded abandonment remains the only path that releases
    /// the barrier.
    #[cfg(windows)]
    pub(crate) fn fail_unwound_without_lease(self, error: &str) {
        self.settled.set(true);
        let mut s = self.shared.lock();
        if !s.phase.is_terminal() && !s.phase.releases_barrier() {
            s.owner = ResourceState::UnknownAcquisition;
            s.acquisition_unknown = true;
            s.phase = CustodyPhase::Failed;
            s.control = None;
            if s.last_error.is_none() {
                s.last_error = Some(error.to_string());
            }
        }
    }

    /// The lease was confirmed reclaimed: publish the terminal `Reclaimed`
    /// report. Producer-side completion never marks the report
    /// holder-observed; the holder must call `acknowledge` after
    /// consuming the evidence. A non-fatal historical cleanup error is
    /// preserved in `last_error` while the final resource status remains
    /// `Reclaimed`.
    fn mark_reclaimed(
        &self,
        historical_error: Option<String>,
        hook_panic: Option<String>,
    ) {
        self.settled.set(true);
        let mut s = self.shared.lock();
        s.phase = CustodyPhase::Reclaimed;
        s.leader_exit_known = true;
        s.live_members = Some(0);
        s.control = None;
        s.abandon_requested = false;
        let mut error = historical_error;
        if let Some(hook_panic) = hook_panic {
            error = Some(merge_error(error, hook_panic));
        }
        if error.is_some() {
            s.last_error = error;
        }
    }

    /// Publish `OwnershipLost` with its actual exit-known fact.
    fn mark_ownership_lost(
        &self,
        error: Option<String>,
        leader_exit_known: bool,
        live_members: Option<usize>,
    ) {
        self.settled.set(true);
        let mut s = self.shared.lock();
        s.phase = CustodyPhase::OwnershipLost;
        s.leader_exit_known = leader_exit_known;
        s.live_members = live_members;
        if error.is_some() {
            s.last_error = error;
        }
        s.control = None;
    }

    /// Settle this reservation against the backend's observation of the
    /// actual lease. The shared core chooses the public phase:
    ///
    /// - confirmed reclamation → `Reclaimed`, explicit safe release;
    /// - lost ownership → `OwnershipLost` (residual ownership retained in
    ///   quarantine when the backend still owns independently unresolved
    ///   resources), token published;
    /// - residual ownership → disarmed and transferred to the reclaimer;
    ///   a failed transfer quarantines the same lease and publishes
    ///   `Failed` with the token.
    pub(crate) fn settle(
        self,
        lease: B::Lease,
        last_error: Option<String>,
        live_members: Option<usize>,
    ) -> Option<CustodyId> {
        let mut lease = LeaseOwner::new(lease);
        let observation = match catch_hook(|| self.registry.inner.backend.observe(lease.get()))
        {
            Ok(observation) => observation,
            Err(panic) => {
                self.settled.set(true);
                let message = format!(
                    "custody observation panicked: {panic}; lease quarantined, not reclaimed"
                );
                let mut last_error = last_error;
                self.registry.inner.quarantine_with_transition(
                    self.id,
                    &self.shared,
                    lease,
                    |s, disarm_panic| {
                        if !s.phase.releases_barrier() {
                            s.phase = CustodyPhase::Failed;
                            if let Some(members) = live_members {
                                s.live_members = Some(members);
                            }
                            s.control = None;
                            let message = match disarm_panic {
                                Some(disarm) => format!("{message}; {disarm}"),
                                None => message,
                            };
                            let existing =
                                last_error.take().or_else(|| s.last_error.take());
                            s.last_error = Some(merge_error(existing, message));
                        }
                    },
                );
                return Some(self.id);
            }
        };
        match observation.state {
            BackendObservedState::Reclaimed => {
                let disarm_panic = self.registry.inner.disarm_protected(&mut lease);
                self.mark_reclaimed(
                    observation.historical_error,
                    disarm_panic,
                );
                self.registry.inner.finish_terminal(
                    self.id,
                    &self.shared,
                    lease,
                    TerminalOperation::ReleaseReclaimed,
                );
                None
            }
            BackendObservedState::OwnershipLost => {
                let error = last_error
                    .or(observation.last_error)
                    .or_else(|| Some("leader ownership lost".to_string()));
                let leader_exit_known = observation.leader_exit_known;
                let live_members = live_members.or(observation.live_members);
                if observation.residual_ownership {
                    self.settled.set(true);
                    self.registry.inner.quarantine_with_transition(
                        self.id,
                        &self.shared,
                        lease,
                        |s, disarm_panic| {
                            if !s.phase.releases_barrier() {
                                s.phase = CustodyPhase::OwnershipLost;
                                s.leader_exit_known = leader_exit_known;
                                s.live_members = live_members;
                                let mut error = error;
                                if let Some(disarm) = disarm_panic {
                                    error = Some(merge_error(error, disarm));
                                }
                                if error.is_some() {
                                    s.last_error = error;
                                }
                                s.control = None;
                            }
                        },
                    );
                } else {
                    let disarm_panic =
                        self.registry.inner.disarm_protected(&mut lease);
                    let mut error = error;
                    if let Some(disarm) = disarm_panic {
                        error = Some(merge_error(error, disarm));
                    }
                    self.mark_ownership_lost(
                        error,
                        leader_exit_known,
                        live_members,
                    );
                    self.registry.inner.finish_terminal(
                        self.id,
                        &self.shared,
                        lease,
                        TerminalOperation::ReleaseOwnershipLost,
                    );
                }
                Some(self.id)
            }
            BackendObservedState::Residual => {
                let leader_exit_known = observation.leader_exit_known;
                match self.transfer(lease, leader_exit_known, last_error, live_members) {
                    Ok(()) => Some(self.id),
                    Err((returned, message)) => self.quarantine_failed(
                        returned,
                        message,
                        leader_exit_known,
                        live_members,
                    ),
                }
            }
        }
    }

    /// Transfer the actual residual lease to the reclaimer. Publishes
    /// `Cleaning` *before* sending so the reclaimer cannot race a
    /// terminal publication with a late sender write. On failure the
    /// same lease is handed back to the caller.
    fn transfer(
        &self,
        mut lease: LeaseOwner<B>,
        leader_exit_known: bool,
        last_error: Option<String>,
        live_members: Option<usize>,
    ) -> Result<(), (LeaseOwner<B>, String)> {
        if let Some(panic) = self.registry.inner.disarm_protected(&mut lease) {
            let message = merge_error(
                last_error,
                format!("custody transfer could not disarm lease destructor: {panic}"),
            );
            return Err((lease, message));
        }
        let tx = self
            .registry
            .inner
            .reclaimer_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(tx) = tx else {
            return Err((
                lease,
                "custody transfer to the registry reclaimer failed".to_string(),
            ));
        };
        {
            let mut s = self.shared.lock();
            if s.phase.releases_barrier() {
                return Err((
                    lease,
                    "custody transfer skipped for already released entry".to_string(),
                ));
            }
            s.phase = CustodyPhase::Cleaning;
            s.owner = ResourceState::Reclaimer;
            s.leader_exit_known = leader_exit_known;
            if let Some(members) = live_members {
                s.live_members = Some(members);
            }
            if let Some(error) = last_error {
                s.last_error = Some(error);
            }
        }
        if test_seams::FAIL_LEASE_TRANSFER.swap(false, Ordering::SeqCst) {
            return Err((
                lease,
                "custody transfer to the registry reclaimer failed".to_string(),
            ));
        }
        match tx.send(ReclaimMsg::Lease {
            id: self.id,
            lease: Delivery {
                core: self.registry.inner.clone(),
                id: self.id,
                shared: self.shared.clone(),
                owner: Some(lease),
            },
            shared: self.shared.clone(),
        }) {
            Ok(()) => {
                self.settled.set(true);
                Ok(())
            }
            Err(mpsc::SendError(msg)) => match msg {
                ReclaimMsg::Lease { lease, .. } => Err((
                    lease.into_owner(),
                    "custody transfer to the registry reclaimer failed".to_string(),
                )),
                ReclaimMsg::Abandon { .. } => {
                    unreachable!("the message just sent was a lease")
                }
            },
        }
    }

    /// Quarantine a lease that could not be transferred and mark the
    /// entry as terminal failure. Disarming was already attempted by the
    /// transfer path (and its panic preserved in `error`); no hook is
    /// repeated here and no hidden cleanup attempt runs. Returns the
    /// custody token.
    fn quarantine_failed(
        &self,
        lease: LeaseOwner<B>,
        error: String,
        leader_exit_known: bool,
        live_members: Option<usize>,
    ) -> Option<CustodyId> {
        self.settled.set(true);
        let released_phase = {
            let s = self.shared.lock();
            if s.phase.releases_barrier() {
                Some(s.phase)
            } else {
                None
            }
        };
        if let Some(phase) = released_phase {
            self.registry
                .inner
                .dispose_after_terminal(self.id, &self.shared, lease, phase);
            return Some(self.id);
        }
        {
            let mut s = self.shared.lock();
            self.registry.inner.quarantine_insert(self.id, lease);
            s.owner = ResourceState::Quarantined;
        }
        // Deterministic handoff seam (outside all registry locks): the
        // lease is now in quarantine but Failed is not yet published.
        test_seams::maybe_block_quarantine_before_publish();
        // Serialize publication with abandonment: if the queued
        // abandonment already removed the lease and recorded Abandoned
        // during the handoff window, do not overwrite that report.
        let (lease_to_dispose, released_phase) = {
            let mut s = self.shared.lock();
            if s.phase.releases_barrier() {
                (
                    self.registry.inner.take_quarantine(self.id),
                    Some(s.phase),
                )
            } else {
                s.phase = CustodyPhase::Failed;
                s.leader_exit_known = leader_exit_known;
                s.live_members = live_members;
                s.last_error = Some(error);
                s.control = None;
                (None, None)
            }
        };
        if let Some(lease) = lease_to_dispose {
            self.registry.inner.dispose_after_terminal(
                self.id,
                &self.shared,
                lease,
                released_phase.unwrap(),
            );
        }
        Some(self.id)
    }
}

impl<B: CustodyBackend> Drop for CustodyReservation<B> {
    fn drop(&mut self) {
        if self.settled.get() {
            return;
        }
        if !self.post_fork.get() {
            // An unsettled pre-resource reservation releases its entry.
            self.rollback_if_empty();
            return;
        }
        // Post-fork: never remove an entry that may name a live child.
        // If the deposit guard has not already claimed/published, record
        // a failure; a live deposit handle keeps the late-deposit
        // ownership obligation charged until it delivers or is dropped.
        let mut s = self.shared.lock();
        if s.owner == ResourceState::Active && !s.phase.is_terminal() && !s.phase.releases_barrier()
        {
            // No lease reached this reservation yet. A later deposit may
            // still claim its prearranged slot while a handle exists.
            s.owner = if s.live_deposit_handles > 0 {
                ResourceState::AwaitingDeposit
            } else {
                ResourceState::Disposed
            };
            s.phase = CustodyPhase::Failed;
            s.control = None;
            if s.last_error.is_none() {
                s.last_error =
                    Some("custody settlement interrupted by unwind; lease retained".to_string());
            }
        }
    }
}

/// Single-consumption deposit authority carried by a post-fork owned lease
/// or an emergency ownership link. If the owner unwinds before explicit
/// settlement, the lease is preserved in registry quarantine and the entry
/// becomes a queryable failure instead of running a hidden second cleanup
/// attempt. Cloning creates another independently consumable emergency
/// capability; repeated or concurrent claims are rejected by ownership state
/// rather than overwriting an existing owner.
///
/// Drop acquires the registry map lock and then the entry lock. A deposit
/// handle must never be dropped while the same thread holds the registry map
/// or entry lock; production transfers and emergency links drop handles
/// outside every registry lock (consuming `on_owned_drop` drops its authority
/// only after the transfer returns and has released all locks).
pub(crate) struct CustodyDeposit<B: CustodyBackend> {
    registry: CustodyRegistry<B>,
    id: CustodyId,
    shared: EntryShared,
}

impl<B: CustodyBackend> Clone for CustodyDeposit<B> {
    fn clone(&self) -> Self {
        let cloned = Self {
            registry: self.registry.clone(),
            id: self.id,
            shared: self.shared.clone(),
        };
        cloned.register();
        cloned
    }
}

impl<B: CustodyBackend> CustodyDeposit<B> {
    fn register(&self) {
        let mut s = self.shared.lock();
        s.live_deposit_handles = s.live_deposit_handles.saturating_add(1);
    }

    #[cfg(windows)]
    pub(crate) fn id(&self) -> CustodyId {
        self.id
    }

    pub(crate) fn on_owned_drop(self, lease: B::Lease) {
        self.registry.finish_unwound(self.id, &self.shared, lease);
    }
}

impl<B: CustodyBackend> Drop for CustodyDeposit<B> {
    fn drop(&mut self) {
        let mut map = self.registry.map_lock();
        let mut s = self.shared.lock();
        s.live_deposit_handles = s.live_deposit_handles.saturating_sub(1);
        let clear_awaiting =
            s.live_deposit_handles == 0 && s.owner == ResourceState::AwaitingDeposit;
        if clear_awaiting {
            // No handle can deliver the late owner anymore: a genuinely
            // empty reservation must not remain permanently charged.
            s.owner = ResourceState::Disposed;
        }
        let remove_evicted = clear_awaiting && s.report_evicted;
        drop(s);
        if remove_evicted {
            map.remove(self.id);
        }
    }
}

struct PendingLease<B: CustodyBackend> {
    id: CustodyId,
    lease: Delivery<B>,
    shared: EntryShared,
    next_attempt: Instant,
}

/// The registry's single reclaimer thread. Owns pending leases; runs only
/// the backend's bounded attempt; publishes terminal status before
/// removing a lease from the pending set. It holds the registry core
/// alive while unresolved entries remain, so a dropped executor facade
/// cannot destroy custody.
fn reclaimer_main<B: CustodyBackend>(
    rx: mpsc::Receiver<ReclaimMsg<B>>,
    core: Arc<RegistryInner<B>>,
) {
    let mut pending: Vec<PendingLease<B>> = Vec::new();
    let mut abandon_pending: HashSet<CustodyId> = Default::default();
    'run: loop {
        // Collect any waiting messages without blocking long.
        loop {
            match rx.try_recv() {
                Ok(ReclaimMsg::Lease { id, lease, shared }) => {
                    let abandon = shared.lock().abandon_requested;
                    if abandon {
                        abandon_pending.insert(id);
                    }
                    pending.push(PendingLease {
                        id,
                        lease,
                        shared,
                        next_attempt: Instant::now(),
                    });
                }
                Ok(ReclaimMsg::Abandon { id }) => {
                    abandon_pending.insert(id);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => break 'run,
            }
        }
        let now = Instant::now();
        // Abandonment first: it is a terminal host decision.
        if let Some(id) = abandon_pending.iter().next().copied() {
            abandon_pending.remove(&id);
            if let Some(pos) = pending.iter().position(|p| p.id == id) {
                let lease = pending.remove(pos);
                reclaim_abandon(&core, lease);
                continue 'run;
            }
            if let Some(shared) = core.shared_for_entry(id) {
                // Serialize quarantine removal and terminal publication
                // under the entry lock (entry -> quarantine order), and
                // dispose of any retained lease only after the report is
                // recorded and all locks are released.
                let (lease_to_dispose, released_phase) = {
                    let mut s = shared.lock();
                    if s.phase.releases_barrier() {
                        let lease = core.take_quarantine(id);
                        (lease, Some(s.phase))
                    } else {
                        let quarantined = core.take_quarantine(id);
                        if quarantined.is_some()
                            || matches!(
                                s.phase,
                                CustodyPhase::Failed | CustodyPhase::OwnershipLost
                            )
                        {
                            let was_ownership_lost = s.phase == CustodyPhase::OwnershipLost;
                            let was_quarantined = quarantined.is_some();
                            s.phase = CustodyPhase::Abandoned;
                            s.resources_not_reclaimed = true;
                            s.abandon_requested = false;
                            s.control = None;
                            if s.last_error.is_none() {
                                s.last_error = Some(if was_ownership_lost {
                                    "leader ownership lost; custody abandoned, resources not reclaimed"
                                        .to_string()
                                } else if was_quarantined {
                                    "custody abandoned after quarantined failure; resources not reclaimed"
                                        .to_string()
                                } else {
                                    "custody abandoned; remaining resources not reclaimed"
                                        .to_string()
                                });
                            }
                            (quarantined, Some(CustodyPhase::Abandoned))
                        } else {
                            (None, None)
                        }
                    }
                };
                if let Some(lease) = lease_to_dispose {
                    core.dispose_after_terminal(id, &shared, lease, released_phase.unwrap());
                }
                continue 'run;
            }
            // Lease not with the reclaimer (still supervised or
            // already terminal): the abandon_requested flag on the
            // entry carries the request to transfer time, or the
            // supervisor/abandon caller completes the transition.
            continue 'run;
        }
        // Round-robin: attempt the first due entry, then move
        // it to the back if it stays unresolved (fairness).
        if let Some(pos) = pending.iter().position(|p| p.next_attempt <= now) {
            let mut lease = pending.remove(pos);
            match reclaim_attempt(&core, &mut lease) {
                ReclaimOutcome::Reclaimed => {
                    let PendingLease {
                        id,
                        lease: owned,
                        shared,
                        ..
                    } = lease;
                    core.finish_terminal(
                        id,
                        &shared,
                        owned.into_owner(),
                        TerminalOperation::ReleaseReclaimed,
                    );
                }
                ReclaimOutcome::OwnershipLost => {
                    let PendingLease {
                        id,
                        lease: owned,
                        shared,
                        ..
                    } = lease;
                    core.finish_terminal(
                        id,
                        &shared,
                        owned.into_owner(),
                        TerminalOperation::ReleaseOwnershipLost,
                    );
                }
                ReclaimOutcome::ResidualOwnershipLost => {
                    let PendingLease {
                        id,
                        lease: owned,
                        shared,
                        ..
                    } = lease;
                    core.quarantine_with_transition(
                        id,
                        &shared,
                        owned.into_owner(),
                        |s, disarm_panic| {
                            if !s.phase.releases_barrier() {
                                s.phase = CustodyPhase::OwnershipLost;
                                s.control = None;
                                if let Some(disarm) = disarm_panic {
                                    s.last_error = Some(merge_error(s.last_error.take(), disarm));
                                }
                            }
                        },
                    );
                }
                ReclaimOutcome::Retry => {
                    // Between attempts the entry is *unresolved*,
                    // not cleaning: publish that honestly (the
                    // attempt itself set Cleaning while it ran).
                    let disarm_panic = core.disarm_protected(lease.lease.owner_mut());
                    if let Some(disarm_panic) = disarm_panic {
                        let PendingLease {
                            id,
                            lease: owned,
                            shared,
                            ..
                        } = lease;
                        core.quarantine_with_transition_after_disarm(
                            id,
                            &shared,
                            owned.into_owner(),
                            Some(disarm_panic),
                            |s, disarm_panic| {
                                if !s.phase.releases_barrier() {
                                    s.phase = CustodyPhase::Failed;
                                    s.control = None;
                                    if let Some(disarm) = disarm_panic {
                                        s.last_error = Some(merge_error(
                                            s.last_error.take(),
                                            format!(
                                                "{disarm}; retry not scheduled, custody quarantined"
                                            ),
                                        ));
                                    }
                                }
                            },
                        );
                    } else {
                        lease.shared.lock().phase = CustodyPhase::Unresolved;
                        lease.next_attempt = Instant::now() + RECLAIM_RETRY_DELAY;
                        pending.push(lease);
                    }
                }
                ReclaimOutcome::Quarantine => {
                    // A panicked or quarantined attempt: quarantine the
                    // actual lease — queryable, never retried, never
                    // dropped through a cleanup destructor. Insert the
                    // lease before publishing Failed so abandonment can
                    // safely remove it.
                    let PendingLease {
                        id,
                        lease: owned,
                        shared,
                        ..
                    } = lease;
                    core.quarantine_with_transition(
                        id,
                        &shared,
                        owned.into_owner(),
                        |s, disarm_panic| {
                            if !s.phase.releases_barrier() {
                                s.phase = CustodyPhase::Failed;
                                s.control = None;
                                if let Some(disarm) = disarm_panic {
                                    s.last_error = Some(merge_error(s.last_error.take(), disarm));
                                }
                            }
                        },
                    );
                }
            }
            continue 'run;
        }
        // Exit only when no external registry handle remains and no
        // pending/quarantined or barrier-holding entry needs owning.
        if core.anchored && pending.is_empty() && Arc::strong_count(&core) == 2 {
            // Serialize with startup. A racing facade either prevents
            // exit or sees the vacant sender and starts a new worker.
            let mut tx = core.reclaimer_tx.lock().unwrap_or_else(|e| e.into_inner());
            if Arc::strong_count(&core) == 2 {
                // The process anchor survives this worker. Release its
                // native thread handle before exposing a vacant sender.
                core.reclaimer_join
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                *tx = None;
                break 'run;
            }
        }
        if Arc::strong_count(&core) <= 1 {
            let has_quarantine = !core
                .quarantine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty();
            let has_pending = !pending.is_empty();
            let has_barrier_held = core
                .map
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entries
                .values()
                .any(|s| !s.phase().releases_barrier());
            if !has_quarantine && !has_pending && !has_barrier_held {
                break 'run;
            }
        }
        // Nothing due: wait briefly for a message or a due time.
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(ReclaimMsg::Lease { id, lease, shared }) => {
                let abandon = shared.lock().abandon_requested;
                if abandon {
                    abandon_pending.insert(id);
                }
                pending.push(PendingLease {
                    id,
                    lease,
                    shared,
                    next_attempt: Instant::now(),
                });
            }
            Ok(ReclaimMsg::Abandon { id }) => {
                abandon_pending.insert(id);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break 'run,
        }
    }
    // Ordinary idle exit has no pending leases. On disconnect the
    // Delivery guards quarantine them. Never drain registry quarantine.
}

/// What the reclaimer does with a lease after an attempt.
enum ReclaimOutcome {
    /// Confirmed reclaimed; the core publishes `Reclaimed` and releases
    /// the lease through the backend.
    Reclaimed,
    /// Ownership lost with no residual retention needed; publish
    /// `OwnershipLost` and release the lease safely.
    OwnershipLost,
    /// Ownership lost but the lease still carries independently
    /// unresolved residual ownership; quarantine the actual lease and
    /// publish `OwnershipLost`.
    ResidualOwnershipLost,
    /// Still unresolved; attempt again after the retry delay.
    Retry,
    /// Residual ownership quarantined (panic or backend `Quarantined`);
    /// quarantine the actual lease and publish `Failed`.
    Quarantine,
}

/// One bounded reclaimer attempt on a lease, using the backend's one
/// cleanup sequence. Publishes the shared-core phase/facts into the
/// entry before returning; a backend attempt finishing is never treated
/// as proof on its own.
fn reclaim_attempt<B: CustodyBackend>(
    core: &RegistryInner<B>,
    lease: &mut PendingLease<B>,
) -> ReclaimOutcome {
    {
        let mut s = lease.shared.lock();
        s.phase = CustodyPhase::Cleaning;
        s.attempts = s.attempts.saturating_add(1);
    }
    let attempt = catch_hook(|| {
        if test_seams::PANIC_IN_RECLAIM_ATTEMPT.swap(false, Ordering::SeqCst) {
            panic!("reclamation attempt panicked (test seam)");
        }
        core.backend
            .attempt(lease.lease.owner_mut().get_mut(), RECLAIM_ATTEMPT_BUDGET)
    });
    match attempt {
        Ok(attempt) => match attempt.disposition {
            BackendDisposition::Reclaimed => {
                if attempt.residual_ownership {
                    // A contradictory "reclaimed with residual ownership"
                    // must never discard retained ownership.
                    let mut s = lease.shared.lock();
                    s.leader_exit_known |= attempt.leader_exit_known;
                    if attempt.live_members.is_some() {
                        s.live_members = attempt.live_members;
                    }
                    s.last_error = Some(
                        "backend reported reclamation while retaining residual ownership; \
                         custody quarantined, not reclaimed"
                            .to_string(),
                    );
                    s.control = None;
                    return ReclaimOutcome::Quarantine;
                }
                let mut s = lease.shared.lock();
                s.phase = CustodyPhase::Reclaimed;
                s.leader_exit_known = true;
                s.live_members = Some(0);
                s.control = None;
                s.abandon_requested = false;
                if attempt.historical_error.is_some() {
                    s.last_error = attempt.historical_error;
                }
                ReclaimOutcome::Reclaimed
            }
            BackendDisposition::OwnershipLost => {
                let retain = attempt.residual_ownership;
                let mut s = lease.shared.lock();
                s.leader_exit_known = attempt.leader_exit_known;
                if attempt.live_members.is_some() {
                    s.live_members = attempt.live_members;
                }
                s.last_error = attempt.last_error.or_else(|| {
                    Some("leader ownership lost during reclamation".to_string())
                });
                s.control = None;
                if retain {
                    ReclaimOutcome::ResidualOwnershipLost
                } else {
                    s.phase = CustodyPhase::OwnershipLost;
                    ReclaimOutcome::OwnershipLost
                }
            }
            BackendDisposition::Unresolved => {
                let mut s = lease.shared.lock();
                s.phase = CustodyPhase::Unresolved;
                s.leader_exit_known = attempt.leader_exit_known;
                s.last_error = attempt.last_error;
                s.live_members = attempt.live_members;
                ReclaimOutcome::Retry
            }
            BackendDisposition::Quarantined => {
                let mut s = lease.shared.lock();
                s.leader_exit_known = attempt.leader_exit_known;
                if attempt.live_members.is_some() {
                    s.live_members = attempt.live_members;
                }
                s.last_error = attempt.last_error.or_else(|| {
                    Some("residual custody quarantined; not reclaimed".to_string())
                });
                s.control = None;
                ReclaimOutcome::Quarantine
            }
        },
        Err(panic) => {
            // A panicked cleanup attempt: the lease stays queryable as
            // terminally Failed (caller quarantines the lease and
            // publishes the phase) — never reclaimed by default, never
            // retried, and the barrier stays held. Preserve the original
            // panic text.
            let mut s = lease.shared.lock();
            s.last_error = Some(format!(
                "reclamation attempt panicked: {panic}; custody retained, not reclaimed"
            ));
            s.control = None;
            ReclaimOutcome::Quarantine
        }
    }
}

/// The abandonment attempt: one final ownership-checked, budgeted run of
/// the one cleanup algorithm, then the recorded terminal transition. If
/// the attempt genuinely reclaims, the phase is `Reclaimed` (truthful);
/// otherwise the phase becomes `Abandoned` with `resources_not_reclaimed`
/// set. Ownership loss transitions without any further attempt against
/// that identity. Disposal occurs only after the transition is recorded.
fn reclaim_abandon<B: CustodyBackend>(core: &RegistryInner<B>, mut lease: PendingLease<B>) {
    let shared = lease.shared.clone();
    let initial = match catch_hook(|| core.backend.observe(lease.lease.owner_mut().get())) {
        Ok(initial) => initial,
        Err(panic) => {
            // Explicit abandonment requested, but observation failed:
            // record `Abandoned` without re-invoking the failing hook or
            // running an attempt against an unknown (possibly lost)
            // identity, then dispose the actual lease through the
            // protected terminal path.
            let disarm_panic = core.disarm_protected(lease.lease.owner_mut());
            let mut message = format!(
                "cleanup observation panicked: {panic}; custody abandoned, resources not reclaimed"
            );
            if let Some(disarm) = disarm_panic {
                message = format!("{message}; {disarm}");
            }
            {
                let mut s = lease.shared.lock();
                s.phase = CustodyPhase::Abandoned;
                s.resources_not_reclaimed = true;
                s.abandon_requested = false;
                s.control = None;
                s.last_error = Some(merge_error(s.last_error.take(), message));
            }
            core.finish_terminal(
                lease.id,
                &shared,
                lease.lease.into_owner(),
                TerminalOperation::DisposeAbandoned,
            );
            return;
        }
    };
    if initial.state == BackendObservedState::Reclaimed && !initial.residual_ownership {
        {
            let mut s = lease.shared.lock();
            s.phase = CustodyPhase::Reclaimed;
            s.leader_exit_known = true;
            s.live_members = Some(0);
            s.abandon_requested = false;
            s.control = None;
            if initial.historical_error.is_some() {
                s.last_error = initial.historical_error;
            }
        }
        core.finish_terminal(
            lease.id,
            &shared,
            lease.lease.into_owner(),
            TerminalOperation::ReleaseReclaimed,
        );
        return;
    }
    if initial.state == BackendObservedState::OwnershipLost {
        let disarm_panic = core.disarm_protected(lease.lease.owner_mut());
        {
            let mut s = lease.shared.lock();
            s.phase = CustodyPhase::Abandoned;
            s.resources_not_reclaimed = true;
            s.abandon_requested = false;
            s.control = None;
            if s.last_error.is_none() {
                s.last_error = Some(
                    "leader ownership lost; custody abandoned, resources not reclaimed".to_string(),
                );
            }
            if let Some(disarm) = disarm_panic {
                s.last_error = Some(merge_error(s.last_error.take(), disarm));
            }
        }
        core.finish_terminal(
            lease.id,
            &shared,
            lease.lease.into_owner(),
            TerminalOperation::DisposeAbandoned,
        );
        return;
    }
    let outcome = reclaim_attempt(core, &mut lease);
    let observed = match catch_hook(|| core.backend.observe(lease.lease.owner_mut().get())) {
        Ok(observed) => observed,
        Err(panic) => {
            let disarm_panic = core.disarm_protected(lease.lease.owner_mut());
            if matches!(outcome, ReclaimOutcome::Reclaimed) {
                // The final attempt already proved reclamation; a panicked
                // post-attempt observation must not rewrite that terminal
                // fact. Release through the protected terminal path.
                core.finish_terminal(
                    lease.id,
                    &shared,
                    lease.lease.into_owner(),
                    TerminalOperation::ReleaseReclaimed,
                );
                return;
            }
            let mut message = format!(
                "cleanup observation panicked after final attempt: {panic}; \
                 custody abandoned, resources not reclaimed"
            );
            if let Some(disarm) = disarm_panic {
                message = format!("{message}; {disarm}");
            }
            {
                let mut s = lease.shared.lock();
                s.abandon_requested = false;
                s.control = None;
                s.phase = CustodyPhase::Abandoned;
                s.resources_not_reclaimed = true;
                s.last_error = Some(merge_error(s.last_error.take(), message));
            }
            core.finish_terminal(
                lease.id,
                &shared,
                lease.lease.into_owner(),
                TerminalOperation::DisposeAbandoned,
            );
            return;
        }
    };
    let reaped = observed.state == BackendObservedState::Reclaimed;
    let ownership_lost = observed.state == BackendObservedState::OwnershipLost;
    let disarm_panic = core.disarm_protected(lease.lease.owner_mut());
    {
        let mut s = lease.shared.lock();
        s.abandon_requested = false;
        s.control = None;
        if !reaped {
            s.phase = CustodyPhase::Abandoned;
            s.resources_not_reclaimed = true;
            if s.last_error.is_none() {
                s.last_error = Some(if ownership_lost {
                    "leader ownership lost; custody abandoned, resources not reclaimed".to_string()
                } else {
                    "cleanup could not be confirmed; custody abandoned, resources not reclaimed"
                        .to_string()
                });
            }
            if let Some(disarm) = disarm_panic {
                s.last_error = Some(merge_error(s.last_error.take(), disarm));
            }
        }
    }
    if reaped {
        core.finish_terminal(
            lease.id,
            &shared,
            lease.lease.into_owner(),
            TerminalOperation::ReleaseReclaimed,
        );
    } else {
        core.finish_terminal(
            lease.id,
            &shared,
            lease.lease.into_owner(),
            TerminalOperation::DisposeAbandoned,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, VecDeque};
    use std::sync::atomic::{AtomicU64, AtomicUsize};
    use std::sync::{Condvar, Mutex};

    #[derive(Clone, Debug)]
    enum Scripted {
        Reclaimed {
            historical_error: Option<String>,
        },
        Unresolved {
            live_members: Option<usize>,
            last_error: Option<String>,
        },
        Lost {
            residual: bool,
            leader_exit_known: bool,
            live_members: Option<usize>,
            last_error: Option<String>,
        },
        Quarantined {
            residual: bool,
            leader_exit_known: bool,
            live_members: Option<usize>,
            last_error: Option<String>,
        },
        /// Models settling an independent process component once; the
        /// lease still retains a pending reader.
        SettleProcess {
            leader_exit_known: bool,
        },
        /// Models settling the independent reader component, completing
        /// the lease without repeating process cleanup.
        SettleReader {
            historical_error: Option<String>,
        },
        Panic,
    }

    struct AttemptGate {
        entered: (Mutex<bool>, Condvar),
        release: (Mutex<bool>, Condvar),
    }

    struct AttemptGateHandle {
        gate: Arc<AttemptGate>,
    }

    impl AttemptGateHandle {
        fn wait_entered(&self, timeout: Duration) -> bool {
            let (mutex, condvar) = &self.gate.entered;
            let deadline = Instant::now() + timeout;
            let mut entered = mutex.lock().unwrap();
            while !*entered {
                let now = Instant::now();
                if now >= deadline {
                    return false;
                }
                let (guard, _) = condvar
                    .wait_timeout(entered, deadline - now)
                    .unwrap();
                entered = guard;
            }
            true
        }

        fn release(&self) {
            let (mutex, condvar) = &self.gate.release;
            let mut released = mutex.lock().unwrap();
            *released = true;
            condvar.notify_all();
        }
    }

    struct LeaseState {
        reaped: bool,
        ownership_lost: bool,
        residual: bool,
        leader_exit_known: bool,
        historical_error: Option<String>,
        disarmed: bool,
        process_cleaned: bool,
        reader_cleaned: bool,
    }

    pub(super) struct FakeLease {
        id: u64,
        state: Arc<Mutex<LeaseState>>,
        backend: FakeBackend,
    }

    impl FakeLease {
        fn id(&self) -> u64 {
            self.id
        }
    }

    impl Drop for FakeLease {
        fn drop(&mut self) {
            let disarmed = self.state.lock().unwrap().disarmed;
            self.backend
                .inner
                .drops
                .fetch_add(1, Ordering::SeqCst);
            if !disarmed {
                self.backend
                    .inner
                    .undisarmed_drops
                    .fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    struct FakeInner {
        next_id: AtomicU64,
        scripts: Mutex<HashMap<u64, VecDeque<Scripted>>>,
        attempts: Mutex<Vec<(u64, Duration)>>,
        process_cleanups: Mutex<Vec<u64>>,
        reader_cleanups: Mutex<Vec<u64>>,
        gates: Mutex<HashMap<u64, Arc<AttemptGate>>>,
        observe_gates: Mutex<HashMap<u64, Arc<AttemptGate>>>,
        released_reclaimed: Mutex<Vec<u64>>,
        released_lost: Mutex<Vec<u64>>,
        disposed_abandoned: Mutex<Vec<u64>>,
        observe_calls: Mutex<Vec<u64>>,
        disarm_calls: Mutex<Vec<u64>>,
        release_reclaimed_calls: Mutex<Vec<u64>>,
        release_lost_calls: Mutex<Vec<u64>>,
        dispose_calls: Mutex<Vec<u64>>,
        panic_observe: Mutex<HashMap<u64, usize>>,
        panic_disarm: Mutex<HashMap<u64, usize>>,
        panic_release_reclaimed: Mutex<HashMap<u64, usize>>,
        panic_release_lost: Mutex<HashMap<u64, usize>>,
        panic_dispose: Mutex<HashMap<u64, usize>>,
        drops: AtomicUsize,
        undisarmed_drops: AtomicUsize,
    }

    #[derive(Clone)]
    struct FakeBackend {
        inner: Arc<FakeInner>,
    }

    impl FakeBackend {
        fn new() -> FakeBackend {
            FakeBackend {
                inner: Arc::new(FakeInner {
                    next_id: AtomicU64::new(1),
                    scripts: Mutex::new(HashMap::new()),
                    attempts: Mutex::new(Vec::new()),
                    process_cleanups: Mutex::new(Vec::new()),
                    reader_cleanups: Mutex::new(Vec::new()),
                    gates: Mutex::new(HashMap::new()),
                    observe_gates: Mutex::new(HashMap::new()),
                    released_reclaimed: Mutex::new(Vec::new()),
                    released_lost: Mutex::new(Vec::new()),
                    disposed_abandoned: Mutex::new(Vec::new()),
                    observe_calls: Mutex::new(Vec::new()),
                    disarm_calls: Mutex::new(Vec::new()),
                    release_reclaimed_calls: Mutex::new(Vec::new()),
                    release_lost_calls: Mutex::new(Vec::new()),
                    dispose_calls: Mutex::new(Vec::new()),
                    panic_observe: Mutex::new(HashMap::new()),
                    panic_disarm: Mutex::new(HashMap::new()),
                    panic_release_reclaimed: Mutex::new(HashMap::new()),
                    panic_release_lost: Mutex::new(HashMap::new()),
                    panic_dispose: Mutex::new(HashMap::new()),
                    drops: AtomicUsize::new(0),
                    undisarmed_drops: AtomicUsize::new(0),
                }),
            }
        }

        fn should_panic(map: &Mutex<HashMap<u64, usize>>, id: u64) -> bool {
            let mut map = map.lock().unwrap();
            if let Some(remaining) = map.get_mut(&id) {
                if *remaining == usize::MAX {
                    return true;
                }
                if *remaining > 0 {
                    *remaining -= 1;
                    return true;
                }
            }
            false
        }

        fn panic_observe(&self, id: u64, times: usize) {
            self.inner.panic_observe.lock().unwrap().insert(id, times);
        }

        fn panic_disarm(&self, id: u64, times: usize) {
            self.inner.panic_disarm.lock().unwrap().insert(id, times);
        }

        fn panic_release_reclaimed(&self, id: u64, times: usize) {
            self.inner
                .panic_release_reclaimed
                .lock()
                .unwrap()
                .insert(id, times);
        }

        fn panic_release_lost(&self, id: u64, times: usize) {
            self.inner
                .panic_release_lost
                .lock()
                .unwrap()
                .insert(id, times);
        }

        fn panic_dispose(&self, id: u64, times: usize) {
            self.inner.panic_dispose.lock().unwrap().insert(id, times);
        }

        fn hook_calls(slot: &Mutex<Vec<u64>>) -> usize {
            slot.lock().unwrap().len()
        }

        fn new_lease_with(
            &self,
            reaped: bool,
            ownership_lost: bool,
            residual: bool,
            leader_exit_known: bool,
            historical_error: Option<String>,
        ) -> FakeLease {
            let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
            FakeLease {
                id,
                state: Arc::new(Mutex::new(LeaseState {
                    reaped,
                    ownership_lost,
                    residual,
                    leader_exit_known,
                    historical_error,
                    disarmed: false,
                    process_cleaned: false,
                    reader_cleaned: false,
                })),
                backend: self.clone(),
            }
        }

        fn new_residual_lease(&self) -> FakeLease {
            self.new_lease_with(false, false, true, true, None)
        }

        fn new_reclaimed_lease(&self, historical_error: Option<String>) -> FakeLease {
            self.new_lease_with(true, false, false, true, historical_error)
        }

        fn script(&self, id: u64, steps: Vec<Scripted>) {
            self.inner
                .scripts
                .lock()
                .unwrap()
                .insert(id, steps.into_iter().collect());
        }

        fn gate_attempt(&self, id: u64) -> AttemptGateHandle {
            let gate = Arc::new(AttemptGate {
                entered: (Mutex::new(false), Condvar::new()),
                release: (Mutex::new(false), Condvar::new()),
            });
            self.inner.gates.lock().unwrap().insert(id, gate.clone());
            AttemptGateHandle { gate }
        }

        fn gate_observe(&self, id: u64) -> AttemptGateHandle {
            let gate = Arc::new(AttemptGate {
                entered: (Mutex::new(false), Condvar::new()),
                release: (Mutex::new(false), Condvar::new()),
            });
            self.inner
                .observe_gates
                .lock()
                .unwrap()
                .insert(id, gate.clone());
            AttemptGateHandle { gate }
        }

        fn attempt_ids(&self) -> Vec<u64> {
            self.inner
                .attempts
                .lock()
                .unwrap()
                .iter()
                .map(|(id, _)| *id)
                .collect()
        }

        fn attempts_len(&self) -> usize {
            self.inner.attempts.lock().unwrap().len()
        }

        fn attempt_budgets(&self) -> Vec<Duration> {
            self.inner
                .attempts
                .lock()
                .unwrap()
                .iter()
                .map(|(_, budget)| *budget)
                .collect()
        }

        fn released_reclaimed(&self) -> Vec<u64> {
            self.inner.released_reclaimed.lock().unwrap().clone()
        }

        fn released_lost(&self) -> Vec<u64> {
            self.inner.released_lost.lock().unwrap().clone()
        }

        fn disposed_abandoned(&self) -> Vec<u64> {
            self.inner.disposed_abandoned.lock().unwrap().clone()
        }

        fn undisarmed_drops(&self) -> usize {
            self.inner.undisarmed_drops.load(Ordering::SeqCst)
        }

        fn drops(&self) -> usize {
            self.inner.drops.load(Ordering::SeqCst)
        }

        fn observe_calls(&self) -> usize {
            Self::hook_calls(&self.inner.observe_calls)
        }

        fn disarm_calls(&self) -> usize {
            Self::hook_calls(&self.inner.disarm_calls)
        }

        fn release_reclaimed_calls(&self) -> usize {
            Self::hook_calls(&self.inner.release_reclaimed_calls)
        }

        fn release_lost_calls(&self) -> usize {
            Self::hook_calls(&self.inner.release_lost_calls)
        }

        fn dispose_calls(&self) -> usize {
            Self::hook_calls(&self.inner.dispose_calls)
        }

        fn process_cleanups(&self) -> Vec<u64> {
            self.inner.process_cleanups.lock().unwrap().clone()
        }

        fn reader_cleanups(&self) -> Vec<u64> {
            self.inner.reader_cleanups.lock().unwrap().clone()
        }
    }

    impl CustodyBackend for FakeBackend {
        type Lease = FakeLease;

        fn attempt(&self, lease: &mut FakeLease, budget: Duration) -> BackendAttempt {
            let gate = self.inner.gates.lock().unwrap().remove(&lease.id);
            if let Some(gate) = gate {
                {
                    let (mutex, condvar) = &gate.entered;
                    let mut entered = mutex.lock().unwrap();
                    *entered = true;
                    condvar.notify_all();
                }
                {
                    let (mutex, condvar) = &gate.release;
                    let mut released = mutex.lock().unwrap();
                    while !*released {
                        released = condvar.wait(released).unwrap();
                    }
                }
            }
            self.inner
                .attempts
                .lock()
                .unwrap()
                .push((lease.id, budget));
            let step = self
                .inner
                .scripts
                .lock()
                .unwrap()
                .get_mut(&lease.id)
                .and_then(|steps| steps.pop_front())
                .unwrap_or_else(|| Scripted::Unresolved {
                    live_members: None,
                    last_error: Some("still unresolved".to_string()),
                });
            match step {
                Scripted::Reclaimed { historical_error } => {
                    {
                        let mut state = lease.state.lock().unwrap();
                        state.reaped = true;
                        state.residual = false;
                        state.historical_error = historical_error.clone();
                    }
                    BackendAttempt {
                        disposition: BackendDisposition::Reclaimed,
                        leader_exit_known: true,
                        live_members: Some(0),
                        last_error: None,
                        historical_error,
                        residual_ownership: false,
                    }
                }
                Scripted::Unresolved {
                    live_members,
                    last_error,
                } => {
                    let leader_exit_known = {
                        let mut state = lease.state.lock().unwrap();
                        state.residual = true;
                        state.leader_exit_known
                    };
                    BackendAttempt {
                        disposition: BackendDisposition::Unresolved,
                        leader_exit_known,
                        live_members,
                        last_error,
                        historical_error: None,
                        residual_ownership: true,
                    }
                }
                Scripted::Lost {
                    residual,
                    leader_exit_known,
                    live_members,
                    last_error,
                } => {
                    {
                        let mut state = lease.state.lock().unwrap();
                        state.ownership_lost = true;
                        state.residual = residual;
                        state.leader_exit_known = leader_exit_known;
                    }
                    BackendAttempt {
                        disposition: BackendDisposition::OwnershipLost,
                        leader_exit_known,
                        live_members,
                        last_error,
                        historical_error: None,
                        residual_ownership: residual,
                    }
                }
                Scripted::Quarantined {
                    residual,
                    leader_exit_known,
                    live_members,
                    last_error,
                } => {
                    {
                        let mut state = lease.state.lock().unwrap();
                        state.residual = residual;
                        state.leader_exit_known = leader_exit_known;
                    }
                    BackendAttempt {
                        disposition: BackendDisposition::Quarantined,
                        leader_exit_known,
                        live_members,
                        last_error,
                        historical_error: None,
                        residual_ownership: residual,
                    }
                }
                Scripted::SettleProcess { leader_exit_known } => {
                    {
                        let mut state = lease.state.lock().unwrap();
                        if !state.process_cleaned {
                            self.inner.process_cleanups.lock().unwrap().push(lease.id);
                            state.process_cleaned = true;
                        }
                        state.residual = true;
                        state.leader_exit_known = leader_exit_known;
                    }
                    BackendAttempt {
                        disposition: BackendDisposition::Unresolved,
                        leader_exit_known,
                        live_members: Some(0),
                        last_error: Some("process settled; reader unresolved".to_string()),
                        historical_error: None,
                        residual_ownership: true,
                    }
                }
                Scripted::SettleReader { historical_error } => {
                    {
                        let mut state = lease.state.lock().unwrap();
                        if !state.reader_cleaned {
                            self.inner.reader_cleanups.lock().unwrap().push(lease.id);
                            state.reader_cleaned = true;
                        }
                        state.reaped = true;
                        state.residual = false;
                        state.historical_error = historical_error.clone();
                    }
                    BackendAttempt {
                        disposition: BackendDisposition::Reclaimed,
                        leader_exit_known: true,
                        live_members: Some(0),
                        last_error: None,
                        historical_error,
                        residual_ownership: false,
                    }
                }
                Scripted::Panic => panic!("scripted backend attempt panic"),
            }
        }

        fn observe(&self, lease: &FakeLease) -> BackendObservation {
            self.inner.observe_calls.lock().unwrap().push(lease.id);
            let gate = self.inner.observe_gates.lock().unwrap().remove(&lease.id);
            if let Some(gate) = gate {
                {
                    let (mutex, condvar) = &gate.entered;
                    let mut entered = mutex.lock().unwrap();
                    *entered = true;
                    condvar.notify_all();
                }
                {
                    let (mutex, condvar) = &gate.release;
                    let mut released = mutex.lock().unwrap();
                    while !*released {
                        released = condvar.wait(released).unwrap();
                    }
                }
            }
            if Self::should_panic(&self.inner.panic_observe, lease.id) {
                panic!("test backend observe panicked for lease {}", lease.id);
            }
            let state = lease.state.lock().unwrap();
            if state.reaped {
                BackendObservation::reclaimed(state.historical_error.clone())
            } else if state.ownership_lost {
                BackendObservation::ownership_lost(state.leader_exit_known, state.residual)
            } else {
                BackendObservation::residual(state.leader_exit_known)
            }
        }

        fn disarm_drop(&self, lease: &mut FakeLease) {
            self.inner.disarm_calls.lock().unwrap().push(lease.id);
            if Self::should_panic(&self.inner.panic_disarm, lease.id) {
                panic!("test backend disarm_drop panicked for lease {}", lease.id);
            }
            lease.state.lock().unwrap().disarmed = true;
        }

        fn release_reclaimed(&self, lease: &mut FakeLease) {
            self.inner
                .release_reclaimed_calls
                .lock()
                .unwrap()
                .push(lease.id);
            if Self::should_panic(&self.inner.panic_release_reclaimed, lease.id) {
                panic!(
                    "test backend release_reclaimed panicked for lease {}",
                    lease.id
                );
            }
            {
                let mut state = lease.state.lock().unwrap();
                assert!(state.reaped, "release_reclaimed requires confirmed reclamation");
                assert!(!state.residual, "release_reclaimed requires no residual ownership");
                state.disarmed = true;
            }
            self.inner.released_reclaimed.lock().unwrap().push(lease.id);
        }

        fn release_ownership_lost(&self, lease: &mut FakeLease) {
            self.inner
                .release_lost_calls
                .lock()
                .unwrap()
                .push(lease.id);
            if Self::should_panic(&self.inner.panic_release_lost, lease.id) {
                panic!(
                    "test backend release_ownership_lost panicked for lease {}",
                    lease.id
                );
            }
            {
                let mut state = lease.state.lock().unwrap();
                assert!(state.ownership_lost, "release_ownership_lost requires lost ownership");
                assert!(!state.residual, "release_ownership_lost requires no residual ownership");
                state.disarmed = true;
            }
            self.inner.released_lost.lock().unwrap().push(lease.id);
        }

        fn dispose_abandoned(&self, lease: &mut FakeLease) {
            self.inner
                .dispose_calls
                .lock()
                .unwrap()
                .push(lease.id);
            if Self::should_panic(&self.inner.panic_dispose, lease.id) {
                panic!("test backend dispose_abandoned panicked for lease {}", lease.id);
            }
            lease.state.lock().unwrap().disarmed = true;
            self.inner.disposed_abandoned.lock().unwrap().push(lease.id);
        }
    }

    fn reserve(
        registry: &CustodyRegistry<FakeBackend>,
        dispatch: u64,
    ) -> CustodyReservation<FakeBackend> {
        registry
            .reserve(DispatchId(dispatch), ExecutionId(dispatch), ExecControl::new())
            .expect("reservation succeeds")
    }

    fn settle_inline_reclaimed(
        registry: &CustodyRegistry<FakeBackend>,
        backend: &FakeBackend,
        dispatch: u64,
    ) -> CustodyId {
        let lease = backend.new_reclaimed_lease(None);
        let reservation = reserve(registry, dispatch);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), None);
        id
    }

    fn settle_residual_entry(
        registry: &CustodyRegistry<FakeBackend>,
        backend: &FakeBackend,
        dispatch: u64,
        steps: Vec<Scripted>,
    ) -> (CustodyId, u64) {
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        backend.script(lease_id, steps);
        let reservation = reserve(registry, dispatch);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), Some(id));
        (id, lease_id)
    }

    fn assert_same_evidence(left: &CustodyReport, right: &CustodyReport) {
        assert_eq!(left.custody_id, right.custody_id);
        assert_eq!(left.execution_id, right.execution_id);
        assert_eq!(left.dispatch_id, right.dispatch_id);
        assert_eq!(left.phase, right.phase);
        assert_eq!(left.leader_exit_known, right.leader_exit_known);
        assert_eq!(left.live_members, right.live_members);
        assert_eq!(left.attempts, right.attempts);
        assert_eq!(left.last_error, right.last_error);
        assert_eq!(left.resources_not_reclaimed, right.resources_not_reclaimed);
    }

    fn break_reclaimer_transfer(registry: &CustodyRegistry<FakeBackend>) {
        let (tx, rx) = std::sync::mpsc::channel::<ReclaimMsg<FakeBackend>>();
        drop(rx);
        let old_tx = {
            let mut slot = registry.inner.reclaimer_tx.lock().unwrap();
            slot.replace(tx)
        };
        drop(old_tx);
        if let Some(handle) = registry.inner.reclaimer_join.lock().unwrap().take() {
            handle.join().expect("old reclaimer exits after sender drop");
        }
    }

    fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if predicate() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_phase(
        registry: &CustodyRegistry<FakeBackend>,
        id: CustodyId,
        phase: CustodyPhase,
        timeout: Duration,
    ) -> CustodyReport {
        assert!(
            wait_until(timeout, || {
                registry
                    .status(id)
                    .is_some_and(|report| report.phase == phase)
            }),
            "entry {id:?} did not reach {phase:?}: {:?}",
            registry.status(id)
        );
        registry.status(id).expect("entry retained")
    }

    #[test]
    fn duplicate_dispatch_is_refused_and_no_resource_rollback_releases() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let first = reserve(&registry, 7);
        let err = registry
            .reserve(DispatchId(7), ExecutionId(8), ExecControl::new())
            .err()
            .expect("duplicate dispatch must be refused");
        assert!(err.contains("dispatch identity"), "{err}");
        drop(first);
        let second = reserve(&registry, 7);
        let id = second.id();
        second.cancel_no_spawn();
        assert!(registry.status(id).is_none(), "no-resource rollback removes entry");

        // A post-fork unsettled reservation is never rolled back as if no
        // resource existed: it records a queryable failure.
        let post = reserve(&registry, 9);
        let post_id = post.id();
        post.mark_post_fork();
        drop(post);
        let report = registry.status(post_id).expect("post-fork entry retained");
        assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
        assert!(
            report
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("interrupted by unwind")),
            "{report:?}"
        );
        match registry.shutdown(Duration::MAX) {
            ShutdownOutcome::Outstanding(reports) => {
                assert_eq!(reports.len(), 1);
                assert_eq!(reports[0].phase, CustodyPhase::Failed);
            }
            other => panic!("Failed must remain Outstanding: {other:?}"),
        }
        let abandoned = registry.abandon(post_id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(10)),
            ShutdownOutcome::Drained
        ));
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn unrepresentable_shutdown_deadline_cannot_wait_forever_on_active_custody() {
        let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 1);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let shutdown = registry.clone();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            tx.send(shutdown.shutdown(Duration::MAX)).unwrap();
        });
        let snapshot = rx.recv_timeout(Duration::from_secs(2));
        // Release even on timeout so the regression cannot strand a worker.
        reservation.cancel_no_spawn();
        worker.join().unwrap();
        assert!(matches!(snapshot, Ok(ShutdownOutcome::Outstanding(r))
            if r.len() == 1 && r[0].custody_id == id && r[0].phase == CustodyPhase::Running));
        assert_eq!(registry.shutdown(Duration::MAX), ShutdownOutcome::Drained);
    }

    #[test]
    fn admission_closure_and_reservation_are_atomic_under_shutdown_race() {
        use std::sync::Barrier;

        for iteration in 0..32u64 {
            let backend = FakeBackend::new();
            let registry = CustodyRegistry::with_backend_capacity(backend, 2);
            let barrier = Arc::new(Barrier::new(2));
            let racer = registry.clone();
            let race_barrier = barrier.clone();
            let dispatch = iteration + 1;
            let reserve_thread = std::thread::spawn(move || {
                race_barrier.wait();
                racer.reserve(
                    DispatchId(dispatch),
                    ExecutionId(dispatch),
                    ExecControl::new(),
                )
            });
            barrier.wait();
            let outcome = registry.shutdown(Duration::ZERO);
            let reserved = reserve_thread.join().expect("reserve thread");
            match reserved {
                Ok(reservation) => {
                    assert!(
                        matches!(outcome, ShutdownOutcome::Outstanding(_)),
                        "iteration {iteration}: reserve succeeded so shutdown must observe it: {outcome:?}"
                    );
                    drop(reservation);
                    assert!(
                        matches!(
                            registry.shutdown(Duration::from_millis(10)),
                            ShutdownOutcome::Drained
                        ),
                        "iteration {iteration}: pre-resource rollback should leave nothing outstanding"
                    );
                }
                Err(reason) => {
                    assert!(reason.contains("shut down"), "{reason}");
                    assert!(
                        matches!(outcome, ShutdownOutcome::Drained),
                        "iteration {iteration}: refused reserve cannot be visible to shutdown: {outcome:?}"
                    );
                }
            }
            assert_eq!(registry.inner.backend.undisarmed_drops(), 0);
        }
    }

    #[test]
    fn lease_transfer_failure_quarantines_and_abandonment_disposes_once() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        // Force the transfer send to fail with a disconnected receiver,
        // using the actual lease.
        break_reclaimer_transfer(&registry);
        assert_eq!(reservation.settle(lease, None, None), Some(id));

        let failed = registry.status(id).expect("failed entry retained");
        assert_eq!(failed.phase, CustodyPhase::Failed, "{failed:?}");
        assert_eq!(failed.attempts, 1, "{failed:?}");
        assert!(!failed.resources_not_reclaimed, "{failed:?}");
        assert!(backend.attempt_ids().is_empty(), "transfer failure runs no cleanup attempt");
        assert!(backend.disposed_abandoned().is_empty());
        assert_eq!(registry.inner.quarantine.lock().unwrap().len(), 1);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(10)),
            ShutdownOutcome::Outstanding(_)
        ));

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
        assert_eq!(abandoned.attempts, 1, "abandonment is not another attempt");
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert!(backend.attempt_ids().is_empty());
        assert!(registry.inner.quarantine.lock().unwrap().is_empty());

        let repeated = registry.abandon(id).expect("repeated abandon report");
        assert_same_evidence(&repeated, &abandoned);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(10)),
            ShutdownOutcome::Drained
        ));
        assert_eq!(backend.undisarmed_drops(), 0);
        assert_eq!(backend.attempt_budgets().len(), 0);
    }

    #[test]
    fn panic_quarantine_preserves_attempts_error_and_abandon_records_before_dispose() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        backend.script(lease_id, vec![Scripted::Panic]);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(true);
        assert_eq!(reservation.settle(lease, None, None), Some(id));

        let failed = wait_phase(&registry, id, CustodyPhase::Failed, Duration::from_secs(3));
        assert_eq!(failed.attempts, 2, "inline plus panicked reclaimer attempt: {failed:?}");
        assert!(failed.leader_exit_known, "{failed:?}");
        assert!(
            failed
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("panicked")),
            "{failed:?}"
        );
        assert!(!failed.resources_not_reclaimed, "only Abandoned sets this");
        assert!(backend.disposed_abandoned().is_empty());
        assert_eq!(registry.inner.quarantine.lock().unwrap().len(), 1);
        assert_eq!(backend.attempt_ids(), vec![lease_id]);
        assert_eq!(backend.attempt_budgets(), vec![RECLAIM_ATTEMPT_BUDGET]);

        match registry.shutdown(Duration::from_secs(5)) {
            ShutdownOutcome::Outstanding(reports) => {
                assert_eq!(reports.len(), 1);
                assert_eq!(reports[0].phase, CustodyPhase::Failed);
            }
            other => panic!("quarantined failure must remain Outstanding: {other:?}"),
        }

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert_eq!(abandoned.attempts, failed.attempts, "no hidden new attempt");
        assert_eq!(abandoned.last_error, failed.last_error);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert_eq!(backend.attempt_ids(), vec![lease_id]);
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn terminal_publication_retention_and_acknowledgment_eviction() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let first = settle_inline_reclaimed(&registry, &backend, 1);
        let second = settle_inline_reclaimed(&registry, &backend, 2);
        let first_report = registry.status(first).expect("first retained");
        assert_eq!(first_report.phase, CustodyPhase::Reclaimed);
        assert_eq!(first_report.attempts, 1);
        assert!(!first_report.resources_not_reclaimed);
        assert!(first_report.leader_exit_known);
        assert_eq!(first_report.live_members, Some(0));

        // Producer completion is not holder acknowledgment: at twice the
        // configured capacity admission refuses rather than evicting.
        let refused = registry
            .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
            .err()
            .expect("unacknowledged reports must hit admission backpressure");
        assert!(refused.contains("capacity exhausted"), "{refused}");
        assert!(registry.status(first).is_some());
        assert!(registry.status(second).is_some());

        // Only acknowledged released reports become evictable.
        registry.acknowledge(first);
        assert_eq!(registry.status(first).unwrap().phase, CustodyPhase::Reclaimed);
        let third = settle_inline_reclaimed(&registry, &backend, 4);
        assert!(registry.status(first).is_none(), "acked oldest report evicted");
        assert!(registry.status(second).is_some(), "unacked report retained");
        assert!(registry.status(third).is_some(), "new report retained");
        assert!(matches!(
            registry.shutdown(Duration::MAX),
            ShutdownOutcome::Drained
        ));
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn early_ack_on_non_releasing_phase_is_ignored_until_late_ack() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        let reservation = reserve(&registry, 1);
        let failed_id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        break_reclaimer_transfer(&registry);
        assert_eq!(reservation.settle(lease, None, None), Some(failed_id));
        assert_eq!(
            registry.status(failed_id).expect("failed report").phase,
            CustodyPhase::Failed
        );
        // Early acknowledgment while Failed is ignored.
        registry.acknowledge(failed_id);
        let abandoned = registry.abandon(failed_id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert_eq!(abandoned.attempts, 1);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);

        // The abandoned report is still unacknowledged; fill to the bound.
        let second = settle_inline_reclaimed(&registry, &backend, 2);
        let refused = registry
            .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
            .err()
            .expect("early ack must not enable eviction");
        assert!(refused.contains("capacity exhausted"), "{refused}");
        assert!(registry.status(failed_id).is_some());
        assert!(registry.status(second).is_some());

        // Acknowledging the released terminal phase permits eviction.
        registry.acknowledge(failed_id);
        let third = settle_inline_reclaimed(&registry, &backend, 3);
        assert!(registry.status(failed_id).is_none());
        assert!(registry.status(second).is_some());
        assert!(registry.status(third).is_some());
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert!(matches!(
            registry.shutdown(Duration::MAX),
            ShutdownOutcome::Drained
        ));
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn observation_paths_do_not_run_cleanup_and_residual_ownership_is_retained() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 4);

        // Settlement observation of an already-reclaimed lease: explicit
        // release only, no attempt, historical error preserved.
        let lease = backend.new_reclaimed_lease(Some("transient enumeration error".to_string()));
        let lease_id = lease.id();
        let reservation = reserve(&registry, 1);
        let reclaimed_id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), None);
        let reclaimed = registry.status(reclaimed_id).expect("reclaimed report");
        assert_eq!(reclaimed.phase, CustodyPhase::Reclaimed);
        assert_eq!(reclaimed.attempts, 1);
        assert!(reclaimed.leader_exit_known);
        assert_eq!(reclaimed.live_members, Some(0));
        assert_eq!(
            reclaimed.last_error.as_deref(),
            Some("transient enumeration error")
        );
        assert!(!reclaimed.resources_not_reclaimed);
        assert!(backend.attempt_ids().is_empty());
        assert_eq!(backend.released_reclaimed(), vec![lease_id]);
        assert!(backend.released_lost().is_empty());
        assert!(backend.disposed_abandoned().is_empty());

        // Lost ownership without retainable residual is published
        // terminally and released through the lost-ownership path.
        let lease = backend.new_lease_with(false, true, false, true, None);
        let lost_lease_id = lease.id();
        let reservation = reserve(&registry, 2);
        let lost_id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, Some("lost".to_string()), None), Some(lost_id));
        let lost = registry.status(lost_id).expect("lost report");
        assert_eq!(lost.phase, CustodyPhase::OwnershipLost);
        assert!(lost.leader_exit_known);
        assert_eq!(lost.last_error.as_deref(), Some("lost"));
        assert_eq!(lost.attempts, 1);
        assert!(backend.attempt_ids().is_empty());
        assert_eq!(backend.released_lost(), vec![lost_lease_id]);
        assert!(registry.inner.quarantine.lock().unwrap().is_empty());

        // Lost ownership with independent residual ownership retains the
        // actual lease in quarantine until recorded abandonment.
        let lease = backend.new_lease_with(false, true, true, true, None);
        let residual_lease_id = lease.id();
        let reservation = reserve(&registry, 3);
        let residual_lost_id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(
            reservation.settle(lease, None, None),
            Some(residual_lost_id)
        );
        let residual_lost = registry.status(residual_lost_id).expect("report");
        assert_eq!(residual_lost.phase, CustodyPhase::OwnershipLost);
        assert!(residual_lost.leader_exit_known);
        assert_eq!(backend.attempt_ids(), Vec::<u64>::new());
        assert!(!backend.released_lost().contains(&residual_lease_id));
        assert!(backend.disposed_abandoned().is_empty());
        assert_eq!(registry.inner.quarantine.lock().unwrap().len(), 1);
        let abandoned = registry
            .abandon(residual_lost_id)
            .expect("residual abandonment report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert_eq!(abandoned.attempts, 1);
        assert_eq!(backend.disposed_abandoned(), vec![residual_lease_id]);
        assert!(backend.attempt_ids().is_empty());

        let abandoned_lost = registry.abandon(lost_id).expect("abandon lost report");
        assert_eq!(abandoned_lost.phase, CustodyPhase::Abandoned);
        assert_eq!(abandoned_lost.attempts, 1);
        assert_eq!(backend.disposed_abandoned(), vec![residual_lease_id]);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(10)),
            ShutdownOutcome::Drained
        ));
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn unwind_observation_uses_established_facts_and_quarantines_residual_lease() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);

        // Unwind after reclamation was already established publishes it
        // without running cleanup or another attempt.
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        let deposit = reservation.deposit_handle();
        let lease = backend.new_reclaimed_lease(Some("historical".to_string()));
        let lease_id = lease.id();
        deposit.on_owned_drop(lease);
        let report = registry.status(id).expect("unwound reclaimed report");
        assert_eq!(report.phase, CustodyPhase::Reclaimed);
        assert_eq!(report.attempts, 1);
        assert!(report.leader_exit_known);
        assert_eq!(report.live_members, Some(0));
        assert_eq!(report.last_error.as_deref(), Some("historical"));
        assert!(backend.attempt_ids().is_empty());
        assert_eq!(backend.released_reclaimed(), vec![lease_id]);
        drop(reservation);

        // Unwind with residual ownership quarantines the actual lease
        // without cleanup and without publishing Reclaimed.
        let reservation = reserve(&registry, 2);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(true);
        let deposit = reservation.deposit_handle();
        let lease = backend.new_lease_with(false, false, true, true, None);
        let lease_id = lease.id();
        deposit.on_owned_drop(lease);
        let report = registry.status(id).expect("unwound quarantined report");
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert_eq!(report.attempts, 1);
        assert!(report.leader_exit_known);
        assert_ne!(report.phase, CustodyPhase::Reclaimed);
        assert!(
            report
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("quarantined")),
            "{report:?}"
        );
        drop(reservation);
        assert!(backend.attempt_ids().is_empty());
        assert!(backend.disposed_abandoned().is_empty());
        assert_eq!(registry.inner.quarantine.lock().unwrap().len(), 1);
        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn reclaimer_rotates_fairly_and_exits_after_settlement() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 4);
        let lease_a = backend.new_residual_lease();
        let lease_a_id = lease_a.id();
        let gate = backend.gate_attempt(lease_a_id);
        let reservation_a = reserve(&registry, 1);
        let id_a = reservation_a.id();
        reservation_a.mark_post_fork();
        reservation_a.begin_cleanup_attempt(false);
        assert_eq!(reservation_a.settle(lease_a, None, None), Some(id_a));
        assert!(
            gate.wait_entered(Duration::from_secs(2)),
            "first attempt was not reached"
        );

        // Enqueue a second unresolved entry while the first attempt is held.
        let lease_b = backend.new_residual_lease();
        let lease_b_id = lease_b.id();
        let reservation_b = reserve(&registry, 2);
        let id_b = reservation_b.id();
        reservation_b.mark_post_fork();
        reservation_b.begin_cleanup_attempt(false);
        assert_eq!(reservation_b.settle(lease_b, None, None), Some(id_b));
        gate.release();

        assert!(
            wait_until(Duration::from_secs(3), || backend.attempts_len() >= 6),
            "reclaimer did not rotate both entries: {:?}",
            backend.attempt_ids()
        );
        let initial_order: Vec<u64> = backend.attempt_ids().into_iter().take(6).collect();
        assert_eq!(
            initial_order,
            vec![
                lease_a_id, lease_b_id, lease_a_id, lease_b_id, lease_a_id, lease_b_id
            ],
            "stubborn entry must not starve the other entry and queue rotates"
        );
        assert!(
            backend
                .attempt_budgets()
                .iter()
                .all(|budget| *budget == RECLAIM_ATTEMPT_BUDGET)
        );

        let report_a = wait_phase(&registry, id_a, CustodyPhase::Unresolved, Duration::from_secs(2));
        let report_b = wait_phase(&registry, id_b, CustodyPhase::Unresolved, Duration::from_secs(2));
        assert!(report_a.attempts >= 2, "{report_a:?}");
        assert!(report_b.attempts >= 2, "{report_b:?}");

        // Explicit abandonment records before disposal and ends both.
        let abandoned_a = registry.abandon(id_a).expect("abandon a");
        let abandoned_b = registry.abandon(id_b).expect("abandon b");
        assert_eq!(abandoned_a.phase, CustodyPhase::Abandoned);
        assert_eq!(abandoned_b.phase, CustodyPhase::Abandoned);
        assert!(abandoned_a.resources_not_reclaimed);
        assert!(abandoned_b.resources_not_reclaimed);
        let mut disposed = backend.disposed_abandoned();
        disposed.sort_unstable();
        let mut expected = vec![lease_a_id, lease_b_id];
        expected.sort_unstable();
        assert_eq!(disposed, expected, "each lease disposed exactly once");
        let repeated = registry.abandon(id_a).expect("repeated abandon");
        assert_same_evidence(&repeated, &abandoned_a);
        assert_eq!(backend.disposed_abandoned().len(), 2);

        // Registry lifetime: take the tracked reclaimer handle, drop the
        // last external handle, and observe eventual idle exit.
        let handle = registry
            .inner
            .reclaimer_join
            .lock()
            .unwrap()
            .take()
            .expect("tracked reclaimer handle");
        drop(registry);
        assert!(
            wait_until(Duration::from_secs(2), || handle.is_finished()),
            "reclaimer thread did not exit after settlement/facade loss"
        );
        handle.join().expect("reclaimer joined");
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn reclaimer_thread_is_single_and_handles_scripted_quarantined_disposition() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        backend.script(
            lease_id,
            vec![Scripted::Quarantined {
                residual: true,
                leader_exit_known: true,
                live_members: Some(1),
                last_error: Some("residual reader unresolved".to_string()),
            }],
        );
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), Some(id));
        let report = wait_phase(&registry, id, CustodyPhase::Failed, Duration::from_secs(2));
        assert_eq!(report.attempts, 2, "{report:?}");
        assert!(report.leader_exit_known, "{report:?}");
        assert_eq!(report.live_members, Some(1), "{report:?}");
        assert_eq!(report.last_error.as_deref(), Some("residual reader unresolved"));
        assert!(!report.resources_not_reclaimed);
        assert!(backend.released_reclaimed().is_empty());
        assert!(backend.released_lost().is_empty());
        assert!(backend.disposed_abandoned().is_empty());
        assert_eq!(registry.inner.quarantine.lock().unwrap().len(), 1);
        // Only one reclaimer exists regardless of how many reservations ran.
        assert_eq!(
            registry.inner.reclaimer_join.lock().unwrap().as_ref().map(|h| !h.is_finished()),
            Some(true)
        );
        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert_eq!(abandoned.last_error.as_deref(), Some("residual reader unresolved"));
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    fn quarantine_lease_ids(registry: &CustodyRegistry<FakeBackend>) -> Vec<u64> {
        let mut ids: Vec<u64> = registry
            .inner
            .quarantine
            .lock()
            .unwrap()
            .values()
            .map(|owner| owner.get().id())
            .collect();
        ids.sort_unstable();
        ids
    }

    fn terminal_retained_len(registry: &CustodyRegistry<FakeBackend>) -> usize {
        registry
            .inner
            .terminal_retained
            .lock()
            .unwrap()
            .len()
    }

    #[test]
    fn observation_panic_during_settle_quarantines_actual_lease_and_publishes_failed() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        backend.panic_observe(lease_id, usize::MAX);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(true);
        // No panic may escape; the actual lease and established facts are
        // retained and published truthfully.
        assert_eq!(
            reservation.settle(lease, Some("cleanup failed".to_string()), Some(2)),
            Some(id)
        );
        let report = registry.status(id).expect("failed report retained");
        assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
        assert_eq!(report.attempts, 1, "{report:?}");
        assert!(report.leader_exit_known, "{report:?}");
        assert_eq!(report.live_members, Some(2), "{report:?}");
        assert!(!report.resources_not_reclaimed, "{report:?}");
        let error = report.last_error.as_deref().unwrap_or("");
        assert!(error.contains("cleanup failed"), "{error}");
        assert!(error.contains("observation panicked"), "{error}");
        assert!(
            error.contains(&format!("test backend observe panicked for lease {lease_id}")),
            "original panic text preserved: {error}"
        );
        assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
        assert_eq!(backend.observe_calls(), 1);
        assert_eq!(backend.attempts_len(), 0, "no hidden cleanup attempt");
        assert_eq!(backend.drops(), 0, "actual lease not dropped");
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Outstanding(ref reports)
                if reports.len() == 1 && reports[0].phase == CustodyPhase::Failed
        ));

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
        assert_eq!(abandoned.attempts, 1, "no hidden abandonment attempt");
        assert_eq!(backend.observe_calls(), 1, "failing observe hook not repeated");
        assert_eq!(backend.dispose_calls(), 1);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert_eq!(backend.drops(), 1, "actual lease disposed exactly once");
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(quarantine_lease_ids(&registry).is_empty());
        assert_eq!(terminal_retained_len(&registry), 0);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Drained
        ));
    }

    #[test]
    fn observation_panic_preserves_unknown_facts() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        backend.panic_observe(lease_id, usize::MAX);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), Some(id));
        let report = registry.status(id).expect("failed report retained");
        assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
        assert_eq!(report.attempts, 1, "{report:?}");
        assert!(!report.leader_exit_known, "unknown exit fact stays unknown");
        assert_eq!(report.live_members, None, "unknown member count stays unknown");
        assert!(!report.resources_not_reclaimed, "only Abandoned sets it: {report:?}");
        assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn observation_panic_during_unwind_quarantines_and_preserves_unknowns() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        let deposit = reservation.deposit_handle();
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        backend.panic_observe(lease_id, usize::MAX);
        deposit.on_owned_drop(lease);
        let report = registry.status(id).expect("unwind failed report retained");
        assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
        assert_eq!(report.attempts, 1, "{report:?}");
        assert!(!report.leader_exit_known, "{report:?}");
        assert_eq!(report.live_members, None, "{report:?}");
        assert!(!report.resources_not_reclaimed, "{report:?}");
        let error = report.last_error.as_deref().unwrap_or("");
        assert!(error.contains("unwind"), "{error}");
        assert!(error.contains("observation panicked"), "{error}");
        assert!(error.contains("quarantined, not reclaimed"), "{error}");
        assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
        assert_eq!(backend.observe_calls(), 1);
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        drop(reservation);

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert_eq!(backend.observe_calls(), 1, "failing observe hook not repeated");
        assert_eq!(backend.dispose_calls(), 1);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert_eq!(backend.drops(), 1);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Drained
        ));
    }

    #[test]
    fn disarming_panic_during_settle_quarantines_and_disposal_does_not_repeat_disarm() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        backend.panic_disarm(lease_id, usize::MAX);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), Some(id));
        let report = registry.status(id).expect("failed report retained");
        assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
        assert_eq!(report.attempts, 1, "{report:?}");
        assert!(report.leader_exit_known, "{report:?}");
        assert_eq!(report.live_members, None, "{report:?}");
        assert!(!report.resources_not_reclaimed, "{report:?}");
        let error = report.last_error.as_deref().unwrap_or("");
        assert!(error.contains("transfer"), "{error}");
        assert!(error.contains("disarm"), "{error}");
        assert!(
            error.contains(&format!("test backend disarm_drop panicked for lease {lease_id}")),
            "original panic text preserved: {error}"
        );
        assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
        assert_eq!(backend.observe_calls(), 1);
        assert_eq!(backend.disarm_calls(), 1);
        assert_eq!(backend.attempts_len(), 0);
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Outstanding(_)
        ));

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
        assert_eq!(abandoned.attempts, 1, "{abandoned:?}");
        assert_eq!(
            backend.disarm_calls(),
            1,
            "disposal must not depend on repeating the failed disarm hook"
        );
        assert_eq!(backend.dispose_calls(), 1);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert_eq!(backend.drops(), 1);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(quarantine_lease_ids(&registry).is_empty());
        let repeated = registry.abandon(id).expect("repeated abandon");
        assert_same_evidence(&repeated, &abandoned);
        assert_eq!(backend.dispose_calls(), 1, "exactly-once disposal");
        assert_eq!(backend.drops(), 1);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Drained
        ));
    }

    #[test]
    fn disarming_panic_during_unwind_quarantines_actual_lease() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(true);
        let deposit = reservation.deposit_handle();
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        backend.panic_disarm(lease_id, usize::MAX);
        deposit.on_owned_drop(lease);
        let report = registry.status(id).expect("unwind failed report retained");
        assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
        assert_eq!(report.attempts, 1, "{report:?}");
        assert!(report.leader_exit_known, "{report:?}");
        let error = report.last_error.as_deref().unwrap_or("");
        assert!(error.contains("unwind"), "{error}");
        assert!(error.contains("quarantined, not reclaimed"), "{error}");
        assert!(error.contains("disarm"), "{error}");
        assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
        assert_eq!(backend.disarm_calls(), 1);
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        drop(reservation);

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert_eq!(backend.disarm_calls(), 1);
        assert_eq!(backend.dispose_calls(), 1);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert_eq!(backend.drops(), 1);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Drained
        ));
    }

    #[test]
    fn disarming_panic_during_reclaimer_retry_quarantines_and_stops_retry() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        let gate = backend.gate_attempt(lease_id);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), Some(id));
        assert!(
            gate.wait_entered(Duration::from_secs(2)),
            "reclaimer attempt was not reached"
        );
        // The transfer already disarmed once; the next disarm is the
        // reclaimer's between-attempt disarm, which must be protected.
        backend.panic_disarm(lease_id, 1);
        gate.release();
        let report = wait_phase(&registry, id, CustodyPhase::Failed, Duration::from_secs(3));
        assert_eq!(report.attempts, 2, "inline plus one reclaimer attempt: {report:?}");
        let error = report.last_error.as_deref().unwrap_or("");
        assert!(error.contains("disarm"), "{error}");
        assert!(
            error.contains(&format!("test backend disarm_drop panicked for lease {lease_id}")),
            "{error}"
        );
        assert!(error.contains("retry not scheduled"), "{error}");
        assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
        assert_eq!(backend.disarm_calls(), 2);
        assert_eq!(backend.attempts_len(), 1);
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            backend.attempts_len(),
            1,
            "failed retry disarm must quarantine, not schedule another attempt"
        );
        assert_eq!(
            registry.status(id).expect("entry retained").phase,
            CustodyPhase::Failed
        );

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert_eq!(abandoned.attempts, 2);
        assert_eq!(backend.disarm_calls(), 2, "disposal does not repeat disarm hook");
        assert_eq!(backend.dispose_calls(), 1);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert_eq!(backend.drops(), 1);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Drained
        ));
    }

    #[test]
    fn abandon_observation_panic_records_abandoned_without_repeating_observe_or_extra_attempt() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        let gate = backend.gate_attempt(lease_id);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), Some(id));
        assert!(
            gate.wait_entered(Duration::from_secs(2)),
            "reclaimer attempt was not reached"
        );
        // Next observe is the explicit-abandonment ownership check.
        backend.panic_observe(lease_id, 1);
        let shared = registry.inner.shared_for_entry(id).expect("entry");
        let abandon_registry = registry.clone();
        let abandoner = std::thread::spawn(move || abandon_registry.abandon(id));
        assert!(
            wait_until(Duration::from_secs(2), || shared.lock().abandon_requested),
            "abandon request was not recorded"
        );
        gate.release();
        let abandoned = abandoner
            .join()
            .expect("abandon thread")
            .expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
        assert_eq!(abandoned.attempts, 2, "{abandoned:?}");
        let error = abandoned.last_error.as_deref().unwrap_or("");
        assert!(error.contains("observation panicked"), "{error}");
        assert!(
            error.contains(&format!("test backend observe panicked for lease {lease_id}")),
            "{error}"
        );
        assert_eq!(backend.observe_calls(), 2, "settle observe + one aborted observe");
        assert_eq!(backend.dispose_calls(), 1);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert_eq!(backend.drops(), 1);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(quarantine_lease_ids(&registry).is_empty());
        assert_eq!(terminal_retained_len(&registry), 0);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Drained
        ));
    }

    #[test]
    fn pre_creation_deposit_prevents_empty_reservation_rollback() {
        for explicit in [true, false] {
            let backend = FakeBackend::new();
            let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
            let reservation = reserve(&registry, 1);
            let id = reservation.id();
            let lease = backend.new_residual_lease();
            let original = lease.id();
            reservation.deposit_handle().on_owned_drop(lease);
            if explicit {
                reservation.cancel_no_spawn();
            } else {
                drop(reservation);
            }
            assert_eq!(
                registry
                    .status_for_dispatch(DispatchId(1))
                    .unwrap()
                    .custody_id,
                id
            );
            assert_eq!(quarantine_lease_ids(&registry), vec![original]);
            assert!(registry
                .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
                .is_err());
            assert_eq!(registry.abandon(id).unwrap().attempts, 0);
            assert_eq!(backend.disposed_abandoned(), vec![original]);
        }
    }

    #[test]
    fn interrupted_pending_delivery_is_quarantined_before_concurrent_abandonment() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let r = reserve(&registry, 1);
        let id = r.id();
        let lease = backend.new_residual_lease();
        let original = lease.id();
        let mut owner = LeaseOwner::new(lease);
        registry.inner.disarm_protected(&mut owner);
        let delivery = Delivery {
            core: registry.inner.clone(),
            id,
            shared: r.shared.clone(),
            owner: Some(owner),
        };
        r.settled.set(true);
        r.shared.lock().owner = ResourceState::Reclaimer;
        let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _pending = delivery;
            panic!("interrupted worker");
        }));
        assert!(interrupted.is_err());
        assert_eq!(registry.resources()[0].owner, ResourceState::Quarantined);
        assert_eq!(quarantine_lease_ids(&registry), vec![original]);
        assert!(registry
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .is_err());
        let callers: Vec<_> = (0..8)
            .map(|_| {
                let registry = registry.clone();
                std::thread::spawn(move || registry.abandon(id).unwrap())
            })
            .collect();
        for caller in callers {
            let report = caller.join().unwrap();
            assert_eq!(report.attempts, 0);
            assert_eq!(report.phase, CustodyPhase::Abandoned);
        }
        assert_eq!(backend.dispose_calls(), 1);
        assert!(!registry.resources()[0].charged);
        reserve(&registry, 2).cancel_no_spawn();
    }

    #[test]
    fn reservation_and_reclaimer_share_the_same_charge() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let r = reserve(&registry, 1);
        let id = r.id();
        let refuse = || {
            assert!(registry
                .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
                .is_err())
        };
        refuse();
        let lease = backend.new_residual_lease();
        let gate = backend.gate_attempt(lease.id());
        r.mark_post_fork();
        r.begin_cleanup_attempt(false);
        r.settle(lease, None, None);
        assert!(gate.wait_entered(Duration::from_secs(2)));
        let row = &registry.resources()[0];
        assert_eq!(row.owner, ResourceState::Reclaimer);
        assert!(row.charged);
        assert_eq!(row.report.phase, CustodyPhase::Cleaning);
        assert_eq!(row.report.attempts, 2);
        refuse();
        gate.release();
        wait_phase(
            &registry,
            id,
            CustodyPhase::Unresolved,
            Duration::from_secs(2),
        );
        refuse();
        registry.abandon(id).unwrap();
        assert!(wait_until(Duration::from_secs(2), || !registry.resources()
            [0]
        .charged));
        let next = reserve(&registry, 2);
        assert_eq!(registry.resources().iter().filter(|r| r.charged).count(), 1);
        next.cancel_no_spawn();
    }

    #[test]
    fn retained_charge_survives_report_eviction_and_concurrent_admission() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let lease = backend.new_reclaimed_lease(None);
        backend.panic_release_reclaimed(lease.id(), 1);
        let first = reserve(&registry, 1);
        let id = first.id();
        first.settle(lease, None, None);
        registry.acknowledge(id);
        for d in 2..=4 {
            registry.acknowledge(settle_inline_reclaimed(&registry, &backend, d));
        }
        let start = Arc::new(std::sync::Barrier::new(9));
        let callers: Vec<_> = (5..13)
            .map(|d| {
                let registry = registry.clone();
                let start = start.clone();
                std::thread::spawn(move || {
                    start.wait();
                    registry.reserve(DispatchId(d), ExecutionId(d), ExecControl::new())
                })
            })
            .collect();
        start.wait();
        let results: Vec<_> = callers.into_iter().map(|c| c.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .all(|e| e.contains("capacity")));
        assert!(registry.status(id).is_none());
        assert_eq!(
            registry
                .status_for_dispatch(DispatchId(1))
                .unwrap()
                .custody_id,
            id
        );
        drop(results);
        assert!(registry
            .reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
            .is_err());
        assert_eq!(backend.release_reclaimed_calls(), 4);
        let retained = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .unwrap();
        assert!(retained.charged && retained.report_evicted);
        assert!(matches!(
            retained.owner,
            ResourceState::Retained {
                operation: "release_reclaimed",
                panicked: true,
                ..
            }
        ));
        assert!(matches!(registry.shutdown(Duration::ZERO),
            ShutdownOutcome::Outstanding(r) if r.len() == 1 && r[0].custody_id == id));
    }

    #[test]
    fn terminal_dispose_panic_preserves_abandonment_and_retains_lease_once() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        break_reclaimer_transfer(&registry);
        assert_eq!(reservation.settle(lease, None, None), Some(id));
        let failed = registry.status(id).expect("failed report");
        assert_eq!(failed.phase, CustodyPhase::Failed, "{failed:?}");
        assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);

        backend.panic_dispose(lease_id, usize::MAX);
        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
        assert_eq!(abandoned.attempts, 1, "{abandoned:?}");
        assert_eq!(backend.dispose_calls(), 1);
        assert!(backend.disposed_abandoned().is_empty());
        assert_eq!(backend.drops(), 0, "retained lease not destructively dropped");
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(quarantine_lease_ids(&registry).is_empty());
        assert_eq!(terminal_retained_len(&registry), 1);
        {
            let retained = registry.inner.terminal_retained.lock().unwrap();
            let entry = &retained[0];
            assert_eq!(entry.id, id);
            assert_eq!(entry.lease.get().id(), lease_id);
            assert_eq!(entry.operation, "dispose_abandoned");
            assert!(
                entry.panic.contains(&format!(
                    "test backend dispose_abandoned panicked for lease {lease_id}"
                )),
                "{}",
                entry.panic
            );
        }
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Outstanding(ref rows) if rows.len() == 1
        ));
        let repeated = registry.abandon(id).expect("repeated abandon");
        assert_same_evidence(&repeated, &abandoned);
        assert_eq!(backend.dispose_calls(), 1, "no duplicate disposal");
        assert_eq!(backend.drops(), 0);
        assert_eq!(terminal_retained_len(&registry), 1);
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn terminal_release_panics_keep_proven_evidence_and_retain_lease() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 4);

        // Confirmed reclamation: a release panic keeps Reclaimed evidence
        // and the released barrier, retaining the actual lease.
        let lease = backend.new_reclaimed_lease(Some("historical".to_string()));
        let lease_id = lease.id();
        backend.panic_release_reclaimed(lease_id, usize::MAX);
        let reservation = reserve(&registry, 1);
        let reclaimed_id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), None);
        let reclaimed = registry.status(reclaimed_id).expect("reclaimed report");
        assert_eq!(reclaimed.phase, CustodyPhase::Reclaimed, "{reclaimed:?}");
        assert_eq!(reclaimed.attempts, 1, "{reclaimed:?}");
        assert_eq!(reclaimed.last_error.as_deref(), Some("historical"));
        assert!(!reclaimed.resources_not_reclaimed, "{reclaimed:?}");
        assert_eq!(backend.release_reclaimed_calls(), 1);
        assert!(backend.released_reclaimed().is_empty());
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert_eq!(terminal_retained_len(&registry), 1);
        {
            let retained = registry.inner.terminal_retained.lock().unwrap();
            let entry = &retained[0];
            assert_eq!(entry.id, reclaimed_id);
            assert_eq!(entry.lease.get().id(), lease_id);
            assert_eq!(entry.operation, "release_reclaimed");
            assert!(entry.panic.contains("release_reclaimed panicked"));
        }
        assert!(
            registry.outstanding().is_empty(),
            "Reclaimed barrier must remain released after terminal panic"
        );
        let repeated = registry.abandon(reclaimed_id).expect("terminal abandon report");
        assert_same_evidence(&repeated, &reclaimed);
        assert_eq!(backend.release_reclaimed_calls(), 1, "no duplicate release");

        // Lost ownership without residual ownership: release panic keeps
        // OwnershipLost evidence/barrier, then explicit abandonment
        // releases the barrier without duplicate disposal.
        let lease = backend.new_lease_with(false, true, false, true, None);
        let lease_id = lease.id();
        backend.panic_release_lost(lease_id, usize::MAX);
        let reservation = reserve(&registry, 2);
        let lost_id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(
            reservation.settle(lease, Some("lost".to_string()), None),
            Some(lost_id)
        );
        let lost = registry.status(lost_id).expect("lost report");
        assert_eq!(lost.phase, CustodyPhase::OwnershipLost, "{lost:?}");
        assert_eq!(lost.attempts, 1, "{lost:?}");
        assert_eq!(lost.last_error.as_deref(), Some("lost"));
        assert!(!lost.resources_not_reclaimed, "{lost:?}");
        assert_eq!(backend.release_lost_calls(), 1);
        assert!(backend.released_lost().is_empty());
        assert_eq!(backend.drops(), 0);
        assert_eq!(terminal_retained_len(&registry), 2);
        let retained_lost_id = {
            let retained = registry.inner.terminal_retained.lock().unwrap();
            let entry = &retained[1];
            assert_eq!(entry.id, lost_id);
            assert_eq!(entry.lease.get().id(), lease_id);
            assert_eq!(entry.operation, "release_ownership_lost");
            assert!(entry.panic.contains("release_ownership_lost panicked"));
            entry.lease.get().id()
        };
        assert_eq!(retained_lost_id, lease_id);
        assert!(
            registry
                .outstanding()
                .iter()
                .any(|r| r.custody_id == lost_id
                    && r.phase == CustodyPhase::OwnershipLost),
            "OwnershipLost barrier remains held after terminal panic"
        );
        let abandoned = registry.abandon(lost_id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
        assert_eq!(backend.dispose_calls(), 0, "retained lease not disposed twice");
        assert_eq!(backend.release_lost_calls(), 1);
        assert_eq!(backend.drops(), 0);
        assert_eq!(terminal_retained_len(&registry), 2);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Outstanding(ref rows) if rows.len() == 2
        ));
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn independent_process_and_reader_settlement_remains_valid() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 4);
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        backend.script(
            lease_id,
            vec![
                Scripted::SettleProcess {
                    leader_exit_known: true,
                },
                Scripted::SettleReader {
                    historical_error: None,
                },
            ],
        );
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), Some(id));
        let report = wait_phase(&registry, id, CustodyPhase::Reclaimed, Duration::from_secs(3));
        assert_eq!(
            report.attempts, 3,
            "inline attempt plus process-only and reader-only reclaimer attempts: {report:?}"
        );
        assert!(report.leader_exit_known, "{report:?}");
        assert_eq!(report.live_members, Some(0), "{report:?}");
        assert!(!report.resources_not_reclaimed, "{report:?}");
        assert_eq!(backend.process_cleanups(), vec![lease_id]);
        assert_eq!(backend.reader_cleanups(), vec![lease_id]);
        assert_eq!(backend.attempt_ids(), vec![lease_id, lease_id]);
        assert_eq!(backend.released_reclaimed(), vec![lease_id]);
        assert_eq!(backend.drops(), 1);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(quarantine_lease_ids(&registry).is_empty());

        // Independently lost process identity with a pending reader is
        // retained without retrying/retargeting that identity, and a
        // retry never repeats the settled process cleanup.
        let lost = backend.new_lease_with(false, true, true, true, None);
        let lost_id = lost.id();
        let reservation = reserve(&registry, 2);
        let lost_custody = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(
            reservation.settle(lost, Some("process identity lost".to_string()), None),
            Some(lost_custody)
        );
        let lost_report = registry.status(lost_custody).expect("lost report");
        assert_eq!(lost_report.phase, CustodyPhase::OwnershipLost, "{lost_report:?}");
        assert_eq!(lost_report.attempts, 1, "{lost_report:?}");
        assert!(lost_report.leader_exit_known, "{lost_report:?}");
        assert_eq!(
            lost_report.last_error.as_deref(),
            Some("process identity lost")
        );
        assert!(!lost_report.resources_not_reclaimed, "{lost_report:?}");
        assert_eq!(quarantine_lease_ids(&registry), vec![lost_id]);
        assert_eq!(backend.process_cleanups(), vec![lease_id]);
        assert_eq!(backend.reader_cleanups(), vec![lease_id]);
        assert_eq!(backend.attempts_len(), 2, "no attempt against lost identity");
        assert_eq!(backend.drops(), 1);
        let abandoned = registry.abandon(lost_custody).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
        assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
        assert_eq!(abandoned.attempts, 1);
        assert_eq!(backend.process_cleanups(), vec![lease_id]);
        assert_eq!(backend.reader_cleanups(), vec![lease_id]);
        assert_eq!(backend.dispose_calls(), 1);
        assert_eq!(backend.disposed_abandoned(), vec![lost_id]);
        assert_eq!(backend.drops(), 2);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(matches!(
            registry.shutdown(Duration::from_millis(20)),
            ShutdownOutcome::Drained
        ));
    }

    #[test]
    fn unused_deposit_handle_does_not_charge_empty_rollback() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let deposit = reservation.deposit_handle();
        reservation.cancel_no_spawn();
        assert!(
            registry.status(id).is_none(),
            "empty rollback removes entry"
        );
        drop(deposit);
        assert!(registry.resources().is_empty());
        assert!(matches!(
            registry.shutdown(Duration::MAX),
            ShutdownOutcome::Drained
        ));
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn b1_abandon_before_late_deposit_keeps_obligation_charged() {
        for shutdown_observation in [true, false] {
            let backend = FakeBackend::new();
            let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
            let reservation = reserve(&registry, 1);
            let id = reservation.id();
            let deposit = reservation.deposit_handle();
            reservation.mark_post_fork();
            drop(reservation);
            assert_eq!(
                registry.status(id).expect("post-fork entry").phase,
                CustodyPhase::Failed
            );
            let abandoned = registry.abandon(id).expect("abandon report");
            assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
            assert!(abandoned.resources_not_reclaimed);
            let row = registry
                .resources()
                .into_iter()
                .find(|r| r.report.custody_id == id)
                .expect("abandoned entry");
            assert!(
                row.charged,
                "late-deposit obligation must stay charged after abandonment: {row:?}"
            );
            assert_eq!(row.owner, ResourceState::AwaitingDeposit, "{row:?}");
            let err = registry
                .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
                .err()
                .expect("second admission must be refused while obligation remains");
            assert!(err.contains("capacity"), "{err}");
            if shutdown_observation {
                match registry.shutdown(Duration::ZERO) {
                    ShutdownOutcome::Outstanding(rows) => {
                        assert_eq!(rows.len(), 1);
                        assert_eq!(rows[0].custody_id, id);
                        assert_eq!(rows[0].phase, CustodyPhase::Abandoned);
                    }
                    other => panic!("shutdown must not report Drained: {other:?}"),
                }
            }
            let lease = backend.new_residual_lease();
            let lease_id = lease.id();
            deposit.on_owned_drop(lease);
            assert_eq!(
                backend.disposed_abandoned(),
                vec![lease_id],
                "late deposit must use the recorded abandonment disposal contract"
            );
            let row = registry
                .resources()
                .into_iter()
                .find(|r| r.report.custody_id == id)
                .expect("entry remains as report");
            assert!(!row.charged);
            assert_eq!(row.owner, ResourceState::Disposed);
            assert_eq!(backend.undisarmed_drops(), 0);
            if shutdown_observation {
                assert!(matches!(
                    registry.shutdown(Duration::MAX),
                    ShutdownOutcome::Drained
                ));
            } else {
                let next = reserve(&registry, 2);
                next.cancel_no_spawn();
            }
        }

        // An unused deposit handle does not permanently charge a genuinely
        // empty post-fork reservation once the last possible deliverer is gone.
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let deposit = reservation.deposit_handle();
        reservation.mark_post_fork();
        drop(reservation);
        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        let row = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .expect("abandoned entry");
        assert!(row.charged);
        assert_eq!(row.owner, ResourceState::AwaitingDeposit);
        drop(deposit);
        let row = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .expect("report remains");
        assert!(!row.charged);
        assert_eq!(row.owner, ResourceState::Disposed);
        assert!(matches!(
            registry.shutdown(Duration::MAX),
            ShutdownOutcome::Drained
        ));
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn b2_acknowledgement_and_eviction_before_late_deposit_preserve_owner() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let deposit = reservation.deposit_handle();
        reservation.mark_post_fork();
        drop(reservation);
        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        registry.acknowledge(id);
        for dispatch in 2..=4u64 {
            let report_id = settle_inline_reclaimed(&registry, &backend, dispatch);
            registry.acknowledge(report_id);
        }
        let fifth = reserve(&registry, 5);
        let fifth_id = fifth.id();
        let row = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .expect("eviction must not remove the sole late-deposit destination");
        assert!(row.charged && row.report_evicted, "{row:?}");
        assert_eq!(row.owner, ResourceState::AwaitingDeposit);
        assert_eq!(
            registry
                .status_for_dispatch(DispatchId(1))
                .expect("dispatch association remains recoverable")
                .custody_id,
            id
        );
        assert!(registry.status(id).is_none(), "ordinary report is evicted");
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        deposit.on_owned_drop(lease);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(quarantine_lease_ids(&registry).is_empty());
        assert_eq!(terminal_retained_len(&registry), 0);
        assert!(registry
            .resources()
            .iter()
            .all(|r| r.report.custody_id != id));
        assert!(registry.status_for_dispatch(DispatchId(1)).is_none());
        fifth.cancel_no_spawn();
        assert_eq!(fifth_id, fifth_id);
        assert!(matches!(
            registry.shutdown(Duration::MAX),
            ShutdownOutcome::Drained
        ));
    }

    #[test]
    fn b3_rollback_racing_in_flight_deposit_cannot_remove_owner() {
        #[derive(Clone, Copy, Debug)]
        enum Rollback {
            Cancel,
            DropPreFork,
            DropPostFork,
        }

        for reclaimed in [true, false] {
            for rollback in [
                Rollback::Cancel,
                Rollback::DropPreFork,
                Rollback::DropPostFork,
            ] {
                let backend = FakeBackend::new();
                let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
                let reservation = reserve(&registry, 1);
                let id = reservation.id();
                let deposit = reservation.deposit_handle();
                let lease = if reclaimed {
                    backend.new_reclaimed_lease(None)
                } else {
                    backend.new_residual_lease()
                };
                let lease_id = lease.id();
                let gate = backend.gate_observe(lease_id);
                let worker = std::thread::spawn(move || deposit.on_owned_drop(lease));
                assert!(
                    gate.wait_entered(Duration::from_secs(2)),
                    "deposit did not pause before publication"
                );
                let row = &registry.resources()[0];
                assert!(
                    row.charged,
                    "in-flight deposit obligation must remain visible: {row:?}"
                );
                assert_eq!(row.owner, ResourceState::Depositing, "{row:?}");
                assert!(
                    registry
                        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
                        .is_err(),
                    "in-flight deposit must keep capacity charged"
                );
                assert!(matches!(
                    registry.shutdown(Duration::ZERO),
                    ShutdownOutcome::Outstanding(rows) if rows.len() == 1
                ));
                match rollback {
                    Rollback::Cancel => reservation.cancel_no_spawn(),
                    Rollback::DropPreFork => drop(reservation),
                    Rollback::DropPostFork => {
                        reservation.mark_post_fork();
                        drop(reservation);
                    }
                }
                assert!(
                    registry.status(id).is_some(),
                    "rollback removed an in-flight deposit entry ({rollback:?}, reclaimed={reclaimed})"
                );
                gate.release();
                worker.join().expect("deposit worker");
                if reclaimed {
                    let report = registry.status(id).expect("reclaimed report");
                    assert_eq!(report.phase, CustodyPhase::Reclaimed);
                    let row = registry
                        .resources()
                        .into_iter()
                        .find(|r| r.report.custody_id == id)
                        .expect("reclaimed row");
                    assert!(!row.charged);
                    assert_eq!(backend.released_reclaimed(), vec![lease_id]);
                    assert_eq!(backend.disposed_abandoned(), Vec::<u64>::new());
                    assert!(quarantine_lease_ids(&registry).is_empty());
                    assert_eq!(backend.undisarmed_drops(), 0);
                    assert!(matches!(
                        registry.shutdown(Duration::MAX),
                        ShutdownOutcome::Drained
                    ));
                } else {
                    let report = registry.status(id).expect("retained report");
                    assert_eq!(report.phase, CustodyPhase::Failed);
                    let row = registry
                        .resources()
                        .into_iter()
                        .find(|r| r.report.custody_id == id)
                        .expect("retained row");
                    assert!(row.charged);
                    assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
                    let abandoned = registry.abandon(id).expect("abandon report");
                    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
                    assert!(abandoned.resources_not_reclaimed);
                    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
                    assert_eq!(backend.undisarmed_drops(), 0);
                    assert!(quarantine_lease_ids(&registry).is_empty());
                    assert_eq!(terminal_retained_len(&registry), 0);
                    assert!(!registry.resources()[0].charged);
                    assert!(matches!(
                        registry.shutdown(Duration::MAX),
                        ShutdownOutcome::Drained
                    ));
                }
            }
        }
    }

    #[test]
    fn defensive_late_publication_missing_entry_never_panics_or_forgets_owner() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);

        // A terminal hook panic with a missing entry must resurrect a
        // charged, attributable entry with the original diagnostic instead
        // of panicking through a map index or dropping the LeaseOwner.
        let reservation = reserve(&registry, 1);
        let missing = reservation.id();
        let missing_shared = reservation.shared.clone();
        reservation.cancel_no_spawn();
        assert!(registry.status(missing).is_none());
        let lease = backend.new_reclaimed_lease(None);
        let lease_id = lease.id();
        backend.panic_release_reclaimed(lease_id, 1);
        registry.inner.finish_terminal(
            missing,
            &missing_shared,
            LeaseOwner::new(lease),
            TerminalOperation::ReleaseReclaimed,
        );
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        let rows = registry.resources();
        assert_eq!(rows.len(), 1, "{rows:?}");
        let row = &rows[0];
        assert_eq!(row.report.custody_id, missing);
        assert!(row.charged, "{row:?}");
        assert!(
            matches!(
                &row.owner,
                ResourceState::Retained {
                    operation: "release_reclaimed",
                    reason,
                    panicked: true,
                } if reason.contains("release_reclaimed panicked")
            ),
            "{row:?}"
        );
        let diagnostic = row.report.last_error.as_deref().unwrap_or("");
        assert!(diagnostic.contains("entry missing"), "{diagnostic}");
        assert!(
            diagnostic.contains("release_reclaimed panicked"),
            "{diagnostic}"
        );
        let retained = registry.inner.terminal_retained.lock().unwrap();
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].id, missing);
        assert_eq!(retained[0].operation, "release_reclaimed");
        assert!(retained[0].panic.contains("release_reclaimed panicked"));
        drop(retained);

        // A late deposit whose entry was already removed is resurrected as
        // a separately charged diagnostic entry rather than panicking or
        // forgetting the actual lease.
        let reservation = reserve(&registry, 2);
        let id = reservation.id();
        let deposit = reservation.deposit_handle();
        reservation.cancel_no_spawn();
        assert!(registry.status(id).is_none());
        let late = backend.new_residual_lease();
        let late_id = late.id();
        deposit.on_owned_drop(late);
        assert_eq!(backend.disposed_abandoned(), Vec::<u64>::new());
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        let rows = registry.resources();
        assert_eq!(rows.len(), 2, "{rows:?}");
        let late_row = rows
            .iter()
            .find(|r| r.report.custody_id == id)
            .expect("late deposit entry");
        assert!(late_row.charged, "{late_row:?}");
        let diagnostic = late_row.report.last_error.as_deref().unwrap_or("");
        assert!(diagnostic.contains("entry missing"), "{diagnostic}");
        assert!(diagnostic.contains("retained"), "{diagnostic}");
        let retained = registry.inner.terminal_retained.lock().unwrap();
        assert_eq!(retained.len(), 2);
        let late_retention = retained
            .iter()
            .find(|r| r.id == id)
            .expect("late retention");
        assert_eq!(late_retention.operation, "late_deposit_unclaimed");
        assert_eq!(late_retention.lease.get().id(), late_id);
        assert!(late_retention.panic.contains("entry missing"));
        drop(retained);
        assert!(matches!(
            registry.shutdown(Duration::ZERO),
            ShutdownOutcome::Outstanding(ref rows)
                if rows.len() == 2
                    && rows.iter().any(|r| r.custody_id == missing)
                    && rows.iter().any(|r| r.custody_id == id)
        ));
    }

    #[test]
    fn b4_repeated_late_deposits_after_empty_rollback_are_visible_and_fail_closed() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let mut late_owners = Vec::new();
        for dispatch in 1..=5u64 {
            let reservation = match registry.reserve(
                DispatchId(dispatch),
                ExecutionId(dispatch),
                ExecControl::new(),
            ) {
                Ok(reservation) => reservation,
                Err(error) => {
                    assert!(error.contains("capacity"), "{error}");
                    break;
                }
            };
            let id = reservation.id();
            let deposit = reservation.deposit_handle();
            reservation.cancel_no_spawn();
            let lease = backend.new_residual_lease();
            let lease_id = lease.id();
            deposit.on_owned_drop(lease);
            late_owners.push((id, lease_id));
        }
        assert_eq!(
            late_owners.len(),
            1,
            "capacity-one registry admitted {} repeated late deposits; resources={:?}, terminal_retained={}",
            late_owners.len(),
            registry.resources(),
            terminal_retained_len(&registry)
        );
        let (id, lease_id) = late_owners[0];
        let rows = registry.resources();
        assert_eq!(
            rows.len(),
            1,
            "late owner must have a visible charged entry: {rows:?}"
        );
        let row = &rows[0];
        assert_eq!(row.report.custody_id, id);
        assert_eq!(row.report.dispatch_id, DispatchId(1));
        assert_eq!(row.report.execution_id, ExecutionId(1));
        assert!(row.charged, "{row:?}");
        assert!(
            matches!(row.owner, ResourceState::Retained { .. }),
            "{row:?}"
        );
        let diagnostic = row.report.last_error.as_deref().unwrap_or("");
        assert!(diagnostic.contains("entry missing"), "{diagnostic}");
        assert!(diagnostic.contains("retained"), "{diagnostic}");
        assert!(
            registry.status(id).is_some(),
            "diagnostic report must remain visible"
        );
        assert!(matches!(
            registry.shutdown(Duration::ZERO),
            ShutdownOutcome::Outstanding(ref rows)
                if rows.len() == 1
                    && rows[0].custody_id == id
                    && rows[0].last_error.as_deref().is_some_and(|e| e.contains("entry missing"))
        ));
        assert_eq!(terminal_retained_len(&registry), 1);
        {
            let retained = registry.inner.terminal_retained.lock().unwrap();
            assert_eq!(retained[0].id, id);
            assert_eq!(retained[0].operation, "late_deposit_unclaimed");
            assert_eq!(retained[0].lease.get().id(), lease_id);
            assert!(retained[0].panic.contains("entry missing"));
        }
        assert!(quarantine_lease_ids(&registry).is_empty());
        assert_eq!(backend.observe_calls(), 0);
        assert_eq!(backend.release_reclaimed_calls(), 0);
        assert_eq!(backend.dispose_calls(), 0);
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
    }

    #[test]
    fn b5_duplicate_residual_deposit_preserves_quarantine() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let first = reservation.deposit_handle();
        let duplicate = first.clone();
        let lease_a = backend.new_residual_lease();
        let lease_a_id = lease_a.id();
        first.on_owned_drop(lease_a);
        let failed = registry.status(id).expect("quarantined report");
        assert_eq!(failed.phase, CustodyPhase::Failed, "{failed:?}");
        assert_eq!(quarantine_lease_ids(&registry), vec![lease_a_id]);
        let first_row = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .expect("quarantined row");
        assert!(first_row.charged);
        assert_eq!(first_row.owner, ResourceState::Quarantined);

        let lease_b = backend.new_residual_lease();
        let lease_b_id = lease_b.id();
        duplicate.on_owned_drop(lease_b);
        let rows = registry.resources();
        assert_eq!(
            rows.len(),
            2,
            "duplicate ownership must be separately charged and visible: {rows:?}"
        );
        let original = rows
            .iter()
            .find(|r| r.report.custody_id == id)
            .expect("original row");
        assert!(original.charged, "{original:?}");
        assert_eq!(original.owner, ResourceState::Quarantined);
        assert_eq!(quarantine_lease_ids(&registry), vec![lease_a_id]);
        let rejected = rows
            .iter()
            .find(|r| r.report.custody_id != id)
            .expect("rejected duplicate row");
        assert!(rejected.charged, "{rejected:?}");
        assert_eq!(rejected.report.dispatch_id, DispatchId(1));
        assert_eq!(rejected.report.execution_id, ExecutionId(1));
        assert_eq!(rejected.report.phase, CustodyPhase::Failed);
        assert!(
            matches!(
                &rejected.owner,
                ResourceState::Retained { operation: "duplicate_deposit", reason, .. }
                    if reason.contains(&format!("{id:?}"))
            ),
            "{rejected:?}"
        );
        let diagnostic = rejected.report.last_error.as_deref().unwrap_or("");
        assert!(diagnostic.contains("unexpected"), "{diagnostic}");
        assert!(diagnostic.contains("retained"), "{diagnostic}");
        assert_eq!(terminal_retained_len(&registry), 1);
        {
            let retained = registry.inner.terminal_retained.lock().unwrap();
            assert_eq!(retained[0].id, rejected.report.custody_id);
            assert_eq!(retained[0].operation, "duplicate_deposit");
            assert_eq!(retained[0].lease.get().id(), lease_b_id);
            assert!(retained[0].panic.contains(&format!("{id:?}")));
        }
        assert_eq!(backend.observe_calls(), 1, "duplicate must not be observed");
        assert_eq!(backend.release_reclaimed_calls(), 0);
        assert_eq!(backend.dispose_calls(), 0);
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(registry
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .is_err());
        assert!(matches!(
            registry.shutdown(Duration::ZERO),
            ShutdownOutcome::Outstanding(ref rows) if rows.len() == 2
        ));

        let abandoned = registry.abandon(id).expect("recorded abandonment");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert_eq!(backend.disposed_abandoned(), vec![lease_a_id]);
        assert_eq!(backend.dispose_calls(), 1);
        assert_eq!(backend.drops(), 1);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert_eq!(quarantine_lease_ids(&registry), Vec::<u64>::new());
        assert_eq!(terminal_retained_len(&registry), 1);
        let rows = registry.resources();
        assert!(
            !rows
                .iter()
                .find(|r| r.report.custody_id == id)
                .expect("abandoned original")
                .charged
        );
        let retained_row = rows
            .iter()
            .find(|r| r.report.custody_id == rejected.report.custody_id)
            .expect("retained duplicate still visible");
        assert!(retained_row.charged, "{retained_row:?}");
        assert!(matches!(
            registry.shutdown(Duration::MAX),
            ShutdownOutcome::Outstanding(ref rows)
                if rows.len() == 1
                    && rows[0].custody_id == rejected.report.custody_id
        ));
    }

    #[test]
    fn b5_duplicate_successful_deposit_preserves_retained_owner() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let lease_a = backend.new_reclaimed_lease(None);
        let lease_a_id = lease_a.id();
        backend.panic_release_reclaimed(lease_a_id, usize::MAX);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let first = reservation.deposit_handle();
        let duplicate = first.clone();
        first.on_owned_drop(lease_a);
        let original = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .expect("retained original owner");
        assert!(original.charged);
        assert!(
            matches!(
                &original.owner,
                ResourceState::Retained {
                    operation: "release_reclaimed",
                    reason,
                    panicked: true,
                } if reason.contains("release_reclaimed panicked")
            ),
            "{original:?}"
        );
        assert_eq!(backend.release_reclaimed_calls(), 1);
        assert_eq!(terminal_retained_len(&registry), 1);
        drop(reservation);

        let lease_b = backend.new_reclaimed_lease(None);
        let lease_b_id = lease_b.id();
        duplicate.on_owned_drop(lease_b);
        let rows = registry.resources();
        assert_eq!(
            rows.len(),
            2,
            "duplicate successful deposit must not release the retained charge: {rows:?}"
        );
        let original = rows
            .iter()
            .find(|r| r.report.custody_id == id)
            .expect("original retained row");
        assert!(original.charged, "{original:?}");
        assert_eq!(original.report.phase, CustodyPhase::Reclaimed);
        assert!(matches!(
            &original.owner,
            ResourceState::Retained {
                operation: "release_reclaimed",
                reason,
                panicked: true,
            } if reason.contains("release_reclaimed panicked")
        ));
        let rejected = rows
            .iter()
            .find(|r| r.report.custody_id != id)
            .expect("rejected duplicate row");
        assert!(rejected.charged, "{rejected:?}");
        assert_eq!(rejected.report.phase, CustodyPhase::Failed);
        assert!(
            matches!(
                &rejected.owner,
                ResourceState::Retained { operation: "duplicate_deposit", reason, .. }
                    if reason.contains(&format!("{id:?}"))
            ),
            "{rejected:?}"
        );
        assert_eq!(
            backend.release_reclaimed_calls(),
            1,
            "duplicate must not run a terminal release hook"
        );
        assert_eq!(backend.observe_calls(), 1);
        assert!(backend.released_reclaimed().is_empty());
        assert_eq!(backend.dispose_calls(), 0);
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert_eq!(terminal_retained_len(&registry), 2);
        {
            let retained = registry.inner.terminal_retained.lock().unwrap();
            let original_retention = retained
                .iter()
                .find(|r| r.id == id)
                .expect("original retention preserved");
            assert_eq!(original_retention.lease.get().id(), lease_a_id);
            assert!(original_retention
                .panic
                .contains("release_reclaimed panicked"));
            let rejected_retention = retained
                .iter()
                .find(|r| r.id == rejected.report.custody_id)
                .expect("rejected retention visible");
            assert_eq!(rejected_retention.operation, "duplicate_deposit");
            assert_eq!(rejected_retention.lease.get().id(), lease_b_id);
        }
        assert!(registry
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .is_err());
        assert!(matches!(
            registry.shutdown(Duration::ZERO),
            ShutdownOutcome::Outstanding(ref rows)
                if rows.len() == 2
                    && rows.iter().any(|r| r.custody_id == id)
                    && rows.iter().any(|r| r.custody_id == rejected.report.custody_id)
        ));
    }

    #[test]
    fn b5_concurrent_duplicate_deposit_preserves_in_flight_owner() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let first = reservation.deposit_handle();
        let duplicate = first.clone();
        let lease_a = backend.new_residual_lease();
        let lease_a_id = lease_a.id();
        let gate = backend.gate_observe(lease_a_id);
        let worker = std::thread::spawn(move || first.on_owned_drop(lease_a));
        assert!(gate.wait_entered(Duration::from_secs(2)));
        let in_flight = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .expect("in-flight row");
        assert!(in_flight.charged);
        assert_eq!(in_flight.owner, ResourceState::Depositing);

        let lease_b = backend.new_reclaimed_lease(None);
        let lease_b_id = lease_b.id();
        duplicate.on_owned_drop(lease_b);
        let rows = registry.resources();
        assert_eq!(
            rows.len(),
            2,
            "duplicate claim must not reset or hide the in-flight owner: {rows:?}"
        );
        let original = rows
            .iter()
            .find(|r| r.report.custody_id == id)
            .expect("in-flight original");
        assert!(original.charged, "{original:?}");
        assert_eq!(original.owner, ResourceState::Depositing);
        let rejected = rows
            .iter()
            .find(|r| r.report.custody_id != id)
            .expect("rejected duplicate row");
        assert!(rejected.charged, "{rejected:?}");
        assert_eq!(rejected.report.phase, CustodyPhase::Failed);
        assert!(
            matches!(
                &rejected.owner,
                ResourceState::Retained { operation: "duplicate_deposit", reason, .. }
                    if reason.contains(&format!("{id:?}"))
            ),
            "{rejected:?}"
        );
        assert_eq!(backend.observe_calls(), 1);
        assert_eq!(backend.release_reclaimed_calls(), 0);
        assert!(backend.released_reclaimed().is_empty());
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(quarantine_lease_ids(&registry).is_empty());
        assert_eq!(terminal_retained_len(&registry), 1);
        {
            let retained = registry.inner.terminal_retained.lock().unwrap();
            assert_eq!(retained[0].id, rejected.report.custody_id);
            assert_eq!(retained[0].operation, "duplicate_deposit");
            assert_eq!(retained[0].lease.get().id(), lease_b_id);
        }
        assert!(registry
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .is_err());
        assert!(matches!(
            registry.shutdown(Duration::ZERO),
            ShutdownOutcome::Outstanding(ref rows) if rows.len() == 2
        ));

        gate.release();
        worker.join().expect("in-flight deposit worker");
        let rows = registry.resources();
        let original = rows
            .iter()
            .find(|r| r.report.custody_id == id)
            .expect("original after publication");
        assert!(original.charged, "{original:?}");
        assert_eq!(original.owner, ResourceState::Quarantined);
        assert_eq!(quarantine_lease_ids(&registry), vec![lease_a_id]);
        let rejected = rows
            .iter()
            .find(|r| r.report.custody_id != id)
            .expect("rejected duplicate after publication");
        assert!(rejected.charged, "{rejected:?}");
        assert_eq!(terminal_retained_len(&registry), 1);
        assert_eq!(
            backend.observe_calls(),
            1,
            "only the authorized lease is observed"
        );
        assert_eq!(backend.release_reclaimed_calls(), 0);
        assert_eq!(backend.drops(), 0);

        let abandoned = registry.abandon(id).expect("abandon original");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert_eq!(backend.disposed_abandoned(), vec![lease_a_id]);
        assert_eq!(backend.dispose_calls(), 1);
        assert_eq!(backend.drops(), 1);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert_eq!(quarantine_lease_ids(&registry), Vec::<u64>::new());
        assert_eq!(terminal_retained_len(&registry), 1);
        assert!(matches!(
            registry.shutdown(Duration::MAX),
            ShutdownOutcome::Outstanding(ref rows)
                if rows.len() == 1
                    && rows[0].custody_id == rejected.report.custody_id
        ));
    }

    #[test]
    fn b5_repeated_missing_entry_deposit_gets_separate_charged_retention() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let first = reservation.deposit_handle();
        let duplicate = first.clone();
        reservation.cancel_no_spawn();
        let lease_a = backend.new_residual_lease();
        let lease_a_id = lease_a.id();
        first.on_owned_drop(lease_a);
        let restored = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .expect("missing entry resurrected");
        assert!(restored.charged, "{restored:?}");
        assert!(
            matches!(
                &restored.owner,
                ResourceState::Retained {
                    operation: "late_deposit_unclaimed",
                    ..
                }
            ),
            "{restored:?}"
        );

        let lease_b = backend.new_residual_lease();
        let lease_b_id = lease_b.id();
        duplicate.on_owned_drop(lease_b);
        let rows = registry.resources();
        assert_eq!(rows.len(), 2, "{rows:?}");
        let restored = rows
            .iter()
            .find(|r| r.report.custody_id == id)
            .expect("restored original");
        assert!(restored.charged, "{restored:?}");
        assert!(
            matches!(
                &restored.owner,
                ResourceState::Retained {
                    operation: "late_deposit_unclaimed",
                    ..
                }
            ),
            "{restored:?}"
        );
        let rejected = rows
            .iter()
            .find(|r| r.report.custody_id != id)
            .expect("rejected repeated deposit");
        assert!(rejected.charged, "{rejected:?}");
        assert!(
            matches!(
                &rejected.owner,
                ResourceState::Retained { operation: "duplicate_deposit", reason, .. }
                    if reason.contains(&format!("{id:?}"))
            ),
            "{rejected:?}"
        );
        assert_eq!(backend.observe_calls(), 0);
        assert_eq!(backend.release_reclaimed_calls(), 0);
        assert_eq!(backend.dispose_calls(), 0);
        assert_eq!(backend.drops(), 0);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert!(quarantine_lease_ids(&registry).is_empty());
        assert_eq!(terminal_retained_len(&registry), 2);
        {
            let retained = registry.inner.terminal_retained.lock().unwrap();
            let first_retention = retained
                .iter()
                .find(|r| r.id == id)
                .expect("restored retention");
            assert_eq!(first_retention.operation, "late_deposit_unclaimed");
            assert_eq!(first_retention.lease.get().id(), lease_a_id);
            let duplicate_retention = retained
                .iter()
                .find(|r| r.id == rejected.report.custody_id)
                .expect("duplicate retention");
            assert_eq!(duplicate_retention.operation, "duplicate_deposit");
            assert_eq!(duplicate_retention.lease.get().id(), lease_b_id);
        }
        assert!(registry
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .is_err());
        assert!(matches!(
            registry.shutdown(Duration::ZERO),
            ShutdownOutcome::Outstanding(ref rows) if rows.len() == 2
        ));
    }

    #[test]
    fn b5_duplicate_after_completed_transfer_is_charged_and_visible() {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let first = reservation.deposit_handle();
        let duplicate = first.clone();
        let lease_a = backend.new_reclaimed_lease(None);
        let lease_a_id = lease_a.id();
        first.on_owned_drop(lease_a);
        let completed = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .expect("completed original");
        assert!(!completed.charged, "{completed:?}");
        assert_eq!(completed.owner, ResourceState::Disposed);
        assert_eq!(backend.released_reclaimed(), vec![lease_a_id]);
        drop(reservation);

        let lease_b = backend.new_reclaimed_lease(None);
        let lease_b_id = lease_b.id();
        duplicate.on_owned_drop(lease_b);
        let rows = registry.resources();
        assert_eq!(rows.len(), 2, "{rows:?}");
        let original = rows
            .iter()
            .find(|r| r.report.custody_id == id)
            .expect("original completed row");
        assert!(!original.charged, "{original:?}");
        assert_eq!(original.owner, ResourceState::Disposed);
        let rejected = rows
            .iter()
            .find(|r| r.report.custody_id != id)
            .expect("rejected invalid deposit");
        assert!(rejected.charged, "{rejected:?}");
        assert_eq!(rejected.report.phase, CustodyPhase::Failed);
        assert!(
            matches!(
                &rejected.owner,
                ResourceState::Retained { operation: "duplicate_deposit", reason, .. }
                    if reason.contains(&format!("{id:?}"))
            ),
            "{rejected:?}"
        );
        assert_eq!(backend.observe_calls(), 1);
        assert_eq!(backend.release_reclaimed_calls(), 1);
        assert_eq!(backend.dispose_calls(), 0);
        assert_eq!(backend.drops(), 1);
        assert_eq!(backend.undisarmed_drops(), 0);
        assert_eq!(terminal_retained_len(&registry), 1);
        {
            let retained = registry.inner.terminal_retained.lock().unwrap();
            assert_eq!(retained[0].id, rejected.report.custody_id);
            assert_eq!(retained[0].operation, "duplicate_deposit");
            assert_eq!(retained[0].lease.get().id(), lease_b_id);
        }
        assert!(registry
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .is_err());
        assert!(matches!(
            registry.shutdown(Duration::ZERO),
            ShutdownOutcome::Outstanding(ref rows)
                if rows.len() == 1
                    && rows[0].custody_id == rejected.report.custody_id
        ));
    }
}
