#![allow(dead_code)]
//! Native Windows resource ownership, process supervision and output reader.
//!
//! This module owns native Windows handle primitives, the durable
//! pre-creation custody boundary, suspended `CreateProcessW` containment in a
//! private kill-on-close Job Object carrying active-process and aggregate
//! job-commit limits, assignment/resume state separation,
//! cancellation/deadline supervision, and process/job termination proof.
//! Captured runs install the private [reader] before acquisition. The
//! supervisor borrows a bounded collector and sink only for this execution.
//! Shell transport, registered host execution and enablement remain separate.
//!
//! # Ownership types
//!
//! - [`OwnedHandle`] owns exactly one valid native handle from an acquisition
//!   API. Callers must use the constructor matching that API's failure
//!   sentinel (`NULL` or `INVALID_HANDLE_VALUE`). It is move-only, never
//!   copied, and closes exactly once through an explicit `close`. Its `Drop`
//!   does **not** close the handle: an unclaimed resource leaks rather than
//!   triggering hidden destructive cleanup during unwinding.
//! - [`SettlementHandle`] is deliberately distinct from an ordinary
//!   disposable handle. It wraps a handle whose owner requires confirmed
//!   settlement before release (a process or job handle). It has no ordinary
//!   close operation; only the backend terminal paths can close it after
//!   reclamation, ownership loss or a recorded abandonment.
//! - [`WindowsLease`] is the residual resource ownership carried by the
//!   accepted [`super::custody::CustodyBackend`] contract. It owns the private
//!   Job Object, settlement-required process handle, disposable thread handle,
//!   temporary child standard-handle parent copies and the assignment, resume
//!   and settlement state. Its destructor performs no cleanup.
//!
//! # Pre-creation ownership
//!
//! [`WindowsOwnershipRegistry`] keeps the caller-visible custody registry.
//! [`WindowsOwnershipRegistry::reserve_pre_creation`] reserves a dispatch
//! entry before any creation attempt, so lookup by [`DispatchId`] works even
//! if a later panic prevents returning a token.
//! [`PreCreationOwnership::arm_process_output_slot`] moves that reservation
//! into an [`ArmedProcessOutputSlot`] that owns a zeroed
//! `PROCESS_INFORMATION` output slot and an explicit [`AcquisitionState`]
//! boundary. Acquisition is performed through the single protected
//! [`ArmedProcessOutputSlot::acquire_process`] operation, which marks the
//! attempt before the API call and records confirmed success immediately with
//! no fallible operation between the API result and accountable lease
//! ownership. Failure output values are never interpreted as resources.
//!
//! Unwind behaviour follows the acquisition state:
//!
//! - **Not attempted**: the reservation rolls back as no-spawn and no handle
//!   ownership is fabricated.
//! - **Attempted, outcome unknown**: the dispatch entry is retained as a
//!   truthful terminal failure describing the unknown acquisition outcome;
//!   undefined output fields are ignored, never adopted or closed.
//! - **Confirmed failure**: explicit failure rolls the reservation back as
//!   no-spawn and ignores undefined outputs completely.
//! - **Confirmed success**: the actual process/thread handles are recorded in
//!   the lease immediately. An unwind before publication runs the unified
//!   bounded process cleanup while the child is still suspended and
//!   unassigned; confirmed settlement is released through the reservation and
//!   an unconfirmed lease is deposited into registry quarantine.
//! - **Published ownership**: [`PublishedProcess`] unwinds through its
//!   deposit guard into the same accountable quarantine path unless the
//!   surrounding supervisor catches the unwind for emergency cleanup.
//!
//! [`WindowsBackend::attempt`] runs the same bounded process/job termination
//! and reader settlement proof as the supervisor. The registered owner remains charged
//! through terminal disposal, including any retained native resources.
mod combined;
mod reader;
pub mod transport;

/// Doc-hidden native reservation-path verification counter. Present only in
/// `test-support` builds; production builds carry no counter.
#[cfg(feature = "test-support")]
static PROCESS_CREATION_ATTEMPTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

mod handle;
mod lease;
mod registry;
mod acquisition;
mod native;
mod resources;
mod spec;
mod supervision;

/// Test-only deterministic seams for ownership transitions, close counts and
/// rare native supervision failure paths. Inert in production builds.
#[cfg(test)]
pub(crate) mod test_seams;

/// Test-only accounting of Windows worker threads so serialized fixtures
/// cannot leak reclaimer or supervisor activity into the next fixture's
/// process-wide seams.
#[cfg(test)]
pub(crate) mod test_fixture_support;

use super::{collector::BoundedCollector, OutputLimits};
#[cfg(test)]
use combined::{supervise_running_leader, Capture};
use reader::ReaderLease;

#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_INVALID_HANDLE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
#[cfg(test)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE};
#[cfg(test)]
use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
#[cfg(test)]
use windows_sys::Win32::System::Threading::{
    CreateProcessW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION,
    STARTUPINFOW,
};

use super::custody::{BackendAttempt, BackendDisposition, CustodyDeposit, CustodyReservation};
#[cfg(test)]
use super::custody::{BackendObservedState, CustodyBackend};
use super::{ExecControl, OutputExcerpt};
#[cfg(test)]
use super::{
    CleanupStatus, CustodyId, CustodyReport, DispatchId, ExecOutcome, ExecResult, ExecutionId,
    ShutdownOutcome,
};

#[cfg(test)]
use acquisition::*;
use handle::*;
use lease::*;
use native::*;
use registry::*;
use spec::*;
use supervision::*;

/// Maximum supervision wait between cancellation, deadline and leader-state
/// observations (10 ms).
pub(crate) const SUPERVISOR_POLL_SLICE: Duration = Duration::from_millis(10);
/// Bounded process/job termination settlement budget (500 ms).
pub(crate) const TERMINATION_SETTLEMENT_BOUND: Duration = Duration::from_millis(500);

#[cfg(test)]
pub(crate) mod tests;
