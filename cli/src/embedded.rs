//! Private process owner for the shell-aware embedded ask.
//!
//! The owner retains the concrete platform executor for diagnostic views and
//! attaches a clone of the same `Arc` as the Session's replaceable executor.
//! It holds the single `Driver` privately; there is no clone, deref, escape
//! accessor, downcast or per-turn executor factory.

use crate::diagnostics;
use crate::recording::Setting;
use crate::session_driver::{Driver, Event};
use gev_ai::ailog::TargetInfo;
use gev_ai::client::AiConfig;
use gev_ai::exec::ExecScope;
use gev_ai::exec::{ResourceStatus, RetirementSummary, ShellExecutor};
use gev_ai::session::{AnswerSink, Outcome, Session};
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[path = "embedded/interrupt.rs"]
pub(crate) mod interrupt;
#[path = "embedded/live.rs"]
pub(crate) mod live;
#[path = "embedded/command_render.rs"]
pub(crate) mod command_render;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[path = "embedded/finish.rs"]
mod finish;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[path = "embedded/health.rs"]
mod health;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use finish::Completion;

#[cfg(any(target_os = "linux", target_os = "macos"))]
use gev_ai::exec::unix_shell::UnixShellExecutor as PlatformExecutor;
#[cfg(windows)]
use gev_ai::exec::WindowsShellExecutor as PlatformExecutor;

/// Process-owned platform shell executor handle used by the daemon route.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) type ProcessExecutor = Arc<dyn ShellExecutor>;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn platform_executor() -> Result<Arc<PlatformExecutor>, String> {
    Ok(Arc::new(PlatformExecutor::for_embedded_host()?))
}

/// Construct the daemon process's single platform shell executor.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) fn daemon_executor() -> Result<ProcessExecutor, String> {
    Ok(platform_executor()?)
}

pub(crate) struct ShellAsk<'a> {
    pub config: AiConfig,
    pub store: Option<crate::Store>,
    pub logging: Setting,
    pub prompt: &'a str,
    pub question: &'a str,
    pub message: String,
    pub target: &'a TargetInfo,
    pub raw: bool,
    pub quiet: bool,
    pub schedule: Option<gev_ai::schedule::ScheduleSubmitter>,
}

pub(crate) fn run_one_shot(
    ask: ShellAsk<'_>,
    scope: Option<ExecScope>,
    sink: Option<diagnostics::Diagnostics>,
    output: impl Write,
) -> i32 {
    let live = if ask.quiet { None } else { live::Live::start() };
    let sink = match &live {
        Some(live) => diagnostics::Diagnostics::start(live.writer()).ok(),
        None => sink,
    };
    let announce = format!(
        "{} | {}\n",
        ask.config.provider_name, ask.config.model
    );
    if let Some(live) = &live {
        live.ask_started(
            1,
            &ask.config.provider_name,
            &ask.config.model,
            ask.config.context_window,
            ask.config.reasoning_lines,
            ask.config.reasoning_keep,
            ask.config.turn_summary,
            ask.config.edit_diff,
            ask.config.context_management.is_enabled(),
            ask.config.collapse_trigger_percent,
        );
    } else if ask.quiet {
        // No announce: the turn receipt is the only stderr line.
    } else if let Some(sink) = &sink {
        sink.submit(&announce);
    } else {
        eprint!("{announce}");
    }
    let _hook = diagnostics::Diagnostics::panic_hook(sink.as_ref());
    let guard = interrupt::Interrupt::install();
    let unset = AtomicBool::new(false);
    let interrupt = guard.as_ref().map_or(&unset, |guard| guard.latch());

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        let raw = ask.raw;
        match EmbeddedOwner::run_one(ask, scope, interrupt, sink, live) {
            Ok(completion) => return completion.deliver(output, interrupt, raw),
            Err((sink, live, reason)) => {
                if let Some(live) = live {
                    live.finish();
                }
                diagnostics::Diagnostics::finish_note(sink, reason);
                return if interrupt.load(Ordering::SeqCst) { 130 } else { 1 };
            }
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = scope;
        let sfx_on = ask.config.sfx;
        let mut driver = Driver::new_embedded(
            ask.config, ask.store, ask.prompt, gev_ai::context::HostPromptKind::Cli, ask.logging,
        );
        driver.enable_embedded_cli_edits();
        if let Some(submit) = ask.schedule {
            driver
                .attach_schedule_submitter(submit)
                .expect("new one-shot session");
        }
        let mut turn = Turn::default();
        turn.sfx = crate::sfx::Sfx::new(sfx_on);
        let mut quiet_display = live::QuietDisplay::default();
        let quiet = ask.quiet;
        let Turn { captured, failed, interrupted, sfx: turn_sfx } = &mut turn;
        let result = catch_unwind(AssertUnwindSafe(|| {
            driver.drive_shell(
                ask.question,
                ask.message,
                ask.target,
                sink.as_ref(),
                || interrupt.load(Ordering::SeqCst),
                |event| {
                    note_status(&event, failed, interrupted);
                    if quiet {
                        note_quiet_event(&event)
                    } else {
                        note_event(sink.as_ref(), &event)
                    }
                },
                |_| {},
                |batch, session| {
                    for outcome in batch {
                        turn_sfx.observe(outcome);
                    }
                    captured.apply(batch, session, if quiet { None } else { sink.as_ref() }, None, None, quiet.then_some(&mut quiet_display))
                },
            );
        }));
        let retired = catch_unwind(AssertUnwindSafe(|| driver.cancel()));
        turn.failed |= result.is_err() || retired.is_err();
        if let Some(live) = live {
            live.finish();
        }
        driver.finish_recording(sink, None, diagnostics::FlushWindow(Instant::now()));
        let recorded_session = driver.recorded_session_id();
        let code = deliver(turn.captured.answer.committed(), turn.failed, true, turn.interrupted, interrupt, output, ask.raw);
        if quiet {
            eprintln!("{}", quiet_display.receipt_line(code == 0, std::time::SystemTime::now()));
        }
        turn.sfx.finish(code == 0, turn.interrupted, true);
        crate::recording::print_resume_hint(recorded_session.as_deref());
        code
    }
}

fn note_event(sink: Option<&diagnostics::Diagnostics>, event: &Event) -> bool {
    if let Some(sink) = sink {
        match event {
            Event::Diagnostic(text) => sink.submit(&format!("{text}\n")),
            Event::Failed(text) => sink.submit(&format!("gev: {text}\n")),
            Event::Cancelled => sink.submit("gev: cancelled\n"),
            Event::TimedOut => sink.submit("gev: the non-execution time limit was reached\n"),
            _ => {}
        }
    }
    true
}

/// Quiet mode keeps only failures on stderr; progress, notices and
/// diagnostics are suppressed and the receipt line closes the turn.
fn note_quiet_event(event: &Event) -> bool {
    match event {
        Event::Failed(text) => eprintln!("gev: {text}"),
        Event::Cancelled => eprintln!("gev: cancelled"),
        Event::TimedOut => eprintln!("gev: the non-execution time limit was reached"),
        Event::Engine(Outcome::Disconnected) => {
            eprintln!("gev: the provider request ended unexpectedly")
        }
        _ => {}
    }
    true
}

struct Turn {
    captured: Captured,
    failed: bool,
    interrupted: bool,
    sfx: crate::sfx::Sfx,
}

impl Default for Turn {
    fn default() -> Self {
        Turn {
            captured: Captured::default(),
            failed: false,
            interrupted: false,
            sfx: crate::sfx::Sfx::new(false),
        }
    }
}

fn note_status(event: &Event, failed: &mut bool, interrupted: &mut bool) {
    *failed |= matches!(event, Event::Failed(_) | Event::TimedOut | Event::Engine(Outcome::Disconnected));
    *interrupted |= matches!(event, Event::Cancelled);
}

#[derive(Default)]
struct Captured {
    answer: AnswerSink,
    commands: Vec<RetirementSummary>,
}

impl Captured {
    fn apply(
        &mut self,
        batch: &[Outcome],
        session: &Session,
        sink: Option<&diagnostics::Diagnostics>,
        live: Option<&live::Live>,
        mut plain: Option<&mut live::PlainDisplay>,
        mut quiet: Option<&mut live::QuietDisplay>,
    ) {
        for outcome in batch {
            self.answer.apply(outcome);
            if let Outcome::ScheduleAccepted(receipt) = outcome {
                if quiet.is_none() {
                    let line = format!("gev: {receipt}");
                    if let Some(live) = live {
                        let _ = live.writer().write_all(format!("{line}\n").as_bytes());
                    } else {
                        eprintln!("{line}");
                    }
                }
            }
            if let Outcome::ExecutionCompleted { execution_id, .. } = outcome {
                if let Some(facts) = session.retirement_summary_for(*execution_id) {
                    self.commands.push(facts);
                }
            }
        }
        if let Some(quiet) = quiet.as_deref_mut() {
            quiet.set_log_path_from_session(session);
            for outcome in batch {
                quiet.observe_outcome(outcome);
            }
        } else if let Some(live) = live {
            live.apply_batch(batch, session);
        } else if let Some(plain) = plain.as_deref_mut() {
            plain.set_log_path_from_session(session);
            let mut text = String::new();
            for outcome in batch {
                for line in plain.observe_outcome(outcome) {
                    text.push_str(&line);
                    text.push('\n');
                }
            }
            if !text.is_empty() {
                if let Some(sink) = sink {
                    sink.submit(&text);
                } else {
                    eprint!("{text}");
                }
            }
        }
        if let Some(sink) = sink {
            sink.shell_batch(batch, session, live.is_some());
        }
    }
}

fn deliver(
    answer: Option<&str>,
    failed: bool,
    clean: bool,
    interrupted: bool,
    interrupt: &AtomicBool,
    mut output: impl Write,
    raw: bool,
) -> i32 {
    let rendered = answer.map(|s| {
        crate::render::render_answer(
            s,
            &crate::render::Gate::from_env(if raw {
                crate::render::RenderMode::Never
            } else {
                crate::render::RenderMode::Auto
            }),
        )
    });
    let delivered = rendered.as_deref().is_some_and(|s| {
        output.write_all(s.as_bytes()).is_ok()
            && (s.ends_with('\n') || output.write_all(b"\n").is_ok())
            && output.flush().is_ok()
    });
    if !clean {
        3
    } else if interrupted || interrupt.load(Ordering::SeqCst) {
        130
    } else if !delivered || failed {
        1
    } else {
        0
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) struct EmbeddedOwner {
    executor: Option<Arc<PlatformExecutor>>,
    driver: Driver,
    attached: bool,
    turn: Turn,
    generation: u64,
    retiring: bool,
    diagnostics: Option<diagnostics::Diagnostics>,
    live: Option<live::Live>,
    plain: live::PlainDisplay,
    quiet: bool,
    quiet_display: live::QuietDisplay,
    report: bool,
    sfx_on: bool,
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
        Self::bind_session(None, config, store, prompt, logging)
    }

    fn bind_session(
        session: Option<Session>,
        config: gev_ai::client::AiConfig,
        store: Option<crate::Store>,
        prompt: &str,
        logging: Setting,
    ) -> Result<Self, String> {
        Self::bind_session_with_shell(session, config, store, prompt, logging, true)
    }

    fn bind_session_with_shell(
        session: Option<Session>,
        config: gev_ai::client::AiConfig,
        store: Option<crate::Store>,
        prompt: &str,
        logging: Setting,
        shell: bool,
    ) -> Result<Self, String> {
        let mut plain = live::PlainDisplay::new(
            &config.provider_name,
            &config.model,
            config.context_window,
        );
        plain.set_turn_summary(config.turn_summary);
        plain.set_edit_diff(config.edit_diff);
        let sfx_on = config.sfx;
        let driver = match session {
            Some(session) => Driver::new_embedded_with_session(
                session,
                config,
                store,
                prompt,
                gev_ai::context::HostPromptKind::Cli,
                logging,
            ),
            None => Driver::new_embedded(
                config,
                store,
                prompt,
                gev_ai::context::HostPromptKind::Cli,
                logging,
            ),
        };
        let executor = if shell {
            // Unix registries are instance-local. A second factory invocation
            // would silently reopen admission after process shutdown.
            #[cfg(unix)]
            {
                static CLAIMED: AtomicBool = AtomicBool::new(false);
                if CLAIMED.swap(true, Ordering::SeqCst) {
                    return Err("embedded process owner already claimed".into());
                }
            }
            Some(platform_executor()?)
        } else {
            None
        };
        Ok(Self {
            executor,
            driver,
            attached: false,
            turn: Turn::default(),
            generation: 0,
            retiring: false,
            diagnostics: None,
            live: None,
            plain,
            quiet: false,
            quiet_display: live::QuietDisplay::default(),
            report: false,
            sfx_on,
        })
    }

    fn run_one(
        ask: ShellAsk<'_>,
        scope: Option<ExecScope>,
        interrupt: &AtomicBool,
        sink: Option<diagnostics::Diagnostics>,
        live: Option<live::Live>,
    ) -> Result<Completion, (Option<diagnostics::Diagnostics>, Option<live::Live>, String)> {
        let mut owner = match Self::bind(ask.config, ask.store, ask.prompt, ask.logging) {
            Ok(owner) => owner,
            // The platform factories return fixed registry failure labels.
            Err(reason) => return Err((sink, live, format!("gev: could not bind the embedded shell owner: {reason}\n"))),
        };
        owner.driver.enable_embedded_cli_edits();
        owner.live = live;
        owner.quiet = ask.quiet;
        owner.report = true;
        let quiet = ask.quiet;
        Ok(owner.run_bound(interrupt, sink, |owner| {
            if let Some(submit) = ask.schedule {
                owner
                    .driver
                    .attach_schedule_submitter(submit)
                    .map_err(|_| "schedule submitter attachment refused")?;
            }
            if let Some(scope) = &scope {
                owner.driver.attach_exec_scope(scope.clone())
                    .map_err(|_| "embedded shell scope attachment refused")?;
            }
            owner.drive(
                owner.generation, ask.question, ask.message, ask.target, interrupt,
                |sink, event| {
                    if quiet {
                        note_quiet_event(event)
                    } else {
                        note_event(sink, event)
                    }
                },
                |_| {},
            )
        }))
    }

    #[cfg(test)]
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
            if let Some(executor) = &self.executor {
                let attached: Arc<dyn ShellExecutor> = executor.clone();
                self.driver
                    .attach_shell_executor(attached)
                    .map_err(|_| "embedded shell executor attachment refused")?;
                self.attached = true;
                #[cfg(test)]
                assert!(self
                    .driver
                    .test_session()
                    .attached_to(&(executor.clone() as Arc<dyn ShellExecutor>)));
            }
            operation(&mut self)
        }));
        if self.report {
            if let (Some(sink), Ok(Err(reason))) = (&self.diagnostics, &result) {
                sink.submit(&format!("gev: {reason}\n"));
            }
        }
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

    #[cfg(test)]
    fn reusable(&mut self) -> bool {
        self.attached
            && self.generation != u64::MAX
            && !self.driver.active_turn()
            && self.driver.hold().is_none()
            && !self.driver.retirement_pending()
            && self.pending_deposit_authorities() == Ok(0)
            && !self.resources().iter().any(|r| r.charged)
    }

    #[cfg(test)]
    fn resume(&mut self) -> bool {
        if !self.reusable() {
            return false;
        }
        self.retiring = false;
        true
    }

    #[cfg(test)]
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
        if let Some(executor) = &self.executor {
            fresh
                .attach_shell_executor(executor.clone())
                .map_err(|e| e.to_string())?;
        }
        self.driver.seal_recording();
        self.driver = fresh;
        self.retiring = false;
        Ok(())
    }

    #[cfg(test)]
    fn cancel_execution(&mut self, generation: u64, id: gev_ai::exec::ExecutionId) -> bool {
        generation == self.generation && !self.retiring && self.driver.cancel_execution(id)
    }

    fn drive(
        &mut self,
        generation: u64,
        question: &str,
        message: String,
        target: &gev_ai::ailog::TargetInfo,
        interrupt: &AtomicBool,
        mut emit: impl FnMut(Option<&diagnostics::Diagnostics>, &Event) -> bool,
        observe: impl FnMut(crate::session_driver::Boundary),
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
        self.turn.sfx = crate::sfx::Sfx::new(self.sfx_on);
        self.quiet_display.begin_turn();
        let Turn { captured, failed, interrupted, sfx: turn_sfx } = &mut self.turn;
        let sink = self.diagnostics.as_ref();
        let report = sink.filter(|_| self.report && !self.quiet);
        let live = self.live.as_ref();
        let mut plain =
            (self.report && live.is_none() && !self.quiet).then_some(&mut self.plain);
        let mut quiet = self.quiet.then_some(&mut self.quiet_display);
        self.driver.drive_shell(
            question,
            message,
            target,
            sink,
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
                note_status(&event, failed, interrupted);
                let delivered = emit(report, &event);
                *failed |= !delivered;
                if !delivered || matches!(event, Event::TimedOut | Event::Cancelled) {
                    invalidate();
                }
                delivered
            },
            observe,
            |batch, session| {
                for outcome in batch {
                    turn_sfx.observe(outcome);
                }
                captured.apply(batch, session, report, live, plain.as_deref_mut(), quiet.as_deref_mut())
            },
        );
        if self.retiring {
            self.driver.cancel();
        }
        Ok(())
    }

    pub(crate) fn resources(&self) -> Vec<ResourceStatus> {
        self.executor
            .as_ref()
            .map_or_else(Vec::new, |executor| executor.resources())
    }

    fn failures(&self) -> Vec<gev_ai::exec::ExecutorFailure> {
        self.executor.as_ref().map_or_else(Vec::new, |executor| {
            gev_ai::exec::executor_failures(&(executor.clone() as Arc<dyn ShellExecutor>))
        })
    }

    pub(crate) fn pending_deposit_authorities(&self) -> Result<usize, String> {
        match &self.executor {
            Some(executor) => executor.pending_deposit_authorities(),
            None => Ok(0),
        }
    }
}

/// Reusable process owner for the continuous-chat loop (`gev pro` and
/// `gev session resume`). One owner, one Session and (when shell is
/// enabled) one executor span every turn; only the final `finish` shuts
/// the executor down and seals recording. Per-turn output is written
/// synchronously so prompts follow each turn's rendered summary.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) struct ShellChat {
    owner: EmbeddedOwner,
    provider: String,
    model: String,
    context_window: Option<u64>,
    reasoning_lines: u64,
    reasoning_keep: bool,
    turn_summary: bool,
    edit_diff: gev_ai::client::EditDiff,
    context_management: bool,
    collapse_trigger_percent: u64,
    next_turn: u64,
    quiet: bool,
}

/// Display number for the next chat turn: one past the last committed
/// turn, so a resumed session continues its numbering.
fn next_display_turn(committed_turns: u64) -> u64 {
    committed_turns + 1
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl ShellChat {
    pub(crate) fn start(
        session: Option<Session>,
        config: gev_ai::client::AiConfig,
        store: Option<crate::Store>,
        prompt: &str,
        logging: Setting,
        shell: bool,
        scope: Option<ExecScope>,
        schedule: Option<gev_ai::schedule::ScheduleSubmitter>,
        quiet: bool,
        recording_extra: Option<serde_json::Value>,
    ) -> Result<Self, String> {
        let provider = config.provider_name.clone();
        let model = config.model.clone();
        let context_window = config.context_window;
        let reasoning_lines = config.reasoning_lines;
        let reasoning_keep = config.reasoning_keep;
        let turn_summary = config.turn_summary;
        let edit_diff = config.edit_diff;
        let context_management = config.context_management.is_enabled();
        let collapse_trigger_percent = config.collapse_trigger_percent;
        let next_turn = next_display_turn(session.as_ref().map_or(0, Session::turn_seq));
        let mut owner = EmbeddedOwner::bind_session_with_shell(
            session, config, store, prompt, logging, shell,
        )?;
        if let Some(extra) = recording_extra {
            owner.driver.set_recording_extra(extra);
        }
        owner.driver.enable_embedded_cli_edits();
        owner.report = true;
        owner.quiet = quiet;
        owner.diagnostics = None;
        owner.live = None;
        if let Some(executor) = &owner.executor {
            let attached: Arc<dyn ShellExecutor> = executor.clone();
            owner
                .driver
                .attach_shell_executor(attached)
                .map_err(|_| "embedded shell executor attachment refused".to_string())?;
        }
        owner.attached = true;
        if let Some(scope) = scope {
            owner
                .driver
                .attach_exec_scope(scope)
                .map_err(|_| "embedded shell scope attachment refused".to_string())?;
        }
        if let Some(submit) = schedule {
            owner
                .driver
                .attach_schedule_submitter(submit)
                .map_err(|_| "schedule submitter attachment refused".to_string())?;
        }
        Ok(Self {
            owner,
            provider,
            model,
            context_window,
            reasoning_lines,
            reasoning_keep,
            turn_summary,
            edit_diff,
            context_management,
            collapse_trigger_percent,
            next_turn,
            quiet,
        })
    }

    pub(crate) fn run_turn(
        &mut self,
        question: &str,
        message: String,
        target: &TargetInfo,
        interrupt: &AtomicBool,
    ) -> Result<Option<String>, &'static str> {
        if self.owner.retiring {
            let clear = !self.owner.driver.active_turn()
                && self.owner.driver.hold().is_none()
                && !self.owner.driver.retirement_pending()
                && self.owner.pending_deposit_authorities() == Ok(0)
                && !self.owner.resources().iter().any(|resource| resource.charged);
            if clear {
                self.owner.retiring = false;
            } else {
                return Err("embedded session unavailable after cancellation");
            }
        }
        self.owner.turn = Turn::default();
        // Mirror the one-shot display: a fresh Live per turn, finished
        // before the answer and prompt return. On a non-terminal stderr
        // Live::start is None and drive falls back to PlainDisplay.
        let live = if self.quiet { None } else { live::Live::start() };
        let live_active = live.is_some();
        let quiet = self.quiet;
        if let Some(live) = &live {
            live.ask_started(
                self.next_turn,
                &self.provider,
                &self.model,
                self.context_window,
                self.reasoning_lines,
                self.reasoning_keep,
                self.turn_summary,
                self.edit_diff,
                self.context_management,
                self.collapse_trigger_percent,
            );
            self.owner.diagnostics = diagnostics::Diagnostics::start(live.writer()).ok();
        }
        self.next_turn += 1;
        self.owner.live = live;
        let owner = &mut self.owner;
        let generation = owner.generation;
        let result = owner.drive(
            generation,
            question,
            message,
            target,
            interrupt,
            |sink, event| {
                if quiet {
                    return note_quiet_event(event);
                }
                if live_active {
                    // Notices reach the live frame through diagnostics
                    // (shell_batch) and note_event, as in one-shot;
                    // direct eprintln would corrupt the dynamic lines.
                    return note_event(sink, event);
                }
                match event {
                    Event::Engine(Outcome::Notice(text)) => eprintln!("gev: {text}"),
                    Event::Diagnostic(text) => eprintln!("{text}"),
                    Event::Failed(text) => eprintln!("gev: {text}"),
                    Event::Cancelled => eprintln!("gev: cancelled"),
                    Event::TimedOut => eprintln!("gev: the non-execution time limit was reached"),
                    Event::Engine(Outcome::Disconnected) => {
                        eprintln!("gev: the provider request ended unexpectedly")
                    }
                    Event::Engine(Outcome::ExecutionRefused { execution_id, reason }) => {
                        eprintln!("gev: shell execution {} refused: {reason}", execution_id.0)
                    }
                    _ => {}
                }
                true
            },
            |_| {},
        );
        if let Some(sink) = owner.diagnostics.take() {
            let window = diagnostics::FlushWindow(Instant::now());
            if let Some(receipt) = sink.begin_close(None) {
                receipt.wait(window.remaining());
            }
        }
        if let Some(live) = owner.live.take() {
            live.finish();
        }
        if quiet {
            let success = result.is_ok()
                && owner.turn.captured.answer.committed().is_some()
                && !owner.turn.failed;
            eprintln!(
                "{}",
                owner
                    .quiet_display
                    .receipt_line(success, std::time::SystemTime::now())
            );
        }
        result?;
        let answered = owner.turn.captured.answer.committed().is_some();
        let success = answered && !owner.turn.failed;
        let interrupted = owner.turn.interrupted;
        owner.turn.sfx.finish(success, interrupted, false);
        Ok(owner.turn.captured.answer.committed().map(str::to_owned))
    }

    pub(crate) fn finish(self, interrupt: &AtomicBool) -> i32 {
        let recorded_session = self.owner.driver.recorded_session_id();
        let _ = self.owner.finish(interrupt, Instant::now());
        crate::recording::print_resume_hint(recorded_session.as_deref());
        0
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
#[path = "../tests/support/se3_cases.rs"]
pub(crate) mod cases;

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn chat_display_turn_continues_resumed_numbering() {
        assert_eq!(next_display_turn(0), 1);
        assert_eq!(next_display_turn(3), 4);
    }
    use gev_ai::client::AiConfig;

    pub(crate) fn replacement(
        cfg: AiConfig,
        store: Option<crate::Store>,
        target: &gev_ai::ailog::TargetInfo,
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
            let pinned = Arc::downgrade(owner.executor.as_ref().unwrap());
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
                        &stop,
                        |_, event| {
                            !matches!(
                                event,
                                Event::Engine(Outcome::AnswerCompleted {
                                    disposition: AnswerDisposition::ToolBatch,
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
                        &stop,
                        |_, _| panic!("retired generation delivered"),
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
                assert!(Arc::ptr_eq(owner.executor.as_ref().unwrap(), &pinned.upgrade().unwrap()));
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
                let executor = Arc::downgrade(owner.executor.as_ref().unwrap());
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
                assert!(Arc::ptr_eq(owner.executor.as_ref().unwrap(), &executor.upgrade().unwrap()));
                assert!(!owner.cancel_execution(epoch, gev_ai::exec::ExecutionId(1)));
                assert!(owner
                    .driver
                    .test_session()
                    .attached_to(&(owner.executor.clone().unwrap() as Arc<dyn ShellExecutor>)));
                completed = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(completed && result.health.clean());
    }
}
