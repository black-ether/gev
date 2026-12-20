#![allow(dead_code)]
//! Native Windows resource-ownership foundation (SE2b.1a).
//!
//! This module is the ownership layer for the later Windows supervision,
//! overlapped-reader and custody-integration slices. It intentionally does
//! not call `CreateProcessW`, create Job Objects, open named pipes or issue
//! overlapped I/O yet. Its only job is to make ownership of native handles
//! and pre-creation dispatch custody exact and non-destructive.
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
//!   settlement before release (a process or job handle in the later
//!   supervision slices). It has no ordinary close operation; only the
//!   backend terminal paths can close it after reclamation, ownership loss or
//!   a recorded abandonment.
//! - [`WindowsLease`] is the residual resource ownership carried by the
//!   accepted [`super::custody::CustodyBackend`] contract. It owns the
//!   settlement-required process handle and the ordinary disposable thread
//!   handle from a successful creation. Its destructor performs no cleanup.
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
//!   the lease immediately and any subsequent unwind deposits that actual
//!   lease into registry quarantine without closing handles or running hidden
//!   cleanup.
//! - **Published ownership**: [`PublishedProcess`] unwinds through its
//!   deposit guard into the same accountable quarantine path.
//!
//! The `WindowsBackend::attempt` implementation in this slice makes no
//! cleanup claim: it quarantines residual ownership with a truthful error.
//! Real Job Object/process cleanup proof belongs to SE2b.1b, the reader to
//! SE2b.1c, combined supervision to SE2b.1d and custody/resource stability to
//! SE2b.1e.

use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Threading::PROCESS_INFORMATION;

use super::custody::{
    BackendAttempt, BackendDisposition, BackendObservation, BackendObservedState, CustodyBackend,
    CustodyDeposit, CustodyRegistry, CustodyReservation,
};
use super::{CustodyId, CustodyReport, DispatchId, ExecControl, ExecutionId, ShutdownOutcome};

/// Which failure sentinel an acquisition API uses for its raw handle result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandleFailureSentinel {
    /// The API returns `NULL` on failure (for example `CreateEventW` and
    /// `CreateJobObjectW`).
    Null,
    /// The API returns `INVALID_HANDLE_VALUE` on failure (for example
    /// `CreateFileW` and `CreateNamedPipeW`).
    InvalidHandleValue,
}

/// Rejection of a raw handle value presented for ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandleAcquireError {
    /// The acquisition API's own failure sentinel was returned.
    FailureSentinel(HandleFailureSentinel),
    /// `NULL` was returned by an API whose documented failure sentinel is
    /// `INVALID_HANDLE_VALUE`.
    UnexpectedNull,
    /// `INVALID_HANDLE_VALUE` was returned by an API whose documented failure
    /// sentinel is `NULL`.
    UnexpectedInvalidHandleValue,
}

/// Error returned by `CloseHandle` for a handle this process owned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HandleCloseError {
    pub code: u32,
}

/// Test-only deterministic seams for ownership transitions and close counts.
#[cfg(test)]
pub(crate) mod test_seams {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};

    static PANIC_BEFORE_ACQUISITION: AtomicBool = AtomicBool::new(false);
    static PANIC_AFTER_ACQUISITION_SUCCESS: AtomicBool = AtomicBool::new(false);
    static PANIC_AFTER_PUBLICATION: AtomicBool = AtomicBool::new(false);

    thread_local! {
        static CLOSE_ATTEMPTS: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn arm_panic_before_acquisition() {
        PANIC_BEFORE_ACQUISITION.store(true, Ordering::SeqCst);
    }

    pub(crate) fn arm_panic_after_acquisition_success() {
        PANIC_AFTER_ACQUISITION_SUCCESS.store(true, Ordering::SeqCst);
    }

    pub(crate) fn arm_panic_after_publication() {
        PANIC_AFTER_PUBLICATION.store(true, Ordering::SeqCst);
    }

    /// Deterministic fault seam inside the protected acquisition operation
    /// after arming but before the acquisition attempt is marked. Unwinding
    /// here must roll back as no-spawn without fabricating ownership.
    pub(crate) fn maybe_panic_before_acquisition_attempt() {
        if PANIC_BEFORE_ACQUISITION.swap(false, Ordering::SeqCst) {
            panic!("ownership test seam: panic after arming before acquisition");
        }
    }

    /// Deterministic fault seam after confirmed acquisition success has been
    /// recorded in the lease, but before normal publication returns to the
    /// caller. Unwinding here must retain the actual handles.
    pub(crate) fn maybe_panic_after_acquisition_success() {
        if PANIC_AFTER_ACQUISITION_SUCCESS.swap(false, Ordering::SeqCst) {
            panic!(
                "ownership test seam: panic after confirmed acquisition success before publication"
            );
        }
    }

    /// Deterministic fault seam immediately after publication: simulates a
    /// panic while the published owner is live, exercising deposit/quarantine
    /// without destructive Drop cleanup.
    pub(crate) fn maybe_panic_after_publication() {
        if PANIC_AFTER_PUBLICATION.swap(false, Ordering::SeqCst) {
            panic!("ownership test seam: panic after publication");
        }
    }

    pub(crate) fn note_close_attempt() {
        CLOSE_ATTEMPTS.with(|count| count.set(count.get() + 1));
    }

    pub(crate) fn close_attempts() -> usize {
        CLOSE_ATTEMPTS.with(|count| count.get())
    }

    pub(crate) fn reset_close_attempts() {
        CLOSE_ATTEMPTS.with(|count| count.set(0));
    }
}

fn close_handle_once(raw: HANDLE) -> Result<(), HandleCloseError> {
    #[cfg(test)]
    test_seams::note_close_attempt();
    // SAFETY: `raw` came from a successful acquisition and is owned solely by
    // the caller; this function is called at most once for that raw value.
    let ok = unsafe { CloseHandle(raw) };
    if ok != 0 {
        Ok(())
    } else {
        // SAFETY: `GetLastError` has no preconditions and reads the calling
        // thread's last-error value.
        Err(HandleCloseError {
            code: unsafe { GetLastError() },
        })
    }
}

/// Exact ownership of one valid native handle for an ordinary safely
/// disposable resource.
///
/// Move-only by construction (`Clone`/`Copy` are not implemented). No `Drop`
/// implementation closes the handle: explicit `close`/`try_close_in_place`
/// performs the one allowed `CloseHandle` call, and dropping an undisposed
/// owner leaks rather than running hidden cleanup.
pub(crate) struct OwnedHandle {
    raw: Option<HANDLE>,
}

// SAFETY: `OwnedHandle` is a unique, move-only owner of a kernel handle
// value. Windows handles are process-wide and may be used/closed from any
// thread; the raw pointer is never dereferenced, and unique ownership means
// only one thread accesses the owner at a time.
unsafe impl Send for OwnedHandle {}

impl OwnedHandle {
    /// Adopt a raw handle returned by an API whose failure sentinel is `NULL`.
    pub(crate) fn from_null_on_failure(raw: HANDLE) -> Result<OwnedHandle, HandleAcquireError> {
        OwnedHandle::from_api_output(raw, HandleFailureSentinel::Null)
    }

    /// Adopt a raw handle returned by an API whose failure sentinel is
    /// `INVALID_HANDLE_VALUE`.
    pub(crate) fn from_invalid_value_on_failure(
        raw: HANDLE,
    ) -> Result<OwnedHandle, HandleAcquireError> {
        OwnedHandle::from_api_output(raw, HandleFailureSentinel::InvalidHandleValue)
    }

    fn from_api_output(
        raw: HANDLE,
        sentinel: HandleFailureSentinel,
    ) -> Result<OwnedHandle, HandleAcquireError> {
        if raw.is_null() {
            return Err(match sentinel {
                HandleFailureSentinel::Null => {
                    HandleAcquireError::FailureSentinel(HandleFailureSentinel::Null)
                }
                HandleFailureSentinel::InvalidHandleValue => {
                    HandleAcquireError::UnexpectedNull
                }
            });
        }
        if raw == INVALID_HANDLE_VALUE {
            return Err(match sentinel {
                HandleFailureSentinel::Null => {
                    HandleAcquireError::UnexpectedInvalidHandleValue
                }
                HandleFailureSentinel::InvalidHandleValue => {
                    HandleAcquireError::FailureSentinel(
                        HandleFailureSentinel::InvalidHandleValue,
                    )
                }
            });
        }
        Ok(OwnedHandle { raw: Some(raw) })
    }

    /// Infallible publication constructor used only after an acquisition API
    /// has already reported success. No validation, allocation, callback or
    /// test hook runs between success and ownership publication.
    fn from_successful_output(raw: HANDLE) -> OwnedHandle {
        OwnedHandle { raw: Some(raw) }
    }

    /// Explicit ownership transfer into a settlement-required resource.
    /// Consumes the ordinary owner; no copy of ownership remains.
    fn into_settlement(self) -> SettlementHandle {
        SettlementHandle { handle: self }
    }

    fn raw(&self) -> Option<HANDLE> {
        self.raw
    }

    /// Attempt the exactly-once close. Returns `Ok(true)` when this call
    /// closed the handle and `Ok(false)` when it was already released; a
    /// second call never invokes `CloseHandle` again.
    fn try_close_in_place(&mut self) -> Result<bool, HandleCloseError> {
        let Some(raw) = self.raw.take() else {
            return Ok(false);
        };
        close_handle_once(raw)?;
        Ok(true)
    }

    /// Consume the owner and close it exactly once.
    pub(crate) fn close(mut self) -> Result<(), HandleCloseError> {
        let _ = self.try_close_in_place()?;
        Ok(())
    }
}

/// A handle whose resource requires confirmed settlement before release.
///
/// This deliberately exposes no ordinary disposable close operation. Only the
/// backend terminal methods (after confirmed reclamation, recorded ownership
/// loss, or recorded abandonment) may consume its handle.
pub(crate) struct SettlementHandle {
    handle: OwnedHandle,
}

impl SettlementHandle {
    fn from_successful_output(raw: HANDLE) -> SettlementHandle {
        OwnedHandle::from_successful_output(raw).into_settlement()
    }

    #[cfg(test)]
    fn from_owned_handle(handle: OwnedHandle) -> SettlementHandle {
        handle.into_settlement()
    }

    fn raw(&self) -> Option<HANDLE> {
        self.handle.raw()
    }

    fn close_after_terminal_transition(&mut self) -> Result<bool, HandleCloseError> {
        self.handle.try_close_in_place()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TerminalTransition {
    Reclaimed,
    OwnershipLost,
    Abandoned,
}

/// Residual Windows resource ownership carried by the custody backend.
///
/// The lease owns a settlement-required process handle and an ordinary
/// disposable thread handle from one successful creation. Its destructor is
/// inert: dropping an unresolved lease never closes handles. Explicit
/// terminal backend methods close them only after the recorded transition.
pub(crate) struct WindowsLease {
    process: Option<SettlementHandle>,
    thread: Option<OwnedHandle>,
}

impl WindowsLease {
    fn empty() -> WindowsLease {
        WindowsLease {
            process: None,
            thread: None,
        }
    }

    /// Infallible ownership publication after successful creation. Raw values
    /// are consumed from the API output slot; no validation or fallible work
    /// occurs here because the API success already established validity.
    fn publish_successful_creation(&mut self, process: HANDLE, thread: HANDLE) {
        self.process = Some(SettlementHandle::from_successful_output(process));
        self.thread = Some(OwnedHandle::from_successful_output(thread));
    }

    fn has_residual_ownership(&self) -> bool {
        self.process.is_some() || self.thread.is_some()
    }

    fn process_raw(&self) -> Option<HANDLE> {
        self.process.as_ref().and_then(SettlementHandle::raw)
    }

    fn thread_raw(&self) -> Option<HANDLE> {
        self.thread.as_ref().and_then(OwnedHandle::raw)
    }

    fn close_terminal(&mut self, transition: TerminalTransition) {
        // The transition is explicit here and only reached from a terminal
        // backend hook; ordinary disposable close paths never touch the
        // settlement-required process handle.
        let _ = transition;
        if let Some(mut process) = self.process.take() {
            let _ = process.close_after_terminal_transition();
        }
        if let Some(mut thread) = self.thread.take() {
            let _ = thread.try_close_in_place();
        }
    }

    /// Confirm an already-empty lease (no residual handles).
    fn observe(&self) -> BackendObservation {
        if self.has_residual_ownership() {
            BackendObservation {
                state: BackendObservedState::Residual,
                leader_exit_known: false,
                live_members: None,
                last_error: None,
                historical_error: None,
                residual_ownership: true,
            }
        } else {
            BackendObservation {
                state: BackendObservedState::Reclaimed,
                leader_exit_known: false,
                live_members: Some(0),
                last_error: None,
                historical_error: None,
                residual_ownership: false,
            }
        }
    }
}

/// Zero-sized custody backend adapter for the SE2b.1a ownership foundation.
///
/// `attempt` intentionally makes no cleanup claim in this slice: actual
/// process/job cleanup and proof arrive in SE2b.1b/1d. It quarantines residual
/// ownership with a truthful content-free error, so no path can misreport
/// unproven handles as reclaimed and no hidden Drop cleanup is triggered.
pub(crate) struct WindowsBackend;

impl CustodyBackend for WindowsBackend {
    type Lease = WindowsLease;

    fn attempt(&self, _lease: &mut WindowsLease, _budget: Duration) -> BackendAttempt {
        BackendAttempt {
            disposition: BackendDisposition::Quarantined,
            leader_exit_known: false,
            live_members: None,
            last_error: Some(
                "Windows cleanup proof is not implemented before SE2b.1b; \
                 residual ownership quarantined, not reclaimed"
                    .to_string(),
            ),
            historical_error: None,
            residual_ownership: true,
        }
    }

    fn observe(&self, lease: &WindowsLease) -> BackendObservation {
        lease.observe()
    }

    fn disarm_drop(&self, _lease: &mut WindowsLease) {
        // WindowsLease's destructor is already inert; there is no hidden
        // cleanup to disarm.
    }

    fn release_reclaimed(&self, lease: &mut WindowsLease) {
        lease.close_terminal(TerminalTransition::Reclaimed);
    }

    fn release_ownership_lost(&self, lease: &mut WindowsLease) {
        lease.close_terminal(TerminalTransition::OwnershipLost);
    }

    fn dispose_abandoned(&self, lease: &mut WindowsLease) {
        lease.close_terminal(TerminalTransition::Abandoned);
    }
}

/// Durable caller-accessible Windows custody registry for pre-creation
/// ownership.
pub(crate) struct WindowsOwnershipRegistry {
    registry: CustodyRegistry<WindowsBackend>,
}

impl WindowsOwnershipRegistry {
    pub(crate) fn new() -> WindowsOwnershipRegistry {
        WindowsOwnershipRegistry {
            registry: CustodyRegistry::new_with_backend(WindowsBackend),
        }
    }

    pub(crate) fn with_capacity(capacity: usize) -> WindowsOwnershipRegistry {
        WindowsOwnershipRegistry {
            registry: CustodyRegistry::with_backend_capacity(WindowsBackend, capacity),
        }
    }

    /// Reserve registry capacity and reclaimer availability before any
    /// process-creation attempt. The entry is immediately visible through
    /// `status_for_dispatch` even if the caller later loses its returned
    /// guard to a panic.
    pub(crate) fn reserve_pre_creation(
        &self,
        dispatch_id: DispatchId,
        execution_id: ExecutionId,
        control: ExecControl,
    ) -> Result<PreCreationOwnership, String> {
        let reservation = self
            .registry
            .reserve(dispatch_id, execution_id, control)?;
        let deposit = reservation.deposit_handle();
        Ok(PreCreationOwnership {
            reservation,
            deposit,
            lease: WindowsLease::empty(),
        })
    }

    pub(crate) fn status(&self, id: CustodyId) -> Option<CustodyReport> {
        self.registry.status(id)
    }

    /// Caller-accessible dispatch lookup used before creation and to recover
    /// accountability if a panic prevents returning a token.
    pub(crate) fn status_for_dispatch(
        &self,
        dispatch_id: DispatchId,
    ) -> Option<CustodyReport> {
        self.registry.status_for_dispatch(dispatch_id)
    }

    pub(crate) fn outstanding(&self) -> Vec<CustodyReport> {
        self.registry.outstanding()
    }

    pub(crate) fn acknowledge(&self, id: CustodyId) {
        self.registry.acknowledge(id);
    }

    pub(crate) fn abandon(&self, id: CustodyId) -> Option<CustodyReport> {
        self.registry.abandon(id)
    }

    pub(crate) fn shutdown(&self, deadline: Duration) -> ShutdownOutcome {
        self.registry.shutdown(deadline)
    }
}

/// Pre-creation ownership guard: a settled-able reservation plus prepared
/// deposit and empty lease. Dropping it before creation rolls the reservation
/// back as no-spawn and touches no handle.
pub(crate) struct PreCreationOwnership {
    reservation: CustodyReservation<WindowsBackend>,
    deposit: CustodyDeposit<WindowsBackend>,
    lease: WindowsLease,
}

impl PreCreationOwnership {
    pub(crate) fn custody_id(&self) -> CustodyId {
        self.reservation.id()
    }

    /// Arm the process/thread output storage before the future creation call.
    /// The output slot stays owned by this guard and is never interpreted as
    /// a resource until a confirmed successful acquisition is recorded.
    pub(crate) fn arm_process_output_slot(self) -> ArmedProcessOutputSlot {
        let PreCreationOwnership {
            reservation,
            deposit,
            lease,
        } = self;
        let custody_id = reservation.id();
        ArmedProcessOutputSlot {
            custody_id,
            guard: AcquisitionGuard::new(reservation, deposit, lease),
            outputs: PROCESS_INFORMATION::default(),
        }
    }

    /// Explicit no-resource rollback before arming/publication.
    pub(crate) fn cancel_no_spawn(self) {
        let PreCreationOwnership {
            reservation,
            deposit,
            lease,
        } = self;
        reservation.cancel_no_spawn();
        drop(deposit);
        drop(lease);
    }
}

/// Explicit acquisition-state boundary for the armed output slot.
///
/// The distinction matters across unwinding: only states strictly before
/// acquisition may roll back as no-spawn; once acquisition may have occurred
/// the custody record must survive, and confirmed success must retain the
/// actual acquired handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AcquisitionState {
    /// The armed slot exists but no acquisition call has been attempted.
    NotAttempted,
    /// The acquisition call was entered, but no confirmed success/failure
    /// outcome was recorded. Undefined outputs must not be adopted.
    AttemptedUnknown,
    /// The acquisition API explicitly reported failure. No resource exists;
    /// output fields are undefined and must be ignored.
    ConfirmedFailure,
    /// The acquisition API reported success and the actual process/thread
    /// handles have been recorded in the lease.
    ConfirmedSuccess,
    /// Confirmed ownership has been published to the caller as
    /// [`PublishedProcess`].
    Published,
}

/// Confirmed no-spawn acquisition result: the API reported failure, its
/// output fields were ignored, and the reservation was rolled back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AcquisitionFailure;

/// Unwind-safe owner of the pre-creation reservation, deposit and lease.
///
/// State transitions are explicit and infallible; `Drop` implements the
/// state-dependent unwind boundary without ever interpreting undefined API
/// output fields or running hidden destructive cleanup.
struct AcquisitionGuard {
    reservation: Option<CustodyReservation<WindowsBackend>>,
    deposit: Option<CustodyDeposit<WindowsBackend>>,
    lease: Option<WindowsLease>,
    state: AcquisitionState,
}

impl AcquisitionGuard {
    fn new(
        reservation: CustodyReservation<WindowsBackend>,
        deposit: CustodyDeposit<WindowsBackend>,
        lease: WindowsLease,
    ) -> AcquisitionGuard {
        AcquisitionGuard {
            reservation: Some(reservation),
            deposit: Some(deposit),
            lease: Some(lease),
            state: AcquisitionState::NotAttempted,
        }
    }

    /// Mark the acquisition call as about to run. From this point on an
    /// implicit unwind can never remove the custody entry as no-spawn.
    fn mark_attempted(&mut self) {
        self.state = AcquisitionState::AttemptedUnknown;
        if let Some(reservation) = self.reservation.as_ref() {
            reservation.mark_post_fork();
        }
    }

    /// Confirmed acquisition failure: deliberately roll back as no-spawn.
    fn confirm_failure_and_rollback(&mut self) {
        self.state = AcquisitionState::ConfirmedFailure;
        if let Some(reservation) = self.reservation.take() {
            reservation.cancel_no_spawn();
        }
        let _ = self.deposit.take();
        let _ = self.lease.take();
    }

    /// Record confirmed acquisition success immediately. Every operation here
    /// is an infallible field write; nothing fallible or observable occurs
    /// between the API result and accountable lease ownership.
    fn record_confirmed_success(&mut self, process: HANDLE, thread: HANDLE) {
        if let Some(lease) = self.lease.as_mut() {
            lease.publish_successful_creation(process, thread);
        }
        self.state = AcquisitionState::ConfirmedSuccess;
    }

    /// Move confirmed ownership into normal published ownership. No
    /// allocation, validation, callback, test hook or fallible conversion
    /// occurs here.
    fn into_published(mut self) -> PublishedProcess {
        self.state = AcquisitionState::Published;
        PublishedProcess {
            lease: self.lease.take(),
            deposit: self.deposit.take(),
            reservation: self.reservation.take(),
        }
    }
}

impl Drop for AcquisitionGuard {
    fn drop(&mut self) {
        match self.state {
            AcquisitionState::NotAttempted | AcquisitionState::ConfirmedFailure => {
                if let Some(reservation) = self.reservation.take() {
                    reservation.cancel_no_spawn();
                }
            }
            AcquisitionState::AttemptedUnknown => {
                // The API may have created a process, but its outcome was never
                // confirmed. Output storage is undefined and is intentionally
                // ignored (never adopted, closed or treated as a handle).
                if let Some(reservation) = self.reservation.take() {
                    reservation.fail_unwound_without_lease(
                        "process acquisition outcome unknown during unwind; \
                         API output fields not interpreted and no handle ownership recorded",
                    );
                }
            }
            AcquisitionState::ConfirmedSuccess => {
                // Confirmed success owns actual handles in the lease; any
                // unwind deposits the actual lease into registry quarantine.
                if let Some(lease) = self.lease.take() {
                    match self.deposit.take() {
                        Some(deposit) => deposit.on_owned_drop(lease),
                        None => std::mem::forget(lease),
                    }
                }
            }
            AcquisitionState::Published => {}
        }
    }
}

/// Armed pre-creation ownership slot that owns the zeroed future
/// `PROCESS_INFORMATION` output storage and the explicit acquisition-state
/// guard.
///
/// Acquisition and confirmed-success recording are encapsulated in the single
/// protected [`ArmedProcessOutputSlot::acquire_process`] operation so later
/// `CreateProcessW` integration cannot insert fallible work between API
/// success and accountable ownership. Unwinding before the attempt rolls back
/// as no-spawn; unwinding after acquisition may have occurred retains the
/// dispatch entry; confirmed success retains the actual handles in quarantine.
pub(crate) struct ArmedProcessOutputSlot {
    custody_id: CustodyId,
    guard: AcquisitionGuard,
    outputs: PROCESS_INFORMATION,
}

impl ArmedProcessOutputSlot {
    pub(crate) fn custody_id(&self) -> CustodyId {
        self.custody_id
    }

    /// Run the creation call and record its result inside one protected
    /// acquisition operation.
    ///
    /// The closure represents only the raw acquisition API call: it receives
    /// the stable, zeroed `PROCESS_INFORMATION` output storage and returns the
    /// API's success boolean. The closure must not perform fallible work after
    /// the API call before returning that boolean; success recording is
    /// performed immediately here with infallible field writes. On `false` the
    /// undefined outputs are ignored and the reservation is explicitly rolled
    /// back as no-spawn.
    pub(crate) fn acquire_process<F>(
        mut self,
        acquire: F,
    ) -> Result<PublishedProcess, AcquisitionFailure>
    where
        F: FnOnce(*mut PROCESS_INFORMATION) -> bool,
    {
        #[cfg(test)]
        test_seams::maybe_panic_before_acquisition_attempt();
        self.guard.mark_attempted();
        let success = acquire(&mut self.outputs as *mut PROCESS_INFORMATION);
        if !success {
            self.guard.confirm_failure_and_rollback();
            return Err(AcquisitionFailure);
        }
        // Confirmed success: capture the actual handles and record ownership
        // immediately, with no intervening fallible operation or test hook.
        let process = self.outputs.hProcess;
        let thread = self.outputs.hThread;
        self.guard.record_confirmed_success(process, thread);
        // This seam runs only after successful ownership is accountable.
        #[cfg(test)]
        test_seams::maybe_panic_after_acquisition_success();
        let guard = self.guard;
        Ok(guard.into_published())
    }

    /// Explicit confirmed no-spawn failure before an acquisition result is
    /// recorded: ignore output storage completely and roll back.
    pub(crate) fn fail_no_spawn(mut self) {
        self.guard.confirm_failure_and_rollback();
    }
}

/// Post-creation ownership guard.
///
/// Explicit settlement consumes the reservation and lease through the shared
/// custody core. An unwind or unhandled drop deposits the actual lease into
/// the registry's failure/quarantine path without invoking destructive Drop
/// cleanup or closing handles.
pub(crate) struct PublishedProcess {
    lease: Option<WindowsLease>,
    deposit: Option<CustodyDeposit<WindowsBackend>>,
    reservation: Option<CustodyReservation<WindowsBackend>>,
}

impl PublishedProcess {
    pub(crate) fn process_handle(&self) -> Option<HANDLE> {
        self.lease.as_ref().and_then(WindowsLease::process_raw)
    }

    pub(crate) fn thread_handle(&self) -> Option<HANDLE> {
        self.lease.as_ref().and_then(WindowsLease::thread_raw)
    }

    /// Settle the registered execution through the accepted custody core.
    /// Returns the custody token when the entry remains observable after
    /// delivery; a residual lease is quarantined in this slice rather than
    /// represented as reclaimed.
    pub(crate) fn settle(
        mut self,
        last_error: Option<String>,
        live_members: Option<usize>,
    ) -> Option<CustodyId> {
        let lease = self.lease.take();
        drop(self.deposit.take());
        let reservation = self.reservation.take();
        match (lease, reservation) {
            (Some(lease), Some(reservation)) => {
                reservation.settle(lease, last_error, live_members)
            }
            (Some(lease), None) => {
                // No accountable reservation: never run destructive cleanup.
                std::mem::forget(lease);
                None
            }
            (None, Some(reservation)) => {
                reservation.cancel_no_spawn();
                None
            }
            (None, None) => None,
        }
    }
}

impl Drop for PublishedProcess {
    fn drop(&mut self) {
        let Some(lease) = self.lease.take() else {
            return;
        };
        match self.deposit.take() {
            Some(deposit) => deposit.on_owned_drop(lease),
            None => {
                // No arranged deposit owner: retain rather than close or run
                // any hidden destructive destructor.
                std::mem::forget(lease);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::CustodyPhase;
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use windows_sys::Win32::Foundation::GetHandleInformation;
    use windows_sys::Win32::System::Threading::CreateEventW;
    use std::ptr;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static NEXT_DISPATCH: AtomicU64 = AtomicU64::new(1);

    fn fresh_dispatch() -> DispatchId {
        DispatchId(NEXT_DISPATCH.fetch_add(1, Ordering::SeqCst))
    }

    fn create_event_raw() -> HANDLE {
        // SAFETY: all optional out/attributes pointers are null; the call has
        // no other preconditions.
        let raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        assert!(!raw.is_null(), "CreateEventW failed");
        assert_ne!(raw, INVALID_HANDLE_VALUE);
        raw
    }

    fn create_event_handle() -> OwnedHandle {
        OwnedHandle::from_null_on_failure(create_event_raw()).expect("valid event handle")
    }

    fn handle_is_open(raw: HANDLE) -> bool {
        let mut flags = 0u32;
        // SAFETY: `raw` is a handle value under test and `flags` is a valid
        // writable pointer for the duration of the call.
        unsafe { GetHandleInformation(raw, &mut flags) != 0 }
    }

    fn write_outputs_ptr(outputs: *mut PROCESS_INFORMATION, process: HANDLE, thread: HANDLE) {
        // SAFETY: `outputs` points at the protected slot-owned
        // PROCESS_INFORMATION for the duration of the acquisition call.
        unsafe {
            *outputs = PROCESS_INFORMATION {
                hProcess: process,
                hThread: thread,
                dwProcessId: 0,
                dwThreadId: 0,
            };
        }
    }

    fn close_manual(raw: HANDLE) {
        OwnedHandle::from_null_on_failure(raw)
            .expect("valid test handle")
            .close()
            .expect("manual cleanup");
    }

    fn wait_for_phase(
        registry: &WindowsOwnershipRegistry,
        dispatch: DispatchId,
        phase: super::super::CustodyPhase,
    ) -> CustodyReport {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(report) = registry.status_for_dispatch(dispatch) {
                if report.phase == phase {
                    return report;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for phase {phase:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn valid_disposable_handle_acquisition_and_release() {
        test_seams::reset_close_attempts();
        let event = create_event_handle();
        let raw = event.raw().expect("valid handle has raw value");
        assert!(handle_is_open(raw));

        event.close().expect("close succeeds");
        assert!(!handle_is_open(raw));
        assert_eq!(test_seams::close_attempts(), 1);
    }

    #[test]
    fn invalid_handle_sentinels_are_rejected_per_acquisition_api() {
        assert_eq!(
            match OwnedHandle::from_null_on_failure(ptr::null_mut()) {
                Ok(_) => panic!("NULL must be rejected for a NULL-failure API"),
                Err(error) => error,
            },
            HandleAcquireError::FailureSentinel(HandleFailureSentinel::Null)
        );
        assert_eq!(
            match OwnedHandle::from_invalid_value_on_failure(INVALID_HANDLE_VALUE) {
                Ok(_) => panic!(
                    "INVALID_HANDLE_VALUE must be rejected for an INVALID_HANDLE_VALUE-failure API"
                ),
                Err(error) => error,
            },
            HandleAcquireError::FailureSentinel(HandleFailureSentinel::InvalidHandleValue)
        );
        assert_eq!(
            match OwnedHandle::from_null_on_failure(INVALID_HANDLE_VALUE) {
                Ok(_) => panic!("INVALID_HANDLE_VALUE is not a valid owned handle"),
                Err(error) => error,
            },
            HandleAcquireError::UnexpectedInvalidHandleValue
        );
        assert_eq!(
            match OwnedHandle::from_invalid_value_on_failure(ptr::null_mut()) {
                Ok(_) => panic!("NULL is not a valid owned handle"),
                Err(error) => error,
            },
            HandleAcquireError::UnexpectedNull
        );
    }

    #[test]
    fn ownership_transfer_moves_resource_owner_without_copy() {
        test_seams::reset_close_attempts();
        let raw = create_event_raw();
        let disposable = OwnedHandle::from_null_on_failure(raw).expect("valid event handle");
        let settlement = SettlementHandle::from_owned_handle(disposable);
        assert_eq!(settlement.raw(), Some(raw));

        let mut lease = WindowsLease {
            process: Some(settlement),
            thread: None,
        };
        assert_eq!(lease.process_raw(), Some(raw));
        let backend = WindowsBackend;
        backend.release_reclaimed(&mut lease);
        assert!(!handle_is_open(raw));
        assert_eq!(test_seams::close_attempts(), 1);
    }

    #[test]
    fn exactly_once_disposal_closes_only_once() {
        test_seams::reset_close_attempts();
        let event = create_event_handle();
        let raw = event.raw().expect("raw handle");
        let mut owner = event;
        assert_eq!(owner.try_close_in_place().expect("first close"), true);
        assert_eq!(owner.try_close_in_place().expect("second call"), false);
        assert!(!handle_is_open(raw));
        assert_eq!(test_seams::close_attempts(), 1);
    }

    #[test]
    fn reservation_rollback_when_no_resource_acquired() {
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::new();
        let dispatch = fresh_dispatch();
        let execution = ExecutionId(1);
        let pre = registry
            .reserve_pre_creation(dispatch, execution, ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let before = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch lookup exists before creation");
        assert_eq!(before.custody_id, id);
        assert_eq!(before.phase, super::super::CustodyPhase::Running);

        pre.cancel_no_spawn();
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert!(registry.outstanding().is_empty());
        assert_eq!(test_seams::close_attempts(), 0);
    }

    #[test]
    fn explicit_acquisition_failure_ignores_undefined_outputs_and_rolls_back() {
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::new();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(2), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();

        // Failure outputs may be undefined garbage. Write real open handles
        // into the output slot to prove explicit failure ignores them and
        // never infers success from nonzero/non-null output fields.
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();
        let result = armed.acquire_process(|outputs| {
            write_outputs_ptr(outputs, process_raw, thread_raw);
            false
        });
        assert!(result.is_err());

        assert!(registry.status(id).is_none());
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert!(registry.outstanding().is_empty());
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        close_manual(process_raw);
        close_manual(thread_raw);
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn panic_before_arming_rolls_back_without_fabricating_ownership() {
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::new();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(3), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();

        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _pre = pre;
            panic!("ownership test seam: panic before arming");
        }));
        assert!(panic.is_err());

        assert!(registry.status(id).is_none());
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert!(registry.outstanding().is_empty());
        assert_eq!(test_seams::close_attempts(), 0);
    }

    #[test]
    fn panic_after_arming_before_acquisition_rolls_back_without_fabricating_ownership() {
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::new();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(4), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();

        test_seams::arm_panic_before_acquisition();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = armed.acquire_process(|_outputs| {
                panic!("acquisition closure must not run after pre-acquisition panic")
            });
        }));
        assert!(panic.is_err());

        assert!(registry.status(id).is_none());
        assert!(registry.status_for_dispatch(dispatch).is_none());
        assert!(registry.outstanding().is_empty());
        assert_eq!(test_seams::close_attempts(), 0);
    }

    #[test]
    fn unknown_acquisition_outcome_retains_entry_without_adopting_outputs() {
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::new();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(5), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();

        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = armed.acquire_process(|outputs| {
                write_outputs_ptr(outputs, process_raw, thread_raw);
                panic!("simulated acquisition interrupted before outcome was confirmed");
            });
        }));
        assert!(panic.is_err());

        let report = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch lookup must survive unknown acquisition unwind");
        assert_eq!(report.custody_id, id);
        assert_eq!(report.phase, CustodyPhase::Failed);
        let error = report
            .last_error
            .as_deref()
            .expect("truthful unknown-acquisition error");
        assert!(error.contains("acquisition outcome unknown"));
        assert!(error.contains("not interpreted"));
        assert!(registry.status(id).is_some());
        assert_eq!(registry.outstanding().len(), 1);
        // Output fields were undefined and must never be adopted or closed.
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(abandoned
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("acquisition outcome unknown")));
        assert!(registry.outstanding().is_empty());
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        close_manual(process_raw);
        close_manual(thread_raw);
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn panic_after_confirmed_acquisition_success_retains_handles_in_quarantine() {
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::new();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(6), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();

        test_seams::arm_panic_after_acquisition_success();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = armed.acquire_process(|outputs| {
                write_outputs_ptr(outputs, process_raw, thread_raw);
                true
            });
        }));
        assert!(panic.is_err());

        let report = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch lookup must survive unwind after confirmed acquisition");
        assert_eq!(report.custody_id, id);
        assert_eq!(report.phase, CustodyPhase::Failed);
        let error = report.last_error.as_deref().expect("truthful unwind error");
        assert!(error.contains("unwind"));
        assert!(error.contains("quarantined"));
        assert!(error.contains("not reclaimed"));
        assert!(registry.status(id).is_some());
        assert_eq!(registry.outstanding().len(), 1);
        // Actual acquired handles remain open and owned by quarantine until
        // explicit recorded abandonment.
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(registry.outstanding().is_empty());
        assert!(!handle_is_open(process_raw));
        assert!(!handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn panic_after_publication_deposits_accountable_lease_without_closing() {
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::new();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(7), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();

        test_seams::arm_panic_after_publication();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let published = match armed.acquire_process(|outputs| {
                write_outputs_ptr(outputs, process_raw, thread_raw);
                true
            }) {
                Ok(published) => published,
                Err(_) => panic!("simulated acquisition success must publish"),
            };
            assert_eq!(published.process_handle(), Some(process_raw));
            assert_eq!(published.thread_handle(), Some(thread_raw));
            test_seams::maybe_panic_after_publication();
            drop(published);
        }));
        assert!(panic.is_err());

        let report = registry
            .status_for_dispatch(dispatch)
            .expect("published entry remains accountable after panic");
        assert_eq!(report.custody_id, id);
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(report.last_error.as_deref().is_some_and(|error| {
            error.contains("unwind") && error.contains("not reclaimed")
        }));
        assert_eq!(registry.outstanding().len(), 1);
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(!handle_is_open(process_raw));
        assert!(!handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn recorded_abandonment_disposes_quarantined_handles_exactly_once() {
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::new();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(8), ExecControl::new())
            .expect("reservation succeeds");
        let id = pre.custody_id();
        let armed = pre.arm_process_output_slot();
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();

        test_seams::arm_panic_after_acquisition_success();
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = armed.acquire_process(|outputs| {
                write_outputs_ptr(outputs, process_raw, thread_raw);
                true
            });
        }));
        assert!(panic.is_err());
        assert_eq!(registry.status_for_dispatch(dispatch).expect("retained").phase, CustodyPhase::Failed);
        assert_eq!(test_seams::close_attempts(), 0);

        let abandoned = registry.abandon(id).expect("first abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(!handle_is_open(process_raw));
        assert!(!handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 2);

        let repeated = registry.abandon(id).expect("recorded abandon report");
        assert_eq!(repeated.phase, CustodyPhase::Abandoned);
        assert_eq!(repeated.custody_id, id);
        assert!(repeated.resources_not_reclaimed);
        assert!(!handle_is_open(process_raw));
        assert!(!handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 2);
    }

    #[test]
    fn unresolved_resource_owner_drop_is_non_destructive() {
        test_seams::reset_close_attempts();
        let raw = create_event_raw();
        let owner = OwnedHandle::from_null_on_failure(raw).expect("valid event handle");
        let lease = WindowsLease {
            process: Some(SettlementHandle::from_owned_handle(owner)),
            thread: None,
        };
        drop(lease);

        assert!(handle_is_open(raw));
        assert_eq!(test_seams::close_attempts(), 0);

        close_manual(raw);
        assert_eq!(test_seams::close_attempts(), 1);
    }

    #[test]
    fn simulated_acquisition_success_preserves_accountable_ownership() {
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::new();
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(9), ExecControl::new())
            .expect("reservation succeeds");
        let reservation_id = pre.custody_id();
        let armed = pre.arm_process_output_slot();
        let process_raw = create_event_raw();
        let thread_raw = create_event_raw();

        let published = match armed.acquire_process(|outputs| {
            write_outputs_ptr(outputs, process_raw, thread_raw);
            true
        }) {
            Ok(published) => published,
            Err(_) => panic!("simulated acquisition success must publish"),
        };
        assert_eq!(published.process_handle(), Some(process_raw));
        assert_eq!(published.thread_handle(), Some(thread_raw));
        let running = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch lookup preserved after publication");
        assert_eq!(running.custody_id, reservation_id);
        assert_eq!(running.phase, CustodyPhase::Running);
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        let custody_id = published
            .settle(None, None)
            .expect("residual lease remains observable");
        let failed = wait_for_phase(&registry, dispatch, CustodyPhase::Failed);
        assert_eq!(failed.custody_id, custody_id);
        assert!(failed
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("not reclaimed")));
        // No cleanup proof exists in 1a: the reclaimer quarantines the lease
        // without closing either handle.
        assert!(handle_is_open(process_raw));
        assert!(handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 0);

        let abandoned = registry.abandon(custody_id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert!(!handle_is_open(process_raw));
        assert!(!handle_is_open(thread_raw));
        assert_eq!(test_seams::close_attempts(), 2);
    }
}
