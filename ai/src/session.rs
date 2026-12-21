//! The AI conversation session (A5b, A5c): the
//! engine-owned half of the ask lifecycle — the
//! resolved provider configuration snapshot, the
//! conversation history (the wire record), the
//! in-flight request and its stream accumulation,
//! the NEED loop (detection, fetch rounds, the
//! fetch-cap redispatch), the soft-cap gate, and the
//! research-logging state group. The host (today: the
//! viewer's ask panel) owns everything rendered, typed
//! or clicked, and everything host-shaped: it resolves
//! the configuration and hands it in (`set_config`),
//! creates the research logger and attaches it
//! (`attach_logger`), assembles each send's message
//! list with its own context gatherers, and — since
//! A5c — drives the conversation by calling `poll`
//! with its current document and applying the returned
//! [`Outcome`]s to its transcript.
//!
//! This is relocation, not redesign: `send`,
//! `dispatch`, `poll` and their finish/fetch halves
//! are the panel's `ai_send` / `ai_dispatch` /
//! `poll_ai_events` / `ai_finish_done` / `ai_do_fetch`
//! bodies with the state references re-homed and the
//! presentation effects returned as outcomes instead
//! of performed. A5d completes the move: `cancel`
//! (the panel's `ai_cancel` engine half — the log
//! claim built from the stream accumulators, the
//! turn's cancelled close, the request stop, the
//! history rules) and `reset` (the conversation
//! clear) are session-owned too, and the host's
//! session surface is the permanent interface below
//! plus a `#[cfg(test)]` seam. The host keeps only
//! the presentation effects of a cancel (entry
//! marking, the "cancelled" notice), driven by the
//! returned [`CancelReport`].

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::ailog::{
    self, redact_with, AiLogger, RequestEnd, RequestTrace, ResponseData, SecretSet, TargetInfo,
};
use super::client::{
    parse_need, request_body_bytes, resolve_key_live, spawn_request_traced_with_facts, AiConfig,
    AiEvent, Capabilities, RequestFacts,
    AuthMethod, ChatMessage, CredentialStore, KeyResolution, Need, Usage,
};
use super::context::{append_shell_layer, est_messages_tokens, system_content_configured};
use super::exec::collector::normalize_excerpt;
use super::exec::{
    self, ApprovalRequest, CleanupFailure, CleanupStatus, CustodyId, CustodyPhase, CustodyReport,
    CustodyWatch, DispatchId, ExecControl, ExecDialect, ExecHandle, ExecOutcome, ExecResult,
    ExecScope,
    ExecutionId, ExecutionSink, NullSink, OutputLimits, OutputSnapshot, PreparedExecRequest,
    RedactionConfig, ShellExecutor, ShutdownOutcome, StreamCaptureReport,
};
use super::retrieval::{fetch, HostDocument};

/// The whole-request soft cap, in estimated tokens: a
/// first Enter over the cap only warns; a second sends.
pub const SOFT_CAP_TOKENS: usize = 8_000;

/// Fetch rounds allowed per user question before the
/// model is told to answer with what it has.
pub const MAX_FETCH_ROUNDS: usize = 4;

/// Shell attempts allowed per turn (SE1 localised policy):
/// counts every SHELL attempt — executed, malformed, denied,
/// refused (no executor) and failed.
pub const MAX_SHELL_ATTEMPTS: usize = 16;

/// Cumulative formatted shell observation budget per turn, in
/// bytes, framing included (SE1 localised policy). Exhaustion
/// uses the existing must-answer path.
pub const MAX_SHELL_OBSERVATION_BYTES: usize = 256 * 1024;

/// The existing must-answer instruction, shared by NEED and
/// shell exhaustion paths (byte-identical to the pre-SE1 text).
const MUST_ANSWER_TEXT: &str = "You have used all your fetches for this question. \
     Answer with what you have, and say what you could not verify.";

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
    /// The config's `stored` method names a
    /// credential the store does not hold (A6d).
    CredentialAbsent,
    /// The credential store could not be reached
    /// (A6d: in this stage no store exists at all,
    /// so every `stored` send refuses here — never
    /// keyless, never by another method).
    StoreUnavailable,
    /// The credential store refused access (A6d).
    StoreDenied,
    /// The user cancelled the credential store's
    /// authentication prompt (A6d).
    StoreCancelled,
    /// The credential store's data is not
    /// trustworthy (A6e-E4): the integrity class,
    /// distinct from the store being unavailable.
    StoreIntegrity,
    /// The stored credential's bound origin does
    /// not match the provider's current endpoint
    /// origin (A6e-E4, D8): the credential exists
    /// and is withheld — it is never transmitted
    /// to a re-pointed endpoint.
    OriginMismatch,
    /// The provider's endpoint is a remote HTTP
    /// origin (A6e-E4): a stored credential is
    /// released only to HTTPS (loopback HTTP
    /// excepted), never silently, never keyless.
    InsecureDestination,
    /// An execution is still active in this Session: a new turn is
    /// refused until it reaches its terminal outcome or is cancelled
    /// and its resources are reclaimed.
    ExecutionActive,
    /// The active provider has no model chosen.
    NoModel,
    /// The explicitly selected provider was rejected
    /// for an invalid authentication definition (A6d
    /// follow-up): the resolved config carries a
    /// `SelectionBlock`, and no request may be
    /// transmitted — to any endpoint — until the
    /// definition is repaired or another provider is
    /// explicitly selected. Enforced here, in the
    /// engine, so every host resolving through it
    /// gets the block, not only the editor's panel.
    SelectedProviderRejected,
}

/// Why `Session::attach_logger` refused: attaching or replacing the
/// research logger is an idle-Session configuration operation, never
/// a live-execution operation. A refusal mutates nothing — the
/// current logger, the shared secret-set identity, a pending request
/// and execution ownership all stay as they were.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoggerAttachRefusal {
    /// A provider turn is active (inference or turn processing).
    TurnActive,
    /// A shell execution approval request is pending.
    ApprovalPending,
    /// A live shell execution is in progress.
    ExecutionActive,
    /// An execution transferred to custody or its cleanup is unresolved.
    CustodyOutstanding,
}

impl std::fmt::Display for LoggerAttachRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TurnActive => "a turn is active",
            Self::ApprovalPending => "an execution approval is pending",
            Self::ExecutionActive => "a shell execution is live",
            Self::CustodyOutstanding => "transferred execution custody or cleanup is unresolved",
        })
    }
}

/// Map a non-key resolution outcome to the send
/// refusal it is (the A6d classes, extended by
/// E4's stored outcomes). `Key` and `NoKey` never
/// reach here — the callers match them first;
/// anything else unexpected is the plain
/// missing-key refusal, as before.
fn refusal_for(outcome: &KeyResolution) -> Refusal {
    match outcome {
        KeyResolution::CredentialAbsent => Refusal::CredentialAbsent,
        KeyResolution::StoreUnavailable => Refusal::StoreUnavailable,
        KeyResolution::StoreDenied => Refusal::StoreDenied,
        KeyResolution::StoreCancelled => Refusal::StoreCancelled,
        KeyResolution::StoreIntegrity => Refusal::StoreIntegrity,
        KeyResolution::OriginMismatch => Refusal::OriginMismatch,
        KeyResolution::InsecureDestination => Refusal::InsecureDestination,
        _ => Refusal::NoKey,
    }
}

/// The mid-turn wording for a redispatch refusal
/// (A6e-E4): a fetch-round or cap redispatch whose
/// resolution refused ends the turn as an error
/// carrying this text. (Send-time refusals are
/// worded by the host from the `Refusal` class; a
/// mid-turn refusal has only the notice channel.)
fn mid_turn_refusal_text(refusal: Refusal) -> String {
    match refusal {
        Refusal::CredentialAbsent => {
            "the stored credential is no longer in the store".to_string()
        }
        Refusal::StoreUnavailable => "the credential store became unavailable".to_string(),
        Refusal::StoreDenied => "the credential store refused access".to_string(),
        Refusal::StoreCancelled => "credential access was cancelled".to_string(),
        Refusal::StoreIntegrity => {
            "the credential store's data is not trustworthy".to_string()
        }
        Refusal::OriginMismatch => {
            "the provider's endpoint no longer matches the stored credential's bound origin"
                .to_string()
        }
        Refusal::InsecureDestination => {
            "the provider's endpoint is not HTTPS; a stored credential is never sent over plain HTTP"
                .to_string()
        }
        _ => "the provider's key could not be resolved".to_string(),
    }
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

/// What became of one completed reply, as
/// [`Outcome::AnswerCompleted`] reports it. The
/// distinction is the NEED protocol's hygiene: only
/// `Final` is a committed answer a host may present
/// as one; a NEED reply is protocol output, never
/// answer material — even the cap-triggering one,
/// which is committed to the history as the
/// assistant's request but is not the turn's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AnswerDisposition {
    /// A committed final answer: it closes the turn
    /// and stands as the reply.
    Final,
    /// No answer text arrived: nothing is committed;
    /// the host shows its empty-answer notice (the
    /// `Notice` outcome that follows).
    Empty,
    /// A NEED reply that triggered a fetch: its
    /// transcript entry is discarded (the reply was a
    /// request, not an answer) and a
    /// [`Outcome::Fetched`] follows. The reply itself
    /// stays in the history — it is the request the
    /// fetched chunk answers.
    DiscardedNeed,
    /// The cap-triggering NEED reply: the fetch rounds
    /// are spent, so the reply is retained — committed
    /// to the history and kept in the transcript — and
    /// the must-answer redispatch follows inside the
    /// same `poll`. The turn is not over.
    RetainedNeed,
    /// A SHELL reply (request, malformed attempt or
    /// refused attempt): protocol output, never the
    /// turn's answer, so its transcript entry is
    /// discarded. The approval/refusal/completion
    /// outcomes follow.
    DiscardedShell,
}

/// The display-safe summary of a terminal shell result
/// carried by [`Outcome::ExecutionCompleted`]. Never
/// carries the environment map or raw unredacted output.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExecResultSummary {
    /// `exited`, `signalled`, `timed_out`, `cancelled`,
    /// `spawn_failed`, or `uncertain`.
    pub outcome: String,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    /// Detail for spawn_failed / uncertain.
    pub reason: Option<String>,
    pub duration_ms: u64,
    pub timeout_clamped: bool,
    pub redactions: usize,
    /// `complete`, `survivors_possible`, or `failed`.
    pub cleanup: String,
    pub cleanup_reason: Option<String>,
    pub raw_bytes_observed: usize,
    pub sanitised_bytes_produced: usize,
    pub retained_bytes: usize,
    pub omitted_bytes: usize,
    pub sanitised_lines_produced: usize,
    pub retained_lines: usize,
    pub omitted_lines: usize,
    pub capture: String,
    /// Structured cleanup failure detail when cleanup is not
    /// confirmed complete (SE2a.3-C1).
    #[serde(default)]
    pub cleanup_failure: Option<CleanupFailure>,
    /// Stream-capture accounting for the merged output pipe
    /// (SE2a.3-C1, obligation 7), when the executor provides it.
    #[serde(default)]
    pub stream: Option<StreamCaptureReport>,
}

impl ExecResultSummary {
    pub fn from_result(result: &ExecResult) -> ExecResultSummary {
        ExecResultSummary {
            outcome: result.outcome.as_str().to_string(),
            exit_code: result.outcome.exit_code(),
            signal: result.outcome.signal(),
            reason: result.outcome.detail().map(str::to_string),
            duration_ms: result.duration.as_millis().min(u64::MAX as u128) as u64,
            timeout_clamped: result.timeout_clamped,
            redactions: result.redactions,
            cleanup: result.cleanup.as_str().to_string(),
            cleanup_reason: result.cleanup.detail().map(str::to_string),
            raw_bytes_observed: result.output.raw_bytes_observed,
            sanitised_bytes_produced: result.output.sanitised_bytes_produced,
            retained_bytes: result.output.retained_bytes,
            omitted_bytes: result.output.omitted_bytes,
            sanitised_lines_produced: result.output.sanitised_lines_produced,
            retained_lines: result.output.retained_lines,
            omitted_lines: result.output.omitted_lines,
            capture: result.output.capture.as_str().to_string(),
            cleanup_failure: result.cleanup.failure().cloned(),
            stream: result.stream,
        }
    }
}

/// One presentation effect of a `Session::poll`
/// drain, in stream order: the host applies them
/// verbatim to its transcript and makes no lifecycle
/// decision of its own — NEED detection, the fetch
/// decision, the cap and every history and logging
/// mutation have already happened inside the session.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Outcome {
    /// Provisional output: a chunk of the in-flight
    /// request's reasoning, appended to the thinking
    /// entry. Not history, not an answer.
    ReasoningDelta(String),
    /// Provisional output: a chunk of the in-flight
    /// request's answer text, appended to the answer
    /// entry. Becomes an answer only if the request
    /// completes with a committing disposition.
    AnswerDelta(String),
    /// The in-flight request completed. Self-contained:
    /// the usage travels with the outcome (there is no
    /// side channel), and `disposition` says what the
    /// reply was (see [`AnswerDisposition`]). The host
    /// collapses the thinking entry; for
    /// `DiscardedNeed` it removes the answer entry,
    /// for every other disposition it attaches `usage`
    /// to it.
    AnswerCompleted {
        /// The request's provider usage, when reported.
        usage: Option<Usage>,
        /// What became of the reply.
        disposition: AnswerDisposition,
    },
    /// A NEED fetch ran against the host's document:
    /// the host pushes its "fetching …" notice (the
    /// label and line count are all it needs) and
    /// sticks its transcript to the bottom. The
    /// follow-up request is already dispatched.
    Fetched {
        /// The fetched chunk's label, e.g.
        /// `lines 500–560`.
        label: String,
        /// How many source lines the chunk carries
        /// (0 = nothing found).
        line_count: usize,
    },
    /// A panel-level fact, rendered as a notice: a
    /// request error (`error — …`) or the empty-answer
    /// notice. The host collapses the thinking entry,
    /// pushes the notice and clears its in-flight
    /// entry indices — the old error arm's effects.
    Notice(String),
    /// The worker vanished without a `Done` (a
    /// panic): the host collapses the thinking entry
    /// and pushes its "request ended unexpectedly"
    /// notice. Unlike `Notice`, the host's in-flight
    /// entry indices are left as they are — the old
    /// disconnect branch's exact shape, preserved.
    Disconnected,
    /// The turn closed (its research-log `turn_end`
    /// is already written). Informational: the host
    /// has nothing to apply.
    TurnEnded,
    /// A prepared SHELL request is awaiting a host
    /// decision. `request` is the display-safe
    /// projection (never the environment map). The
    /// worker starts only from `Session::approve`.
    ApprovalRequested {
        execution_id: ExecutionId,
        request: ApprovalRequest,
    },
    /// The host denied the pending request
    /// (`Session::deny`); no worker ran.
    ExecutionDenied { execution_id: ExecutionId },
    /// The request was refused (no executor, no scope,
    /// invalid cwd, budget exhaustion, or a stale/
    /// invalidated approval); no worker ran.
    ExecutionRefused {
        execution_id: ExecutionId,
        reason: String,
    },
    /// A dispatched execution reached its terminal
    /// result (the reliable terminal-result channel;
    /// progress never travels here).
    ExecutionCompleted {
        execution_id: ExecutionId,
        result: ExecResultSummary,
    },
}

/// The shared outcome-disposition reducer (PG1 of the
/// shared-harness-runtime assessment): the one place
/// that decides what a turn's streamed outcomes amount
/// to — the answer text accumulates as *pending*, a
/// `Final` completion commits it as the turn's answer,
/// every other completion drops it, and `Notice`
/// outcomes collect in order. Everything else
/// (reasoning, fetches, disconnect, turn end) changes
/// nothing here.
///
/// Hosts keep their own presentation — the editor's
/// transcript entries, the CLI's printing — and take
/// these decisions from the sink instead of re-deriving
/// them from `AnswerDisposition` on their own: the CLI
/// driver reads `committed`/`notices` at turn end, and
/// the editor takes a `Final` turn's proposal text from
/// `committed`, so both frontends agree on what the
/// answer was.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct AnswerSink {
    pending: String,
    committed: Option<String>,
    notices: Vec<String>,
}

impl AnswerSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one outcome, in stream order.
    pub fn apply(&mut self, outcome: &Outcome) {
        match outcome {
            Outcome::AnswerDelta(text) => self.pending.push_str(text),
            Outcome::AnswerCompleted { disposition, .. } => {
                if *disposition == AnswerDisposition::Final {
                    self.committed = Some(std::mem::take(&mut self.pending));
                } else {
                    self.pending.clear();
                }
            }
            Outcome::Notice(text) => self.notices.push(text.clone()),
            _ => {}
        }
    }

    /// The in-flight answer text, not yet committed or
    /// dropped.
    pub fn pending(&self) -> &str {
        &self.pending
    }

    /// The turn's committed answer, once a `Final`
    /// completion has landed.
    pub fn committed(&self) -> Option<&str> {
        self.committed.as_deref()
    }

    /// Every notice, in the order the outcomes arrived.
    pub fn notices(&self) -> &[String] {
        &self.notices
    }
}

/// How a poll drain ended for the request it was
/// draining (session-internal flow; the successor of
/// the panel's old `AiFlow`).
enum PollEnd {
    /// Still streaming: the receiver goes back.
    Streaming,
    /// The turn finished (answer, error, empty reply
    /// or disconnect): the log turn closes.
    Finished,
    /// A follow-up request was dispatched inside the
    /// drain (a fetch round or the cap redispatch):
    /// the turn continues on the new receiver.
    Redispatched,
    /// A SHELL request produced a pending approval: the
    /// provider request completed, the turn stays open and
    /// waits for the host's one-shot decision.
    AwaitingApproval,
}

/// What a host needs to know after a
/// [`Session::cancel`]: the session has already
/// claimed the request's log end, closed the turn,
/// stopped the request and applied the history
/// rules; what remains host-side is presentation.
pub struct CancelReport {
    /// The cancelled request had produced answer
    /// text: the partial stands (the host marks its
    /// answer entry cancelled). With no answer text,
    /// the pending question has left the history and
    /// the host shows its "cancelled" notice instead.
    /// This is the old answer-entry distinction,
    /// observed from the accumulator side: the
    /// transport never emits an empty delta, so an
    /// answer entry exists host-side exactly when
    /// this is true.
    pub answer_had_text: bool,
}

/// One prepared request awaiting the host's one-shot decision
/// (A10). Session holds at most one. The executor and request are
/// pinned when the approval is prepared: changing the Session's
/// executor attachment afterwards cannot alter this approval's
/// execution.
struct PendingApproval {
    execution_id: ExecutionId,
    origin: (u64, u64),
    request: PreparedExecRequest,
    executor: Option<Arc<dyn ShellExecutor>>,
}

/// Progress sink wrapper: each `OutputSnapshot` is a complete,
/// bounded, independently sanitised display snapshot (never an
/// incremental chunk), so it is redacted as a whole against the
/// live registered-secret set — never fed into a streaming redactor
/// as if consecutive snapshots were consecutive chunks. A snapshot
/// whose producer did not attest boundary-safe redaction cannot be
/// shown safe, so it is omitted rather than forwarded. In a complete
/// cumulative snapshot the only possible not-yet-completed secret is
/// a trailing prefix of one, which is withheld (the next snapshot or
/// the final output resolves it); no redaction tail is ever held
/// back indefinitely.
struct RedactingSink {
    inner: Arc<dyn ExecutionSink>,
    secrets: SecretSet,
    /// Revision of the secret set the execution's collector was
    /// configured with. Truncated snapshots are only trusted while
    /// the live set still has this revision: a late-registered
    /// secret could sit as an invisible fragment at a head/tail
    /// retention seam. Complete snapshots are always re-redacted
    /// as a whole against the live set.
    collection_revision: u64,
}

/// Drop a trailing fragment that is a proper prefix of a registered
/// secret. Used on complete display snapshots: anything withheld is
/// still resolved by a later snapshot or the final output.
fn withhold_partial_secret_suffix(secrets: &[String], text: &str) -> String {
    let mut keep = text.len();
    let boundaries: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    for secret in secrets {
        let sbytes = secret.as_bytes();
        if sbytes.len() < 2 {
            continue;
        }
        for &idx in &boundaries {
            let k = text.len() - idx;
            if k == 0 || k >= sbytes.len() || idx >= keep {
                continue;
            }
            if text.as_bytes()[idx..] == sbytes[..k] {
                keep = idx;
            }
        }
    }
    text[..keep].to_string()
}

impl ExecutionSink for RedactingSink {
    fn progress(&self, snapshot: &OutputSnapshot) {
        // Safe redaction cannot be established for a snapshot whose
        // producer did not attest it (truncated or not): omit it.
        if !snapshot.boundary_safe_redaction {
            return;
        }
        // One consistent snapshot of the secret set: the revision
        // check and the redaction below use the same secrets.
        let (secrets, current_revision) = self.secrets.snapshot_with_revision();
        // A truncated snapshot's boundary safety was attested against
        // the secret set in force when it was collected. If a secret
        // was registered since, a fragment at the head/tail seam
        // cannot be detected by whole-snapshot redaction: omit it.
        if snapshot.truncated && current_revision != self.collection_revision {
            return;
        }
        let mut out = snapshot.clone();
        if !secrets.is_empty() {
            let (clean, _) = redact_with(&secrets, &snapshot.text);
            out.text = withhold_partial_secret_suffix(&secrets, &clean);
        }
        self.inner.progress(&out);
    }
}

/// Bounded single-slot replaceable mailbox handed to every executor
/// (including the mock) as its `ExecutionSink` (SE2a.3-C1). Its
/// `progress` only stores non-blockingly on the executor/supervisor
/// thread — arbitrary host sink code never runs there. `Session::poll`
/// drains the mailbox and forwards through [`RedactingSink`] on the
/// host's poll thread.
struct MailboxSink {
    mailbox: Arc<std::sync::Mutex<Option<OutputSnapshot>>>,
}

impl ExecutionSink for MailboxSink {
    fn progress(&self, snapshot: &OutputSnapshot) {
        if let Ok(mut slot) = self.mailbox.try_lock() {
            *slot = Some(snapshot.clone());
        }
    }
}

struct ExecProgress {
    executor: Arc<dyn ShellExecutor>,
    dispatch_id: DispatchId,
    mailbox: Arc<std::sync::Mutex<Option<OutputSnapshot>>>,
    sink: Arc<dyn ExecutionSink>,
}

#[derive(Clone)]
struct UnconfirmedCustody {
    executor: Arc<dyn ShellExecutor>,
    dispatch_id: DispatchId,
    execution_id: ExecutionId,
    started: Instant,
}

/// One AI conversation's engine-owned state. Exactly
/// one authoritative copy of each field lives here;
/// the host keeps no shadow of any of them.
pub struct Session {
    /// The session identity (PG3): minted at
    /// construction — or supplied by a host that must
    /// speak for the session before it exists (the
    /// daemon, whose refusal events precede driver
    /// construction) via `Session::with_id`. This one
    /// value is the identity in the session log (the
    /// logger is created with it) and in runtime
    /// events; hosts keep no second id for the session.
    id: String,
    /// The conversation title: derived deterministically
    /// from the first meaningful non-empty line of the
    /// first user question accepted into the
    /// conversation (never from UI width or additional
    /// model inference). `None` before the first
    /// accepted question and after `reset`; the session
    /// id survives both. Ordinary later turns do not
    /// replace it.
    title: Option<String>,
    /// Turns committed in this session, logged or not:
    /// the sequence the turn identity numbers. The log
    /// turn uses the same number when a logger is
    /// attached, so a turn's identity is one value
    /// across its runtime events and its log records.
    turn_seq: u64,
    /// The highest turn number ever reserved by a host
    /// (`reserve_turn_id`, PG5 amendment D1′): numbers
    /// at or below it are never reissued, even when the
    /// reserving turn ended before it could commit.
    turn_high_water: u64,
    /// A reservation not yet consumed by a commit: the
    /// next committed turn carries this number instead
    /// of `turn_seq + 1`. Cleared by the commit that
    /// consumes it or by `abandon_turn_reservation`.
    reserved_turn: Option<u64>,
    /// The committed turn currently in flight, if any:
    /// what `turn_id` reports, independent of logging.
    active_turn: Option<u64>,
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
    worker: Option<std::thread::JoinHandle<()>>,
    /// Facts the in-flight worker publishes as it
    /// observes them (HTTP status, usage), so the
    /// cancellation claim below records the real
    /// values instead of `status: None` when headers
    /// had already arrived (E2 B2.4).
    request_facts: Option<RequestFacts>,
    /// The in-flight request's accumulated reasoning
    /// and answer text (A5c): while a request runs,
    /// its stream text lives here — the finish logic
    /// and the NEED check read the accumulators, never
    /// the host's rendered transcript. Both reset at
    /// every dispatch, so no reasoning, answer text or
    /// (with the per-request usage arriving separately
    /// on `Done`) usage fact from one request can leak
    /// into the next, across fetch rounds and the cap
    /// redispatch alike.
    cur_reasoning: String,
    cur_answer: String,
    /// The active turn's capability snapshot (C2):
    /// taken from the resolved config at `send`'s
    /// commit and consulted by every NEED decision
    /// and redispatch of that turn. A profile edit —
    /// or even a `set_config` — landing mid-turn
    /// cannot alter it; the next turn re-snapshots.
    /// `None` between turns.
    turn_capabilities: Option<Capabilities>,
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
    /// The installed credential store (A6e-E4):
    /// the backend the persisted storage policy
    /// selects, built by the host
    /// (`gevcard::installed_store`) and attached
    /// here, so `stored` resolution goes through
    /// the engine's live path (`resolve_key_live`)
    /// identically for every host. `None` — the
    /// default — is the pre-E4 world: `stored`
    /// resolves `StoreUnavailable`.
    store: Option<Arc<dyn CredentialStore>>,
    /// Research logging (opt-in; see `super::ailog`):
    /// the session logger, created by the host at the
    /// first panel open that finds a log directory
    /// configured, and attached here. `None` — the
    /// default — changes nothing at all.
    log: Option<Arc<AiLogger>>,
    /// The host's layer-2 system prompt and its kind
    /// (C1 composition contract, `context::
    /// compose_layers`): a host that does not speak
    /// the viewer's NEED protocol — the lightweight
    /// CLI — sets this; `None` — the default, and the
    /// editor's permanent state — composes layer 1
    /// with the engine's protocol core, exactly as
    /// before C1, byte-identically. Whether layer 1
    /// (the profile's user instructions) joins a host
    /// prompt is decided at dispatch by the profile
    /// regime and the prompt kind — see
    /// `dispatch_with`.
    system_prompt: Option<(String, crate::context::HostPromptKind)>,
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
    /// The replaceable shell executor (SE1): absent by
    /// default; an enabled capability with no executor
    /// refuses explicitly, never falls back.
    executor: Option<Arc<dyn ShellExecutor>>,
    /// Host-supplied execution scope: base cwd, pinned
    /// shell resolution and environment source. Session
    /// never resolves a shell or reads the process
    /// environment itself.
    exec_scope: Option<ExecScope>,
    /// Optional host sink for execution progress
    /// (snapshots only; default drops them).
    exec_sink: Arc<dyn ExecutionSink>,
    /// Registered secrets shared with the logger when one is
    /// attached; owned by Session otherwise, so redaction works
    /// independently of persistent logging.
    secrets: SecretSet,
    /// At most one pending approval (A10).
    pending_approval: Option<PendingApproval>,
    /// The live execution owned by Session (A9).
    exec_handle: Option<ExecHandle>,
    /// Completion barrier for an execution transferred to custody
    /// (reset/cancel/drop, SE1-C2): the transferred worker remains an
    /// outstanding execution until the joiner finishes and cleanup
    /// is confirmed complete.
    custody: Option<CustodyWatch>,
    /// SE2a.3 registry custody barrier: set when a delivered
    /// result carried a custody token whose registry phase has
    /// not released the barrier. The Session barrier (send /
    /// approval / attach / conflicting execution refusals) stays
    /// held while this is present; `poll` refreshes it from the
    /// executor's custody status without ever blocking on
    /// cleanup. Distinct from `custody` above (the SE1 worker
    /// joiner watch), which tracks a transferred *worker*; this
    /// tracks *process custody* after the worker was joined and
    /// the result delivered.
    exec_custody: Option<(Arc<dyn ShellExecutor>, CustodyId)>,
    /// The pinned executor of the live execution (SE2a.3):
    /// custody queries and progress pulls for the in-flight
    /// dispatch go through it, never through a later attachment.
    live_executor: Option<Arc<dyn ShellExecutor>>,
    /// Progress forwarding source for the live execution
    /// (SE2a.3-C1): executor, dispatch identity, bounded session
    /// mailbox (populated by the MailboxSink handed to every
    /// executor including the mock), and the redacting host sink.
    /// On `poll`, snapshots are pulled and forwarded through the
    /// redacting sink — so host sink code runs on the host's poll
    /// thread, never on a supervisor or worker thread.
    exec_progress: Option<ExecProgress>,
    /// Non-Complete live result delivered without any custody token
    /// or recoverable per-dispatch report (SE2a.3-C1). Keeps the
    /// barrier fail-closed instead of silently releasing it.
    exec_unconfirmed: Option<UnconfirmedCustody>,
    /// Terminal result channel from the live worker.
    exec_result_rx: Option<Receiver<ExecResult>>,
    /// Observation context (dialect + effective cwd) for the
    /// live execution; taken when its result is processed.
    exec_observation: Option<(ExecDialect, PathBuf)>,
    /// Authorisation-decision outcomes produced outside
    /// `poll` (deny etc.) and delivered on the next drain.
    deferred_outcomes: VecDeque<Outcome>,
    /// Per-session execution identity sequence (never reset).
    shell_exec_seq: u64,
    /// Per-turn provider request sequence, independent of logging.
    turn_request_seq: u64,
    /// Per-turn shell attempt counter and observation
    /// accumulator (SE1 localised budgets).
    shell_attempts: usize,
    shell_observation_bytes: usize,
}

impl Default for Session {
    fn default() -> Session {
        Session::new()
    }
}

impl Session {
    pub fn new() -> Session {
        Session::with_id(crate::ailog::new_session_id())
    }

    /// A session with a host-supplied identity: the
    /// daemon mints the connection's id before the
    /// executing session exists (its refusal events
    /// precede driver construction) and hands it here,
    /// so the events already sent and the session that
    /// runs share one identity.
    pub fn with_id(id: String) -> Session {
        // Retention (PG4) stores sessions in the daemon
        // across connections and threads; pin the inferred
        // `Send`-ness so a future field cannot silently
        // revoke it.
        fn assert_send<T: Send>() {}
        assert_send::<Session>();
        Session {
            id,
            title: None,
            turn_seq: 0,
            turn_high_water: 0,
            reserved_turn: None,
            active_turn: None,
            config: None,
            history: Vec::new(),
            rx: None,
            cancel: None,
            worker: None,
            request_facts: None,
            cur_reasoning: String::new(),
            cur_answer: String::new(),
            turn_capabilities: None,
            fetch_rounds: 0,
            must_answer: false,
            cap_warned: false,
            store: None,
            log: None,
            system_prompt: None,
            log_turn: None,
            log_turn_seq: 0,
            log_req_seq: 0,
            log_ret_seq: 0,
            log_req_started: None,
            log_first_event: None,
            log_turn_error: false,
            log_turn_cap: false,
            executor: None,
            exec_scope: None,
            exec_sink: Arc::new(NullSink),
            secrets: SecretSet::new(),
            pending_approval: None,
            exec_handle: None,
            custody: None,
            exec_custody: None,
            exec_unconfirmed: None,
            live_executor: None,
            exec_progress: None,
            exec_result_rx: None,
            exec_observation: None,
            deferred_outcomes: VecDeque::new(),
            shell_exec_seq: 0,
            turn_request_seq: 0,
            shell_attempts: 0,
            shell_observation_bytes: 0,
        }
    }

    /// The session identity: the value the session log
    /// and the runtime events carry for this session.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The conversation title, when one is established:
    /// the first meaningful non-empty line of the first
    /// accepted user question, independent of display
    /// width and unchanged by later ordinary turns.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// The active turn's identity — session id and turn
    /// sequence as one value (`<session>/<n>`) — while
    /// a turn is committed; `None` between turns.
    pub fn turn_id(&self) -> Option<String> {
        self.active_turn.map(|n| format!("{}/{n}", self.id))
    }

    /// The identity the next committed turn will carry:
    /// for a host speaking immediately before dispatch
    /// (the daemon's per-connection events).
    /// The number of turns committed so far. Committed
    /// turn identities are `<id>/<n>` with n drawn from
    /// a monotonic sequence: n advances at each commit
    /// and is never reused or reset (see `reset`), but
    /// reservations (`reserve_turn_id`) can leave gaps —
    /// a burned number names no committed turn. A host
    /// retaining the session across connections (PG4)
    /// can still tell whether any turn was ever
    /// committed (this is zero exactly then).
    pub fn turn_seq(&self) -> u64 {
        self.turn_seq
    }

    pub fn next_turn_id(&self) -> String {
        format!("{}/{}", self.id, self.next_turn_number())
    }

    /// The number the next turn identity will use: one
    /// past the greater of the last committed number
    /// and the reservation high-water mark.
    fn next_turn_number(&self) -> u64 {
        self.turn_seq.max(self.turn_high_water) + 1
    }

    /// Reserve the next turn identity for a turn whose
    /// identity must be fixed before it can commit
    /// (PG5 amendment D1′: a daemon-owned detached
    /// execution registers under this identity). The
    /// number is burned immediately — the high-water
    /// mark advances whether or not the turn commits —
    /// and if the turn does commit, it commits under
    /// this number, so its runtime events and its log
    /// records carry the reserved identity. The host
    /// calls `abandon_turn_reservation` when the
    /// reserving turn ends without committing, so a
    /// later unrelated turn does not inherit the
    /// reservation (the number stays burned either way).
    pub fn reserve_turn_id(&mut self) -> String {
        let n = self.next_turn_number();
        self.turn_high_water = n;
        self.reserved_turn = Some(n);
        format!("{}/{}", self.id, n)
    }

    /// Drop a pending reservation without committing:
    /// the number stays burned (the high-water mark
    /// does not move back), but no later turn will
    /// commit under it.
    pub fn abandon_turn_reservation(&mut self) {
        self.reserved_turn = None;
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
    ///
    /// Attaching or replacing the logger is an
    /// idle-Session configuration operation: while a
    /// turn is active, an approval is pending, a
    /// shell execution is live or its transferred
    /// custody/cleanup is outstanding, this returns
    /// `Err` and mutates nothing — the current logger,
    /// the shared secret-set identity, the pending
    /// request and execution ownership stay untouched.
    /// On success, previously registered Session
    /// secrets join the logger's shared secret set.
    pub fn attach_logger(&mut self, log: Arc<AiLogger>) -> Result<(), LoggerAttachRefusal> {
        // Refresh registry custody before deciding refusal: a report
        // that has already reached a releasing phase must not refuse
        // logger attachment merely because no other entry point ran.
        self.refresh_custody_hold();
        if let Some(refusal) = self.logger_attach_refusal() {
            return Err(refusal);
        }
        // Share one registered-secret set between the logger and
        // the Session: host registrations on the logger protect
        // model-facing observations too, and Session registrations
        // protect every record.
        let set = log.secret_set();
        set.merge_from(&self.secrets);
        self.secrets = set;
        if let Some(title) = self.title.as_deref() {
            log.metadata_update(Some(title));
        }
        self.log = Some(log);
        Ok(())
    }

    /// The outstanding activity that makes logger
    /// attachment/replacement a refused configuration
    /// change, if any. Ordered so the most specific
    /// lifecycle state is reported: pending approval,
    /// live execution, transferred custody, then the
    /// active turn (provider inference / turn processing).
    fn logger_attach_refusal(&self) -> Option<LoggerAttachRefusal> {
        if self.pending_approval.is_some() {
            return Some(LoggerAttachRefusal::ApprovalPending);
        }
        if self.exec_handle.is_some() || self.exec_result_rx.is_some() {
            return Some(LoggerAttachRefusal::ExecutionActive);
        }
        if self.exec_custody.is_some()
            || self.exec_unconfirmed.is_some()
            || self
                .custody
                .as_ref()
                .map(CustodyWatch::outstanding)
                .unwrap_or(false)
        {
            return Some(LoggerAttachRefusal::CustodyOutstanding);
        }
        if self.active_turn.is_some() || self.rx.is_some() {
            return Some(LoggerAttachRefusal::TurnActive);
        }
        None
    }

    /// Register a credential value for scrubbing from model-facing
    /// observations, subsequent provider requests, progress
    /// snapshots, executor diagnostics and (when attached) log
    /// records. Works with logging on or off. Every non-empty value
    /// is scrubbed; there is no minimum-length restriction.
    pub fn add_secret(&mut self, secret: Option<&str>) {
        self.secrets.add(secret);
    }

    /// Install the host's layer-2 system prompt and
    /// its kind (see the `system_prompt` field). An
    /// empty string is a legitimate prompt (the CLI
    /// ask's, for now). Hosts that never call this —
    /// the editor, permanently — dispatch with
    /// `context::system_content` exactly as before.
    pub fn set_host_prompt(&mut self, content: String, kind: crate::context::HostPromptKind) {
        self.system_prompt = Some((content, kind));
    }

    /// The kind of host prompt this session composes
    /// with (the protocol core when none was set) —
    /// the research log's per-turn record names it.
    pub fn host_prompt_kind(&self) -> crate::context::HostPromptKind {
        match &self.system_prompt {
            Some((_, kind)) => *kind,
            None => crate::context::HostPromptKind::Protocol,
        }
    }

    /// Whether layer 1 (the config's user
    /// instructions) actually joins this session's
    /// wire prompt under the composition contract —
    /// the same rule `dispatch_with` applies, stated
    /// once for the per-turn effective record (E1):
    /// with a host prompt, layer 1 joins only under a
    /// named profile and never for command generation
    /// (D6); with no host prompt the composition is
    /// `system_content`, where layer 1 always joins.
    fn layer1_applied(&self, cfg: &crate::client::AiConfig) -> bool {
        match &self.system_prompt {
            Some((_, kind)) => {
                cfg.profile_name != crate::profile::DEFAULT_PROFILE
                    && *kind != crate::context::HostPromptKind::CliCommand
            }
            None => true,
        }
    }

    /// Attach the installed credential store
    /// (A6e-E4): the backend the persisted storage
    /// policy selects, built by the host through
    /// `gevcard::installed_store`. From here,
    /// `stored` providers resolve live through it
    /// (see `resolve_request_key`).
    pub fn attach_store(&mut self, store: Arc<dyn CredentialStore>) {
        self.store = Some(store);
    }

    /// Refusal for executor/scope/sink replacement while an
    /// execution is live or its custody is unresolved (SE2a.3-C1,
    /// B13; decision 1). Pending approvals remain replaceable
    /// because the approved executor/scope/request are already
    /// pinned.
    fn execution_attachment_refusal(&self) -> Option<LoggerAttachRefusal> {
        if self.exec_handle.is_some() || self.exec_result_rx.is_some() {
            return Some(LoggerAttachRefusal::ExecutionActive);
        }
        if self.exec_custody.is_some()
            || self.exec_unconfirmed.is_some()
            || self
                .custody
                .as_ref()
                .map(CustodyWatch::outstanding)
                .unwrap_or(false)
        {
            return Some(LoggerAttachRefusal::CustodyOutstanding);
        }
        None
    }

    /// Attach the replaceable shell executor (SE1): the
    /// `attach_logger`/`attach_store` pattern. An enabled
    /// shell capability with no executor refuses explicitly.
    /// Refuses while an execution is live or its custody is
    /// unresolved (SE2a.3-C1).
    pub fn attach_executor(
        &mut self,
        exec: Arc<dyn ShellExecutor>,
    ) -> Result<(), LoggerAttachRefusal> {
        self.refresh_custody_hold();
        if let Some(refusal) = self.execution_attachment_refusal() {
            return Err(refusal);
        }
        self.executor = Some(exec);
        Ok(())
    }

    /// Attach the host-supplied execution scope (base cwd,
    /// pinned shell resolution, environment source and the
    /// host-managed credential variable names). Session never
    /// resolves a shell executable and never reads the process
    /// environment itself. Refuses while an execution is live or
    /// its custody is unresolved (SE2a.3-C1).
    pub fn attach_exec_scope(&mut self, scope: ExecScope) -> Result<(), LoggerAttachRefusal> {
        self.refresh_custody_hold();
        if let Some(refusal) = self.execution_attachment_refusal() {
            return Err(refusal);
        }
        self.exec_scope = Some(scope);
        Ok(())
    }

    /// Attach the host sink for live execution progress
    /// (sanitised snapshots only; never terminal results). Refuses
    /// while an execution is live or its custody is unresolved, so
    /// the host sink cannot change mid-dispatch (SE2a.3-C1).
    pub fn attach_execution_sink(
        &mut self,
        sink: Arc<dyn ExecutionSink>,
    ) -> Result<(), LoggerAttachRefusal> {
        self.refresh_custody_hold();
        if let Some(refusal) = self.execution_attachment_refusal() {
            return Err(refusal);
        }
        self.exec_sink = sink;
        Ok(())
    }

    /// The installed credential store, when one is
    /// attached. The host reads it for its own
    /// engine-path resolutions (the model-list
    /// fetch resolves a bare provider through the
    /// same store).
    pub fn credential_store(&self) -> Option<&Arc<dyn CredentialStore>> {
        self.store.as_ref()
    }

    /// Resolve the config's key for one request —
    /// the session's one resolution entry (A6e-E4):
    /// through the installed store when one is
    /// attached (the live path: envelope read,
    /// origin binding, the HTTPS rule), the
    /// store-less A6d outcome otherwise. Called
    /// exactly once per request — by `send` for
    /// the first request of a turn, by `dispatch`
    /// for each NEED/cap redispatch — and the
    /// value it returns is the value dispatched
    /// and the value registered with the logger's
    /// redaction set.
    fn resolve_request_key(&self, cfg: &AiConfig) -> KeyResolution {
        resolve_key_live(cfg, self.store.as_deref())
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
        self.refresh_custody_hold();
        // B1 (policy ruling 5): a new turn is refused while an
        // execution remains active, without mutating the active
        // turn's history, identity, budgets, provider receiver or
        // execution ownership.
        if self.execution_active() {
            return SendOutcome::Refused(Refusal::ExecutionActive);
        }
        // The selection block is checked before
        // everything else: a blocked config has no
        // endpoint, no key and no model by
        // construction, and none of those absences is
        // the story — the story is that the send is
        // refused, full stop, so the user's request
        // can never reach a substitute endpoint.
        if cfg.selection_block.is_some() {
            return SendOutcome::Refused(Refusal::SelectedProviderRejected);
        }
        // The panel opens even when the active provider
        // is unusable; sending is where that refuses.
        // The refusal names the resolution class
        // (A6d, extended by E4): a missing env
        // credential is not a store failure, and a
        // stored provider whose store cannot produce
        // its credential refuses as the store outcome
        // it is — never as a keyless send. This is
        // the first request's one resolution
        // (A6e-E4): the value resolved here is the
        // value the dispatch below sends, and it is
        // registered with the logger's redaction set
        // now, before the turn's first record.
        let mut dispatch_key: Option<String> = None;
        if cfg.wants_key() {
            match self.resolve_request_key(&cfg) {
                KeyResolution::Key(value) => {
                    self.secrets.add(Some(&value));
                    dispatch_key = Some(value);
                }
                outcome => return SendOutcome::Refused(refusal_for(&outcome)),
            }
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
        // A pending approval from a previous turn is invalidated
        // by the new turn commit (A5): it can never start a worker.
        self.invalidate_pending_approval("superseded by a new turn");
        // The send is committed: the turn starts here,
        // before the first request goes out. The turn
        // sequence advances whether or not a logger is
        // attached — the turn identity exists in both
        // worlds, and the log turn takes the same
        // number when one is. A pending reservation
        // (PG5 amendment D1′) is consumed here: the
        // turn commits under its reserved number.
        // Without one, the commit takes the next
        // number past the high-water mark, so a burned
        // reservation is never reissued by an ordinary
        // commit either.
        let committed = match self.reserved_turn.take() {
            Some(n) => n,
            None => self.next_turn_number(),
        };
        self.turn_seq = committed;
        self.active_turn = Some(self.turn_seq);
        // The title is established once, from the first
        // accepted question (not a refused or cap-warned
        // submission, which returned above). It is logged
        // before the turn starts so a sequential log
        // reader sees the title change before the turn it
        // belongs to; later turns leave it alone.
        self.establish_title(question);
        if let Some(log) = &self.log {
            self.log_turn_seq = self.turn_seq;
            let tid = self.log_turn_seq;
            self.log_turn = Some(tid);
            self.log_req_seq = 0;
            self.log_ret_seq = 0;
            self.log_turn_error = false;
            self.log_turn_cap = false;
            // C1 (§9.6): every turn records the
            // effective resolution it commits under —
            // the config in force at THIS turn commit,
            // so a profile edit between turns is
            // visible as a changed record, never as a
            // silent mid-session drift.
            let effective = ailog::turn_effective_record(
                &cfg,
                self.host_prompt_kind(),
                self.layer1_applied(&cfg),
            );
            log.turn_start(tid, question, target, effective);
        }
        if let Some(last) = messages.into_iter().last() {
            self.history.push(last);
        }
        // The turn's capability snapshot (C2): from
        // this commit on, the turn executes under
        // exactly these capabilities, whatever edits
        // land while it runs.
        self.turn_capabilities = Some(cfg.capabilities);
        self.fetch_rounds = 0;
        self.must_answer = false;
        self.turn_request_seq = 0;
        self.shell_attempts = 0;
        self.shell_observation_bytes = 0;
        self.dispatch_with(dispatch_key);
        SendOutcome::Dispatched
    }

    /// The active turn's NEED capability, from its
    /// snapshot (C2): enabled when no turn snapshot
    /// stands (the legacy default).
    fn turn_need_enabled(&self) -> bool {
        self.turn_capabilities.map(|c| c.need).unwrap_or(true)
    }

    /// The active turn's shell capability, from its snapshot
    /// (SE1): disabled when no turn snapshot stands. The CLI
    /// command-generation host prompt (`gev -c`) stays
    /// generation-only irrespective of the shell capability
    /// (policy ruling 3).
    fn turn_shell_enabled(&self) -> bool {
        let enabled = self.turn_capabilities.map(|c| c.shell).unwrap_or(false);
        enabled
            && !matches!(
                &self.system_prompt,
                Some((_, crate::context::HostPromptKind::CliCommand))
            )
    }

    /// SE2a.3: refresh the registry custody hold from the
    /// executor's current status (non-blocking). Called from
    /// `poll` and from the `&mut self` entry points that consult
    /// the barrier (`send`, `approve`), so a barrier release is
    /// observed at the first consultation after the registry
    /// confirms it — never on elapsed time, and a missing entry
    /// is never treated as reclaimed.
    fn refresh_custody_hold(&mut self) {
        if let Some((executor, custody_id)) = self.exec_custody.clone() {
            if let Some(report) = executor.custody_status(custody_id) {
                if report.phase.releases_barrier() {
                    executor.acknowledge_custody(custody_id);
                    self.exec_custody = None;
                }
            }
        }
        if let Some(unconfirmed) = &self.exec_unconfirmed {
            if let Some(report) =
                exec::recover_dispatch_custody(&unconfirmed.executor, unconfirmed.dispatch_id)
            {
                let executor = unconfirmed.executor.clone();
                if report.phase.releases_barrier() {
                    executor.acknowledge_custody(report.custody_id);
                    self.exec_unconfirmed = None;
                } else {
                    self.exec_custody = Some((executor, report.custody_id));
                    self.exec_unconfirmed = None;
                }
            }
        }
        if let Some(watch) = self.custody.clone() {
            if !watch.outstanding() {
                // The transferred watch is settled (including an
                // acknowledged report that was later evicted). Clear
                // the settled Session watch so it cannot resurrect the
                // barrier or retain a stale executor reference.
                self.custody = None;
            }
        }
    }

    fn custody_owner_executor(&self) -> Option<Arc<dyn ShellExecutor>> {
        if let Some((executor, _)) = &self.exec_custody {
            return Some(executor.clone());
        }
        if let Some(unconfirmed) = &self.exec_unconfirmed {
            return Some(unconfirmed.executor.clone());
        }
        if let Some(executor) = &self.live_executor {
            return Some(executor.clone());
        }
        if let Some(executor) = self.custody.as_ref().and_then(CustodyWatch::executor) {
            return Some(executor);
        }
        self.executor.clone()
    }

    fn unconfirmed_pending_report(unconfirmed: &UnconfirmedCustody) -> CustodyReport {
        exec::unconfirmed_custody_report(
            unconfirmed.execution_id,
            unconfirmed.dispatch_id,
            unconfirmed.started,
            CustodyPhase::Failed,
            "custody could not be confirmed: no registry entry was recovered; \
             absence of an entry does not prove absence of a process"
                .to_string(),
        )
    }

    fn unconfirmed_abandonment_report(unconfirmed: &UnconfirmedCustody) -> CustodyReport {
        exec::unconfirmed_custody_report(
            unconfirmed.execution_id,
            unconfirmed.dispatch_id,
            unconfirmed.started,
            CustodyPhase::Abandoned,
            "unconfirmed custody abandoned by explicit Session request: \
             no registry entry was recovered and reclamation was not confirmed"
                .to_string(),
        )
    }

    fn execution_active(&self) -> bool {
        self.exec_handle.is_some()
            || self.exec_result_rx.is_some()
            || self.exec_custody.is_some()
            || self.exec_unconfirmed.is_some()
            || self
                .custody
                .as_ref()
                .map(CustodyWatch::outstanding)
                .unwrap_or(false)
    }

    /// Redispatch within a turn (a NEED fetch round
    /// or the cap's must-answer retry): resolves the
    /// request's key once, exactly as `send` does for
    /// the first request, registers it with the
    /// logger, and dispatches with that value. A
    /// stored provider whose resolution refuses
    /// returns the refusal — the caller ends the
    /// turn with it — rather than sending keyless;
    /// for `env`/`none` the pre-E4 behavior is
    /// unchanged (a resolution miss dispatches
    /// without a key). Session-internal since A5c:
    /// `send` and `poll`'s fetch/cap redispatches
    /// are the only callers of the dispatch pair.
    fn dispatch(&mut self) -> Result<(), Refusal> {
        let Some(cfg) = self.config.clone() else {
            return Ok(());
        };
        let key = match self.resolve_request_key(&cfg) {
            KeyResolution::Key(value) => {
                self.secrets.add(Some(&value));
                Some(value)
            }
            KeyResolution::NoKey => None,
            outcome if cfg.auth == AuthMethod::Stored => {
                return Err(refusal_for(&outcome));
            }
            _ => None,
        };
        self.dispatch_with(key);
        Ok(())
    }

    /// Dispatch the request for the current history
    /// on a worker thread (see `super::client::
    /// spawn_request_traced`), with the key the
    /// caller resolved for this request (A6e-E4:
    /// resolution happens exactly once per request,
    /// in `send` or `dispatch` — never again in
    /// here).
    fn dispatch_with(&mut self, key: Option<String>) {
        let Some(cfg) = self.config.clone() else {
            return;
        };
        // Per-turn request sequence (independent of logging):
        // the completed provider response's sequence is the
        // SHELL request origin's request component (A10).
        self.turn_request_seq += 1;
        // The C1 composition contract (§9.4): layer 1
        // (the config's user instructions) joins a
        // host prompt ONLY under a named profile, and
        // never joins the command-generation prompt
        // (D6). Under the default profile a host
        // prompt stands alone exactly as it did before
        // C1 — the CLI's legacy pin, preserved
        // deliberately. With no host prompt the
        // composition is `system_content`, unchanged.
        let shell_enabled = self.turn_shell_enabled();
        let shell_dialect = self.exec_scope.as_ref().map(|s| s.shell.dialect);
        let system = match &self.system_prompt {
            Some((content, kind)) => {
                let named = cfg.profile_name != crate::profile::DEFAULT_PROFILE;
                let base = if named && *kind != crate::context::HostPromptKind::CliCommand {
                    crate::context::compose_layers(&cfg.system_prompt_extra, content)
                } else {
                    content.clone()
                };
                if shell_enabled {
                    append_shell_layer(&base, shell_dialect)
                } else {
                    base
                }
            }
            None => system_content_configured(
                &cfg,
                self.turn_need_enabled(),
                shell_enabled,
                shell_dialect,
            ),
        };
        let mut messages = vec![ChatMessage::system(system)];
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
                self.secrets.add(key.as_deref());
                log.request_start(tid, rid, &body, &cfg.provider_name, &cfg.model, &cfg.base_url);
                Some(RequestTrace {
                    logger: log,
                    turn_id: tid,
                    request_id: rid,
                    need_enabled: self.turn_need_enabled(),
                })
            }
            _ => None,
        };
        self.log_req_started = Some(Instant::now());
        self.log_first_event = None;
        // A new request starts with clean accumulation:
        // nothing of the previous request's reasoning
        // or answer text carries over its boundary.
        self.cur_reasoning.clear();
        self.cur_answer.clear();
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let facts = RequestFacts::new();
        self.worker = Some(spawn_request_traced_with_facts(
            cfg,
            key,
            body,
            tx,
            cancel.clone(),
            trace,
            Some(facts.clone()),
        ));
        self.rx = Some(rx);
        self.cancel = Some(cancel);
        self.request_facts = Some(facts);
    }

    /// Reset the conversation: drop its engine-owned
    /// contents — history, any in-flight request, the
    /// loop counters and the cap warning — without a
    /// word. An open log turn closes as cancelled; the
    /// in-flight request's own end is claimed by its
    /// worker when it notices the cancellation (or
    /// lands late against the finalized turn — the
    /// logger's `turn_amend` path, unchanged). The
    /// host calls this from its conversation clear
    /// path and from its reload reset, and drops its
    /// own display state alongside. The configuration
    /// snapshot, the logger and the log id sequences
    /// survive: they belong to the gev session, not
    /// the conversation (and turn ids must never be
    /// reused while the logger remembers them).
    pub fn reset(&mut self) {
        self.invalidate_pending_approval("session reset");
        self.transfer_execution_to_custody();
        self.deferred_outcomes.clear();
        self.close_turn_cancelled();
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
        self.rx = None;
        self.cancel = None;
        self.request_facts = None;
        self.history.clear();
        self.cur_reasoning.clear();
        self.cur_answer.clear();
        self.turn_capabilities = None;
        self.fetch_rounds = 0;
        self.must_answer = false;
        self.cap_warned = false;
        self.turn_request_seq = 0;
        self.shell_attempts = 0;
        self.shell_observation_bytes = 0;
        // The title belongs to the conversation, so it
        // clears with the history; the session id, turn
        // sequence, config and logger survive. The clear
        // is recorded explicitly (and only when a title
        // was actually present, so no redundant update is
        // emitted).
        if self.title.take().is_some() {
            if let Some(log) = &self.log {
                log.metadata_update(None);
            }
        }
    }

    /// Establish the conversation title from `question`
    /// when none exists yet: the first meaningful
    /// non-empty line, trimmed, independent of display
    /// width. Only a committed send calls this, so a
    /// refused or cap-warned submission can never set a
    /// title. A logger attached from here on receives
    /// the corresponding metadata update; establishing a
    /// title on an already-titled conversation is a
    /// no-op (no redundant log event).
    fn establish_title(&mut self, question: &str) {
        if self.title.is_some() {
            return;
        }
        let Some(title) = question
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_string)
        else {
            return;
        };
        if let Some(log) = &self.log {
            log.metadata_update(Some(&title));
        }
        self.title = Some(title);
    }

    /// Close the active log turn as `cancelled`, when
    /// one is open (used by `cancel` and `reset`).
    /// Session-internal since A5d.
    fn close_turn_cancelled(&mut self) {
        self.active_turn = None;
        self.turn_capabilities = None;
        if let (Some(log), Some(tid)) = (self.log.clone(), self.log_turn.take()) {
            log.turn_end(tid, "cancelled");
        }
    }

    /// Cancel the in-flight request: the panel's old
    /// `ai_cancel` engine half, in its original order.
    /// The research log's `request_end` is claimed
    /// from here, with the partial response taken from
    /// the stream accumulators (the worker, still
    /// blocked on the stream, would otherwise claim it
    /// later and less completely; the logger's claim
    /// set makes this exactly-once either way), and
    /// the turn closes as cancelled. The request is
    /// then stopped — its flag set, its receiver
    /// dropped, so nothing it sends afterwards can
    /// reach a later request or conversation — and
    /// the history rules apply: a partial answer is
    /// kept as the assistant's message; with no answer
    /// text, the pending user message leaves history
    /// instead, so the wire record stays well-formed.
    /// The request's accumulation is consumed by the
    /// claim and the history push, and cleared.
    pub fn cancel(&mut self) -> CancelReport {
        self.invalidate_pending_approval("turn cancelled");
        self.transfer_execution_to_custody();
        if let (Some(log), Some(tid)) = (self.log.clone(), self.log_turn) {
            let duration_ms = self
                .log_req_started
                .map(|t| t.elapsed().as_millis() as u64)
                .unwrap_or(0);
            let ttft_ms = self
                .log_req_started
                .zip(self.log_first_event)
                .map(|(a, b)| b.duration_since(a).as_millis() as u64);
            log.request_end(RequestEnd {
                turn_id: tid,
                request_id: self.log_req_seq,
                outcome: "cancelled",
                status: self.request_facts.as_ref().and_then(|f| f.status()),
                duration_ms,
                time_to_first_token_ms: ttft_ms,
                usage: self.request_facts.as_ref().and_then(|f| f.usage()),
                error: None,
                response: Some(ResponseData {
                    content: self.cur_answer.clone(),
                    reasoning: self.cur_reasoning.clone(),
                    need_line: None,
                    partial: true,
                }),
            });
        }
        self.close_turn_cancelled();
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
        self.rx = None;
        self.cancel = None;
        self.request_facts = None;
        let answer_had_text = !self.cur_answer.is_empty();
        if answer_had_text {
            let text = std::mem::take(&mut self.cur_answer);
            self.history.push(ChatMessage::assistant(text));
        } else if matches!(self.history.last(), Some(m) if m.role == "user") {
            self.history.pop();
        }
        self.cur_reasoning.clear();
        CancelReport { answer_had_text }
    }

    /// Wait for the most recent request worker after a turn ends or is
    /// cancelled. A resident one-shot host can hold its execution slot
    /// until the HTTP worker and any late log writes have finished.
    pub fn wait_for_request_worker(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    // ---- Shell execution lifecycle (SE1) ----------------

    fn next_execution_id(&mut self) -> ExecutionId {
        self.shell_exec_seq += 1;
        ExecutionId(self.shell_exec_seq)
    }

    fn current_turn_for_records(&self) -> u64 {
        self.active_turn.unwrap_or(self.turn_seq)
    }

    fn escape_observation_text(text: &str) -> String {
        text.replace(exec::SHELL_START_MARKER, "&lt;:SHELL_Start:&gt;")
            .replace(exec::SHELL_END_MARKER, "&lt;:SHELL_End:&gt;")
    }

    fn format_duration(duration: Duration) -> String {
        let ms = duration.as_millis().min(u64::MAX as u128) as u64;
        format!("{ms}ms")
    }

    fn format_execution_observation(
        dialect: ExecDialect,
        cwd: &Path,
        result: &ExecResult,
        output_omitted_for_redaction: bool,
    ) -> String {
        let mut summary = match &result.outcome {
            ExecOutcome::Exited(code) => format!("exited {code}"),
            ExecOutcome::Signalled(sig) => format!("signalled {sig}"),
            ExecOutcome::TimedOut => "timed out".to_string(),
            ExecOutcome::Cancelled => "cancelled".to_string(),
            ExecOutcome::SpawnFailed(reason) => format!("spawn failed: {reason}"),
            ExecOutcome::Uncertain(reason) => format!("uncertain: {reason}"),
        };
        match &result.cleanup {
            CleanupStatus::Complete => summary.push_str(", cleanup complete"),
            CleanupStatus::SurvivorsPossible => {
                summary.push_str(", cleanup survivors possible")
            }
            CleanupStatus::Failed(failure) => {
                summary.push_str(&format!(", cleanup failed: {}", failure.reason));
            }
        }
        let mut out = format!(
            "[gev executed: {}, cwd {}, {}, {}]",
            dialect.as_str(),
            cwd.display(),
            summary,
            Self::format_duration(result.duration)
        );
        // SE2a.3 stream accounting: an incomplete stream capture
        // is stated next to the result, never folded into the
        // retention-truncation line below (the two are different
        // facts). Byte counts are drain-observed lower bounds
        // when unobserved output may remain.
        if let Some(stream) = &result.stream {
            if !stream.complete {
                out.push_str(&format!(
                    "\n[output capture incomplete: final drain stopped at {} ({} bytes handed to the collector during the drain, {} observed bytes discarded after the drain cap, EOF {}); counts are lower bounds]",
                    stream.stop.as_str(),
                    stream.drain_handed_bytes,
                    stream.drain_discarded_observed_bytes,
                    if stream.eof_reached { "reached" } else { "not reached" },
                ));
            }
        }
        if output_omitted_for_redaction {
            out.push_str(
                "\n[output omitted: replacement executor did not provide boundary-safe redaction for registered secrets]",
            );
        } else {
            let escaped = Self::escape_observation_text(&result.output.text);
            if !escaped.is_empty() {
                out.push('\n');
                out.push_str(&escaped);
            }
        }
        if result.output.truncated() {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            let stream_incomplete = result
                .stream
                .as_ref()
                .is_some_and(|s| !s.complete || s.unobserved_remaining_possible);
            if stream_incomplete {
                out.push_str(&format!(
                    "[output truncated: at least {} raw bytes observed (lower bound; stream capture incomplete); sanitised UTF-8 at least {} bytes produced ({} retained, {} omitted observed); at least {} lines produced ({} retained, {} omitted observed); stream stop {}]",
                    result.output.raw_bytes_observed,
                    result.output.sanitised_bytes_produced,
                    result.output.retained_bytes,
                    result.output.omitted_bytes,
                    result.output.sanitised_lines_produced,
                    result.output.retained_lines,
                    result.output.omitted_lines,
                    result
                        .stream
                        .as_ref()
                        .map(|s| s.stop.as_str())
                        .unwrap_or("unknown")
                ));
            } else {
                out.push_str(&format!(
                    "[output truncated: {} raw bytes observed; sanitised UTF-8 {} bytes produced ({} retained, {} omitted); {} lines produced ({} retained, {} omitted)]",
                    result.output.raw_bytes_observed,
                    result.output.sanitised_bytes_produced,
                    result.output.retained_bytes,
                    result.output.omitted_bytes,
                    result.output.sanitised_lines_produced,
                    result.output.retained_lines,
                    result.output.omitted_lines
                ));
            }
        }
        out
    }

    /// Enforce the cumulative observation budget BEFORE inserting an
    /// observation into history (A4/B5). Returns false when the
    /// observation would exceed the turn's budget. Registered
    /// secrets are scrubbed from every observation here as the final
    /// model-facing gate, independently of persistent logging.
    fn insert_shell_observation(&mut self, observation: String) -> bool {
        let observation = if self.secrets.is_empty() {
            observation
        } else {
            self.secrets.redact(&observation).0
        };
        if self
            .shell_observation_bytes
            .saturating_add(observation.len())
            > MAX_SHELL_OBSERVATION_BYTES
        {
            return false;
        }
        self.shell_observation_bytes += observation.len();
        self.history.push(ChatMessage::user(observation));
        true
    }

    fn trigger_must_answer(&mut self) {
        self.must_answer = true;
        self.log_turn_cap = true;
        self.history
            .push(ChatMessage::user(MUST_ANSWER_TEXT.to_string()));
    }

    /// Dispatch the follow-up provider request after a shell attempt;
    /// mirrors the NEED/cap redispatch error path.
    fn redispatch_after_shell(&mut self, outcomes: &mut Vec<Outcome>) -> PollEnd {
        match self.dispatch() {
            Ok(()) => PollEnd::Redispatched,
            Err(r) => {
                self.log_turn_error = true;
                outcomes.push(Outcome::Notice(format!(
                    "error — {}",
                    mid_turn_refusal_text(r)
                )));
                PollEnd::Finished
            }
        }
    }

    /// Outside `poll` (deny/invalidation follow-up): continue the turn
    /// after inserting the observation or triggering must-answer, and
    /// close the turn explicitly if the redispatch refuses.
    fn continue_after_shell_observation(&mut self, observation: String, outcomes: &mut Vec<Outcome>) {
        if !self.insert_shell_observation(observation) {
            self.trigger_must_answer();
        }
        if let Err(r) = self.dispatch() {
            self.log_turn_error = true;
            outcomes.push(Outcome::Notice(format!(
                "error — {}",
                mid_turn_refusal_text(r)
            )));
            self.cancel = None;
            self.turn_capabilities = None;
            self.finish_turn_log();
            outcomes.push(Outcome::TurnEnded);
        }
    }

    /// Invalidate a pending approval (A5/A10): the entry is consumed
    /// and the attempt records `refused`; a later approve/deny on that
    /// id is a no-op and never affects a newer pending request.
    fn invalidate_pending_approval(&mut self, reason: &str) {
        if let Some(pending) = self.pending_approval.take() {
            exec::write_execution_attempt(
                self.log.as_deref(),
                pending.origin.0,
                pending.execution_id,
                "refused",
                reason,
            );
        }
    }

    /// Hand a live execution to the custody joiner (A9.3): set its
    /// cancel flag, then move the handle to the exec module's joiner,
    /// which joins the worker and writes `execution_end`. Works with
    /// or without an attached logger. The returned watch becomes the
    /// Session's completion barrier: the transferred worker stays an
    /// outstanding execution (refusing new turns) until cleanup and
    /// joining complete; a contract violation keeps the barrier held.
    fn transfer_execution_to_custody(&mut self) {
        if let Some(handle) = self.exec_handle.take() {
            handle.control.cancel();
            self.exec_result_rx = None;
            self.exec_progress = None;
            self.exec_observation = None;
            // The joiner/watch now owns the pinned executor; do not
            // leave a stale live_executor on the Session after transfer.
            self.live_executor = None;
            self.custody = Some(exec::spawn_custody_joiner(handle));
        }
    }

    fn refuse_shell_attempt(
        &mut self,
        usage: Option<Usage>,
        execution_id: ExecutionId,
        reason: &str,
        outcomes: &mut Vec<Outcome>,
    ) -> PollEnd {
        exec::write_execution_attempt(
            self.log.as_deref(),
            self.current_turn_for_records(),
            execution_id,
            "refused",
            reason,
        );
        outcomes.push(Outcome::AnswerCompleted {
            usage,
            disposition: AnswerDisposition::DiscardedShell,
        });
        outcomes.push(Outcome::ExecutionRefused {
            execution_id,
            reason: reason.to_string(),
        });
        let observation = format!(
            "[gev shell: execution refused — {}; nothing ran]",
            Self::escape_observation_text(reason)
        );
        if !self.insert_shell_observation(observation) {
            self.trigger_must_answer();
        }
        self.redispatch_after_shell(outcomes)
    }

    /// The SHELL branch of `finish_done`: strict grammar, preparation,
    /// one-shot pending approval, explicit refusals (no executor / no
    /// scope / invalid cwd / budget exhaustion) or the malformed path.
    fn finish_shell_request(
        &mut self,
        usage: Option<Usage>,
        text: &str,
        outcomes: &mut Vec<Outcome>,
    ) -> PollEnd {
        let execution_id = self.next_execution_id();
        // Attempt cap: the next SHELL reply after MAX_SHELL_ATTEMPTS
        // triggers the existing must-answer path (B8 test 9).
        if self.shell_attempts >= MAX_SHELL_ATTEMPTS {
            exec::write_execution_attempt(
                self.log.as_deref(),
                self.current_turn_for_records(),
                execution_id,
                "refused",
                "shell attempt budget exhausted",
            );
            outcomes.push(Outcome::AnswerCompleted {
                usage,
                disposition: AnswerDisposition::DiscardedShell,
            });
            outcomes.push(Outcome::ExecutionRefused {
                execution_id,
                reason: "shell attempt budget exhausted".to_string(),
            });
            self.trigger_must_answer();
            return self.redispatch_after_shell(outcomes);
        }
        self.shell_attempts += 1;
        let parsed = match exec::parse_shell_request(text) {
            Ok(parsed) => parsed,
            Err(reason) => {
                exec::write_execution_attempt(
                    self.log.as_deref(),
                    self.current_turn_for_records(),
                    execution_id,
                    "malformed",
                    &reason,
                );
                outcomes.push(Outcome::AnswerCompleted {
                    usage,
                    disposition: AnswerDisposition::DiscardedShell,
                });
                let observation = format!(
                    "[gev shell: malformed request — {}; nothing ran]",
                    Self::escape_observation_text(&reason)
                );
                if !self.insert_shell_observation(observation) {
                    self.trigger_must_answer();
                }
                return self.redispatch_after_shell(outcomes);
            }
        };
        // Absent executor with an enabled capability is an explicit
        // refusal, never a fallback to plain text.
        if self.executor.is_none() {
            return self.refuse_shell_attempt(
                usage,
                execution_id,
                "no shell executor attached",
                outcomes,
            );
        }
        let Some(scope) = self.exec_scope.clone() else {
            return self.refuse_shell_attempt(
                usage,
                execution_id,
                "no execution scope configured",
                outcomes,
            );
        };
        let cwd = match &parsed.cwd {
            Some(raw) => exec::resolve_lexical_path(&scope.base_cwd, Path::new(raw)),
            None => exec::resolve_lexical_path(&scope.base_cwd, Path::new("")),
        };
        if !cwd.is_absolute() || !cwd.is_dir() {
            let reason = format!(
                "working directory does not exist or is not a directory: {}",
                cwd.display()
            );
            return self.refuse_shell_attempt(usage, execution_id, &reason, outcomes);
        }
        let (timeout_s, timeout_clamped) = match parsed.timeout_s {
            Some(s) if s > exec::MAX_SHELL_TIMEOUT_S => {
                (exec::MAX_SHELL_TIMEOUT_S, true)
            }
            Some(s) => (s, false),
            None => (exec::DEFAULT_SHELL_TIMEOUT_S, false),
        };
        // Complete child environment under J-1: shell-init and
        // supervisor internals removed, deterministic additions, then
        // credential exclusions LAST.
        let mut credential_vars = scope.credential_vars.clone();
        if let Some(cfg) = &self.config {
            let name = cfg.api_key_env.trim();
            if !name.is_empty() {
                credential_vars.push(OsString::from(name));
            }
        }
        let env = exec::build_child_environment(
            &scope.env,
            &credential_vars,
            exec::DETERMINISTIC_ENV_ADDITIONS,
        );
        let (secret_snapshot, secret_revision) = self.secrets.snapshot_with_revision();
        let request = PreparedExecRequest {
            execution_id,
            dispatch_id: DispatchId::mint(),
            command: parsed.command,
            shell: scope.shell.clone(),
            cwd,
            env,
            timeout: Duration::from_secs(timeout_s),
            timeout_clamped,
            output_limits: OutputLimits::default(),
            redaction: RedactionConfig::with_revision(secret_snapshot, secret_revision),
        };
        let view = ApprovalRequest::from_prepared(&request);
        outcomes.push(Outcome::AnswerCompleted {
            usage,
            disposition: AnswerDisposition::DiscardedShell,
        });
        // A newer request replaces a pending one: the old approval is
        // invalidated (records refused).
        if self.pending_approval.is_some() {
            self.invalidate_pending_approval("superseded by a newer shell request");
        }
        self.pending_approval = Some(PendingApproval {
            execution_id,
            origin: (self.turn_seq, self.turn_request_seq),
            request,
            // Pin the executor at preparation: later attachment
            // changes cannot alter this approval's execution.
            executor: self.executor.clone(),
        });
        outcomes.push(Outcome::ApprovalRequested {
            execution_id,
            request: view,
        });
        PollEnd::AwaitingApproval
    }

    /// Approve the pending request with this exact execution ID.
    /// Identity is checked BEFORE consuming the pending entry: a stale
    /// decision is a no-op and never affects a newer pending request.
    /// The worker starts only inside this transition; duplicate
    /// approve/deny calls on the same id find no entry. Defensive
    /// guard: an approval never overwrites a live execution handle or
    /// result receiver.
    pub fn approve(&mut self, id: ExecutionId) -> bool {
        self.refresh_custody_hold();
        if self.execution_active() {
            return false;
        }
        let matches = self
            .pending_approval
            .as_ref()
            .map(|p| p.execution_id == id)
            .unwrap_or(false);
        if !matches {
            return false;
        }
        let pending = self.pending_approval.take().expect("identity checked");
        let Some(executor) = pending.executor.clone() else {
            let mut outcomes = Vec::new();
            self.refuse_shell_attempt(
                None,
                id,
                "no shell executor attached",
                &mut outcomes,
            );
            self.deferred_outcomes.extend(outcomes);
            return true;
        };
        let control = ExecControl::new();
        let (tx, rx) = mpsc::channel();
        let origin = pending.origin;
        let request = pending.request.clone();
        let collection_revision = request.redaction.revision();
        let logger = self.log.clone();
        let sink: Arc<dyn ExecutionSink> = Arc::new(RedactingSink {
            inner: self.exec_sink.clone(),
            secrets: self.secrets.clone(),
            collection_revision,
        });
        let mailbox: Arc<std::sync::Mutex<Option<OutputSnapshot>>> =
            Arc::new(std::sync::Mutex::new(None));
        let worker_sink: Arc<dyn ExecutionSink> = Arc::new(MailboxSink {
            mailbox: mailbox.clone(),
        });
        let worker_control = control.clone();
        let worker_logger = logger.clone();
        let worker_request = request.clone();
        // SE2a.3-C1: pin the executor and dispatch identity for
        // custody queries and progress pulls for this dispatch.
        let pinned_executor = executor.clone();
        self.live_executor = Some(pinned_executor.clone());
        self.exec_progress = Some(ExecProgress {
            executor: pinned_executor.clone(),
            dispatch_id: request.dispatch_id,
            mailbox,
            sink,
        });
        self.exec_observation = Some((request.shell.dialect, request.cwd.clone()));
        let worker = std::thread::spawn(move || {
            // Committed execution dispatch: written at worker start,
            // before the executor is called; process_started is false.
            exec::write_execution_start(
                worker_logger.as_deref(),
                origin.0,
                origin,
                &worker_request,
            );
            let started = Instant::now();
            let execution_id = worker_request.execution_id;
            let timeout_clamped = worker_request.timeout_clamped;
            let mut result = if worker_control.is_cancelled() {
                let mut r = ExecResult::new(execution_id, ExecOutcome::Cancelled);
                r.duration = started.elapsed();
                r.timeout_clamped = timeout_clamped;
                r
            } else if !worker_request.cwd.is_dir() {
                let mut r = ExecResult::new(
                    execution_id,
                    ExecOutcome::SpawnFailed(format!(
                        "working directory does not exist: {}",
                        worker_request.cwd.display()
                    )),
                );
                r.duration = started.elapsed();
                r.timeout_clamped = timeout_clamped;
                r
            } else if !worker_request.shell.executable.is_file() {
                let mut r = ExecResult::new(
                    execution_id,
                    ExecOutcome::SpawnFailed(format!(
                        "shell executable does not exist: {}",
                        worker_request.shell.executable.display()
                    )),
                );
                r.duration = started.elapsed();
                r.timeout_clamped = timeout_clamped;
                r
            } else {
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    executor.execute(worker_request, worker_control.clone(), worker_sink)
                })) {
                    Ok(result) => result,
                    Err(_) => {
                        let mut r = ExecResult::new(
                            execution_id,
                            ExecOutcome::Uncertain("executor panicked".to_string()),
                        );
                        r.duration = started.elapsed();
                        r.timeout_clamped = timeout_clamped;
                        r.cleanup = CleanupStatus::Failed(CleanupFailure::unattempted(
                            "executor panicked; custody preserved for registry observation",
                        ));
                        r
                    }
                }
            };
            // Session owns execution identity and timeout-clamp
            // metadata: never trust arbitrary executor-returned values.
            result.execution_id = execution_id;
            result.timeout_clamped = timeout_clamped;
            let _ = tx.send(result.clone());
            result
        });
        self.exec_handle = Some(
            ExecHandle::new(
                worker,
                control,
                id,
                request.timeout_clamped,
                request.output_limits,
                logger,
                origin.0,
            )
            .with_redaction_revision(collection_revision)
            .with_executor(pinned_executor)
            .with_dispatch_id(request.dispatch_id),
        );
        self.exec_result_rx = Some(rx);
        true
    }

    /// Deny the pending request with this exact execution ID. Identity
    /// is checked before consuming; stale denials are no-ops.
    pub fn deny(&mut self, id: ExecutionId) -> bool {
        let matches = self
            .pending_approval
            .as_ref()
            .map(|p| p.execution_id == id)
            .unwrap_or(false);
        if !matches {
            return false;
        }
        let pending = self.pending_approval.take().expect("identity checked");
        exec::write_execution_attempt(
            self.log.as_deref(),
            pending.origin.0,
            id,
            "denied",
            "denied by host",
        );
        let mut outcomes = vec![Outcome::ExecutionDenied { execution_id: id }];
        self.continue_after_shell_observation(
            "[gev shell: execution denied by the host; nothing ran]".to_string(),
            &mut outcomes,
        );
        self.deferred_outcomes.extend(outcomes);
        true
    }

    /// Cancel an execution by ID. For a live execution this sets its
    /// execution-local cancel control and returns true; the terminal
    /// `Cancelled` result still flows back through `poll`. For a
    /// pending approval ID it cancels the approval (defined
    /// semantics): the pending entry is consumed, an
    /// `execution_attempt{refused, reason: "approval cancelled by
    /// host"}` is recorded, an `ExecutionRefused` outcome is queued
    /// and the turn continues — no worker runs. Unknown/stale IDs
    /// return false and change nothing.
    pub fn cancel_execution(&mut self, id: ExecutionId) -> bool {
        if let Some(handle) = &self.exec_handle {
            if handle.execution_id == id {
                handle.control.cancel();
                return true;
            }
        }
        let pending_matches = self
            .pending_approval
            .as_ref()
            .map(|p| p.execution_id == id)
            .unwrap_or(false);
        if pending_matches {
            let pending = self.pending_approval.take().expect("identity checked");
            exec::write_execution_attempt(
                self.log.as_deref(),
                pending.origin.0,
                id,
                "refused",
                "approval cancelled by host",
            );
            let mut outcomes = vec![Outcome::ExecutionRefused {
                execution_id: id,
                reason: "approval cancelled by host".to_string(),
            }];
            self.continue_after_shell_observation(
                "[gev shell: approval cancelled by host; nothing ran]".to_string(),
                &mut outcomes,
            );
            self.deferred_outcomes.extend(outcomes);
            return true;
        }
        false
    }

    /// SE2a.3: the custody report for the dispatch whose
    /// unresolved custody currently holds this Session's
    /// barrier, if any. Status inspection stays possible while
    /// the barrier is held; this never blocks on cleanup.
    pub fn custody_status(&self) -> Option<CustodyReport> {
        if let Some((executor, custody_id)) = &self.exec_custody {
            return executor.custody_status(*custody_id);
        }
        if let Some(unconfirmed) = &self.exec_unconfirmed {
            if let Some(report) =
                exec::recover_dispatch_custody(&unconfirmed.executor, unconfirmed.dispatch_id)
            {
                return Some(report);
            }
            return Some(Self::unconfirmed_pending_report(unconfirmed));
        }
        self.custody.as_ref()?.custody_report()
    }

    /// SE2a.3: all outstanding custody reports from the
    /// executor that owns this Session's held custody (or the
    /// attached executor when nothing is held), including any
    /// Session-side unconfirmed entry that has no registry record.
    pub fn outstanding_custody(&self) -> Vec<CustodyReport> {
        let mut reports = self
            .custody_owner_executor()
            .map(|executor| executor.outstanding_custody())
            .unwrap_or_default();
        let push_unique = |reports: &mut Vec<CustodyReport>, report: CustodyReport| {
            if !reports.iter().any(|r| {
                r.custody_id == report.custody_id && r.dispatch_id == report.dispatch_id
            }) {
                reports.push(report);
            }
        };
        if let Some(unconfirmed) = &self.exec_unconfirmed {
            if let Some(report) =
                exec::recover_dispatch_custody(&unconfirmed.executor, unconfirmed.dispatch_id)
            {
                if !report.phase.releases_barrier() {
                    push_unique(&mut reports, report);
                }
            } else {
                push_unique(&mut reports, Self::unconfirmed_pending_report(unconfirmed));
            }
        }
        if let Some(watch) = &self.custody {
            if let Some(report) = watch.custody_report() {
                if !report.phase.releases_barrier() {
                    push_unique(&mut reports, report);
                }
            }
        }
        if let Some((executor, custody_id)) = &self.exec_custody {
            if let Some(report) = executor.custody_status(*custody_id) {
                if !report.phase.releases_barrier() {
                    push_unique(&mut reports, report);
                }
            }
        }
        reports
    }

    /// SE2a.3: bounded shutdown of the executor that owns this
    /// Session's held custody (or the attached executor), reported as
    /// a Session-wide outcome. An executor-local `Drained` is never
    /// returned as `Drained` while this Session still holds an
    /// outstanding or unconfirmed custody barrier; the local outcome
    /// supplies the executor's entries and Session state contributes
    /// any unconfirmed entry the executor cannot know about. Hosts
    /// must call shutdown before process exit — abrupt exit cannot
    /// guarantee descendant cleanup. Returns `None` when no executor
    /// is known to this Session.
    pub fn shutdown_executor(&self, deadline: Duration) -> Option<ShutdownOutcome> {
        let executor = self.custody_owner_executor()?;
        let local = executor.shutdown(deadline);
        let mut outstanding = match local {
            ShutdownOutcome::Drained => Vec::new(),
            ShutdownOutcome::Outstanding(reports) => reports,
        };
        for report in self.outstanding_custody() {
            if !outstanding.iter().any(|r| {
                r.custody_id == report.custody_id && r.dispatch_id == report.dispatch_id
            }) {
                outstanding.push(report);
            }
        }
        if outstanding.is_empty() {
            Some(ShutdownOutcome::Drained)
        } else {
            Some(ShutdownOutcome::Outstanding(outstanding))
        }
    }

    /// SE2a.3: explicitly abandon the custody holding this
    /// Session's barrier, through the executor's recorded
    /// abandonment transition or, when no registry entry can be
    /// recovered, a Session-side recorded unconfirmed abandonment
    /// identifying the affected dispatch and stating that reclamation
    /// was not confirmed. This is the *only* way a failed or
    /// unresolved custody barrier releases without confirmed
    /// reclamation; the returned report preserves the distinction from
    /// successful reclamation. No automatic abandonment exists.
    /// Returns `None` when no custody is held.
    pub fn abandon_custody(&mut self) -> Option<CustodyReport> {
        if let Some((executor, custody_id)) = self.exec_custody.clone() {
            let report = executor.abandon_custody(custody_id);
            match &report {
                Some(r) if r.phase.releases_barrier() => {
                    executor.acknowledge_custody(custody_id);
                    self.exec_custody = None;
                }
                _ => {
                    // The transition has not published a releasing
                    // phase yet (e.g. the lease was still with the
                    // supervisor): the barrier stays held and the
                    // recorded request takes effect at transfer.
                }
            }
            return report;
        }
        if let Some(unconfirmed) = self.exec_unconfirmed.clone() {
            if let Some(report) = exec::recover_dispatch_custody(
                &unconfirmed.executor,
                unconfirmed.dispatch_id,
            ) {
                let result = unconfirmed.executor.abandon_custody(report.custody_id);
                match &result {
                    Some(r) if r.phase.releases_barrier() => {
                        unconfirmed.executor.acknowledge_custody(report.custody_id);
                        self.exec_unconfirmed = None;
                    }
                    Some(_) => {
                        self.exec_unconfirmed = None;
                        self.exec_custody =
                            Some((unconfirmed.executor.clone(), report.custody_id));
                    }
                    None => {
                        // Keep the fail-closed unconfirmed barrier when
                        // the executor could not record abandonment.
                    }
                }
                return result;
            }
            // No registry entry can be recovered. Record the explicit
            // Session-side abandonment (identified by dispatch, stating
            // reclamation was not confirmed) and only then release the
            // barrier by consuming exec_unconfirmed.
            let report = Self::unconfirmed_abandonment_report(&unconfirmed);
            self.exec_unconfirmed = None;
            return Some(report);
        }
        let watch = self.custody.clone()?;
        let report = watch.abandon_custody();
        if let Some(report) = &report {
            if report.phase.releases_barrier() {
                self.refresh_custody_hold();
            }
        }
        report
    }

    fn count_text_lines(text: &str) -> usize {
        if text.is_empty() {
            return 0;
        }
        let newlines = text.bytes().filter(|b| *b == b'\n').count();
        if text.ends_with('\n') {
            newlines
        } else {
            newlines + 1
        }
    }

    /// Scrub registered secrets from executor diagnostics and the
    /// bounded excerpt. For a truncated excerpt whose producer did
    /// not attest boundary-safe redaction, or whose boundary safety
    /// was attested against a secret set that has since changed, fail
    /// closed: drop the excerpt text and report omitted output
    /// instead of transmitting it. Returns true when output was
    /// failed closed.
    fn apply_result_redaction(
        result: &mut ExecResult,
        secrets: &[String],
        collection_revision: u64,
        current_revision: u64,
    ) -> bool {
        if secrets.is_empty() {
            return false;
        }
        let mut extra = 0usize;
        result.outcome = match &result.outcome {
            ExecOutcome::SpawnFailed(reason) => {
                let (clean, n) = redact_with(secrets, reason);
                extra += n;
                ExecOutcome::SpawnFailed(clean)
            }
            ExecOutcome::Uncertain(reason) => {
                let (clean, n) = redact_with(secrets, reason);
                extra += n;
                ExecOutcome::Uncertain(clean)
            }
            other => other.clone(),
        };
        result.cleanup = match &result.cleanup {
            CleanupStatus::Failed(failure) => {
                let (clean, n) = redact_with(secrets, &failure.reason);
                extra += n;
                CleanupStatus::Failed(CleanupFailure {
                    reason: clean,
                    ..failure.clone()
                })
            }
            other => other.clone(),
        };
        if result.output.truncated()
            && (!result.output.boundary_safe_redaction
                || current_revision != collection_revision)
        {
            result.output.text.clear();
            result.output.retained_bytes = 0;
            result.output.retained_lines = 0;
            result.output.omitted_bytes = result.output.sanitised_bytes_produced;
            result.output.omitted_lines = result.output.sanitised_lines_produced;
            result.redactions += extra;
            return true;
        }
        if !result.output.text.is_empty() {
            let (clean, n) = redact_with(secrets, &result.output.text);
            if n > 0 {
                let new_bytes = clean.len();
                let new_lines = Self::count_text_lines(&clean);
                result.output.text = clean;
                result.output.retained_bytes = new_bytes;
                result.output.sanitised_bytes_produced = result.output.omitted_bytes + new_bytes;
                result.output.retained_lines = new_lines;
                result.output.sanitised_lines_produced = result.output.omitted_lines + new_lines;
                result.redactions += n;
            }
        }
        result.redactions += extra;
        false
    }

    /// Process the live execution's terminal result once, non-blocking.
    fn poll_execution_result(&mut self, outcomes: &mut Vec<Outcome>) {
        let received = match &self.exec_result_rx {
            Some(rx) => match rx.try_recv() {
                Ok(result) => Some(Ok(result)),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(())),
            },
            None => None,
        };
        let Some(received) = received else { return };
        self.exec_result_rx = None;
        let handle = self.exec_handle.take();
        let (
            mut result,
            logger,
            turn_id,
            exec_id,
            timeout_clamped,
            limits,
            collection_revision,
            mut result_executor,
            dispatch_id,
        ) = match (received, handle)
        {
            (Ok(result), Some(handle)) => {
                let ExecHandle {
                    worker,
                    control: _,
                    execution_id,
                    timeout_clamped,
                    output_limits,
                    logger,
                    turn_id,
                    redaction_revision,
                    executor,
                    dispatch_id,
                } = handle;
                let _ = worker.join();
                (
                    result,
                    logger,
                    turn_id,
                    execution_id,
                    timeout_clamped,
                    output_limits,
                    redaction_revision,
                    executor,
                    dispatch_id,
                )
            }
            (Ok(result), None) => {
                let id = result.execution_id;
                let clamped = result.timeout_clamped;
                (
                    result,
                    self.log.clone(),
                    self.current_turn_for_records(),
                    id,
                    clamped,
                    OutputLimits::default(),
                    u64::MAX,
                    None,
                    DispatchId(0),
                )
            }
            (Err(()), Some(handle)) => {
                let ExecHandle {
                    worker,
                    control: _,
                    execution_id,
                    timeout_clamped,
                    output_limits,
                    logger,
                    turn_id,
                    redaction_revision,
                    executor,
                    dispatch_id,
                } = handle;
                let joined = worker.join();
                let result = match joined {
                    Ok(result) => result,
                    Err(_) => {
                        let mut r = ExecResult::new(
                            execution_id,
                            ExecOutcome::Uncertain(
                                "execution worker terminated unexpectedly".to_string(),
                            ),
                        );
                        r.cleanup = CleanupStatus::Failed(CleanupFailure::unattempted(
                            "execution worker terminated unexpectedly; custody preserved for registry observation",
                        ));
                        r
                    }
                };
                (
                    result,
                    logger,
                    turn_id,
                    execution_id,
                    timeout_clamped,
                    output_limits,
                    redaction_revision,
                    executor,
                    dispatch_id,
                )
            }
            (Err(()), None) => return,
        };
        // SE2a.3-C1 custody barrier: the worker has been joined and
        // the result is about to be delivered. A non-Complete result
        // with no token recovers custody by the globally unique
        // dispatch identity; with no recoverable evidence it keeps a
        // fail-closed unconfirmed barrier rather than silently
        // releasing. A token follows the registry until a
        // barrier-releasing phase (Confirmed Reclaimed or recorded
        // Abandoned) is observed.
        let previous_progress = self.exec_progress.take();
        if result_executor.is_none() {
            result_executor = previous_progress
                .as_ref()
                .map(|p| p.executor.clone())
                .or_else(|| self.live_executor.take());
        }
        self.live_executor = None;
        if let Some(executor) = result_executor {
            if result.custody_id.is_none() {
                if result.cleanup != CleanupStatus::Complete {
                    if let Some(report) = exec::recover_dispatch_custody(&executor, dispatch_id) {
                        result.custody_id = Some(report.custody_id);
                    } else {
                        self.exec_unconfirmed = Some(UnconfirmedCustody {
                            executor: executor.clone(),
                            dispatch_id,
                            execution_id: exec_id,
                            started: Instant::now(),
                        });
                    }
                } else if let Some(report) =
                    exec::recover_dispatch_custody(&executor, dispatch_id)
                {
                    // The holder consumed a clean result whose terminal
                    // report was reclaimed inline; acknowledge it so
                    // bounded retention cannot fill with observed
                    // completions.
                    if report.phase.releases_barrier() {
                        executor.acknowledge_custody(report.custody_id);
                    }
                }
            }
            if let Some(custody_id) = result.custody_id {
                let released = matches!(
                    executor.custody_status(custody_id),
                    Some(report) if report.phase.releases_barrier()
                );
                if released {
                    executor.acknowledge_custody(custody_id);
                } else {
                    self.exec_custody = Some((executor, custody_id));
                }
            }
        }
        // Session-owned identity and clamp metadata; enforce output
        // limits and accounting at the replacement boundary.
        result.execution_id = exec_id;
        result.timeout_clamped = timeout_clamped;
        normalize_excerpt(&mut result.output, limits);
        let (secrets, current_revision) = self.secrets.snapshot_with_revision();
        let output_omitted_for_redaction = Self::apply_result_redaction(
            &mut result,
            &secrets,
            collection_revision,
            current_revision,
        );
        normalize_excerpt(&mut result.output, limits);
        let (dialect, cwd) = self
            .exec_observation
            .take()
            .unwrap_or((ExecDialect::Bash, PathBuf::new()));
        let mut observation = Self::format_execution_observation(
            dialect,
            &cwd,
            &result,
            output_omitted_for_redaction,
        );
        if !secrets.is_empty() {
            let (clean, n) = redact_with(&secrets, &observation);
            if n > 0 {
                observation = clean;
                result.redactions += n;
            }
        }
        exec::write_execution_end(logger.as_deref(), turn_id, &result);
        outcomes.push(Outcome::ExecutionCompleted {
            execution_id: exec_id,
            result: ExecResultSummary::from_result(&result),
        });
        if !self.insert_shell_observation(observation) {
            self.trigger_must_answer();
        }
        if let Err(r) = self.dispatch() {
            self.log_turn_error = true;
            outcomes.push(Outcome::Notice(format!(
                "error — {}",
                mid_turn_refusal_text(r)
            )));
            self.cancel = None;
            self.turn_capabilities = None;
            self.finish_turn_log();
            outcomes.push(Outcome::TurnEnded);
        }
    }

    // ---- The drain (A5c) ------------------------------
    // `poll` and its finish/fetch halves are the
    // panel's old `poll_ai_events` / `ai_on_event` /
    // `ai_finish_done` / `ai_do_fetch` with the state
    // references re-homed: every decision is made
    // here, and only presentation effects cross back
    // to the host, as `Outcome`s.

    /// Drain the in-flight request once (non-blocking):
    /// consume every event the worker has delivered so
    /// far, run the finish logic on a completion —
    /// including a NEED fetch against `doc` and the
    /// cap-exhaustion redispatch, both performed inside
    /// this call — and return the presentation outcomes
    /// in the order they occurred. One call resolves at
    /// most one request: a redispatched follow-up's
    /// events are drained by the next call, exactly as
    /// the host's old drain returned after dispatching.
    /// With no request in flight this returns empty.
    /// The host drives the cadence (it calls `poll`
    /// from its event loop); the session has no loop,
    /// timer or thread of its own.
    pub fn poll(&mut self, doc: &dyn HostDocument) -> Vec<Outcome> {
        let mut outcomes = Vec::new();
        // SE2a.3-C1 progress forwarding: pull the latest snapshot
        // from the session mailbox (populated by MailboxSink for
        // every executor, including the mock) or the executor's
        // dispatch-keyed mailbox, and forward it through the
        // redacting sink here, on the host's poll thread — host sink
        // code never runs on a supervisor or worker thread.
        if let Some(progress) = &self.exec_progress {
            let from_mailbox = progress
                .mailbox
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let snapshot = from_mailbox.or_else(|| {
                progress.executor.take_progress(progress.dispatch_id)
            });
            if let Some(snapshot) = snapshot {
                progress.sink.progress(&snapshot);
            }
        }
        // SE2a.3 custody barrier refresh: if the registry now
        // reports a barrier-releasing phase for the held token,
        // the barrier clears. This only *queries* status —
        // poll never waits on cleanup.
        self.refresh_custody_hold();
        // Authorisation-decision outcomes produced outside poll
        // (deny etc.) drain first.
        outcomes.extend(self.deferred_outcomes.drain(..));
        // A live execution's terminal result and follow-up dispatch
        // can complete even with no provider request streaming.
        self.poll_execution_result(&mut outcomes);
        let Some(rx) = self.rx.take() else {
            return outcomes;
        };
        let mut end = PollEnd::Streaming;
        loop {
            match rx.try_recv() {
                Ok(AiEvent::Reasoning(s)) => {
                    self.note_first_event();
                    self.cur_reasoning.push_str(&s);
                    outcomes.push(Outcome::ReasoningDelta(s));
                }
                Ok(AiEvent::Token(s)) => {
                    self.note_first_event();
                    self.cur_answer.push_str(&s);
                    outcomes.push(Outcome::AnswerDelta(s));
                }
                Ok(AiEvent::Error(msg)) => {
                    self.log_turn_error = true;
                    outcomes.push(Outcome::Notice(format!("error — {msg}")));
                    end = PollEnd::Finished;
                    break;
                }
                Ok(AiEvent::Done { usage }) => {
                    end = self.finish_done(usage, doc, &mut outcomes);
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The worker vanished without a Done
                    // (a panic): surface it, never hang.
                    self.log_turn_error = true;
                    outcomes.push(Outcome::Disconnected);
                    end = PollEnd::Finished;
                    break;
                }
            }
        }
        match end {
            PollEnd::Streaming => self.rx = Some(rx),
            PollEnd::Finished => {
                self.cancel = None;
                self.turn_capabilities = None;
                self.finish_turn_log();
                outcomes.push(Outcome::TurnEnded);
            }
            // A follow-up request was dispatched during
            // the drain; its receiver is already in
            // place and the taken one is spent.
            PollEnd::Redispatched => {}
            // A SHELL request is awaiting the host's one-shot
            // approval: the provider request completed, the
            // turn stays open with its capability snapshot.
            PollEnd::AwaitingApproval => {
                self.cancel = None;
            }
        }
        outcomes
    }

    /// Note the in-flight request's first streamed
    /// event (the cancellation claim's TTFT input).
    fn note_first_event(&mut self) {
        if self.log_first_event.is_none() {
            self.log_first_event = Some(Instant::now());
        }
    }

    /// Close out the active log turn (a request flow
    /// reached its end): the outcome is the turn's
    /// error when one was seen, else `cap_stopped`
    /// when the fetch cap forced the final answer,
    /// else `answered`.
    fn finish_turn_log(&mut self) {
        self.active_turn = None;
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

    /// A completed reply: record it in history and run
    /// the NEED check — a reply containing a NEED line
    /// is a fetch request, not a final answer (unless
    /// the model has been told to answer with what it
    /// has). The reply's text is the answer accumulator
    /// (taken, so the next request starts clean); the
    /// usage travels with the completion outcome.
    fn finish_done(
        &mut self,
        usage: Option<Usage>,
        doc: &dyn HostDocument,
        outcomes: &mut Vec<Outcome>,
    ) -> PollEnd {
        let text = std::mem::take(&mut self.cur_answer);
        self.cur_reasoning.clear();
        if text.is_empty() {
            outcomes.push(Outcome::AnswerCompleted {
                usage,
                disposition: AnswerDisposition::Empty,
            });
            outcomes.push(Outcome::Notice(
                "the model returned an empty answer".to_string(),
            ));
            return PollEnd::Finished;
        }
        self.history.push(ChatMessage::assistant(text.clone()));
        // SE1 arbitration (A4, fail-closed): when shell is enabled
        // and any SHELL delimiter is present, the reply is a SHELL
        // attempt — parse strictly or count malformed — and never
        // falls through to NEED parsing. With shell disabled the
        // path is untouched, so NEED behaviour stays byte-for-byte
        // existing and SHELL-shaped text is ordinary final text.
        if self.turn_shell_enabled() && !self.must_answer && exec::contains_shell_markers(&text) {
            return self.finish_shell_request(usage, &text, outcomes);
        }
        // C2 enforcement: the NEED interpretation runs
        // only under the turn's enabled capability.
        // Disabled, the reply — NEED-shaped or not —
        // is ordinary response text: no retrieval, no
        // redispatch, no fetch-budget consumption, no
        // discarded/retained disposition; it falls
        // through to the Final completion below with
        // its exact text standing in history.
        if self.turn_need_enabled() && !self.must_answer {
            if let Some(need) = parse_need(&text) {
                if self.fetch_rounds < MAX_FETCH_ROUNDS {
                    // The reply was a request, not an
                    // answer: its entry is discarded and
                    // the fetch runs (see `do_fetch`).
                    let raw = text
                        .lines()
                        .find(|l| l.trim_start().starts_with("NEED:"))
                        .map(|l| l.trim().to_string());
                    outcomes.push(Outcome::AnswerCompleted {
                        usage,
                        disposition: AnswerDisposition::DiscardedNeed,
                    });
                    return self.do_fetch(need, raw, doc, outcomes);
                }
                self.must_answer = true;
                self.log_turn_cap = true;
                self.history
                    .push(ChatMessage::user(MUST_ANSWER_TEXT.to_string()));
                outcomes.push(Outcome::AnswerCompleted {
                    usage,
                    disposition: AnswerDisposition::RetainedNeed,
                });
                return match self.dispatch() {
                    Ok(()) => PollEnd::Redispatched,
                    Err(r) => {
                        self.log_turn_error = true;
                        outcomes.push(Outcome::Notice(format!(
                            "error — {}",
                            mid_turn_refusal_text(r)
                        )));
                        PollEnd::Finished
                    }
                };
            }
        }
        self.must_answer = false;
        outcomes.push(Outcome::AnswerCompleted {
            usage,
            disposition: AnswerDisposition::Final,
        });
        PollEnd::Finished
    }

    /// Run one NEED fetch against the host's document
    /// and dispatch the follow-up request with the
    /// chunk in history.
    fn do_fetch(
        &mut self,
        need: Need,
        raw_line: Option<String>,
        doc: &dyn HostDocument,
        outcomes: &mut Vec<Outcome>,
    ) -> PollEnd {
        self.fetch_rounds += 1;
        let fetch_started = Instant::now();
        let fetched = fetch(doc, &need);
        // The retrieval is a research-log event: the
        // request that triggered it is the request
        // just finished (the current per-turn count).
        // Counted only when a logger and an open turn
        // exist — otherwise nothing is recorded, as
        // before.
        if let (Some(log), Some(tid)) = (self.log.clone(), self.log_turn) {
            self.log_ret_seq += 1;
            let (kind, argument) = match &need {
                Need::Lines(a, b) => ("lines", format!("{a}-{b}")),
                Need::Section(p) => ("section", p.clone()),
                Need::Find(t) => ("find", t.clone()),
            };
            log.retrieval(
                tid,
                self.log_ret_seq,
                self.log_req_seq,
                kind,
                &argument,
                raw_line.as_deref(),
                &fetched.content,
                fetched.line_count,
                fetch_started.elapsed().as_millis() as u64,
            );
        }
        outcomes.push(Outcome::Fetched {
            label: fetched.label,
            line_count: fetched.line_count,
        });
        self.history.push(ChatMessage::user(fetched.content));
        match self.dispatch() {
            Ok(()) => PollEnd::Redispatched,
            Err(r) => {
                self.log_turn_error = true;
                outcomes.push(Outcome::Notice(format!(
                    "error — {}",
                    mid_turn_refusal_text(r)
                )));
                PollEnd::Finished
            }
        }
    }

    // ---- Test seam ----------------------------------
    // Not part of the host interface: the suite
    // stages mid-conversation states (a bare channel
    // for a streaming or vanished worker, a seeded
    // history) that the production paths reach only
    // through a live dispatch.

    /// Install an in-flight request's channel pair
    /// without dispatching (test seam: the suite
    /// simulates a streaming or vanished worker with a
    /// bare channel). Since A7c the seam also compiles
    /// under gev-ai's `test-support` feature — the
    /// gevcard pattern — because gev's panel suite,
    /// now across the crate boundary, stages its
    /// disconnect pins through it; a release build
    /// (neither cfg) never sees it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn install_request(&mut self, rx: Receiver<AiEvent>, cancel: Arc<AtomicBool>) {
        self.rx = Some(rx);
        self.cancel = Some(cancel);
    }

    /// Seed the history with one message without a
    /// send (test seam: the drain-level disconnect
    /// pin stages the conversation a bare channel
    /// then acts on). Compiled under the same
    /// `test-support` gate as `install_request` (A7c).
    #[cfg(any(test, feature = "test-support"))]
    pub fn seed_history(&mut self, message: ChatMessage) {
        self.history.push(message);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Pending approval invalidation and worker custody transfer
        // on Session drop (A5/A9.3): works with or without a logger.
        self.invalidate_pending_approval("session closed");
        self.transfer_execution_to_custody();
    }
}

#[cfg(test)]
mod sink_tests {
    use super::{AnswerDisposition, AnswerSink, Outcome};

    fn completed(disposition: AnswerDisposition) -> Outcome {
        Outcome::AnswerCompleted {
            usage: None,
            disposition,
        }
    }

    #[test]
    fn final_completion_commits_the_accumulated_text() {
        let mut sink = AnswerSink::new();
        sink.apply(&Outcome::AnswerDelta("par".to_string()));
        sink.apply(&Outcome::ReasoningDelta("ignored".to_string()));
        sink.apply(&Outcome::AnswerDelta("tial".to_string()));
        assert_eq!(sink.pending(), "partial");
        assert_eq!(sink.committed(), None);
        sink.apply(&completed(AnswerDisposition::Final));
        assert_eq!(sink.committed(), Some("partial"));
        assert_eq!(sink.pending(), "");
    }

    #[test]
    fn non_final_completions_drop_the_pending_text() {
        for disposition in [
            AnswerDisposition::Empty,
            AnswerDisposition::DiscardedNeed,
            AnswerDisposition::RetainedNeed,
        ] {
            let mut sink = AnswerSink::new();
            sink.apply(&Outcome::AnswerDelta("need: lines 1-2".to_string()));
            sink.apply(&completed(disposition));
            assert_eq!(sink.committed(), None, "{disposition:?} commits nothing");
            assert_eq!(sink.pending(), "", "{disposition:?} clears the buffer");
            // The turn continues (a fetch or the cap
            // redispatch): fresh deltas accumulate and a
            // later Final commits only those.
            sink.apply(&Outcome::AnswerDelta("answer".to_string()));
            sink.apply(&completed(AnswerDisposition::Final));
            assert_eq!(sink.committed(), Some("answer"));
        }
    }

    #[test]
    fn notices_collect_in_order_and_other_outcomes_change_nothing() {
        let mut sink = AnswerSink::new();
        sink.apply(&Outcome::Notice("first".to_string()));
        sink.apply(&Outcome::Fetched {
            label: "lines 1–2".to_string(),
            line_count: 2,
        });
        sink.apply(&Outcome::Disconnected);
        sink.apply(&Outcome::Notice("second".to_string()));
        sink.apply(&Outcome::TurnEnded);
        assert_eq!(sink.notices(), ["first", "second"]);
        assert_eq!(sink.committed(), None);
        assert_eq!(sink.pending(), "");
    }
}

#[cfg(test)]
mod b1_guard_tests {
    use super::*;
    use crate::exec::ResolvedShell;
    use std::sync::mpsc;

    #[cfg(windows)]
    #[test]
    fn windows_session_recovers_dispatch_and_holds_until_settled() {
        use crate::exec::windows::{test_seams, tests::registered::isolated};
        use crate::exec::windows_shell::{resolve_windows_shell, ShellSelection};
        use crate::exec::WindowsShellExecutor;

        // Isolate global failure injection and terminal shutdown.
        let name = "session::b1_guard_tests::windows_session_recovers_dispatch_and_holds_until_settled";
        if std::env::var("GEV_CUSTODY_CHILD").as_deref() != Ok(name) {
            return isolated(name, Duration::from_secs(30));
        }
        let executor = Arc::new(WindowsShellExecutor::new());
        let shell = resolve_windows_shell(
            ShellSelection::Explicit("pwsh"),
            &std::env::vars_os().collect::<Vec<_>>(),
        )
        .unwrap();
        let mut session = Session::new();
        session.attach_executor(executor.clone()).unwrap();
        for case in ["reclaim", "panic", "unconfirmed"] {
            let dispatch = DispatchId::mint();
            let id = ExecutionId(dispatch.0);
            let request = PreparedExecRequest {
                execution_id: id,
                dispatch_id: dispatch,
                command: "exit 259".into(),
                shell: shell.clone(),
                cwd: std::env::current_dir().unwrap(),
                env: vec![],
                timeout: Duration::from_secs(10),
                timeout_clamped: false,
                output_limits: OutputLimits::default(),
                redaction: RedactionConfig::default(),
            };
            session.pending_approval = Some(PendingApproval {
                execution_id: id,
                origin: (1, 1),
                request,
                executor: Some(executor.clone()),
            });
            match case {
                "reclaim" => test_seams::arm_job_query_failure(5, usize::MAX),
                "panic" => {
                    test_seams::arm_job_query_failure(5, usize::MAX);
                    test_seams::arm_panic_after_acquisition_success();
                }
                _ => test_seams::arm_panic_before_arming(),
            }
            assert!(session.approve(id));
            let mut outcomes = vec![];
            let end = Instant::now() + Duration::from_secs(12);
            while session.exec_result_rx.is_some() {
                session.poll_execution_result(&mut outcomes);
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(5));
            }
            session.poll_execution_result(&mut outcomes);
            let [Outcome::ExecutionCompleted { result, .. }] = outcomes.as_slice() else {
                panic!("expected one terminal result: {outcomes:?}");
            };
            assert_eq!(result.cleanup, "failed");
            let held = session.custody_status().unwrap();
            assert_eq!(held.dispatch_id, dispatch);
            assert!(!held.phase.releases_barrier());
            assert_eq!(
                session.attach_executor(executor.clone()),
                Err(LoggerAttachRefusal::CustodyOutstanding)
            );
            if case == "reclaim" {
                assert_eq!(result.exit_code, Some(259));
                test_seams::clear_job_query_failure();
                while session.execution_active() {
                    session.refresh_custody_hold();
                    assert!(Instant::now() < end);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(
                    executor.custody_status(held.custody_id).unwrap().phase,
                    CustodyPhase::Reclaimed
                );
                assert_eq!(result.cleanup, "failed");
            } else {
                assert_eq!(result.outcome, "uncertain");
                test_seams::clear_job_query_failure();
                if case == "panic" {
                    assert_eq!(
                        executor
                            .custody_status_for_dispatch(dispatch)
                            .unwrap()
                            .custody_id,
                        held.custody_id
                    );
                } else {
                    assert!(executor.custody_status_for_dispatch(dispatch).is_none());
                    assert!(matches!(session.shutdown_executor(Duration::ZERO),
                        Some(ShutdownOutcome::Outstanding(rows)) if rows.iter().any(|r| r.dispatch_id == dispatch)));
                }
                let released = session.abandon_custody().unwrap();
                assert_eq!(released.phase, CustodyPhase::Abandoned);
                assert!(released.resources_not_reclaimed);
                assert!(session.abandon_custody().is_none());
            }
            assert!(!session.execution_active());
        }
    }

    #[test]
    fn approve_refuses_to_overwrite_live_execution_handle_and_receiver() {
        let mut session = Session::new();
        let (tx, rx) = mpsc::channel::<ExecResult>();
        let handle = ExecHandle::new(
            std::thread::spawn(|| {
                ExecResult::new(ExecutionId(1), ExecOutcome::Exited(0))
            }),
            ExecControl::new(),
            ExecutionId(1),
            false,
            OutputLimits::default(),
            None,
            0,
        );
        session.exec_handle = Some(handle);
        session.exec_result_rx = Some(rx);
        let request = PreparedExecRequest {
            execution_id: ExecutionId(2),
            dispatch_id: DispatchId::mint(),
            command: "echo x".to_string(),
            shell: ResolvedShell {
                dialect: ExecDialect::Bash,
                executable: PathBuf::from("/bin/bash"),
            },
            cwd: PathBuf::from("/tmp"),
            env: Vec::new(),
            timeout: Duration::from_secs(120),
            timeout_clamped: false,
            output_limits: OutputLimits::default(),
            redaction: RedactionConfig::default(),
        };
        session.pending_approval = Some(PendingApproval {
            execution_id: ExecutionId(2),
            origin: (1, 1),
            request,
            executor: None,
        });
        assert!(
            !session.approve(ExecutionId(2)),
            "approve must refuse while an execution handle is live"
        );
        assert_eq!(
            session
                .exec_handle
                .as_ref()
                .expect("live handle retained")
                .execution_id,
            ExecutionId(1)
        );
        assert!(
            session.exec_result_rx.is_some(),
            "live result receiver not overwritten"
        );
        assert_eq!(
            session
                .pending_approval
                .as_ref()
                .expect("pending entry left untouched")
                .execution_id,
            ExecutionId(2)
        );
        let _ = tx.send(ExecResult::new(ExecutionId(1), ExecOutcome::Exited(0)));
        let handle = session.exec_handle.take().expect("handle");
        let _ = handle.worker.join();
    }
}
