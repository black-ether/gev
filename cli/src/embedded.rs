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
    generation: u64,
    retiring: bool,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl EmbeddedOwner {
    /// Build and bind the one embedded executor for this route, then attach a
    /// clone of the same `Arc` to the driver's fresh idle Session.
    pub(crate) fn new(mut driver: Driver) -> Result<Self, String> {
        if driver.active_turn() || driver.hold().is_some() || driver.retirement_pending() {
            return Err("embedded owner requires an idle driver".into());
        }
        let executor = Arc::new(PlatformExecutor::for_embedded_host()?);
        let attached: Arc<dyn ShellExecutor> = executor.clone();
        driver
            .attach_shell_executor(attached)
            .map_err(|refusal| format!("embedded shell executor attachment refused: {refusal}"))?;
        Ok(Self {
            executor,
            driver,
            generation: 0,
            retiring: false,
        })
    }

    /// Invalidate host callbacks before signalling either kind of worker.
    fn retire(&mut self, reset: bool) {
        if !self.retiring {
            self.generation = self
                .generation
                .checked_add(1)
                .expect("embedded generation exhausted");
            self.retiring = true;
            if reset {
                self.driver.reset();
            } else {
                self.driver.cancel();
            }
        }
    }

    fn reusable(&mut self) -> bool {
        !self.driver.active_turn()
            && self.driver.hold().is_none()
            && !self.driver.retirement_pending()
            && self.pending_deposit_authorities() == Ok(0)
            && !self.resources().iter().any(|r| r.charged)
    }

    fn resume(&mut self) -> bool {
        if !self.reusable() {
            return false;
        }
        self.retiring = false;
        true
    }

    fn replace(
        &mut self,
        config: gev_ai::client::AiConfig,
        store: Option<crate::Store>,
        prompt: &str,
        scope: gev_ai::exec::ExecScope,
    ) -> Result<(), String> {
        if !self.retiring || !self.reusable() {
            return Err("embedded session has not retired".into());
        }
        let mut fresh = Driver::new(config, store, prompt, gev_ai::context::HostPromptKind::Cli);
        fresh.attach_exec_scope(scope).map_err(|e| e.to_string())?;
        fresh
            .attach_shell_executor(self.executor.clone())
            .map_err(|e| e.to_string())?;
        self.driver = fresh;
        self.retiring = false;
        Ok(())
    }

    fn cancel_execution(&mut self, generation: u64, id: gev_ai::exec::ExecutionId) -> bool {
        generation == self.generation && !self.retiring && self.driver.cancel_execution(id)
    }

    fn drive(
        &mut self,
        generation: u64,
        question: &str,
        message: String,
        target: &gev_ai::ailog::TargetInfo,
        doc: &dyn gev_ai::retrieval::HostDocument,
        logging: &crate::session_driver::LogSetting,
        mut cancelled: impl FnMut() -> bool,
        mut emit: impl FnMut(crate::session_driver::Event) -> bool,
        mut observe: impl FnMut(crate::session_driver::Boundary),
    ) -> Result<(), &'static str> {
        // Only resuming/replacing a retired owner uses the independent A
        // fence. Ordinary sends retain B1's backend reserve/refusal path.
        if self.retiring
            || generation != self.generation
            || self.driver.active_turn()
            || self.driver.hold().is_some()
            || self.driver.retirement_pending()
        {
            return Err("embedded session unavailable");
        }
        let retiring = std::cell::Cell::from_mut(&mut self.retiring);
        let epoch = std::cell::Cell::from_mut(&mut self.generation);
        let invalidate = || {
            if !retiring.replace(true) {
                epoch.set(
                    epoch
                        .get()
                        .checked_add(1)
                        .expect("embedded generation exhausted"),
                );
            }
        };
        self.driver.drive_observed(
            question,
            message,
            target,
            doc,
            logging,
            || {
                let stop = cancelled();
                if stop {
                    invalidate();
                }
                stop
            },
            |event| {
                let timeout = matches!(event, crate::session_driver::Event::TimedOut);
                let delivered = emit(event);
                if !delivered || timeout {
                    invalidate();
                }
                delivered
            },
            |boundary| {
                if !retiring.get() {
                    observe(boundary);
                }
            },
        );
        if self.retiring {
            self.driver.cancel();
        }
        Ok(())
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

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
mod tests {
    use super::*;
    #[cfg(unix)]
    use gev_ai::client::AiConfig;
    use gev_ai::context::HostPromptKind;

    #[test]
    fn replacement_waits_for_worker_before_reserve_and_reuses_only_same_executor() {
        use crate::session_driver::{Event, LogSetting};
        use gev_ai::session::{AnswerDisposition, HoldStage, Outcome};
        use std::time::{Duration, Instant};
        crate::tests::with_retirement_provider(|cfg, store, target| {
            let scope = gev_ai::exec::ExecScope::new(
                std::env::current_dir().unwrap(),
                gev_ai::exec::ResolvedShell {
                    dialect: gev_ai::exec::ExecDialect::Bash,
                    executable: std::env::current_exe().unwrap(),
                },
                vec![],
            );
            let driver = Driver::new(cfg.clone(), store.clone(), "", HostPromptKind::Cli);
            let mut owner = EmbeddedOwner::new(driver).unwrap();
            owner.driver.attach_exec_scope(scope.clone()).unwrap();
            let pinned = Arc::downgrade(&owner.executor);
            let mut previous: Option<gev_ai::session::ExecutionHold> = None;
            for round in 0..2 {
                let (release, gate) = std::sync::mpsc::channel();
                owner.driver.gate_next_worker(gate);
                let epoch = owner.generation;
                owner
                    .drive(
                        epoch,
                        "question",
                        "question".into(),
                        target,
                        &crate::document::EmptyDoc,
                        &LogSetting::Off,
                        || false,
                        |event| {
                            !matches!(
                                event,
                                Event::Engine(Outcome::AnswerCompleted {
                                    disposition: AnswerDisposition::DiscardedShell,
                                    ..
                                })
                            )
                        },
                        |_| {},
                    )
                    .unwrap();
                assert!(owner.retiring && owner.generation != epoch);
                assert!(!owner.driver.active_turn());
                let hold = owner.driver.hold().unwrap();
                assert_eq!(hold.stage, HoldStage::Transferring);
                assert_eq!(owner.pending_deposit_authorities(), Ok(0));
                assert!(owner.resources().is_empty());
                assert!(!owner.resume());
                assert!(owner
                    .replace(cfg.clone(), store.clone(), "", scope.clone())
                    .is_err());
                assert!(owner
                    .drive(
                        epoch,
                        "stale",
                        "stale".into(),
                        target,
                        &crate::document::EmptyDoc,
                        &LogSetting::Off,
                        || false,
                        |_| panic!("retired generation delivered"),
                        |_| panic!("retired observation")
                    )
                    .is_err());
                if let Some(old) = previous.take() {
                    assert_eq!(old.execution_id, hold.execution_id);
                    assert_ne!(old.dispatch_id, hold.dispatch_id);
                    assert_ne!(old.origin.session_id, hold.origin.session_id);
                }
                previous = Some(hold);
                release.send(()).unwrap();
                let end = Instant::now() + Duration::from_secs(5);
                while owner.driver.hold().is_some() {
                    assert!(Instant::now() < end);
                    std::thread::yield_now();
                }
                assert_eq!(owner.driver.terminal().unwrap().outcome, "cancelled");
                if round == 0 {
                    owner
                        .replace(cfg.clone(), store.clone(), "", scope.clone())
                        .unwrap();
                }
                assert!(Arc::ptr_eq(&owner.executor, &pinned.upgrade().unwrap()));
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn embedded_owner_binds_views_are_clean_on_idle_driver() {
        let driver = Driver::new(AiConfig::default(), None, "", HostPromptKind::Cli);
        let mut owner = EmbeddedOwner::new(driver).expect("owner binds on Unix");
        assert!(owner.resources().is_empty());
        assert_eq!(owner.pending_deposit_authorities(), Ok(0));
        let old = owner.driver.turn_id();
        let executor = Arc::downgrade(&owner.executor);
        owner.retire(true);
        let epoch = owner.generation;
        owner.retire(true);
        assert_eq!(owner.generation, epoch);
        assert!(owner.resume());
        assert_eq!(owner.driver.turn_id(), old, "reset preserves identity");
        owner.retire(false);
        let scope = gev_ai::exec::ExecScope::new(
            std::env::current_dir().unwrap(),
            gev_ai::exec::ResolvedShell {
                dialect: gev_ai::exec::ExecDialect::Sh,
                executable: "/bin/sh".into(),
            },
            vec![],
        );
        owner.replace(AiConfig::default(), None, "", scope).unwrap();
        assert_ne!(owner.driver.turn_id(), old);
        assert!(Arc::ptr_eq(&owner.executor, &executor.upgrade().unwrap()));
        assert!(!owner.cancel_execution(epoch, gev_ai::exec::ExecutionId(1)));
    }
}
