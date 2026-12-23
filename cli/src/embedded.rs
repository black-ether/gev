#![allow(dead_code)]

//! SE3-A private embedded owner (not constructed by any production route yet).
//!
//! The owner retains the concrete platform executor for diagnostic views and
//! attaches a clone of the same `Arc` as the Session's replaceable executor.
//! It holds the single `Driver` privately; there is no clone, deref, escape
//! accessor, downcast or per-turn executor factory.

use gev_ai::exec::ResourceStatus;

use crate::session_driver::Driver;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use std::sync::Arc;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use gev_ai::exec::ShellExecutor;

#[cfg(any(target_os = "linux", target_os = "macos"))]
use gev_ai::exec::unix_shell::UnixShellExecutor as PlatformExecutor;
#[cfg(windows)]
use gev_ai::exec::WindowsShellExecutor as PlatformExecutor;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) struct EmbeddedOwner {
    executor: Arc<PlatformExecutor>,
    driver: Driver,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl EmbeddedOwner {
    /// Build and bind the one embedded executor for this route, then attach a
    /// clone of the same `Arc` to the driver's fresh idle Session.
    pub(crate) fn new(mut driver: Driver) -> Result<Self, String> {
        let executor = Arc::new(PlatformExecutor::for_embedded_host()?);
        let attached: Arc<dyn ShellExecutor> = executor.clone();
        driver
            .attach_shell_executor(attached)
            .map_err(|refusal| format!("embedded shell executor attachment refused: {refusal}"))?;
        Ok(Self { executor, driver })
    }

    pub(crate) fn resources(&self) -> Vec<ResourceStatus> {
        self.executor.resources()
    }

    pub(crate) fn pending_deposit_authorities(&self) -> Result<usize, String> {
        self.executor.pending_deposit_authorities()
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) struct EmbeddedOwner {
    _driver: Driver,
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
impl EmbeddedOwner {
    pub(crate) fn new(_driver: Driver) -> Result<Self, String> {
        Err("embedded shell execution is unsupported on this target".to_string())
    }

    pub(crate) fn resources(&self) -> Vec<ResourceStatus> {
        Vec::new()
    }

    pub(crate) fn pending_deposit_authorities(&self) -> Result<usize, String> {
        Err("embedded shell execution is unsupported on this target".to_string())
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use gev_ai::client::AiConfig;
    use gev_ai::context::HostPromptKind;

    #[test]
    fn embedded_owner_binds_views_are_clean_on_idle_driver() {
        let driver = Driver::new(
            AiConfig::default(),
            None,
            "",
            HostPromptKind::Cli,
        );
        let owner = EmbeddedOwner::new(driver).expect("owner binds on Unix");
        assert!(owner.resources().is_empty());
        assert_eq!(owner.pending_deposit_authorities(), Ok(0));
    }
}
