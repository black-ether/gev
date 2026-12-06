//! The AI conversation session (A5b): the engine-owned
//! half of the ask lifecycle — the resolved provider
//! configuration snapshot, the conversation history (the
//! wire record), the in-flight request, the NEED loop's
//! counters, the soft-cap gate, and the research-logging
//! state group. The host (today: the viewer's ask panel)
//! owns everything rendered, typed or clicked, and
//! everything host-shaped: it resolves the configuration
//! and hands it in (`set_config`), creates the research
//! logger and attaches it (`attach_logger`), assembles
//! each send's message list with its own context
//! gatherers, and drives the in-flight request's event
//! drain until A5c moves that in too.
//!
//! This stage is relocation, not redesign: `send` and
//! `dispatch` are the panel's `ai_send` / `ai_dispatch`
//! bodies with the state references re-homed, and the
//! poll / finish / fetch / cancel paths still live with
//! the host, reading and writing session state through
//! the narrow accessors below. Every accessor that
//! exists only because a lifecycle path is still
//! host-side is marked with the stage that removes it
//! (A5c: poll + finish + fetch move in; A5d: cancel +
//! clear/reset finish the move).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Instant;

use super::ailog::{AiLogger, RequestTrace, TargetInfo};
use super::client::{
    request_body_bytes, resolve_key, spawn_request_traced, AiConfig, AiEvent, ChatMessage,
};
use super::context::{est_messages_tokens, system_content};

/// The whole-request soft cap, in estimated tokens: a
/// first Enter over the cap only warns; a second sends.
pub const SOFT_CAP_TOKENS: usize = 8_000;

/// Fetch rounds allowed per user question before the
/// model is told to answer with what it has.
pub const MAX_FETCH_ROUNDS: usize = 4;

/// Why a send refused, as `SendOutcome::Refused`
/// reports it: the host renders the notice (the texts
/// are host-side, as they always were).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// No configuration resolved. The current host
    /// guards this before calling `send`, so the arm
    /// is defensive only.
    NoConfig,
    /// The config expects a key its environment
    /// variable does not provide.
    NoKey,
    /// The active provider has no model chosen.
    NoModel,
}

/// How a `Session::send` ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    /// The send committed: the log turn started, the
    /// user message entered history, and the first
    /// request is in flight.
    Dispatched,
    /// The first Enter over the soft cap: nothing was
    /// sent; the warning is armed (`cap_warned`) and a
    /// second send goes through.
    CapWarning {
        /// The pending messages' estimated tokens.
        est_tokens: usize,
    },
    /// The send refused before anything was recorded.
    Refused(Refusal),
}

/// The research-log facts a host-side cancellation
/// claim is built from (A5b transitional; see
/// `Session::cancel_claim`).
pub struct CancelClaim {
    /// The session logger the claim is recorded on.
    pub logger: Arc<AiLogger>,
    /// The active turn's log id.
    pub turn_id: u64,
    /// The in-flight request's per-turn id.
    pub request_id: u64,
    /// The in-flight request's dispatch instant.
    pub started: Option<Instant>,
    /// When the request's first streamed event
    /// reached the host.
    pub first_event: Option<Instant>,
}

/// The research-log handles one retrieval event is
/// recorded with (A5b transitional; see
/// `Session::next_retrieval_log`).
pub struct RetrievalLog {
    /// The session logger.
    pub logger: Arc<AiLogger>,
    /// The active turn's log id.
    pub turn_id: u64,
    /// This retrieval's per-turn id (already
    /// incremented past).
    pub retrieval_id: u64,
    /// The request whose reply asked for the fetch.
    pub request_id: u64,
}

/// One AI conversation's engine-owned state. Exactly
/// one authoritative copy of each field lives here;
/// the host keeps no shadow of any of them.
#[derive(Default)]
pub struct Session {
    /// The resolved provider configuration snapshot,
    /// handed in by the host at open / provider switch
    /// (the panel's `ai_apply_provider` moments).
    config: Option<AiConfig>,
    /// The API history (user/assistant messages; the
    /// system message is rebuilt per send). The first
    /// user message carries the context block.
    history: Vec<ChatMessage>,
    /// The in-flight request's event receiver and
    /// cancel flag, while one runs.
    rx: Option<Receiver<AiEvent>>,
    cancel: Option<Arc<AtomicBool>>,
    /// NEED fetch rounds spent on the current question.
    fetch_rounds: usize,
    /// The model has used its fetches and been told to
    /// answer with what it has: the next completed reply
    /// is final even if it contains a NEED line.
    must_answer: bool,
    /// The current input already drew the over-cap
    /// warning; a second send goes through. Any input
    /// edit clears it (the host calls
    /// `note_input_edited`).
    cap_warned: bool,
    /// Research logging (opt-in; see `super::ailog`):
    /// the session logger, created by the host at the
    /// first panel open that finds a log directory
    /// configured, and attached here. `None` — the
    /// default — changes nothing at all.
    log: Option<Arc<AiLogger>>,
    /// The active turn's log id, while a turn runs,
    /// and the per-turn id sequence.
    log_turn: Option<u64>,
    log_turn_seq: u64,
    /// Request / retrieval counters within the
    /// active turn.
    log_req_seq: u64,
    log_ret_seq: u64,
    /// The in-flight request's dispatch instant, and
    /// when its first streamed event reached the
    /// host — the timings a cancellation claim reports
    /// (the worker's own are exact; a cancellation
    /// usually pre-empts them).
    log_req_started: Option<Instant>,
    log_first_event: Option<Instant>,
    /// The active turn saw a request error / hit the
    /// fetch cap: `turn_end` outcome inputs.
    log_turn_error: bool,
    log_turn_cap: bool,
}

impl Session {
    pub fn new() -> Session {
        Session::default()
    }

    /// Hand in the host's resolved configuration
    /// snapshot. Taken at exactly the moments the
    /// panel assigned its config field: panel open and
    /// every provider / model switch.
    pub fn set_config(&mut self, cfg: AiConfig) {
        self.config = Some(cfg);
    }

    /// The resolved configuration snapshot, when one
    /// has been handed in.
    pub fn config(&self) -> Option<&AiConfig> {
        self.config.as_ref()
    }

    /// Attach the host-created research logger (the
    /// host resolves the directory, gathers the
    /// secrets for scrubbing, and records
    /// `session_start` before handing it over; every
    /// later log call is made from in here or by the
    /// request worker).
    pub fn attach_logger(&mut self, log: Arc<AiLogger>) {
        self.log = Some(log);
    }

    /// The attached research logger, when logging is
    /// on. The host reads it for the logger's session
    /// directory (its open announcement) and its
    /// existence check.
    pub fn logger(&self) -> Option<&Arc<AiLogger>> {
        self.log.as_ref()
    }

    /// A request is streaming in.
    pub fn streaming(&self) -> bool {
        self.rx.is_some()
    }

    /// The conversation history (the wire record),
    /// read-only: the host's message assembly and
    /// preview build on it; only session methods
    /// mutate it.
    pub fn history(&self) -> &[ChatMessage] {
        &self.history
    }

    /// No turn has been recorded yet.
    pub fn history_is_empty(&self) -> bool {
        self.history.is_empty()
    }

    /// The over-cap warning is armed for the current
    /// input (the host's preview line reads it).
    pub fn cap_warned(&self) -> bool {
        self.cap_warned
    }

    /// The host edited the follow-up input: the
    /// over-cap warning no longer applies to it.
    pub fn note_input_edited(&mut self) {
        self.cap_warned = false;
    }

    /// Send a question. `messages` is the host's
    /// assembled pending list (system + history + the
    /// new user message — the context block on the
    /// first turn, the bare question afterwards); its
    /// last message is what enters history. `target`
    /// is the ask target as the research log records
    /// it. Performs, in the panel's original order:
    /// refusal checks → soft-cap gate → log turn start
    /// → history push → loop-counter reset → dispatch.
    pub fn send(
        &mut self,
        question: &str,
        messages: Vec<ChatMessage>,
        target: &TargetInfo,
    ) -> SendOutcome {
        let Some(cfg) = self.config.clone() else {
            return SendOutcome::Refused(Refusal::NoConfig);
        };
        // The panel opens even when the active provider
        // is unusable; sending is where that refuses.
        if cfg.wants_key() && resolve_key(&cfg).is_none() {
            return SendOutcome::Refused(Refusal::NoKey);
        }
        if cfg.model.trim().is_empty() {
            return SendOutcome::Refused(Refusal::NoModel);
        }
        let est = est_messages_tokens(&messages);
        if est > SOFT_CAP_TOKENS && !self.cap_warned {
            self.cap_warned = true;
            return SendOutcome::CapWarning { est_tokens: est };
        }
        self.cap_warned = false;
        // The send is committed: the log turn starts
        // here, before the first request goes out.
        if let Some(log) = &self.log {
            self.log_turn_seq += 1;
            let tid = self.log_turn_seq;
            self.log_turn = Some(tid);
            self.log_req_seq = 0;
            self.log_ret_seq = 0;
            self.log_turn_error = false;
            self.log_turn_cap = false;
            log.turn_start(tid, question, target);
        }
        if let Some(last) = messages.into_iter().last() {
            self.history.push(last);
        }
        self.fetch_rounds = 0;
        self.must_answer = false;
        self.dispatch();
        SendOutcome::Dispatched
    }

    /// Dispatch the request for the current history on
    /// a worker thread (see `super::client::
    /// spawn_request_traced`).
    ///
    /// A5b transitional: the host's poll routing (the
    /// cap-exhaustion redispatch) and its NEED fetch
    /// still call this directly; when they move in
    /// (A5c) dispatch becomes session-internal.
    pub fn dispatch(&mut self) {
        let Some(cfg) = self.config.clone() else {
            return;
        };
        let key = resolve_key(&cfg);
        let mut messages = vec![ChatMessage::system(system_content(&cfg))];
        messages.extend(self.history.iter().cloned());
        // The body is built once, here: the research
        // logger records these exact bytes and the
        // worker sends them verbatim, so the record
        // and the wire cannot drift apart.
        let body = request_body_bytes(&cfg, &messages);
        let trace = match (self.log.clone(), self.log_turn) {
            (Some(log), Some(tid)) => {
                self.log_req_seq += 1;
                let rid = self.log_req_seq;
                log.add_secret(key.as_deref());
                log.request_start(tid, rid, &body, &cfg.provider_name, &cfg.model, &cfg.base_url);
                Some(RequestTrace {
                    logger: log,
                    turn_id: tid,
                    request_id: rid,
                })
            }
            _ => None,
        };
        self.log_req_started = Some(Instant::now());
        self.log_first_event = None;
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        spawn_request_traced(cfg, key, body, tx, cancel.clone(), trace);
        self.rx = Some(rx);
        self.cancel = Some(cancel);
    }

    /// Drop the conversation's engine-owned contents —
    /// history, any in-flight request, the loop
    /// counters and the cap warning — without a word.
    /// An open log turn closes as cancelled; the
    /// in-flight request's own end is claimed by its
    /// worker when it notices the cancellation. The
    /// host calls this from its conversation clear /
    /// reset paths and drops its own display state
    /// alongside.
    pub fn clear_conversation(&mut self) {
        self.close_turn_cancelled();
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
        self.rx = None;
        self.cancel = None;
        self.history.clear();
        self.fetch_rounds = 0;
        self.must_answer = false;
        self.cap_warned = false;
    }

    /// Close the active log turn as `cancelled`, when
    /// one is open (used by `clear_conversation`).
    ///
    /// A5b transitional as a host-called step: the
    /// host's cancel path claims the in-flight
    /// request's end first, then closes the turn
    /// through here. Session-internal from A5d.
    pub fn close_turn_cancelled(&mut self) {
        if let (Some(log), Some(tid)) = (self.log.clone(), self.log_turn.take()) {
            log.turn_end(tid, "cancelled");
        }
    }

    // ---- A5b transitional accessors -------------------
    // Each exists only because a lifecycle path is
    // still host-side this stage; each names the stage
    // that removes it. None is part of the session's
    // permanent host interface.

    /// Take the in-flight request's receiver for the
    /// host's event drain. A5c (the drain moves in).
    pub fn take_receiver(&mut self) -> Option<Receiver<AiEvent>> {
        self.rx.take()
    }

    /// Put back a receiver whose request is still
    /// streaming after a drain. A5c.
    pub fn restore_receiver(&mut self, rx: Receiver<AiEvent>) {
        self.rx = Some(rx);
    }

    /// Drop the finished request's cancel flag (its
    /// receiver is already taken and dropped by the
    /// drain). A5c.
    pub fn clear_cancel(&mut self) {
        self.cancel = None;
    }

    /// Note the in-flight request's first streamed
    /// event (the cancellation claim's TTFT input).
    /// A5c.
    pub fn note_first_event(&mut self) {
        if self.log_first_event.is_none() {
            self.log_first_event = Some(Instant::now());
        }
    }

    /// Note that the active turn saw a request error
    /// (a `turn_end` outcome input). A5c.
    pub fn note_turn_error(&mut self) {
        self.log_turn_error = true;
    }

    /// Note that the active turn hit the fetch cap
    /// (a `turn_end` outcome input). A5c.
    pub fn note_turn_cap(&mut self) {
        self.log_turn_cap = true;
    }

    /// Close out the active log turn (a request flow
    /// reached its end): the outcome is the turn's
    /// error when one was seen, else `cap_stopped`
    /// when the fetch cap forced the final answer,
    /// else `answered`. A5c (the poll tail that calls
    /// it moves in).
    pub fn finish_turn_log(&mut self) {
        let (Some(log), Some(tid)) = (self.log.clone(), self.log_turn.take()) else {
            return;
        };
        let outcome = if self.log_turn_error {
            "error"
        } else if self.log_turn_cap {
            "cap_stopped"
        } else {
            "answered"
        };
        self.log_turn_error = false;
        self.log_turn_cap = false;
        log.turn_end(tid, outcome);
    }

    /// NEED fetch rounds spent on the current question.
    /// A5c (the finish path that reads it moves in).
    pub fn fetch_rounds(&self) -> usize {
        self.fetch_rounds
    }

    /// Count one NEED fetch round spent. A5c (the
    /// fetch path moves in).
    pub fn note_fetch_round(&mut self) {
        self.fetch_rounds += 1;
    }

    /// The model has been told to answer with what it
    /// has. A5c (the finish path moves in).
    pub fn must_answer(&self) -> bool {
        self.must_answer
    }

    /// Set the answer-with-what-you-have state. A5c.
    pub fn set_must_answer(&mut self, value: bool) {
        self.must_answer = value;
    }

    /// Append a message to the history (a completed
    /// reply, a fetched chunk, a partial answer kept
    /// on cancel). A5d (the last host-side writer, the
    /// cancel path, moves in then).
    pub fn push_history(&mut self, message: ChatMessage) {
        self.history.push(message);
    }

    /// Drop the history's last message (a pending
    /// question whose request was cancelled before
    /// any answer text). A5d.
    pub fn pop_history(&mut self) -> Option<ChatMessage> {
        self.history.pop()
    }

    /// Begin a retrieval log record: hands out the
    /// logger and ids, with the per-turn retrieval
    /// counter incremented — `None` when logging is
    /// off or no turn is open, in which case nothing
    /// is counted. A5c (the fetch path moves in).
    pub fn next_retrieval_log(&mut self) -> Option<RetrievalLog> {
        let log = self.log.clone()?;
        let tid = self.log_turn?;
        self.log_ret_seq += 1;
        Some(RetrievalLog {
            logger: log,
            turn_id: tid,
            retrieval_id: self.log_ret_seq,
            request_id: self.log_req_seq,
        })
    }

    /// The research-log facts the host's cancellation
    /// claim is built from — `None` when logging is
    /// off or no turn is open. Read-only: the claim's
    /// turn is closed through `close_turn_cancelled`
    /// afterwards. A5d (the cancel path moves in).
    pub fn cancel_claim(&self) -> Option<CancelClaim> {
        let log = self.log.clone()?;
        let tid = self.log_turn?;
        Some(CancelClaim {
            logger: log,
            turn_id: tid,
            request_id: self.log_req_seq,
            started: self.log_req_started,
            first_event: self.log_first_event,
        })
    }

    /// Stop the in-flight request: set its cancel
    /// flag and drop the receiver and flag. A5d (the
    /// cancel path moves in).
    pub fn stop_request(&mut self) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
        self.rx = None;
        self.cancel = None;
    }

    /// Install an in-flight request's channel pair
    /// without dispatching (test seam: the suite
    /// simulates a streaming or vanished worker with a
    /// bare channel).
    #[cfg(test)]
    pub fn install_request(&mut self, rx: Receiver<AiEvent>, cancel: Arc<AtomicBool>) {
        self.rx = Some(rx);
        self.cancel = Some(cancel);
    }
}
