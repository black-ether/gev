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
//!   holding it; a backend attempt borrows it and never copies it.
//! - [`CustodyBackend::attempt`] runs one bounded reclamation attempt
//!   outside all registry locks and returns a [`BackendAttempt`]. A
//!   panic is caught by the core and quarantines the same lease.
//! - [`CustodyBackend::observe`] reports already-established facts
//!   without initiating cleanup, blocking or panicking; the core uses it
//!   on settlement and unwind paths.
//! - [`CustodyBackend::disarm_drop`] disarms any destructive destructor
//!   behavior before the lease moves into registry custody (transfer,
//!   quarantine). It retains all residual ownership.
//! - [`CustodyBackend::release_reclaimed`] is the explicit safe release
//!   after confirmed reclamation.
//! - [`CustodyBackend::release_ownership_lost`] releases a lease whose
//!   owned identity was lost without targeting that identity again.
//! - [`CustodyBackend::dispose_abandoned`] is the separate disposal path
//!   used only after the core records the terminal `Abandoned` phase.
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

/// Default registry capacity (concurrent unresolved entries).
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
    /// Ownership remains unresolved and may be retried by the single
    /// reclaimer after the configured retry interval.
    Unresolved,
    /// Ownership of the owned identity was lost. No later attempt may
    /// target that identity; a lease may still retain independent
    /// residual ownership (see [`BackendAttempt::residual_ownership`]).
    OwnershipLost,
    /// Residual ownership exists that cannot safely be retried or
    /// released and must be retained in registry quarantine until an
    /// explicit recorded abandonment.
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
pub(crate) trait CustodyBackend: Send + Sync + 'static {
    /// The actual residual resource ownership for one dispatch. It may
    /// hold several independently unresolved resources; the core never
    /// interprets its fields.
    type Lease: Send + 'static;

    /// Run one bounded reclamation attempt against the actual lease.
    /// No registry lock is held across this call. The core increments
    /// the attempt count and catches panics, retaining the same lease.
    fn attempt(&self, lease: &mut Self::Lease, budget: Duration) -> BackendAttempt;

    /// Observe already-established facts without initiating cleanup.
    /// Must not panic, block, wait or perform I/O.
    fn observe(&self, lease: &Self::Lease) -> BackendObservation;

    /// Disarm any destructive destructor behavior before the lease is
    /// moved into registry custody (transfer, reclaimer or quarantine).
    /// The lease keeps all residual ownership; no cleanup is run.
    fn disarm_drop(&self, lease: &mut Self::Lease);

    /// Explicit safe release after confirmed reclamation. Consumes the
    /// lease; must not run cleanup, waits, I/O or cancellation.
    fn release_reclaimed(&self, lease: Self::Lease);

    /// Explicit release after ownership was lost. Consumes the lease
    /// without targeting the lost identity or initiating cleanup.
    fn release_ownership_lost(&self, lease: Self::Lease);

    /// Separate disposal after a recorded `Abandoned` transition.
    /// Consumes the lease; must not run a hidden cleanup attempt or
    /// untracked reclamation thread.
    fn dispose_abandoned(&self, lease: Self::Lease);
}

#[derive(Clone)]
struct EntryShared {
    state: Arc<Mutex<EntryState>>,
}

struct EntryState {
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

enum ReclaimMsg<B: CustodyBackend> {
    Lease {
        id: CustodyId,
        lease: B::Lease,
        shared: EntryShared,
    },
    Abandon {
        id: CustodyId,
    },
}

struct RegistryInner<B: CustodyBackend> {
    backend: B,
    capacity: usize,
    next_id: AtomicU64,
    closed: AtomicBool,
    map: Mutex<RegistryMap>,
    reclaimer_tx: Mutex<Option<mpsc::Sender<ReclaimMsg<B>>>>,
    reclaimer_join: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Leases whose owner cannot safely resume or retry (reclaimer
    /// panic, deposit unwind, transfer failure, or a backend-reported
    /// quarantined residual). Values are inert on Drop; abandonment
    /// removes and disposes of them after recording the terminal
    /// transition, and live entries are never silently lost.
    quarantine: Mutex<HashMap<CustodyId, B::Lease>>,
}

impl<B: CustodyBackend> RegistryInner<B> {
    /// Lock order: registry map -> entry state -> quarantine. No path
    /// holds the quarantine lock while acquiring an entry lock.
    fn quarantine_lease(&self, id: CustodyId, mut lease: B::Lease) {
        self.backend.disarm_drop(&mut lease);
        self.quarantine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, lease);
    }

    fn take_quarantine(&self, id: CustodyId) -> Option<B::Lease> {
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

    /// Dispose of a lease removed after its entry already recorded a
    /// barrier-releasing terminal transition through another path.
    /// Never runs cleanup; caller must hold no registry lock.
    fn dispose_after_terminal(&self, lease: B::Lease, phase: CustodyPhase) {
        debug_assert!(phase.releases_barrier());
        match phase {
            CustodyPhase::Reclaimed => self.backend.release_reclaimed(lease),
            _ => self.backend.dispose_abandoned(lease),
        }
    }

    /// Insert the actual lease into quarantine, then publish the terminal
    /// transition under the entry lock. If the entry already released its
    /// barrier, the stale lease is removed and disposed after all locks
    /// are dropped. Lock order is entry state -> quarantine.
    fn quarantine_with_transition(
        &self,
        id: CustodyId,
        shared: &EntryShared,
        lease: B::Lease,
        apply: impl FnOnce(&mut EntryState),
    ) {
        self.quarantine_lease(id, lease);
        let (lease_to_dispose, released_phase) = {
            let mut s = shared.lock();
            if s.phase.releases_barrier() {
                (self.take_quarantine(id), Some(s.phase))
            } else {
                apply(&mut s);
                (None, None)
            }
        };
        if let Some(lease) = lease_to_dispose {
            self.dispose_after_terminal(lease, released_phase.unwrap());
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

    /// Construct a registry with an explicit backend and capacity.
    pub fn with_backend_capacity(backend: B, capacity: usize) -> CustodyRegistry<B> {
        CustodyRegistry {
            inner: Arc::new(RegistryInner {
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
                quarantine: Mutex::new(HashMap::new()),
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
            return Ok(());
        }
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
            .spawn(move || reclaimer_main(rx, core));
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
        // Evict only released, explicitly holder-acknowledged terminal
        // reports so outstanding status and Session observation remain
        // correct. Unacknowledged reports stay bounded by pre-resource
        // admission refusal at 2 * capacity.
        loop {
            if map.entries.len() < self.inner.capacity.saturating_mul(2) {
                break;
            }
            let victim = map
                .entries
                .iter()
                .filter_map(|(id, s)| {
                    let st = s.lock();
                    if st.phase.releases_barrier() && st.holder_observed {
                        Some((*id, st.started))
                    } else {
                        None
                    }
                })
                .min_by_key(|(_, started)| *started)
                .map(|(id, _)| id);
            let Some(id) = victim else { break };
            map.remove(id);
        }
        if map.entries.len() >= self.inner.capacity.saturating_mul(2) {
            return Err(
                "custody registry report capacity exhausted; execution refused before spawn"
                    .to_string(),
            );
        }
        let active = map
            .entries
            .values()
            .filter(|s| !s.phase().releases_barrier())
            .count();
        if active >= self.inner.capacity {
            return Err(format!(
                "custody registry capacity exhausted ({active} unresolved entries); \
                 execution refused before spawn"
            ));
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

    /// Status of one entry, if the registry holds it.
    pub fn status(&self, id: CustodyId) -> Option<CustodyReport> {
        let shared = self.map_lock().entries.get(&id).cloned()?;
        Some(shared.report(id))
    }

    /// Status lookup by the globally unique dispatch identity.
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
    pub fn shutdown(&self, deadline: Duration) -> ShutdownOutcome {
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
        // A very large deadline (for example Duration::MAX) cannot be
        // added to an Instant: treat an unrepresentable deadline as no
        // effective finite deadline rather than panicking after admission
        // has already been closed.
        let until = Instant::now().checked_add(deadline);
        loop {
            let outstanding = self.outstanding();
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
            if until.is_some_and(|until| now >= until) {
                return ShutdownOutcome::Outstanding(outstanding);
            }
            let wait = match until {
                Some(until) => {
                    let remaining = until.saturating_duration_since(now);
                    Duration::from_millis(5).min(remaining)
                }
                None => Duration::from_millis(5),
            };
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
                .dispose_after_terminal(lease, CustodyPhase::Abandoned);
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

    /// Explicit terminal transition from the post-fork deposit guard
    /// when an unwind skipped explicit settlement.
    fn finish_unwound(&self, id: CustodyId, shared: &EntryShared, mut lease: B::Lease) {
        let observation = self.inner.backend.observe(&lease);
        match observation.state {
            BackendObservedState::Reclaimed => {
                self.inner.backend.disarm_drop(&mut lease);
                let historical_error = observation.historical_error;
                {
                    let mut s = shared.lock();
                    if !s.phase.releases_barrier() {
                        s.phase = CustodyPhase::Reclaimed;
                        s.leader_exit_known = true;
                        s.live_members = Some(0);
                        s.control = None;
                        if historical_error.is_some() {
                            s.last_error = historical_error;
                        }
                    }
                }
                self.inner.backend.release_reclaimed(lease);
            }
            BackendObservedState::OwnershipLost => {
                let leader_exit_known = observation.leader_exit_known;
                if observation.residual_ownership {
                    self.inner.quarantine_with_transition(id, shared, lease, |s| {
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
                        }
                    });
                } else {
                    self.inner.backend.disarm_drop(&mut lease);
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
                        }
                    }
                    self.inner.backend.release_ownership_lost(lease);
                }
            }
            BackendObservedState::Residual => {
                let leader_exit_known = observation.leader_exit_known;
                self.inner.quarantine_lease(id, lease);
                let (lease_to_dispose, released_phase) = {
                    let mut s = shared.lock();
                    if s.phase.releases_barrier() {
                        (self.inner.take_quarantine(id), Some(s.phase))
                    } else {
                        s.phase = CustodyPhase::Failed;
                        s.leader_exit_known = leader_exit_known;
                        s.control = None;
                        s.abandon_requested = false;
                        if s.last_error.is_none() {
                            s.last_error = Some(
                                "custody settlement interrupted by unwind; lease quarantined, not reclaimed"
                                    .to_string(),
                            );
                        }
                        (None, None)
                    }
                };
                if let Some(lease) = lease_to_dispose {
                    self.inner
                        .dispose_after_terminal(lease, released_phase.unwrap());
                }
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
        CustodyDeposit {
            registry: self.registry.clone(),
            id: self.id,
            shared: self.shared.clone(),
        }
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

    /// No resource was created: release the entry without any custody
    /// history.
    pub fn cancel_no_spawn(self) {
        self.settled.set(true);
        self.registry.map_lock().remove(self.id);
    }

    /// The lease was confirmed reclaimed: publish the terminal `Reclaimed`
    /// report. Producer-side completion never marks the report
    /// holder-observed; the holder must call `acknowledge` after
    /// consuming the evidence. A non-fatal historical cleanup error is
    /// preserved in `last_error` while the final resource status remains
    /// `Reclaimed`.
    fn mark_reclaimed(&self, historical_error: Option<String>) {
        self.settled.set(true);
        let mut s = self.shared.lock();
        s.phase = CustodyPhase::Reclaimed;
        s.leader_exit_known = true;
        s.live_members = Some(0);
        s.control = None;
        s.abandon_requested = false;
        if historical_error.is_some() {
            s.last_error = historical_error;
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
        mut lease: B::Lease,
        last_error: Option<String>,
        live_members: Option<usize>,
    ) -> Option<CustodyId> {
        let observation = self.registry.inner.backend.observe(&lease);
        match observation.state {
            BackendObservedState::Reclaimed => {
                self.registry.inner.backend.disarm_drop(&mut lease);
                self.mark_reclaimed(observation.historical_error);
                self.registry.inner.backend.release_reclaimed(lease);
                None
            }
            BackendObservedState::OwnershipLost => {
                self.registry.inner.backend.disarm_drop(&mut lease);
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
                        |s| {
                            if !s.phase.releases_barrier() {
                                s.phase = CustodyPhase::OwnershipLost;
                                s.leader_exit_known = leader_exit_known;
                                s.live_members = live_members;
                                if error.is_some() {
                                    s.last_error = error;
                                }
                                s.control = None;
                            }
                        },
                    );
                } else {
                    self.mark_ownership_lost(error, leader_exit_known, live_members);
                    self.registry.inner.backend.release_ownership_lost(lease);
                }
                Some(self.id)
            }
            BackendObservedState::Residual => {
                let leader_exit_known = observation.leader_exit_known;
                match self.transfer(lease, leader_exit_known, last_error, live_members) {
                    Ok(()) => Some(self.id),
                    Err(returned) => self.quarantine_failed(
                        returned,
                        "custody transfer to the registry reclaimer failed".to_string(),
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
        mut lease: B::Lease,
        leader_exit_known: bool,
        last_error: Option<String>,
        live_members: Option<usize>,
    ) -> Result<(), B::Lease> {
        self.registry.inner.backend.disarm_drop(&mut lease);
        let tx = self
            .registry
            .inner
            .reclaimer_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(tx) = tx else {
            return Err(lease);
        };
        {
            let mut s = self.shared.lock();
            if s.phase.releases_barrier() {
                return Err(lease);
            }
            s.phase = CustodyPhase::Cleaning;
            s.leader_exit_known = leader_exit_known;
            if let Some(members) = live_members {
                s.live_members = Some(members);
            }
            if let Some(error) = last_error {
                s.last_error = Some(error);
            }
        }
        if test_seams::FAIL_LEASE_TRANSFER.swap(false, Ordering::SeqCst) {
            return Err(lease);
        }
        match tx.send(ReclaimMsg::Lease {
            id: self.id,
            lease,
            shared: self.shared.clone(),
        }) {
            Ok(()) => {
                self.settled.set(true);
                Ok(())
            }
            Err(mpsc::SendError(msg)) => match msg {
                ReclaimMsg::Lease { lease, .. } => Err(lease),
                ReclaimMsg::Abandon { .. } => {
                    unreachable!("the message just sent was a lease")
                }
            },
        }
    }

    /// Quarantine a lease that could not be transferred and mark the
    /// entry as terminal failure. The lease is inert on Drop; no
    /// hidden cleanup attempt runs. Returns the custody token.
    fn quarantine_failed(
        &self,
        mut lease: B::Lease,
        error: String,
        leader_exit_known: bool,
        live_members: Option<usize>,
    ) -> Option<CustodyId> {
        self.settled.set(true);
        self.registry.inner.backend.disarm_drop(&mut lease);
        let released_phase = {
            let s = self.shared.lock();
            if s.phase.releases_barrier() {
                Some(s.phase)
            } else {
                None
            }
        };
        if let Some(phase) = released_phase {
            self.registry.inner.dispose_after_terminal(lease, phase);
            return Some(self.id);
        }
        self.registry.inner.quarantine_lease(self.id, lease);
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
            self.registry
                .inner
                .dispose_after_terminal(lease, released_phase.unwrap());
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
            self.registry.map_lock().remove(self.id);
            return;
        }
        // Post-fork: never remove an entry that may name a live child.
        // If the deposit guard has not already published a failure,
        // record one; the lease itself is retained by the deposit
        // quarantine path.
        let mut s = self.shared.lock();
        if !s.phase.is_terminal() && !s.phase.releases_barrier() {
            s.phase = CustodyPhase::Failed;
            s.control = None;
            if s.last_error.is_none() {
                s.last_error =
                    Some("custody settlement interrupted by unwind; lease retained".to_string());
            }
        }
    }
}

/// Inert-on-Drop deposit guard carried by a post-fork owned lease.
/// If the owner unwinds before explicit settlement, the lease is
/// preserved in registry quarantine and the entry becomes a queryable
/// failure instead of running a hidden second cleanup attempt.
pub(crate) struct CustodyDeposit<B: CustodyBackend> {
    registry: CustodyRegistry<B>,
    id: CustodyId,
    shared: EntryShared,
}

impl<B: CustodyBackend> CustodyDeposit<B> {
    pub(crate) fn on_owned_drop(&self, lease: B::Lease) {
        self.registry.finish_unwound(self.id, &self.shared, lease);
    }
}

struct PendingLease<B: CustodyBackend> {
    id: CustodyId,
    lease: B::Lease,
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
                // dispose of any inert lease only after the report is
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
                    core.dispose_after_terminal(lease, released_phase.unwrap());
                }
                continue 'run;
            }
            let orphan = core.take_quarantine(id);
            if let Some(orphan) = orphan {
                // Entry already gone (for example evicted after a recorded
                // release); dispose the stale lease explicitly without
                // cleanup. Abandonment is the only removal path for a
                // quarantine lease under a live entry.
                core.dispose_after_terminal(orphan, CustodyPhase::Abandoned);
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
                    core.backend.release_reclaimed(lease.lease);
                }
                ReclaimOutcome::OwnershipLost => {
                    core.backend.release_ownership_lost(lease.lease);
                }
                ReclaimOutcome::ResidualOwnershipLost => {
                    let PendingLease {
                        id,
                        lease: owned,
                        shared,
                        ..
                    } = lease;
                    core.quarantine_with_transition(id, &shared, owned, |s| {
                        if !s.phase.releases_barrier() {
                            s.phase = CustodyPhase::OwnershipLost;
                            s.control = None;
                        }
                    });
                }
                ReclaimOutcome::Retry => {
                    // Between attempts the entry is *unresolved*,
                    // not cleaning: publish that honestly (the
                    // attempt itself set Cleaning while it ran).
                    core.backend.disarm_drop(&mut lease.lease);
                    lease.shared.lock().phase = CustodyPhase::Unresolved;
                    lease.next_attempt = Instant::now() + RECLAIM_RETRY_DELAY;
                    pending.push(lease);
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
                    core.quarantine_with_transition(id, &shared, owned, |s| {
                        if !s.phase.releases_barrier() {
                            s.phase = CustodyPhase::Failed;
                            s.control = None;
                        }
                    });
                }
            }
            continue 'run;
        }
        // Exit only when no external registry handle remains and no
        // pending/quarantined or barrier-holding entry needs owning.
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
    // Exit invariant: pending/quarantine are empty and every remaining
    // entry released its barrier (or no external handle can observe
    // it). Nothing is silently dropped through a cleanup destructor;
    // these defensive drains happen without any pending ownership in
    // the normal exit path.
    for mut pending_lease in pending {
        core.backend.disarm_drop(&mut pending_lease.lease);
        drop(pending_lease);
    }
    for (_, mut lease) in core
        .quarantine
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain()
    {
        core.backend.disarm_drop(&mut lease);
        drop(lease);
    }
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
    let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if test_seams::PANIC_IN_RECLAIM_ATTEMPT.swap(false, Ordering::SeqCst) {
            panic!("reclamation attempt panicked (test seam)");
        }
        core.backend.attempt(&mut lease.lease, RECLAIM_ATTEMPT_BUDGET)
    }));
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
        Err(_) => {
            // A panicked cleanup attempt: the lease stays queryable as
            // terminally Failed (caller quarantines the lease and
            // publishes the phase) — never reclaimed by default, never
            // retried, and the barrier stays held.
            let mut s = lease.shared.lock();
            s.last_error = Some(
                "reclamation attempt panicked; custody retained, not reclaimed".to_string(),
            );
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
    let initial = core.backend.observe(&lease.lease);
    if initial.state == BackendObservedState::OwnershipLost {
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
        }
        core.backend.disarm_drop(&mut lease.lease);
        core.backend.dispose_abandoned(lease.lease);
        return;
    }
    let _ = reclaim_attempt(core, &mut lease);
    let observed = core.backend.observe(&lease.lease);
    let reaped = observed.state == BackendObservedState::Reclaimed;
    let ownership_lost = observed.state == BackendObservedState::OwnershipLost;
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
        }
    }
    core.backend.disarm_drop(&mut lease.lease);
    if reaped {
        core.backend.release_reclaimed(lease.lease);
    } else {
        core.backend.dispose_abandoned(lease.lease);
    }
}
