use std::time::Duration;

use super::super::custody::CustodyRegistry;
use super::super::{
    CustodyId, CustodyReport, DispatchId, ExecControl, ExecutionId, ShutdownOutcome,
};
use super::acquisition::PreCreationOwnership;
use super::lease::{WindowsBackend, WindowsLease};


/// Durable caller-accessible Windows custody registry for pre-creation
/// ownership.
pub(crate) struct WindowsOwnershipRegistry {
    pub(super) registry: CustodyRegistry<WindowsBackend>,
    #[cfg(test)]
    isolated_fixture: bool,
}

/// The one process-lifetime Windows core. It stays unbound; only private
/// clones returned by `for_embedded_host` carry the sticky bound marker.
fn anchored_core() -> &'static CustodyRegistry<WindowsBackend> {
    static CORE: std::sync::OnceLock<CustodyRegistry<WindowsBackend>> =
        std::sync::OnceLock::new();
    CORE.get_or_init(|| CustodyRegistry::anchored(WindowsBackend))
}

impl WindowsOwnershipRegistry {
    /// Production facades share the actual bounded registry. Recreating
    /// a facade cannot reset a charge, lose dispatch lookup or bypass
    /// shutdown. The process anchor owns no additional resource pool.
    pub(crate) fn new() -> WindowsOwnershipRegistry {
        WindowsOwnershipRegistry {
            registry: anchored_core().clone(),
            #[cfg(test)]
            isolated_fixture: false,
        }
    }

    /// Return a facade holding a private clone of the process-anchored core
    /// bound once for embedded host use. Older or recreated `new()` facades
    /// remain unbound and are refused once binding succeeds; a second bind
    /// or bind after process-terminal shutdown is refused.
    pub(crate) fn for_embedded_host() -> Result<WindowsOwnershipRegistry, String> {
        Ok(WindowsOwnershipRegistry {
            registry: anchored_core().clone().bind_embedded()?,
            #[cfg(test)]
            isolated_fixture: false,
        })
    }

    pub(crate) fn pending_deposit_authorities(&self) -> Result<usize, String> {
        self.registry.pending_deposit_authorities()
    }

    pub(crate) fn admission_status(&self) -> crate::exec::AdmissionStatus {
        self.registry.admission_status()
    }

    pub(crate) fn admission_status_with_pending(&self, pending: usize) -> crate::exec::AdmissionStatus {
        self.registry.admission_status_with_pending(pending)
    }

    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        Self::with_capacity(crate::exec::custody::CUSTODY_REGISTRY_CAPACITY)
    }

    #[cfg(test)]
    pub(super) fn with_capacity(capacity: usize) -> Self {
        Self {
            registry: CustodyRegistry::with_backend_capacity(WindowsBackend, capacity),
            isolated_fixture: true,
        }
    }

    pub(crate) fn resources(&self) -> Vec<crate::exec::custody::ResourceStatus> {
        self.registry.resources()
    }

    pub(crate) fn capacity(&self) -> usize {
        self.registry.capacity()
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
        let reservation = self.registry.reserve(dispatch_id, execution_id, control)?;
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
    pub(crate) fn status_for_dispatch(&self, dispatch_id: DispatchId) -> Option<CustodyReport> {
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

    /// Bounded process-terminal shutdown for the process-lifetime
    /// Windows registry. Admission closes permanently for the whole
    /// process, so this is never per-session teardown and a recreated
    /// facade shares the closed registry. Hosts must surface retained
    /// rows through `resources()`: acknowledgement and `outstanding()`
    /// deliberately hide barrier-released retained ownership.
    pub(crate) fn shutdown(&self, deadline: Duration) -> ShutdownOutcome {
        self.registry.shutdown(deadline)
    }
}

#[cfg(test)]
impl Drop for WindowsOwnershipRegistry {
    fn drop(&mut self) {
        if !self.isolated_fixture {
            return;
        }
        // Test-only fixture teardown: a failed fixture must not leave a
        // detached reclaimer retaining quarantine or barrier-held entries.
        // Explicit recorded abandonment is the ordinary accountable release;
        // no cleanup attempt is added and no report is rewritten silently.
        let outstanding = self.registry.outstanding();
        if outstanding.is_empty() {
            return;
        }
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for report in outstanding {
                let _ = self.registry.abandon(report.custody_id);
            }
        }));
    }
}
