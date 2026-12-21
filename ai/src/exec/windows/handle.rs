use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};

#[cfg(test)]
use super::{test_seams, tests};

use super::probe_handle_identity;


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

/// Outcome of one explicit disposal attempt while the owner keeps the handle
/// unless close success or genuine identity loss is established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandleCloseOutcome {
    Closed,
    AlreadyReleased,
    /// CloseHandle failed and the handle identity is still established.
    Rejected { code: u32 },
    /// CloseHandle failed and identity is no longer valid (genuine loss).
    IdentityLost { code: u32 },
    /// CloseHandle failed and identity could not be confirmed either way.
    Ambiguous { code: u32, probe_code: Option<u32> },
    /// Disposal was interrupted by unwinding before a native result existed.
    Interrupted,
}

impl HandleCloseOutcome {
    pub(super) fn is_residual(self) -> bool {
        matches!(
            self,
            HandleCloseOutcome::Rejected { .. }
                | HandleCloseOutcome::Ambiguous { .. }
                | HandleCloseOutcome::Interrupted
        )
    }

    pub(super) fn residual_code(self) -> u32 {
        match self {
            HandleCloseOutcome::Rejected { code } | HandleCloseOutcome::IdentityLost { code } => {
                code
            }
            HandleCloseOutcome::Ambiguous { code, .. } => code,
            HandleCloseOutcome::Interrupted => 0,
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HandleCloseState {
    Open,
    Rejected { code: u32 },
    Ambiguous { code: u32, probe_code: Option<u32> },
    Interrupted,
}

/// Tri-state identity probe: positive validity, explicit invalid-handle
/// evidence, or an inconclusive query failure that preserves ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HandleIdentityProbe {
    Valid,
    InvalidHandle,
    Inconclusive(u32),
}

fn close_handle_once(raw: HANDLE) -> Result<(), HandleCloseError> {
    #[cfg(test)]
    test_seams::maybe_panic_before_close();
    #[cfg(test)]
    test_seams::maybe_panic_on_captured_process_close(raw);
    #[cfg(test)]
    test_seams::note_close_attempt();
    // SAFETY: `raw` came from a successful acquisition and is owned solely by
    // the caller; this function is called at most once for that raw value.
    let ok = unsafe { CloseHandle(raw) };
    if ok != 0 {
        #[cfg(test)]
        test_seams::note_closed_handle(raw);
        #[cfg(test)]
        tests::stability::closed(raw);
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
    pub(super) close_state: HandleCloseState,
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
                HandleFailureSentinel::InvalidHandleValue => HandleAcquireError::UnexpectedNull,
            });
        }
        if raw == INVALID_HANDLE_VALUE {
            return Err(match sentinel {
                HandleFailureSentinel::Null => HandleAcquireError::UnexpectedInvalidHandleValue,
                HandleFailureSentinel::InvalidHandleValue => {
                    HandleAcquireError::FailureSentinel(HandleFailureSentinel::InvalidHandleValue)
                }
            });
        }
        #[cfg(test)]
        test_seams::note_handle_open(raw);
        Ok(OwnedHandle {
            raw: Some(raw),
            close_state: HandleCloseState::Open,
        })
    }

    /// Infallible publication constructor used only after an acquisition API
    /// has already reported success. No validation, allocation, callback or
    /// test hook runs between success and ownership publication.
    pub(super) fn from_successful_output(raw: HANDLE) -> OwnedHandle {
        OwnedHandle {
            raw: Some(raw),
            close_state: HandleCloseState::Open,
        }
    }

    /// Explicit ownership transfer into a settlement-required resource.
    /// Consumes the ordinary owner; no copy of ownership remains.
    fn into_settlement(self) -> SettlementHandle {
        SettlementHandle { handle: self }
    }

    pub(super) fn raw(&self) -> Option<HANDLE> {
        self.raw
    }

    /// Attempt disposal while preserving the actual handle number until close
    /// success or genuine identity loss is established. A rejected close with
    /// identity still established may be retried only after revalidating that
    /// identity; an ambiguous or interrupted disposal is never blindly retried.
    pub(super) fn try_close_in_place(&mut self) -> HandleCloseOutcome {
        let Some(raw) = self.raw else {
            return HandleCloseOutcome::AlreadyReleased;
        };
        match self.close_state {
            HandleCloseState::Interrupted => return HandleCloseOutcome::Interrupted,
            HandleCloseState::Ambiguous { code, probe_code } => {
                return HandleCloseOutcome::Ambiguous { code, probe_code };
            }
            HandleCloseState::Rejected { code } => {
                // Identity was established at rejection; revalidate before any
                // later retry so a recycled stale handle number is never closed.
                // Only explicit invalid-handle evidence establishes loss;
                // positive validity allows a retry and an inconclusive probe
                // preserves the actual retained handle without blind retry.
                match probe_handle_identity(raw) {
                    HandleIdentityProbe::Valid => {}
                    HandleIdentityProbe::InvalidHandle => {
                        self.raw = None;
                        self.close_state = HandleCloseState::Open;
                        return HandleCloseOutcome::IdentityLost { code };
                    }
                    HandleIdentityProbe::Inconclusive(probe_code) => {
                        self.close_state = HandleCloseState::Ambiguous {
                            code,
                            probe_code: Some(probe_code),
                        };
                        return HandleCloseOutcome::Ambiguous {
                            code,
                            probe_code: Some(probe_code),
                        };
                    }
                }
            }
            HandleCloseState::Open => {}
        }
        // Mark interrupted before the native call. If anything unwinds before
        // a result is published, the owner keeps the actual handle and later
        // recovery will not blindly retry a potentially stale number.
        self.close_state = HandleCloseState::Interrupted;
        match close_handle_once(raw) {
            Ok(()) => {
                self.raw = None;
                self.close_state = HandleCloseState::Open;
                HandleCloseOutcome::Closed
            }
            Err(error) => {
                let code = error.code;
                // Before probing identity, block any retry: the close call was
                // rejected and the handle may still be valid or may have been
                // consumed. GetHandleInformation distinguishes the cases.
                self.close_state = HandleCloseState::Ambiguous {
                    code,
                    probe_code: None,
                };
                match probe_handle_identity(raw) {
                    HandleIdentityProbe::Valid => {
                        self.close_state = HandleCloseState::Rejected { code };
                        HandleCloseOutcome::Rejected { code }
                    }
                    HandleIdentityProbe::InvalidHandle => {
                        self.raw = None;
                        self.close_state = HandleCloseState::Open;
                        HandleCloseOutcome::IdentityLost { code }
                    }
                    HandleIdentityProbe::Inconclusive(probe_code) => {
                        self.close_state = HandleCloseState::Ambiguous {
                            code,
                            probe_code: Some(probe_code),
                        };
                        HandleCloseOutcome::Ambiguous {
                            code,
                            probe_code: Some(probe_code),
                        }
                    }
                }
            }
        }
    }

    /// Consume the owner and close it exactly once. Residual ownership after a
    /// failed close is reported as an error; identity loss is accounted as a
    /// released handle.
    pub(crate) fn close(mut self) -> Result<(), HandleCloseError> {
        match self.try_close_in_place() {
            HandleCloseOutcome::Closed
            | HandleCloseOutcome::AlreadyReleased
            | HandleCloseOutcome::IdentityLost { .. } => Ok(()),
            outcome => Err(HandleCloseError {
                code: outcome.residual_code(),
            }),
        }
    }

    /// Drop a handle value that is genuinely known to be lost or stale
    /// without issuing `CloseHandle`, preventing a stale numeric close from
    /// targeting an unrelated recycled handle slot.
    pub(super) fn forget_without_close(&mut self) {
        self.raw = None;
        self.close_state = HandleCloseState::Open;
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
    pub(super) fn from_successful_output(raw: HANDLE) -> SettlementHandle {
        OwnedHandle::from_successful_output(raw).into_settlement()
    }

    pub(super) fn from_owned_handle(handle: OwnedHandle) -> SettlementHandle {
        handle.into_settlement()
    }

    pub(super) fn raw(&self) -> Option<HANDLE> {
        self.handle.raw()
    }

    fn try_close_in_place(&mut self) -> HandleCloseOutcome {
        self.handle.try_close_in_place()
    }

    fn close_after_terminal_transition(&mut self) -> Result<bool, HandleCloseError> {
        match self.try_close_in_place() {
            HandleCloseOutcome::Closed => Ok(true),
            HandleCloseOutcome::AlreadyReleased | HandleCloseOutcome::IdentityLost { .. } => {
                Ok(false)
            }
            outcome => Err(HandleCloseError {
                code: outcome.residual_code(),
            }),
        }
    }

    pub(super) fn forget_without_close(&mut self) {
        self.handle.forget_without_close();
    }
}

pub(super) fn close_optional_owned(slot: &mut Option<OwnedHandle>) -> HandleCloseOutcome {
    let Some(handle) = slot.as_mut() else {
        return HandleCloseOutcome::AlreadyReleased;
    };
    let outcome = handle.try_close_in_place();
    if !outcome.is_residual() {
        *slot = None;
    }
    outcome
}

pub(super) fn close_optional_settlement(slot: &mut Option<SettlementHandle>) -> HandleCloseOutcome {
    let Some(handle) = slot.as_mut() else {
        return HandleCloseOutcome::AlreadyReleased;
    };
    let outcome = handle.try_close_in_place();
    if !outcome.is_residual() {
        *slot = None;
    }
    outcome
}

pub(super) fn disposal_residual_message(label: &str, outcome: HandleCloseOutcome) -> Option<String> {
    match outcome {
        HandleCloseOutcome::IdentityLost { code } => Some(format!(
            "{label} failed (Win32 error {code}); handle identity lost"
        )),
        HandleCloseOutcome::Rejected { code } => Some(format!(
            "{label} failed (Win32 error {code}); handle identity retained"
        )),
        HandleCloseOutcome::Ambiguous { code, probe_code } => Some(format!(
            "{label} ambiguous (Win32 error {code}; identity probe {})",
            probe_code
                .map(|value| format!("Win32 error {value}"))
                .unwrap_or_else(|| "not available".to_string())
        )),
        HandleCloseOutcome::Interrupted => Some(format!(
            "{label} interrupted before native close; handle identity retained"
        )),
        _ => None,
    }
}
