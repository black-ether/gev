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

#![allow(dead_code)] // removed when the registry extraction wires this module

use std::time::Duration;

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
