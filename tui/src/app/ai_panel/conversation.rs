//! Conversation lifecycle and the research log: dispatch,
//! cancellation, the event drain and the transcript effects of
//! every session outcome. Split out of `ai_panel.rs`; the
//! panel keeps its state and the open path.

use super::*;

use super::config::ai_setup_notice;
use super::context::PanelDocument;

impl Model {
    /// Create the research logger when an explicit
    /// log destination is configured (the env var beats
    /// `ai.toml`; see `crate::ailog`) and record the
    /// session's start. Runs at panel open; once a
    /// logger exists it is kept for the whole gev
    /// session. With nothing configured — the default
    /// — this is a no-op and no file is ever created:
    /// the editor never enables recording automatically
    /// (the canonical ~/.gev/sessions default applies to
    /// hosts that explicitly request recording, like the
    /// CLI's --log). An explicit empty `log_dir` also
    /// keeps recording off.
    pub(super) fn ai_log_ensure(&mut self) {
        if self.ai.session.logger().is_some() {
            return;
        }
        let Some(dir) = ailog::resolve_explicit_log_dir(self.ai.log_dir_cfg.as_deref()) else {
            return;
        };
        // The bootstrap itself — create, scrub-secret
        // registration, the session_start record — is
        // the shared gev-ai helper (PG1); this host
        // keeps its directory resolution, its key
        // resolution, and its own extra record fields.
        // All key resolution lives inside the closure:
        // it runs only after the logger has been
        // created, so an uncreatable log directory
        // causes no credential access at all (E1).
        let Some(logger) = ailog::bootstrap_logger(&dir, self.ai.session.id(), || {
            let cfg = self.ai.session.config().cloned().unwrap_or_default();
            // The keys, handed over only so the logger
            // can scrub them out of anything it records.
            let mut secrets: Vec<Option<String>> = self
                .ai
                .providers
                .iter()
                .map(|p| self.ai_provider_key_for(p))
                .collect();
            secrets.push(self.ai_key_for(&cfg));
            let record = ailog::session_start_record(
                &cfg,
                env!("CARGO_PKG_VERSION"),
                self.ai_key_for(&cfg).is_some(),
                &dir.display().to_string(),
                serde_json::json!({
                    "file": {
                        "path": self.path,
                        "language": self.outline.lang,
                    },
                    // The current conversation title, when one
                    // is established (e.g. logging enabled after
                    // the first accepted question): null when
                    // none is, never the filename presentation
                    // fallback.
                    "title": self.ai.session.title(),
                    // The current repository metadata (full
                    // paths and commit id), or null when
                    // unavailable. Independent of the
                    // conversation title and the native
                    // session identity.
                    "repository": crate::repo::repository_json(self.repo.as_ref()),
                }),
            );
            (secrets, record)
        }) else {
            return;
        };
        let attached = self.ai.session.attach_logger(logger);
        if let Err(refusal) = attached {
            self.ai_notice(format!(
                "the research logger could not be attached: {refusal}"
            ));
        }
    }

    /// Push a panel-level notice and stick the
    /// transcript to its bottom. While the settings
    /// view is open it is the active interface, so
    /// the notice is ALSO mirrored into its pinned
    /// feedback (C3.2 E1/B3): a selector opened from
    /// settings reports its persistence failure
    /// through this path, and a transcript-only
    /// notice is invisible until the user leaves
    /// the view — the failure must be visible in
    /// the interface the user is looking at, beside
    /// the (unchanged) old effective value.
    pub(super) fn ai_notice(&mut self, text: String) {
        if let Some(s) = &mut self.ai.settings {
            s.mirror_notice(&text);
        }
        self.ai.entries.push(AiEntry::Notice(text));
        self.ai.follow = true;
    }

    /// Drop the conversation's contents — history,
    /// transcript, target, any in-flight request —
    /// without a word. Only the conversation goes —
    /// and with it, its profile binding (E2/N1): the
    /// binding is conversation-lifetime, so a genuine
    /// reset RELEASES it (a deleted bound profile can
    /// no longer refuse every future conversation)
    /// and the next conversation binds afresh at its
    /// first resolution — the open's reconcile-then-
    /// resolve, or the freshness gate's bind path for
    /// a send in the still-open panel — from the
    /// then-current assignment. The pending
    /// session-only override was the old
    /// conversation's next turn, and the resolved
    /// config was its resolution; both go too. The
    /// binding is deliberately NOT re-taken here: an
    /// assignment change may stand in the state file
    /// not yet reconciled into this process, and a
    /// binding taken from stale state would stand
    /// for the whole next conversation.
    pub(super) fn clear_ai_conversation(&mut self) {
        // The engine-owned half (history, the
        // in-flight request, the loop counters, the
        // log turn's cancelled close) is the session's;
        // the display half is dropped here.
        self.ai.session.reset();
        self.ai.entries.clear();
        self.ai.target = None;
        self.ai.target_path = None;
        self.ai.proposal = None;
        self.ai.thinking_entry = None;
        self.ai.answer_entry = None;
        self.ai.dropdown = None;
        self.ai.form = None;
        self.ai.credential_form = None;
        self.ai.bound_profile = None;
        self.ai.pending_override = None;
        self.ai.resolved_cfg = None;
        // E3: the discarded conversation's error
        // state goes with it — a profile load error
        // and an armed removal block describe the
        // conversation that was just dropped, and
        // the next conversation re-derives both from
        // the current assignment at its first
        // resolution. (The installed session config
        // itself cannot be uninstalled — the engine
        // has no such operation — but the freshness
        // gate's bind path now runs before any check
        // against it, so it can no longer govern a
        // conversation it was installed for another
        // binding.)
        self.ai.profile_error = None;
        self.ai.selection_block = None;
        self.ai.profile = gev_ai::profile::Profile::builtin_default();
    }

    /// Reset the AI conversation (a reload adopted a
    /// changed file: the conversation's context
    /// describes the old text). An in-flight request is
    /// cancelled; the panel, if open, keeps a notice.
    pub(in crate::app) fn reset_ai_conversation(&mut self) {
        let had = !self.ai.session.history_is_empty() || !self.ai.entries.is_empty();
        self.clear_ai_conversation();
        if had && self.ai.open {
            self.ai.entries.push(AiEntry::Notice(
                "the file changed on disk — conversation reset".to_string(),
            ));
        }
    }

    /// Send the input's question (Enter in the panel).
    /// The panel-side wrapper around
    /// `Session::send`: it resolves the question,
    /// assembles the pending messages with the
    /// panel's context gatherers, and builds the
    /// log's target record; the session runs the
    /// refusal checks, the soft-cap gate, the log
    /// turn start, the history push and the dispatch.
    /// Over the soft cap, the first Enter only arms
    /// the warning the preview line shows; the
    /// second sends.
    pub(super) fn ai_send(&mut self) {
        if self.ai.streaming() || self.ai.session.config().is_none() {
            return;
        }
        // A8d (W2): no send under a configuration
        // another process has since changed — the
        // freshness gate re-resolves from fresh
        // state and refuses the turn on any
        // security-field difference, before the
        // question is even assembled.
        if !self.ai_freshness_gate() {
            return;
        }
        // A reset (reload) may have cleared the target
        // while the panel stayed open: recapture it for
        // the fresh conversation.
        if self.ai.session.history_is_empty() && self.ai.target.is_none() {
            let (target, path) = self
                .selection_target()
                .unwrap_or_else(|| self.ai_target());
            self.ai.target = Some(target);
            self.ai.target_path = path;
        }
        // A8i: the range-shape check — a selection
        // whose shape the v1 landing can't hold
        // refuses here, by name, before the question
        // is assembled or anything is transmitted.
        if let Err(notice) = self.ai_edit_shape_check() {
            self.ai_notice(notice);
            return;
        }
        let typed = self.ai.input.trim().to_string();
        let question = if typed.is_empty() {
            self.ai_default_question().to_string()
        } else {
            typed
        };
        let messages = self.ai_pending_messages(&question);
        let cfg = self.ai.session.config().cloned().unwrap_or_default();
        let info = self.ai_target_info(&cfg);
        match self.ai.session.send(&question, messages, &info) {
            ai::SendOutcome::Dispatched => {
                self.ai.entries.push(AiEntry::Question(question));
                self.ai.input.clear();
                self.ai.input_cursor = 0;
                self.ai.follow = true;
                self.ai.answer_sink = ai::AnswerSink::new();
                // A new turn supersedes any pending
                // proposal: it was the previous
                // turn's offer, and this send's
                // reply is the one that may replace
                // it.
                self.ai.proposal = None;
            }
            // The warning is armed in the session; the
            // preview line shows it. Nothing else
            // happens on this Enter.
            ai::SendOutcome::CapWarning { .. } => {}
            // The selection block (A6d follow-up): the
            // send refused in the engine, before any
            // endpoint was involved. The wording names
            // the cause — the selected provider's
            // invalid authentication definition — and
            // both ways out.
            ai::SendOutcome::Refused(ai::Refusal::SelectedProviderRejected) => {
                let detail = cfg
                    .selection_block
                    .as_ref()
                    .map(|b| format!("\"{}\" ({})", b.provider_name, b.reason))
                    .unwrap_or_else(|| format!("\"{}\"", cfg.provider_name));
                self.ai_notice(format!(
                    "sending is blocked: the selected provider {detail} has an invalid authentication definition — repair it in ai.toml, or press Ctrl+P to select another provider"
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::NoKey) => {
                self.ai_notice(ai_setup_notice(&cfg));
            }
            // The stored method's refusals (A6d; the
            // store is live since A6e-E4): the send
            // never goes out keyless and never borrows
            // another method — each store outcome gets
            // its own wording.
            ai::SendOutcome::Refused(ai::Refusal::StoreUnavailable) => {
                self.ai_notice(format!(
                    "{} uses a stored credential ({}), but the gevcard credential store isn't available — check the [gevcard] storage policy in ai.toml, or press Ctrl+P to switch provider",
                    cfg.provider_name, cfg.credential
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::CredentialAbsent) => {
                self.ai_notice(format!(
                    "no credential is stored under {} for {} — or press Ctrl+P to switch provider",
                    cfg.credential, cfg.provider_name
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::StoreDenied) => {
                self.ai_notice(format!(
                    "the credential store refused access to {} — or press Ctrl+P to switch provider",
                    cfg.credential
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::StoreCancelled) => {
                self.ai_notice(format!(
                    "credential access for {} was cancelled — or press Ctrl+P to switch provider",
                    cfg.provider_name
                ));
            }
            // The E4 stored outcomes: the credential
            // exists but is withheld — the store's
            // data is not trustworthy, the endpoint
            // moved away from the origin the
            // credential was bound to, or the
            // endpoint is not HTTPS. Each names its
            // cause and its fix; none of them sends.
            ai::SendOutcome::Refused(ai::Refusal::StoreIntegrity) => {
                self.ai_notice(format!(
                    "the credential store's data for {} is damaged or untrustworthy, so nothing was sent — the stored credential may need to be set up again, or press Ctrl+P to switch provider",
                    cfg.credential
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::OriginMismatch) => {
                self.ai_notice(format!(
                    "{} now points at {}, but its stored credential ({}) was bound to a different endpoint — a stored credential is never sent to a re-pointed endpoint; fix the provider's base_url in ai.toml, or press Ctrl+P to switch provider",
                    cfg.provider_name, cfg.base_url, cfg.credential
                ));
            }
            ai::SendOutcome::Refused(ai::Refusal::InsecureDestination) => {
                self.ai_notice(format!(
                    "{} uses plain HTTP ({}), and a stored credential is only ever sent over HTTPS (loopback HTTP is fine) — change the provider's base_url to https:// in ai.toml, or press Ctrl+P to switch provider",
                    cfg.provider_name, cfg.base_url
                ));
            }
            // An execution (or its transferred cleanup custody) is
            // still outstanding: the engine refuses a new turn until
            // it is finished and joined, so nothing is queued or run.
            ai::SendOutcome::Refused(ai::Refusal::ExecutionActive) => {
                self.ai_notice(
                    "a shell execution is still active or being cleaned up — wait for it to finish or cancel it"
                        .to_string(),
                );
            }
            ai::SendOutcome::Refused(ai::Refusal::NoModel) => {
                self.ai_notice(format!(
                    "no model chosen for {} — press Ctrl+P and pick one",
                    cfg.provider_name
                ));
            }
            // The guard above returns first when no
            // config is resolved.
            ai::SendOutcome::Refused(ai::Refusal::NoConfig) => {}
        }
    }

    /// Drain the in-flight request's events (called on
    /// every event-loop iteration and poll timeout).
    /// The drain itself — event consumption, stream
    /// accumulation, the finish logic, NEED fetches,
    /// the cap redispatch, history and logging — is
    /// the session's; the panel hands it the current
    /// document and applies the returned outcomes to
    /// the transcript, in order.
    pub fn poll_ai_events(&mut self) {
        self.poll_ai_models();
        self.poll_pending_select();
        self.poll_ai_test();
        // The host document for a possible NEED fetch,
        // built from the live fields by path — not via
        // `active_sections()`, whose whole-`self`
        // borrow would collide with the session's
        // mutable borrow for the call's duration. The
        // match mirrors `active_sections()` exactly.
        let doc = PanelDocument {
            lines: &self.lines,
            sections: match self.view {
                crate::app::ViewKind::Structure => &self.outline.sections,
                crate::app::ViewKind::Comments => match &self.comments {
                    Some(data) => &data.sections,
                    None => &self.outline.sections,
                },
            },
        };
        let outcomes = self.ai.session.poll(&doc);
        for outcome in outcomes {
            self.ai_apply_outcome(outcome);
        }
    }

    /// Apply one session outcome to the transcript.
    /// Pure entry effects, transcribed from the old
    /// per-event arms: the session has already made
    /// every decision (NEED, cap, history, logging) —
    /// nothing here parses a reply or chooses a fetch.
    pub(super) fn ai_apply_outcome(&mut self, outcome: ai::Outcome) {
        // The shared disposition sink sees every
        // outcome first (PG1): the Final arm below
        // takes its proposal text from the sink's
        // committed answer.
        self.ai.answer_sink.apply(&outcome);
        match outcome {
            ai::Outcome::ReasoningDelta(s) => {
                let idx = match self.ai.thinking_entry {
                    Some(i) => i,
                    None => {
                        self.ai.entries.push(AiEntry::Thinking {
                            text: String::new(),
                            expanded: true,
                        });
                        let i = self.ai.entries.len() - 1;
                        self.ai.thinking_entry = Some(i);
                        i
                    }
                };
                if let Some(AiEntry::Thinking { text, .. }) = self.ai.entries.get_mut(idx) {
                    text.push_str(&s);
                }
            }
            ai::Outcome::AnswerDelta(s) => {
                let idx = match self.ai.answer_entry {
                    Some(i) => i,
                    None => {
                        self.ai.entries.push(AiEntry::Answer {
                            text: String::new(),
                            usage: None,
                            cancelled: false,
                        });
                        let i = self.ai.entries.len() - 1;
                        self.ai.answer_entry = Some(i);
                        i
                    }
                };
                if let Some(AiEntry::Answer { text, .. }) = self.ai.entries.get_mut(idx) {
                    text.push_str(&s);
                }
            }
            ai::Outcome::AnswerCompleted { usage, disposition } => {
                self.ai_collapse_thinking();
                self.ai.thinking_entry = None;
                let aidx = self.ai.answer_entry.take();
                match disposition {
                    // The reply was a fetch request, not
                    // an answer: drop its entry.
                    ai::AnswerDisposition::DiscardedNeed => {
                        if let Some(i) = aidx {
                            self.ai.entries.remove(i);
                        }
                    }
                    // A committed final answer: the one
                    // disposition an A8i proposal can be
                    // extracted from.
                    ai::AnswerDisposition::Final => {
                        if let Some(i) = aidx {
                            if let Some(AiEntry::Answer { usage: u, .. }) =
                                self.ai.entries.get_mut(i)
                            {
                                *u = usage;
                            }
                        }
                        self.ai_note_proposal();
                    }
                    _ => {
                        if let Some(i) = aidx {
                            if let Some(AiEntry::Answer { usage: u, .. }) =
                                self.ai.entries.get_mut(i)
                            {
                                *u = usage;
                            }
                        }
                    }
                }
            }
            ai::Outcome::Fetched { label, line_count } => {
                let notice = if line_count > 0 {
                    format!("fetching {} · +{} lines", label, line_count)
                } else {
                    format!("fetching {} · nothing found", label)
                };
                self.ai.entries.push(AiEntry::Notice(notice));
                self.ai.follow = true;
            }
            ai::Outcome::Notice(text) => {
                self.ai_collapse_thinking();
                self.ai.entries.push(AiEntry::Notice(text));
                self.ai.thinking_entry = None;
                self.ai.answer_entry = None;
            }
            ai::Outcome::Disconnected => {
                // Collapse and notice, and reset the
                // entry indices like every other
                // terminal arm (Notice, completion,
                // error, cancel). Leaving them set was
                // the stale-index defect: the next
                // send's deltas resolved the dead turn's
                // indices and appended to its entries
                // instead of starting fresh ones.
                self.ai_collapse_thinking();
                self.ai.entries.push(AiEntry::Notice(
                    "error — the request ended unexpectedly".to_string(),
                ));
                self.ai.thinking_entry = None;
                self.ai.answer_entry = None;
            }
            ai::Outcome::TurnEnded => {}
            // SE1 execution lifecycle outcomes: hosts that do not
            // wire shell execution yet ignore them (no execution
            // wiring in SE1).
            ai::Outcome::ApprovalRequested { .. }
            | ai::Outcome::ExecutionDenied { .. }
            | ai::Outcome::ExecutionRefused { .. }
            | ai::Outcome::ExecutionCompleted { .. } => {}
        }
    }

    /// Cancel the in-flight request (Esc while
    /// streaming): the session claims the request's
    /// log end from its own accumulators, closes the
    /// turn, stops the request and applies the history
    /// rules — the partial answer stays as the
    /// assistant's message; with no answer text yet,
    /// the pending question leaves history instead, so
    /// the wire record stays well-formed. What remains
    /// here is the transcript's half: collapse the
    /// thinking block, and mark the answer entry
    /// cancelled when the request had produced one —
    /// or, when it never did, note the cancellation.
    pub(super) fn ai_cancel(&mut self) {
        let report = self.ai.session.cancel();
        self.ai_collapse_thinking();
        self.ai.thinking_entry = None;
        let aidx = self.ai.answer_entry.take();
        if report.answer_had_text {
            if let Some(i) = aidx {
                if let Some(AiEntry::Answer { cancelled, .. }) =
                    self.ai.entries.get_mut(i)
                {
                    *cancelled = true;
                }
            }
        } else if aidx.is_none() {
            self.ai.entries
                .push(AiEntry::Notice("cancelled".to_string()));
        }
    }

    /// Collapse every thinking block (an answer
    /// completing — or a stream ending — folds the
    /// reasoning back to its header).
    pub(super) fn ai_collapse_thinking(&mut self) {
        for e in self.ai.entries.iter_mut() {
            if let AiEntry::Thinking { expanded, .. } = e {
                *expanded = false;
            }
        }
    }

    /// Toggle one thinking block's expansion (Enter on
    /// an empty input, or a click on its header).
    pub(in crate::app) fn ai_toggle_thinking(&mut self, entry: usize) {
        if let Some(AiEntry::Thinking { expanded, .. }) = self.ai.entries.get_mut(entry) {
            *expanded = !*expanded;
        }
    }
}
