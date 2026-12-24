#![allow(dead_code)]

//! Private process owner. No production route constructs it yet.
//!
//! The owner retains the concrete platform executor for diagnostic views and
//! attaches a clone of the same `Arc` as the Session's replaceable executor.
//! It holds the single `Driver` privately; there is no clone, deref, escape
//! accessor, downcast or per-turn executor factory.

use crate::session_driver::{Driver, Event};
use crate::diagnostics;
use crate::recording::Setting;
use gev_ai::exec::{ResourceStatus, RetirementSummary, ShellExecutor};
use gev_ai::session::{AnswerSink, Outcome};
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[path = "embedded/finish.rs"]
mod finish;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[path = "embedded/health.rs"]
mod health;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use finish::{Completion, Turn};

#[cfg(any(target_os = "linux", target_os = "macos"))]
use gev_ai::exec::unix_shell::UnixShellExecutor as PlatformExecutor;
#[cfg(windows)]
use gev_ai::exec::WindowsShellExecutor as PlatformExecutor;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) struct EmbeddedOwner {
    executor: Arc<PlatformExecutor>,
    driver: Driver,
    attached: bool,
    turn: Turn,
    generation: u64,
    retiring: bool,
    diagnostics: Option<diagnostics::Diagnostics>,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl EmbeddedOwner {
    // Construct the fresh driver here. There is no caller-supplied Session
    // that could delegate shutdown to an earlier executor.
    fn bind(
        config: gev_ai::client::AiConfig,
        store: Option<crate::Store>,
        prompt: &str,
        logging: Setting,
    ) -> Result<Self, String> {
        let driver = Driver::new_embedded(config, store, prompt, gev_ai::context::HostPromptKind::Cli, logging);
        // Unix registries are instance-local. A second factory invocation
        // would silently reopen admission after process shutdown.
        #[cfg(unix)]
        {
            static CLAIMED: AtomicBool = AtomicBool::new(false);
            if CLAIMED.swap(true, Ordering::SeqCst) {
                return Err("embedded process owner already claimed".into());
            }
        }
        let executor = Arc::new(PlatformExecutor::for_embedded_host()?);
        Ok(Self {
            executor,
            driver,
            attached: false,
            turn: Turn::default(),
            generation: 0,
            retiring: false,
            diagnostics: None,
        })
    }

    fn run(
        config: gev_ai::client::AiConfig,
        store: Option<crate::Store>,
        prompt: &str,
        interrupt: &AtomicBool,
        sink: Option<diagnostics::Diagnostics>,
        operation: impl FnOnce(&mut Self) -> Result<(), &'static str>,
    ) -> Result<Completion, String> {
        let owner = Self::bind(config, store, prompt, Setting::Off)?;
        Ok(owner.run_bound(interrupt, sink, operation))
    }

    fn run_bound(
        mut self,
        interrupt: &AtomicBool,
        sink: Option<diagnostics::Diagnostics>,
        operation: impl FnOnce(&mut Self) -> Result<(), &'static str>,
    ) -> Completion {
        self.diagnostics = sink;
        let result = catch_unwind(AssertUnwindSafe(|| {
            let attached: Arc<dyn ShellExecutor> = self.executor.clone();
            self.driver
                .attach_shell_executor(attached)
                .map_err(|_| "embedded shell executor attachment refused")?;
            self.attached = true;
            #[cfg(test)]
            assert!(self
                .driver
                .test_session()
                .attached_to(&(self.executor.clone() as Arc<dyn ShellExecutor>)));
            operation(&mut self)
        }));
        self.turn.failed |= !matches!(result, Ok(Ok(())));
        self.finish(interrupt, Instant::now())
    }

    /// Invalidate host callbacks before signalling either kind of worker.
    fn retire(&mut self, reset: bool) {
        if !self.retiring {
            self.generation = self.generation.saturating_add(1);
            self.retiring = true;
            if reset {
                self.driver.reset();
            } else {
                self.driver.cancel();
            }
        }
    }

    fn reusable(&mut self) -> bool {
        self.attached
            && self.generation != u64::MAX
            && !self.driver.active_turn()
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
        logging: Setting,
    ) -> Result<(), String> {
        if !self.retiring || !self.reusable() {
            return Err("embedded session has not retired".into());
        }
        let mut fresh = Driver::new_embedded(config, store, prompt, gev_ai::context::HostPromptKind::Cli, logging);
        fresh.attach_exec_scope(scope).map_err(|e| e.to_string())?;
        fresh
            .attach_shell_executor(self.executor.clone())
            .map_err(|e| e.to_string())?;
        self.driver.seal_recording();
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
        interrupt: &AtomicBool,
        mut emit: impl FnMut(crate::session_driver::Event) -> bool,
        mut observe: impl FnMut(crate::session_driver::Boundary),
    ) -> Result<(), &'static str> {
        // Only resuming/replacing a retired owner uses the independent A
        // fence. Ordinary sends retain B1's backend reserve/refusal path.
        if !self.attached
            || self.retiring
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
                epoch.set(epoch.get().saturating_add(1));
            }
        };
        let turn = &mut self.turn;
        self.driver.drive_embedded(
            question,
            message,
            target,
            doc,
            self.diagnostics.as_ref(),
            || true,
            || {
                let stop = interrupt.load(Ordering::SeqCst);
                if stop {
                    invalidate();
                }
                stop
            },
            |event| {
                let event = match event {
                    Event::TimedOut if interrupt.load(Ordering::SeqCst) => Event::Cancelled,
                    event => event,
                };
                let timeout = matches!(event, crate::session_driver::Event::TimedOut);
                turn.failed |= matches!(
                    event,
                    Event::Failed(_) | Event::TimedOut | Event::Engine(Outcome::Disconnected)
                );
                turn.interrupted |= matches!(event, Event::Cancelled);
                let delivered = emit(event);
                turn.failed |= !delivered;
                if !delivered || timeout || turn.interrupted {
                    invalidate();
                }
                delivered
            },
            |boundary| {
                if !retiring.get() {
                    observe(boundary);
                }
            },
            |batch, session| {
                for outcome in batch {
                    turn.answer.apply(outcome);
                    if matches!(outcome, Outcome::ExecutionCompleted { .. }) {
                        if let Some(facts) = session.retirement_summary() {
                            turn.commands.push(facts);
                        }
                    }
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

    fn failures(&self) -> Vec<gev_ai::exec::ExecutorFailure> {
        gev_ai::exec::executor_failures(&(self.executor.clone() as Arc<dyn ShellExecutor>))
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
#[path = "../tests/support/se3_cases.rs"]
pub(crate) mod cases;

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) mod tests {
    use super::*;
    use gev_ai::client::AiConfig;

    pub(crate) fn replacement(
        cfg: AiConfig,
        store: Option<crate::Store>,
        target: &gev_ai::ailog::TargetInfo,
        doc: &dyn gev_ai::retrieval::HostDocument,
    ) {
        use crate::session_driver::Event;
        use gev_ai::session::{AnswerDisposition, HoldStage, Outcome};
        use std::time::{Duration, Instant};
        let stop = AtomicBool::new(false);
        let result = EmbeddedOwner::run(cfg.clone(), store.clone(), "", &stop, None, |owner| {
            let scope = gev_ai::exec::ExecScope::new(
                std::env::current_dir().unwrap(),
                gev_ai::exec::ResolvedShell {
                    dialect: gev_ai::exec::ExecDialect::Bash,
                    executable: std::env::current_exe().unwrap(),
                },
                vec![],
            );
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
                        doc,
                        &stop,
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
                    .replace(cfg.clone(), store.clone(), "", scope.clone(), Setting::Off)
                    .is_err());
                assert!(owner
                    .drive(
                        epoch,
                        "stale",
                        "stale".into(),
                        target,
                        doc,
                        &stop,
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
                        .replace(cfg.clone(), store.clone(), "", scope.clone(), Setting::Off)
                        .unwrap();
                }
                assert!(Arc::ptr_eq(&owner.executor, &pinned.upgrade().unwrap()));
            }
            Ok(())
        })
        .unwrap();
        assert!(result.health.clean());
        assert_eq!(result.commands.last().unwrap().outcome, "cancelled");
    }

    pub(crate) fn idle() {
        let mut completed = false;
        let result = EmbeddedOwner::run(
            AiConfig::default(),
            None,
            "",
            &AtomicBool::new(false),
            None,
            |owner| {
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
                owner.replace(AiConfig::default(), None, "", scope, Setting::Off).unwrap();
                assert_ne!(owner.driver.turn_id(), old);
                assert!(Arc::ptr_eq(&owner.executor, &executor.upgrade().unwrap()));
                assert!(!owner.cancel_execution(epoch, gev_ai::exec::ExecutionId(1)));
                assert!(owner
                    .driver
                    .test_session()
                    .attached_to(&(owner.executor.clone() as Arc<dyn ShellExecutor>)));
                completed = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(completed && result.health.clean());
    }
}
