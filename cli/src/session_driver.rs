//! The CLI's one-shot session policy, shared by both execution modes.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gev_ai::ailog::TargetInfo;
use gev_ai::client::{AiConfig, ChatMessage};
use gev_ai::session::{
    AnswerSink, DispatchDescription, ExecutionTransition, Outcome, RequestSnapshot, SendOutcome, Session,
};
use serde::{Deserialize, Serialize};

use crate::Store;
use crate::diagnostics::{Diagnostics, FlushWindow};
use crate::recording::{FinalIo, Recording, Setting};

#[cfg(test)]
#[path = "session_driver/budget_tests.rs"]
mod budget_tests;

#[cfg(test)]
pub(crate) const TURN_TIMEOUT: Duration = Duration::from_secs(300);

struct NonExecutionBudget {
    remaining: Duration,
    charging_since: Option<Instant>,
}

impl NonExecutionBudget {
    fn new(start: Instant, remaining: Duration) -> Self {
        Self { remaining, charging_since: Some(start) }
    }

    fn reconcile(&mut self, transition: Option<ExecutionTransition>) {
        match transition {
            Some(ExecutionTransition::Installed(installed)) => {
                if let Some(start) = self.charging_since.take() {
                    self.remaining = self.remaining.saturating_sub(installed.saturating_duration_since(start));
                }
            }
            Some(ExecutionTransition::Consumed(consumed)) => self.charging_since = Some(consumed),
            None => {}
        }
    }

    fn expired(&self, now: Instant) -> bool {
        self.remaining <= self.charging_since.map_or(Duration::ZERO, |start| now.saturating_duration_since(start))
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) enum LogSetting {
    Off,
    MissingDirectory,
    Directory { path: PathBuf, label: String },
}

impl LogSetting {
    pub(crate) fn resolve(enabled: bool, configured: Option<&str>) -> std::io::Result<Self> {
        if !enabled {
            return Ok(Self::Off);
        }
        let Some(path) = gev_ai::ailog::resolve_log_dir(configured) else {
            return Ok(Self::MissingDirectory);
        };
        let label = path.display().to_string();
        Ok(Self::Directory {
            path: std::path::absolute(path)?,
            label,
        })
    }
}

/// The daemon protocol's event vocabulary. `Finished`
/// (consumer completion) and `Released` (execution
/// release) are synthesized by the daemon host, never
/// emitted by `Driver::drive`; see the lifecycle
/// protocol text in `daemon.rs`.
#[derive(Serialize, Deserialize)]
pub(crate) enum Event {
    Diagnostic(String),
    Dispatched,
    Engine(Outcome),
    Failed(String),
    Cancelled,
    TimedOut,
    Finished,
    Released,
}

/// Private, synchronous observations. Never serialized into daemon events.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct Boundary<'a> {
    pub ended: Option<&'a RequestSnapshot>,
    pub started: Option<RequestSnapshot>,
    pub dispatch: Option<DispatchDescription>,
}

/// Session ownership is independent of the event consumer and the transport.
pub(crate) struct Driver {
    session: Session,
    recording: Recording,
    turn_timeout: Option<Duration>,
    #[cfg(test)]
    pub(crate) timeout: Option<Duration>,
    #[cfg(test)]
    pub(crate) disconnect: bool,
    #[cfg(test)]
    pub(crate) clock: Option<Box<dyn Fn() -> Instant + Send>>,
}

impl Driver {
    pub(crate) fn new(
        cfg: AiConfig,
        store: Option<Store>,
        system_prompt: &str,
        kind: gev_ai::context::HostPromptKind,
    ) -> Self {
        Self::with_session(Session::new(), cfg, store, system_prompt, kind)
    }

    /// A driver whose session carries a host-supplied
    /// identity (PG3): the daemon mints the connection's
    /// id before the session exists, so the events sent
    /// before this driver was constructed and the
    /// session that now runs share one identity.
    pub(crate) fn new_with_id(
        cfg: AiConfig,
        store: Option<Store>,
        system_prompt: &str,
        session_id: String,
        kind: gev_ai::context::HostPromptKind,
    ) -> Self {
        Self::with_session(Session::with_id(session_id), cfg, store, system_prompt, kind)
    }

    fn with_session(
        mut session: Session,
        cfg: AiConfig,
        store: Option<Store>,
        system_prompt: &str,
        kind: gev_ai::context::HostPromptKind,
    ) -> Self {
        let turn_timeout = (cfg.turn_timeout_s > 0)
            .then(|| Duration::from_secs(cfg.turn_timeout_s));
        session.set_config(cfg);
        session.set_host_prompt(system_prompt.to_string(), kind);
        if let Some(store) = store {
            session.attach_store(store);
        }
        Self {
            session,
            recording: Recording::new(Setting::Off),
            turn_timeout,
            #[cfg(test)]
            timeout: None,
            #[cfg(test)]
            disconnect: false,
            #[cfg(test)]
            clock: None,
        }
    }

    pub(crate) fn new_embedded(
        cfg: AiConfig,
        store: Option<Store>,
        system_prompt: &str,
        kind: gev_ai::context::HostPromptKind,
        setting: Setting,
    ) -> Self {
        let mut driver = Self::new(cfg, store, system_prompt, kind);
        driver.recording = Recording::new(setting);
        driver
    }

    pub(crate) fn new_embedded_with_id(
        cfg: AiConfig,
        store: Option<Store>,
        system_prompt: &str,
        session_id: String,
        kind: gev_ai::context::HostPromptKind,
        setting: Setting,
    ) -> Self {
        let mut driver = Self::with_session(
            Session::with_id(session_id),
            cfg,
            store,
            system_prompt,
            kind,
        );
        driver.recording = Recording::new(setting);
        driver
    }

    /// A driver over an existing (resumed or retained) Session for the
    /// continuous chat loop, with a resolved recording setting or Off when
    /// the caller already attached a logger to the session directory.
    pub(crate) fn new_embedded_with_session(
        session: Session,
        cfg: AiConfig,
        store: Option<Store>,
        system_prompt: &str,
        kind: gev_ai::context::HostPromptKind,
        setting: Setting,
    ) -> Self {
        let mut driver = Self::with_session(session, cfg, store, system_prompt, kind);
        driver.recording = Recording::new(setting);
        driver
    }

    pub(crate) fn finish_recording(
        &mut self,
        sink: Option<Diagnostics>,
        warning: Option<String>,
        window: FlushWindow,
    ) -> FinalIo {
        self.recording.finish(&self.session, sink, warning, window)
    }

    pub(crate) fn set_recording_extra(&mut self, extra: serde_json::Value) {
        self.recording.set_extra(extra);
    }

    pub(crate) fn set_host_prompt(
        &mut self,
        content: String,
        kind: gev_ai::context::HostPromptKind,
    ) {
        self.session.set_host_prompt(content, kind);
    }

    pub(crate) fn set_job_metadata(&mut self, job: gev_ai::session::state::PersistedJobMeta) {
        self.session.set_job_metadata(job);
    }

    pub(crate) fn set_job_run_state(
        &mut self,
        run_state: &str,
        incomplete: bool,
        recording_error: Option<String>,
    ) {
        self.session
            .set_job_run_state(run_state, incomplete, recording_error);
    }

    pub(crate) fn attach_recording_required(
        &mut self,
        sink: Option<&Diagnostics>,
    ) -> Result<(), String> {
        self.recording.set_allow_unresolved_key();
        self.recording.attach_required(&mut self.session, sink)
    }

    pub(crate) fn save_session_state(&mut self) -> Result<(), String> {
        self.session.save_state()
    }

    #[cfg(test)]
    pub(crate) fn seal_recording(&self) {
        self.recording.seal();
    }

    pub(crate) fn recording_logger(&self) -> Option<&gev_ai::ailog::AiLogger> {
        self.session.logger().map(|logger| logger.as_ref())
    }

    /// The recorded session's real id when a logger is attached; `None`
    /// when this invocation was unrecorded.
    pub(crate) fn recorded_session_id(&self) -> Option<String> {
        self.session.logger().map(|logger| logger.session_id().to_string())
    }

    /// A driver over a session the host retained from an
    /// earlier turn (PG4): the session keeps its identity,
    /// history, turn sequence, and logger; the freshly
    /// resolved configuration and the host system prompt
    /// are installed for this turn, exactly as for a new
    /// session.
    pub(crate) fn from_session(
        session: Session,
        cfg: AiConfig,
        store: Option<Store>,
        system_prompt: &str,
        kind: gev_ai::context::HostPromptKind,
    ) -> Self {
        Self::with_session(session, cfg, store, system_prompt, kind)
    }

    /// Hand the session back to its host (PG4 retention):
    /// the inverse of `from_session`. The caller must
    /// have waited for the request worker first, so the
    /// session changes hands with no turn in flight.
    pub(crate) fn into_session(self) -> Session {
        self.session
    }

    /// How many turns this session has committed across
    /// its whole lifetime (PG4: a created session is
    /// retained only once this is non-zero).
    pub(crate) fn committed_turns(&self) -> u64 {
        self.session.turn_seq()
    }

    /// The executing session's active turn identity, or
    /// the identity its next turn will carry before one
    /// is committed.
    pub(crate) fn turn_id(&self) -> String {
        self.session
            .turn_id()
            .unwrap_or_else(|| self.session.next_turn_id())
    }

    /// Reserve the session's next turn identity for a
    /// turn whose identity must be fixed before it can
    /// commit (PG5 amendment D1′: detached execution
    /// registration). See `Session::reserve_turn_id`.
    pub(crate) fn reserve_turn_id(&mut self) -> String {
        self.session.reserve_turn_id()
    }

    /// Abandon a pending turn reservation after the
    /// reserving turn ended without committing (PG5
    /// amendment D1′). See
    /// `Session::abandon_turn_reservation`.
    pub(crate) fn abandon_turn_reservation(&mut self) {
        self.session.abandon_turn_reservation();
    }

    pub(crate) fn drive(
        &mut self,
        question: &str,
        first_message: String,
        target: &TargetInfo,
        logging: &LogSetting,
        cancelled: impl FnMut() -> bool,
        emit: impl FnMut(Event) -> bool,
    ) {
        self.drive_observed(
            question,
            first_message,
            target,
            logging,
            cancelled,
            emit,
            |_| {},
        );
    }

    pub(crate) fn drive_observed(
        &mut self,
        question: &str,
        first_message: String,
        target: &TargetInfo,
        logging: &LogSetting,
        cancelled: impl FnMut() -> bool,
        emit: impl FnMut(Event) -> bool,
        observe: impl FnMut(Boundary),
    ) {
        self.drive_capturing(question, first_message, target, logging, cancelled, emit, observe, |_, _| {});
    }

    pub(crate) fn drive_capturing(
        &mut self,
        question: &str,
        first_message: String,
        target: &TargetInfo,
        logging: &LogSetting,
        cancelled: impl FnMut() -> bool,
        emit: impl FnMut(Event) -> bool,
        observe: impl FnMut(Boundary),
        capture: impl FnMut(&[Outcome], &Session),
    ) {
        self.drive_inner(question, first_message, target, Some(logging), None, false, cancelled, emit, observe, capture);
    }

    pub(crate) fn drive_embedded(
        &mut self,
        question: &str,
        first_message: String,
        target: &TargetInfo,
        sink: Option<&Diagnostics>,
        cancelled: impl FnMut() -> bool,
        emit: impl FnMut(Event) -> bool,
        observe: impl FnMut(Boundary),
        capture: impl FnMut(&[Outcome], &Session),
    ) {
        self.drive_inner(question, first_message, target, None, sink, false, cancelled, emit, observe, capture);
    }

    pub(crate) fn drive_shell(
        &mut self,
        question: &str,
        first_message: String,
        target: &TargetInfo,
        sink: Option<&Diagnostics>,
        cancelled: impl FnMut() -> bool,
        emit: impl FnMut(Event) -> bool,
        observe: impl FnMut(Boundary),
        capture: impl FnMut(&[Outcome], &Session),
    ) {
        self.drive_inner(question, first_message, target, None, sink, true, cancelled, emit, observe, capture);
    }

    /// Recorded daemon job turns use the embedded Recording path (the job
    /// already attached it before starting) with the shell-aware budget.
    pub(crate) fn drive_recorded_shell(
        &mut self,
        question: &str,
        first_message: String,
        target: &TargetInfo,
        cancelled: impl FnMut() -> bool,
        emit: impl FnMut(Event) -> bool,
        observe: impl FnMut(Boundary),
    ) {
        self.drive_inner(
            question,
            first_message,
            target,
            None,
            None,
            true,
            cancelled,
            emit,
            observe,
            |_, _| {},
        );
    }

    /// Daemon shell turns keep the connection's legacy research-logging
    /// setting while using the shell-aware non-execution time budget.
    pub(crate) fn drive_daemon_shell(
        &mut self,
        question: &str,
        first_message: String,
        target: &TargetInfo,
        logging: &LogSetting,
        cancelled: impl FnMut() -> bool,
        emit: impl FnMut(Event) -> bool,
        observe: impl FnMut(Boundary),
    ) {
        self.drive_inner(
            question,
            first_message,
            target,
            Some(logging),
            None,
            true,
            cancelled,
            emit,
            observe,
            |_, _| {},
        );
    }

    fn drive_inner(
        &mut self,
        question: &str,
        first_message: String,
        target: &TargetInfo,
        legacy: Option<&LogSetting>,
        sink: Option<&Diagnostics>,
        shell: bool,
        mut cancelled: impl FnMut() -> bool,
        mut emit: impl FnMut(Event) -> bool,
        mut observe: impl FnMut(Boundary),
        mut capture: impl FnMut(&[Outcome], &Session),
    ) {
        #[cfg(test)]
        let timeout = self.timeout.or(self.turn_timeout);
        #[cfg(not(test))]
        let timeout = self.turn_timeout;
        let mut budget = if shell {
            timeout.map(|timeout| NonExecutionBudget::new(self.now(), timeout))
        } else {
            None
        };
        if cancelled() {
            // A cancellation observed before the drive
            // begins (a preset cancel) is an explicit
            // outcome, exactly as one observed mid-drive
            // (PG5 amendment D2′): never a silent return.
            emit(Event::Cancelled);
            return;
        }
        // A retained session (PG4) keeps the logger its
        // first logged turn attached — one log per
        // session, spanning all its turns — so attach
        // only when the session has none. A fresh session
        // never has one here, so one-shot behavior is
        // unchanged.
        if let Some(logging) = legacy {
            if self.session.logger().is_none() {
                if let Some(note) = crate::attach_cli_logger(&mut self.session, logging) {
                    if !emit(Event::Diagnostic(note)) {
                        return;
                    }
                }
            }
        } else {
            self.recording.attach(&mut self.session, sink);
        }
        let messages = vec![ChatMessage::user(first_message)];
        if self.check_shell_stop(budget.as_ref(), &mut cancelled, &mut emit, &mut observe) {
            return;
        }
        let mut outcome = self.session.send(question, messages.clone(), target);
        if let SendOutcome::CapWarning { est_tokens } = outcome {
            if self.check_shell_stop(budget.as_ref(), &mut cancelled, &mut emit, &mut observe) {
                return;
            }
            if !emit(Event::Diagnostic(format!(
                "gev: the request is estimated at {est_tokens} tokens, over the soft cap — sending"
            ))) {
                return;
            }
            if cancelled() {
                emit(Event::Cancelled);
                return;
            }
            if self.check_shell_stop(budget.as_ref(), &mut cancelled, &mut emit, &mut observe) {
                return;
            }
            outcome = self.session.send(question, messages, target);
        }
        match outcome {
            SendOutcome::Dispatched => {}
            SendOutcome::Refused(refusal) => {
                if !self.check_shell_stop(budget.as_ref(), &mut cancelled, &mut emit, &mut observe) {
                    emit(Event::Failed(crate::refusal_text(refusal)));
                }
                return;
            }
            SendOutcome::CapWarning { .. } => {
                emit(Event::Failed(
                    "the request is over the soft cap and was not sent".into(),
                ));
                return;
            }
        }
        observe(Boundary {
            ended: None,
            started: self.session.current_request(),
            dispatch: None,
        });
        if !emit(Event::Dispatched) {
            self.cancel_observed(&mut observe);
            return;
        }

        #[cfg(test)]
        if self.disconnect { self.session.disconnect_fixture(); }
        let deadline = timeout.map(|timeout| (self.now(), timeout));
        loop {
            if cancelled() {
                self.cancel_observed(&mut observe);
                emit(Event::Cancelled);
                return;
            }
            if budget.as_ref().is_some_and(|time| time.expired(self.now())) {
                self.cancel_observed(&mut observe);
                emit(if cancelled() { Event::Cancelled } else { Event::TimedOut });
                return;
            }
            let mut ended = false;
            let before = self.session.request_ordinal();
            let streaming = self.session.streaming();
            let batch = self.session.poll();
            if let Some(budget) = &mut budget {
                budget.reconcile(self.session.execution_transition());
            }
            let after = self.session.request_ordinal();
            debug_assert!(after == before || after == before + 1);
            let started = after != before;
            let completed = streaming && (started || !self.session.streaming());
            let boundary = (completed || started).then(|| Boundary {
                ended: completed.then(|| self.session.last_request()).flatten(),
                started: started.then(|| self.session.current_request()).flatten(),
                dispatch: self.session.live_dispatch(),
            });
            // Preserve the full poll batch, including a committed answer and
            // the end/start pair, before cancellation or fallible emission.
            capture(&batch, &self.session);
            let interrupted = if shell { cancelled() } else { self.active_turn() && cancelled() };
            if let Some(boundary) = boundary { observe(boundary); }
            // The sole mutable poll may have installed a worker or committed
            // a redispatch while the host was interrupted. Retire that work
            // before engine delivery or another poll (but never edit a closed turn).
            if interrupted {
                self.cancel_observed(&mut observe);
                emit(Event::Cancelled);
                return;
            }
            if self.check_shell_stop(budget.as_ref(), &mut cancelled, &mut emit, &mut observe) {
                return;
            }
            self.recording.sample(&self.session, sink);
            for outcome in batch {
                ended |= matches!(outcome, Outcome::TurnEnded);
                if !emit(Event::Engine(outcome)) {
                    self.cancel_observed(&mut observe);
                    return;
                }
            }
            if self.check_shell_stop(budget.as_ref(), &mut cancelled, &mut emit, &mut observe) || ended {
                return;
            }
            if !shell
                && deadline.is_some_and(|(start, timeout)| {
                    self.now().saturating_duration_since(start) >= timeout
                })
            {
                emit(Event::TimedOut);
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn check_shell_stop(
        &mut self,
        budget: Option<&NonExecutionBudget>,
        cancelled: &mut impl FnMut() -> bool,
        emit: &mut impl FnMut(Event) -> bool,
        observe: &mut impl FnMut(Boundary),
    ) -> bool {
        let Some(budget) = budget else { return false };
        let expired = budget.expired(self.now());
        if cancelled() || expired {
            self.cancel_observed(observe);
            emit(if cancelled() { Event::Cancelled } else { Event::TimedOut });
            return true;
        }
        false
    }

    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(clock) = &self.clock {
            return clock();
        }
        Instant::now()
    }

    fn cancel_observed(&mut self, observe: &mut impl FnMut(Boundary)) {
        if !self.active_turn() { return; }
        let streaming = self.session.streaming();
        self.session.cancel();
        if streaming {
            observe(Boundary {
                ended: self.session.last_request(),
                started: None,
                dispatch: None,
            });
        }
    }

    #[cfg(test)]
    pub(crate) fn test_session(&mut self) -> &mut Session {
        &mut self.session
    }

    #[cfg(test)]
    pub(crate) fn gate_next_worker(&mut self, gate: std::sync::mpsc::Receiver<()>) {
        self.session.gate_next_worker(gate);
    }

    #[cfg(test)]
    pub(crate) fn set_recording_fault(&mut self, fault: gev_ai::ailog::RecordingFault) {
        self.recording.fault = Some(fault);
    }

    pub(crate) fn wait_for_worker(&mut self) {
        self.session.wait_for_request_worker();
    }

    pub(crate) fn cancel(&mut self) {
        if self.active_turn() { self.session.cancel(); }
    }

    pub(crate) fn active_turn(&self) -> bool {
        self.session.turn_id().is_some() || self.session.streaming()
    }

    pub(crate) fn reset(&mut self) { self.session.reset(); }
    pub(crate) fn hold(&mut self) -> Option<gev_ai::session::ExecutionHold> { self.session.execution_hold() }
    pub(crate) fn retirement_pending(&self) -> bool { self.session.executor_retirement_pending() }
    #[cfg(test)]
    pub(crate) fn cancel_execution(&mut self, id: gev_ai::exec::ExecutionId) -> bool { self.session.cancel_execution(id) }
    #[allow(dead_code)] // private lifecycle projection; no production attachment
    pub(crate) fn terminal(&self) -> Option<gev_ai::exec::RetirementSummary> { self.session.retirement_summary() }
    #[allow(dead_code)]
    pub(crate) fn reports(&self) -> Vec<gev_ai::exec::CustodyReport> { self.session.outstanding_custody() }
    #[allow(dead_code)]
    pub(crate) fn shutdown(&self, budget: Duration) -> Option<gev_ai::exec::ShutdownOutcome> { self.session.shutdown_executor(budget) }

    /// Minimal forwarding used only by the private embedded owner; production
    /// routes keep their existing Session attachment behavior in SE3-A.
    pub(crate) fn attach_shell_executor(
        &mut self,
        executor: std::sync::Arc<dyn gev_ai::exec::ShellExecutor>,
    ) -> Result<(), gev_ai::session::LoggerAttachRefusal> {
        self.session.attach_executor(executor)
    }

    pub(crate) fn enable_embedded_cli_edits(&mut self) {
        self.session.enable_embedded_cli_edits();
    }

    pub(crate) fn attach_schedule_submitter(
        &mut self,
        submit: gev_ai::schedule::ScheduleSubmitter,
    ) -> Result<(), gev_ai::session::LoggerAttachRefusal> {
        self.session.attach_schedule_submitter(submit)
    }

    pub(crate) fn protect_shell_credentials(&mut self) {
        self.session.protect_shell_credentials();
    }

    pub(crate) fn redact_provider_credentials(&self, text: &str) -> String {
        self.session.redact_provider_credentials(text)
    }

    pub(crate) fn set_execution_environment(
        &mut self,
        env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    ) {
        self.session.set_execution_environment(env);
    }

    #[allow(dead_code)]
    pub(crate) fn attach_exec_scope(
        &mut self,
        scope: gev_ai::exec::ExecScope,
    ) -> Result<(), gev_ai::session::LoggerAttachRefusal> {
        self.session.attach_exec_scope(scope)
    }
}

/// Only a final answer reaches stdout.
/// The disposition decisions — what accumulates, what a
/// completion commits or drops, which notices collect —
/// are gev-ai's shared `AnswerSink` (PG1); this type
/// keeps only the CLI's printing and failure tracking.
#[derive(Default)]
pub(crate) struct Output {
    sink: AnswerSink,
    failed: bool,
    printed_notices: usize,
}

impl Output {
    pub(crate) fn apply(&mut self, event: Event) {
        match event {
            Event::Engine(outcome) => {
                if let Outcome::Notice(text) = &outcome {
                    eprintln!("gev: {text}");
                    self.printed_notices += 1;
                }
                self.sink.apply(&outcome);
            }
            Event::Diagnostic(text) => eprintln!("{text}"),
            Event::Failed(text) => {
                eprintln!("gev: {text}");
                self.failed = true;
            }
            Event::Cancelled => {
                eprintln!("gev: cancelled");
                self.failed = true;
            }
            Event::TimedOut => {
                eprintln!("gev: the provider did not answer in time");
                self.failed = true;
            }
            // Lifecycle frames carry no output; the
            // daemon client consumes them itself.
            Event::Dispatched | Event::Finished | Event::Released => {}
        }
    }

    pub(crate) fn finish(self) -> Result<String, i32> {
        self.finish_inner(false)
    }

    /// Command generation keeps its named empty-generation failure:
    /// a response with no content is not a command, so it reports the
    /// established `no command` diagnostic rather than a generic answer
    /// failure.
    pub(crate) fn finish_command(self) -> Result<String, i32> {
        self.finish_inner(true)
    }

    fn finish_inner(self, command: bool) -> Result<String, i32> {
        if self.failed {
            return Err(1);
        }
        if let Some(answer) = self.sink.committed() {
            return Ok(answer.to_string());
        }
        let notices = self.sink.notices();
        if command
            && notices.len() == 1
            && notices[0] == "the model returned an empty answer"
        {
            eprintln!("gev: the model returned no command");
            return Err(1);
        }
        for notice in notices.iter().skip(self.printed_notices) {
            eprintln!("gev: {notice}");
        }
        if notices.is_empty() {
            eprintln!("gev: the turn ended without an answer");
        }
        Err(1)
    }
}
