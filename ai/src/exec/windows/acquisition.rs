use windows_sys::Win32::Foundation::{GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::PROCESS_INFORMATION;

use super::super::custody::{BackendAttempt, BackendDisposition, CustodyDeposit, CustodyReservation};
use super::super::CustodyId;
use super::handle::OwnedHandle;
use super::lease::{
    inline_cleanup, AssignmentState, ResumeState, WindowsBackend, WindowsChildStdio, WindowsLease,
};

#[cfg(test)]
use super::{test_seams, tests};


/// Pre-creation ownership guard: a settled-able reservation plus prepared
/// deposit and empty lease. Dropping it before creation rolls the reservation
/// back as no-spawn and touches no handle.
pub(crate) struct PreCreationOwnership {
    pub(super) reservation: CustodyReservation<WindowsBackend>,
    pub(super) deposit: CustodyDeposit<WindowsBackend>,
    pub(super) lease: WindowsLease,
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

    /// Arm the output slot together with the already-acquired private Job
    /// Object, child standard handles and optional reader. They enter the
    /// accountable lease before the acquisition call so confirmed success
    /// records only infallible field writes and any later unwind retains the
    /// real setup ownership with the process.
    pub(crate) fn arm_process_output_slot_with_setup(
        self,
        job: OwnedHandle,
        stdio: WindowsChildStdio,
    ) -> ArmedProcessOutputSlot {
        let PreCreationOwnership {
            reservation,
            deposit,
            lease,
        } = self;
        let custody_id = reservation.id();
        drop(lease);
        let lease = WindowsLease::with_setup(job, stdio);
        ArmedProcessOutputSlot {
            custody_id,
            guard: AcquisitionGuard::new(reservation, deposit, lease),
            outputs: PROCESS_INFORMATION::default(),
        }
    }

    /// Explicit no-resource rollback before arming/publication. Never cancels
    /// an admitted reservation while its lease still carries residual
    /// resources; those are deposited into accountable quarantine instead.
    pub(crate) fn cancel_no_spawn(self) {
        let PreCreationOwnership {
            reservation,
            deposit,
            lease,
        } = self;
        if lease.has_residual_ownership() {
            reservation.mark_post_fork();
            deposit.on_owned_drop(lease);
            drop(reservation);
            return;
        }
        reservation.cancel_no_spawn();
        drop(deposit);
        drop(lease);
    }

    /// Deposit residual pre-creation setup ownership into the admitted
    /// reservation's accountable quarantine. The reservation remains live and
    /// publishes a terminal `Failed` custody record instead of cancelling.
    pub(crate) fn deposit_setup_residual(self, residual: WindowsLease) -> CustodyId {
        let PreCreationOwnership {
            reservation,
            deposit,
            lease,
        } = self;
        let id = reservation.id();
        debug_assert!(!lease.has_residual_ownership());
        drop(lease);
        reservation.mark_post_fork();
        deposit.on_owned_drop(residual);
        drop(reservation);
        id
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
/// output fields were ignored, and known setup resources were disposed or
/// accountably retained. The saved last-error code is captured before any
/// cleanup call can clobber it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AcquisitionFailure {
    pub(crate) last_error: Option<u32>,
    pub(crate) cleanup_error: Option<String>,
    pub(crate) custody_id: Option<CustodyId>,
}

struct ConfirmedFailureRollback {
    cleanup_error: Option<String>,
    custody_id: Option<CustodyId>,
}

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

    /// Confirmed acquisition failure: deliberately roll back as no-spawn and
    /// explicitly dispose known pre-creation setup handles (no process exists).
    /// If any known setup handle cannot be disposed, retain that residual lease
    /// in accountable quarantine rather than dropping the last owner.
    fn confirm_failure_and_rollback(&mut self) -> ConfirmedFailureRollback {
        self.state = AcquisitionState::ConfirmedFailure;
        if self.lease.is_none() {
            if let Some(reservation) = self.reservation.take() {
                reservation.cancel_no_spawn();
            }
            self.state = AcquisitionState::Published;
            return ConfirmedFailureRollback {
                cleanup_error: None,
                custody_id: None,
            };
        }
        // Borrow the lease through the potentially panicking disposal. If a
        // disposal panic unwinds, the guard still owns the actual lease and
        // its Drop deposits the retained residual without cancelling.
        let residual = self
            .lease
            .as_mut()
            .is_some_and(WindowsLease::dispose_no_process_setup);
        if residual {
            let lease = self
                .lease
                .take()
                .expect("residual setup lease remains owned by guard");
            let cleanup_error = lease
                .last_error
                .clone()
                .or_else(|| Some("preliminary setup disposal failed".to_string()));
            let custody_id = self.reservation.as_ref().map(|reservation| reservation.id());
            if let Some(reservation) = self.reservation.as_ref() {
                reservation.mark_post_fork();
            }
            self.deposit_residual(lease);
            self.state = AcquisitionState::Published;
            return ConfirmedFailureRollback {
                cleanup_error,
                custody_id,
            };
        }
        let _ = self.lease.take();
        if let Some(reservation) = self.reservation.take() {
            reservation.cancel_no_spawn();
        }
        self.state = AcquisitionState::Published;
        ConfirmedFailureRollback {
            cleanup_error: None,
            custody_id: None,
        }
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
        let deposit = self
            .deposit
            .take()
            .expect("acquisition guard retains one deposit authority");
        self.state = AcquisitionState::Published;
        PublishedProcess {
            lease: self.lease.take(),
            deposit: Some(deposit),
            reservation: self.reservation.take(),
        }
    }

    /// Deposit actual residual ownership without running active cleanup.
    fn deposit_residual(&mut self, lease: WindowsLease) {
        // on_owned_drop consumes this single-use authority and installs the
        // shared LeaseOwner before any backend hook. Do not move the sole
        // lease into a catch_unwind closure.
        let deposit = self
            .deposit
            .take()
            .expect("acquisition guard retains one deposit authority");
        deposit.on_owned_drop(lease);
    }

    /// Confirm the complete pre-arm/no-spawn disposal and settlement while
    /// retaining the actual lease inside the guard throughout the protected
    /// disposal. Never cancels an admitted reservation while residual setup
    /// resources still require custody.
    fn finish_unarmed_guard(&mut self, attempted_unknown: bool) {
        let disposal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            match self.lease.as_mut() {
                Some(lease) => lease.dispose_no_process_setup(),
                None => false,
            }
        }));
        let residual = match disposal {
            Ok(residual) => residual,
            Err(_) => self.lease.is_some(),
        };
        if residual {
            if attempted_unknown {
                if let Some(reservation) = &self.reservation {
                    reservation.note_unknown_acquisition();
                }
            }
            if let Some(lease) = self.lease.take() {
                if let Some(reservation) = self.reservation.as_ref() {
                    reservation.mark_post_fork();
                }
                self.deposit_residual(lease);
            }
            self.state = AcquisitionState::Published;
            return;
        }
        let _ = self.lease.take();
        if attempted_unknown {
            if let Some(reservation) = self.reservation.take() {
                reservation.fail_unwound_without_lease(
                    "process acquisition outcome unknown during unwind; \
                     API output fields not interpreted and no handle ownership recorded",
                );
            }
        } else {
            if let Some(reservation) = self.reservation.take() {
                reservation.cancel_no_spawn();
            }
        }
        self.state = AcquisitionState::Published;
    }

    /// Protected emergency cleanup for a confirmed acquisition that unwound
    /// before publication. The guard keeps the actual lease outside the whole
    /// protected cleanup + post-proof disposal operation; any cleanup or
    /// disposal panic deposits the actual residual ownership without replacing
    /// the original unwind payload and without repeating positive proof.
    fn handle_confirmed_success_unwind(&mut self) {
        let protected = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Some(lease) = self.lease.as_mut() else {
                return false;
            };
            let attempt = inline_cleanup(self.reservation.as_ref(), lease);
            attempt.disposition == BackendDisposition::Reclaimed
                && !lease.has_residual_ownership()
        }));
        if matches!(protected, Ok(true)) {
            if let Some(lease) = self.lease.take() {
                if let Some(reservation) = self.reservation.take() {
                    let _ = reservation.settle(lease, None, None);
                } else {
                    drop(lease);
                }
            }
        } else if let Some(lease) = self.lease.take() {
            self.deposit_residual(lease);
        }
        self.state = AcquisitionState::Published;
    }
}

impl Drop for AcquisitionGuard {
    fn drop(&mut self) {
        match self.state {
            AcquisitionState::NotAttempted | AcquisitionState::ConfirmedFailure => {
                self.finish_unarmed_guard(false);
            }
            AcquisitionState::AttemptedUnknown => {
                // The API may have created a process, but its outcome was never
                // confirmed. Output storage is undefined and is intentionally
                // ignored (never adopted, closed or treated as a handle). The
                // known pre-creation job/stdio setup handles are disposable
                // because assignment cannot have occurred before publication.
                self.finish_unarmed_guard(true);
            }
            AcquisitionState::ConfirmedSuccess => {
                // A destructor may deposit actual residual ownership into the
                // prearranged custody sink, but must not run active process /
                // Job Object supervision while unwinding.
                if let Some(lease) = self.lease.take() {
                    self.deposit_residual(lease);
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
            // Capture the failure error before any cleanup call can clobber it.
            // The closure itself remains only the raw acquisition API call.
            let last_error = Some(unsafe { GetLastError() });
            let rollback = self.guard.confirm_failure_and_rollback();
            return Err(AcquisitionFailure {
                last_error,
                cleanup_error: rollback.cleanup_error,
                custody_id: rollback.custody_id,
            });
        }
        // Confirmed success: capture the actual handles and record ownership
        // immediately, with no intervening fallible operation or test hook.
        let process = self.outputs.hProcess;
        let thread = self.outputs.hThread;
        self.guard.record_confirmed_success(process, thread);
        #[cfg(test)]
        {
            let lease = self.guard.lease.as_ref().expect("confirmed lease");
            tests::stability::created(lease, self.outputs.dwProcessId);
            test_seams::maybe_capture_spawn(
                self.outputs.dwProcessId,
                lease.job_raw().map(|h| h as usize),
                lease.process_raw().map(|h| h as usize),
                lease.thread_raw().map(|h| h as usize),
                lease.child_stdin_raw().map(|h| h as usize),
                lease.child_stdout_raw().map(|h| h as usize),
            );
            // This seam runs only after successful ownership is accountable.
            let seam = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                test_seams::maybe_panic_after_acquisition_success();
            }));
            if let Err(payload) = seam {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.guard.handle_confirmed_success_unwind();
                }));
                std::panic::resume_unwind(payload);
            }
        }
        let guard = self.guard;
        Ok(guard.into_published())
    }

    /// Explicit confirmed no-spawn failure before an acquisition result is
    /// recorded: ignore output storage completely and roll back.
    pub(crate) fn fail_no_spawn(mut self) {
        let _ = self.guard.confirm_failure_and_rollback();
    }
}

/// Post-creation ownership guard.
///
/// Explicit settlement consumes the reservation and lease through the shared
/// custody core. An unwind or unhandled drop deposits the actual lease into
/// the registry's failure/quarantine path without invoking destructive Drop
/// cleanup or closing handles.
pub(crate) struct PublishedProcess {
    pub(super) lease: Option<WindowsLease>,
    pub(super) deposit: Option<CustodyDeposit<WindowsBackend>>,
    pub(super) reservation: Option<CustodyReservation<WindowsBackend>>,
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
        let reservation = self.reservation.take();
        match (lease, reservation) {
            (Some(lease), Some(reservation)) => reservation.settle(lease, last_error, live_members),
            (Some(lease), None) => {
                let deposit = self
                    .deposit
                    .take()
                    .expect("published process retains one deposit authority");
                let id = deposit.id();
                deposit.on_owned_drop(lease);
                Some(id)
            }
            (None, Some(reservation)) => {
                let id = reservation.id();
                reservation.fail_unwound_without_lease(
                    "published process lease missing; settlement unknown",
                );
                Some(id)
            }
            (None, None) => None,
        }
    }

    /// Deposit the actual residual lease into the prearranged accountable
    /// custody sink without running active supervision or destructive Drop
    /// cleanup. Used when emergency cleanup/disposal itself unwinds.
    pub(super) fn deposit_residual_ownership(&mut self) {
        let Some(lease) = self.lease.take() else {
            return;
        };
        let deposit = self
            .deposit
            .take()
            .expect("published process retains one deposit authority");
        deposit.on_owned_drop(lease);
    }
}

impl Drop for PublishedProcess {
    fn drop(&mut self) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.deposit_residual_ownership();
        }));
    }
}

impl PublishedProcess {
    /// Emergency cleanup borrows the published owner for the complete
    /// protected operation: termination, waiting, job accounting, exit
    /// observation, settlement classification, post-proof handle disposal
    /// and finalization. The caller keeps `self` outside catch_unwind so a
    /// secondary panic can deposit the actual residual lease.
    pub(super) fn emergency_cleanup_and_finalize(
        &mut self,
    ) -> (BackendAttempt, AssignmentState, ResumeState, bool) {
        let Some(lease) = self.lease.as_mut() else {
            return (
                BackendAttempt {
                    disposition: BackendDisposition::Quarantined,
                    leader_exit_known: false,
                    live_members: None,
                    last_error: Some(
                        "published lease missing during emergency cleanup".to_string(),
                    ),
                    historical_error: None,
                    residual_ownership: true,
                },
                AssignmentState::NotAttempted,
                ResumeState::NotAttempted,
                false,
            );
        };
        if let Some(reader) = &mut lease.reader {
            reader.stop_after_panic();
        }
        let attempt = inline_cleanup(self.reservation.as_ref(), lease);
        (
            attempt,
            lease.assignment,
            lease.resume,
            lease.leader_exit_known,
        )
    }
}
