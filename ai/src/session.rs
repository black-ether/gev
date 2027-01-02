//! Shared conversation history, provider requests and native SHELL execution.
//! Hosts supply configuration, context and an optional execution owner, then
//! drive the lifecycle through `poll` and consume its presentation outcomes.

mod native;
use native::PendingBatch;
mod file_tracking;
pub mod segments;
pub mod round_status;
pub mod state;
pub mod tool_trims;
pub use round_status::RoundStatus;
pub use file_tracking::{
    DirectEditDiff, FileChange, FileChangeClassification, FileChangeKind, FileChangeSource,
};
pub use crate::usage::UsageSums;
mod observation;
pub use observation::*;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use super::ailog::{self, AiLogger, RequestTrace, SecretSet, TargetInfo};
use super::client::{
    resolve_key_live, spawn_native_request, AiConfig, AiEvent, ChatMessage, CredentialStore,
    InvocationId, KeyResolution, Message, ReasoningReplay, RequestFacts, SegmentRetention,
    ToolStatus, Usage,
};
use super::context::{est_messages_tokens, system_content};
use super::exec::{
    self, ArtifactReference, ArtifactStatus, CleanupFailure, CleanupStatus, CustodyId,
    CustodyPhase, CustodyReport, CustodyWatch, DispatchId, ExecControl, ExecDialect, ExecHandle,
    ExecOutcome, ExecResult, ExecScope, ExecutionId, ExecutionSink, NullSink, OutputLimits,
    OutputSnapshot, PreparedExecRequest, ShellExecutor, ShutdownOutcome,
    StreamCaptureReport,
};
use crate::schedule::{ScheduleReceipt, ScheduleSubmitter};

/// The whole-request soft cap, in estimated tokens: a
/// first Enter over the cap only warns; a second sends.
pub const SOFT_CAP_TOKENS: usize = 8_000;

/// Why a send refused, as `SendOutcome::Refused`
/// reports it: the host renders the notice (the texts
/// are host-side, as they always were).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The previous provider request is still active.
    TurnActive,
    /// Native history requires its original endpoint and model with SHELL enabled.
    ReplayRequiresReset,
    /// The JSON request exceeds the hard context bound.
    ContextTooLarge,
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
    /// A live shell execution is in progress.
    ExecutionActive,
    /// An execution transferred to custody or its cleanup is unresolved.
    CustodyOutstanding,
}

impl std::fmt::Display for LoggerAttachRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TurnActive => "a turn is active",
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
/// (A6e-E4): a SHELL redispatch whose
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
/// [`Outcome::AnswerCompleted`] reports it. Only
/// `Final` is a committed answer a host may present as
/// one; a SHELL reply is protocol output, never answer
/// material.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AnswerDisposition {
    /// A committed final answer: it closes the turn
    /// and stands as the reply.
    Final,
    /// No answer text arrived: nothing is committed;
    /// the host shows its empty-answer notice (the
    /// `Notice` outcome that follows).
    Empty,
    /// The provider accepted a native batch. Its provisional commentary is discarded.
    ToolBatch,
}

/// The display-safe summary of a terminal shell result
/// carried by [`Outcome::ExecutionCompleted`]. Never
/// carries the environment map or raw output text.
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

/// Plain-data aggregate of one completed turn's usage, work and timing.
/// Fresh input is derived at display as `input - cache_read - cache_write`
/// and is deliberately not stored.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TurnSummary {
    /// Provider usage summed from the turn's rounds; a component is present
    /// only when at least one round reported it.
    pub usage: UsageSums,
    /// Provider request rounds dispatched in the turn.
    pub requests: u64,
    /// Tool calls settled in the turn.
    pub tool_calls: u64,
    /// Settled tool calls whose status was not success (including refusals
    /// and cancellations).
    pub tool_failures: u64,
    /// Largest single round's input token count; zero when none was reported.
    pub peak_prompt_tokens: u64,
    /// Outbound trimming actions (stubs, dropped exchanges or shortened
    /// results) during the turn.
    pub trim_count: u64,
    /// Closed segments collapsed during the turn. Their projected bytes
    /// removed are included in `trim_bytes`.
    #[serde(default)]
    pub trim_segments: u64,
    /// Total content bytes dropped by those trimming actions and collapses.
    pub trim_bytes: u64,
    /// Wall-clock time from the turn's first request to its completion.
    pub duration_ms: u64,
    /// The session's cumulative active time at this turn's completion
    /// (`Session::active_ms`): this turn plus every earlier active window
    /// the session kept, including time restored by a resume. Zero when the
    /// host has no active-time figure to show.
    #[serde(default)]
    pub session_active_ms: u64,
    /// One-time context-window detection note for this turn's stats line
    /// (failure/absent report only; success produces no note).
    #[serde(default)]
    pub context_note: Option<String>,
}

/// One presentation effect of a `Session::poll`
/// drain, in stream order: the host applies them
/// verbatim to its transcript and makes no lifecycle
/// decision of its own — native tool admission
/// and every history and logging mutation have already
/// happened inside the session.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Outcome {
    /// An embedded host acknowledged a scheduled job.
    #[serde(skip)]
    ScheduleAccepted(ScheduleReceipt),
    /// One native slot settled. Execution and custody evidence use the execution ID.
    NativeToolSettled {
        invocation_id: InvocationId,
        execution_id: ExecutionId,
        status: ToolStatus,
    },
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
    /// collapses the thinking entry and attaches `usage`
    /// to the answer entry.
    AnswerCompleted {
        /// The request's provider usage, when reported.
        usage: Option<Usage>,
        /// What became of the reply.
        disposition: AnswerDisposition,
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
    /// Provisional live output for one execution. Snapshots are complete
    /// display snapshots (never concatenated) and are coalesced per poll.
    ExecutionOutput {
        execution_id: ExecutionId,
        snapshot: OutputSnapshot,
    },
    /// A dispatched execution started; `command` is the full display command
    /// (the persisted record keeps its own scrubbed, bounded form).
    ExecutionStarted {
        execution_id: ExecutionId,
        command: String,
    },
    /// Worktree file changes caused by one drained native shell batch.
    FileChanges {
        #[serde(default)]
        source: FileChangeSource,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell_segment_ordinal: Option<u64>,
        batch_id: u64,
        turn_id: u64,
        request_id: u64,
        files: Vec<FileChange>,
        /// A3 direct-edit diff evidence for inline display; absent for
        /// shell-observed worktree changes. Never carries unscrubbed content.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direct_diff: Option<DirectEditDiff>,
    },
    /// A segment checkpoint closed: its global round range and model text
    /// (`None` for a mechanical close).
    Checkpoint {
        first_round: u64,
        last_round: u64,
        text: Option<String>,
    },
    /// A closed segment collapsed out of the outbound projection.
    Collapse {
        first_round: u64,
        last_round: u64,
        path: PathBuf,
    },
    /// A long tool result resolved to a summary replacement, with its full
    /// output saved at `path`.
    ToolResultTrim {
        call_id: String,
        path: PathBuf,
        summary: String,
    },
    /// Statistics for a completed turn, emitted once after its final answer.
    TurnSummary(TurnSummary),
    /// The timing snapshot due at this round boundary: one sample per due
    /// round, carrying the session's cumulative active time and/or the
    /// host's local wall-clock time. The same value is injected into the
    /// model context and recorded in the transcript.
    RoundStatus(RoundStatus),
    /// A malformed or refused request. No worker ran.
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
/// (reasoning, disconnect, turn end) changes nothing
/// here.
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
#[derive(PartialEq, Eq)]
enum PollEnd {
    /// Still streaming: the receiver goes back.
    Streaming,
    /// The turn finished (answer, error, empty reply
    /// or disconnect): the log turn closes.
    Finished,
    /// A follow-up request was dispatched inside the
    /// drain (after draining a native batch): the turn
    /// continues on the new receiver.
    Redispatched,
    /// Provider finished, turn remains open on the execution worker.
    Running,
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

/// Bounded single-slot replaceable mailbox handed to every executor
/// (including the mock) as its `ExecutionSink` (SE2a.3-C1). Its
/// `progress` only stores non-blockingly on the executor/supervisor
/// thread — arbitrary host sink code never runs there. `Session::poll`
/// drains the mailbox and forwards it to the host's sink on the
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

/// Installed atomically. The ticket never travels inside the worker handle.
struct LiveWorker {
    handle: ExecHandle,
    ticket: exec::WaiterTicket,
    rx: Receiver<ExecResult>,
    progress: ExecProgress,
    description: DispatchDescription,
    completion_order: Arc<AtomicU64>,
}

struct ExecProgress {
    executor: Arc<dyn ShellExecutor>,
    dispatch_id: DispatchId,
    mailbox: Arc<std::sync::Mutex<Option<OutputSnapshot>>>,
    sink: Arc<dyn ExecutionSink>,
}

/// Admission-order fence for execution_start records. Workers still write
/// their own start event (preserving late-start semantics for a worker that
/// never entered), but they publish in the order Session admitted them.
struct ShellStartOrder {
    next: Mutex<u64>,
    ready: Condvar,
}

impl ShellStartOrder {
    fn new() -> ShellStartOrder {
        ShellStartOrder {
            next: Mutex::new(0),
            ready: Condvar::new(),
        }
    }

    fn publish(&self, seq: u64, write: impl FnOnce()) {
        let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
        while *next != seq {
            next = self.ready.wait(next).unwrap_or_else(|e| e.into_inner());
        }
        let guard = AdvanceStart {
            order: self,
            _armed: true,
        };
        drop(next);
        write();
        drop(guard);
    }
}

struct AdvanceStart<'a> {
    order: &'a ShellStartOrder,
    _armed: bool,
}

impl Drop for AdvanceStart<'_> {
    fn drop(&mut self) {
        let mut next = self.order.next.lock().unwrap_or_else(|e| e.into_inner());
        *next = next.saturating_add(1);
        self.order.ready.notify_all();
    }
}

/// A live handle transferred to the custody joiner on reset/cancel/drop.
struct TransferredExecution {
    watch: CustodyWatch,
    origin: RequestOrigin,
    execution_id: ExecutionId,
    dispatch_id: DispatchId,
    description: DispatchDescription,
}

/// A registry charge the Session is still tracking after a result was
/// delivered (unresolved cleanup or token-backed custody).
struct HeldCustody {
    origin: RequestOrigin,
    executor: Arc<dyn ShellExecutor>,
    execution_id: ExecutionId,
    dispatch_id: DispatchId,
    custody_id: CustodyId,
    token_backed: bool,
}

#[derive(Clone)]
struct UnconfirmedCustody {
    origin: RequestOrigin,
    executor: Arc<dyn ShellExecutor>,
    dispatch_id: DispatchId,
    execution_id: ExecutionId,
    started: Instant,
}

impl UnconfirmedCustody {
    fn recover(&self) -> Option<CustodyReport> {
        exec::recover_dispatch_custody(&self.executor, self.execution_id, self.dispatch_id)
    }
}

/// One AI conversation's engine-owned state. Exactly
/// one authoritative copy of each field lives here;
/// the host keeps no shadow of any of them.
struct PendingContextDetection {
    provider: String,
    model: String,
    rx: Receiver<Result<u64, String>>,
}

/// One session's cumulative active time: a single monotonic window, opened
/// when a turn commits work and closed when that turn ends, over an
/// accumulated duration that outlives turns, interruptions and resumes.
///
/// Because the window is wall-clock (monotonic) rather than a sum of
/// activity durations, parallel tool executions are counted once, and
/// provider thinking, tool waiting, inter-round processing, context
/// management and automatic retries are all covered by the one window. The
/// accumulated total is what a resume restores — never `running_since`,
/// which is a process-local clock reference.
#[derive(Debug, Default, Clone)]
struct ActiveClock {
    accumulated: Duration,
    running_since: Option<Instant>,
}

impl ActiveClock {
    /// Open the active window. Already open means already counting.
    fn start(&mut self) {
        if self.running_since.is_none() {
            self.running_since = Some(Instant::now());
        }
    }

    /// Close the active window, banking the elapsed time. Closed means the
    /// session is idle, waiting on the user, interrupted or closed.
    fn stop(&mut self) {
        if let Some(since) = self.running_since.take() {
            self.accumulated += since.elapsed();
        }
    }

    /// Banked time plus the open window, if one is running.
    fn elapsed(&self) -> Duration {
        self.accumulated
            + self
                .running_since
                .map(|since| since.elapsed())
                .unwrap_or(Duration::ZERO)
    }

    /// Restore a persisted accumulated duration. A fresh session starts
    /// idle, so the restored total only grows with the next turn.
    fn restore(&mut self, accumulated: Duration) {
        self.accumulated = accumulated;
    }
}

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
    /// Session construction time, used for the recording-off session
    /// directory stamp (the same scheme the logger uses).
    started_at: SystemTime,
    /// Segment cadence, checkpoint boundaries and closed-segment metadata.
    segments: segments::Tracker,
    /// Model-directed tool-result trim state and in-flight presentation set.
    tool_trims: tool_trims::Tracker,
    /// Global segment-file retention in force for this session.
    segment_retention: SegmentRetention,
    /// Whether this recorded embedded session persists state.json/meta.json
    /// at turn end and clean exit. Off for unrecorded, editor and daemon
    /// sessions.
    state_persistence: bool,
    /// Optional daemon-job provenance persisted in state.json/meta.json.
    job: crate::session::state::PersistedJobMeta,
    /// Last time the session persisted state (or was created).
    last_active: SystemTime,
    /// Resumed sessions pin their directory here so state saves, segment
    /// files, trimmed results and artifacts stay under the resumed dir even
    /// when the current config points `log_dir` elsewhere.
    pinned_session_dir: Option<PathBuf>,
    /// OS lock held for the lifetime of a resumed session; dropping the file
    /// releases it (and process exit releases it automatically).
    _session_lock: Option<std::fs::File>,
    /// Configured global `log_dir` carried in the resolved config, for the
    /// shared retention setup's sessions-root resolution.
    log_dir_cfg: Option<String>,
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
    history: Vec<Message>,
    /// The in-flight request's event receiver and
    /// cancel flag, while one runs.
    rx: Option<Receiver<AiEvent>>,
    cancel: Option<Arc<AtomicBool>>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// Facts the in-flight worker publishes as it
    /// observes them (HTTP status, usage and timing), so the
    /// cancellation claim below records the real
    /// values instead of `status: None` when headers
    /// had already arrived (E2 B2.4).
    request_facts: Option<RequestFacts>,
    /// The in-flight request's accumulated reasoning
    /// and answer text (A5c): while a request runs,
    /// its stream text lives here — the finish logic
    /// and the finish check read the accumulators, never
    /// the host's rendered transcript. Both reset at
    /// every dispatch, so no reasoning, answer text or
    /// (with the per-request usage arriving separately
    /// on `Done`) usage fact from one request can leak
    /// into the next, across redispatch alike.
    cur_reasoning: String,
    cur_answer: String,
    /// The committed turn's provider and capability authority.
    turn_config: Option<AiConfig>,
    /// Lazy context-window detection worker result channel. The pending
    /// result is tagged with the provider+model it was fetched for, and
    /// one attempt is made per config identity (switching provider/model
    /// resets the attempt).
    context_detection: Option<PendingContextDetection>,
    context_detection_identity: Option<(String, String)>,
    context_detection_attempted: bool,
    pending_context_note: Option<String>,
    context_note_reported: bool,
    /// Projected request byte size of the in-flight attempt; paired with a
    /// completed response's prompt tokens for collapse estimation.
    request_projected_bytes: Option<usize>,
    /// One reactive length-rejection recovery is allowed per provider round.
    round_recovery_attempted: bool,
    /// Textual tool-call nudges spent this turn (cap 2): a model
    /// that prints the shell call as JSON text instead of emitting
    /// it natively gets told to use the tool, not executed.
    textual_tool_nudges: u32,
    /// Textual shell calls executed this turn under the opt-in
    /// profile setting (cap 10, then the text stands as answer).
    textual_tool_executions: u32,
    /// Tool consumptions carried by the in-flight round, reused if a length
    /// rejection redispatches that round.
    inflight_consumes: Vec<ailog::ToolConsumption>,
    advertised_tools: native::AdvertisedTools,
    embedded_cli_edits: bool,
    schedule_submitter: Option<ScheduleSubmitter>,
    schedule_in_flight: Option<native::ScheduleInFlight>,
    pending_batch: Option<PendingBatch>,
    replay_blocked: bool,
    sent_invalid_arguments: bool,
    /// Provider of the most recent committed turn in this
    /// conversation, used to warn once when it changes.
    last_turn_provider: Option<String>,
    /// Model name of the most recent committed turn (display only).
    last_turn_model: Option<String>,
    last_turn_profile: Option<String>,
    /// Per-profile shell environment allowlist captured when this session
    /// started. Resumed sessions reuse it so environment rules stay fixed
    /// for the session's life; embedded recorded sessions persist it.
    shell_env_allow: Option<Vec<String>>,
    /// Last completed turn's emitted statistics.
    last_turn_summary: Option<TurnSummary>,
    /// Last committed final answer text.
    last_answer: Option<String>,
    pending_notice: Option<String>,
    /// Outcomes produced while building an outbound projection before the
    /// host next polls (segment collapses and file-less warnings).
    pending_outcomes: Vec<Outcome>,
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
    /// the viewer's document protocol — the lightweight
    /// CLI — sets this; `None` — the default, and the
    /// editor's permanent state — composes layer 1
    /// with the engine's protocol core, exactly as
    /// before C1, byte-identically. With a host
    /// prompt, layer 1 joins unless the kind is
    /// `CliCommand` — see `turn_system`.
    system_prompt: Option<(String, crate::context::HostPromptKind)>,
    /// A committed turn awaiting its recording close.
    log_turn: Option<u64>,
    /// The in-flight request's dispatch instant, and
    /// when its first streamed event reached the
    /// host — the timings a cancellation claim reports
    /// (the worker's own are exact; a cancellation
    /// usually pre-empts them).
    log_req_started: Option<Instant>,
    log_first_event: Option<Instant>,
    /// The active turn saw a request error / hit the
    /// Request failure state for the turn-end record.
    log_turn_error: bool,
    /// The replaceable shell executor (SE1): absent by
    /// default; an enabled capability with no executor
    /// refuses explicitly, never falls back.
    executor: Option<Arc<dyn ShellExecutor>>,
    /// Host-supplied execution scope: base cwd, pinned
    /// shell resolution and environment source. Optional: when
    /// absent, Session defaults cwd to its start directory and
    /// resolves the shell at first use.
    exec_scope: Option<ExecScope>,
    /// Environment snapshot forwarded by a daemon client when this
    /// session was created. In memory only and fixed for the
    /// session's life; `None` means scope resolution reads the
    /// process environment as before (the embedded route).
    execution_environment: Option<Vec<(OsString, OsString)>>,
    /// Process invocation directory captured when the Session starts.
    start_cwd: PathBuf,
    /// Optional host sink for execution progress
    /// (snapshots only; default drops them).
    exec_sink: Arc<dyn ExecutionSink>,
    /// Session-owned private overflow artifact manager (NT1 Step 4).
    spool: exec::spool::SpoolManager,
    /// Registered provider credentials shared with the logger when
    /// one is attached, so resolved keys are scrubbed from records.
    secrets: SecretSet,
    protect_shell_credentials: bool,
    last_request: Option<RequestSnapshot>,
    #[cfg(feature = "test-support")]
    worker_gate: Option<Receiver<()>>,
    #[cfg(feature = "test-support")]
    fail_spawn: bool,
    #[cfg(feature = "test-support")]
    fail_waiter: bool,
    #[cfg(feature = "test-support")]
    return_gate: Option<(mpsc::Sender<()>, Receiver<()>)>,
    /// The live execution owned by Session (A9).
    #[cfg(test)]
    waiter_exit: Option<mpsc::Sender<()>>,
    #[cfg(test)]
    entry_gate: Option<Receiver<()>>,
    /// The bounded set of live executions admitted for the current batch.
    exec_live: Vec<LiveWorker>,
    execution_transition: Option<ExecutionTransition>,
    last_hold: Option<(RequestOrigin, ExecutionId, DispatchId)>,
    terminals: Vec<exec::RetirementSummary>,
    /// Handles transferred to the custody joiner (reset/cancel/drop):
    /// each remains an outstanding execution until its joiner proves
    /// termination and cleanup confirmation.
    transferred: Vec<TransferredExecution>,
    /// Registry charges tracked after result delivery while their
    /// cleanup/barrier is unresolved.
    held_custody: Vec<HeldCustody>,
    /// Non-Complete live results delivered without any custody token
    /// or recoverable per-dispatch report. Keeps the barrier held.
    exec_unconfirmed: Vec<UnconfirmedCustody>,
    /// Admission-order sequence for execution_start records.
    shell_start_seq: u64,
    shell_start_order: Arc<ShellStartOrder>,
    shell_completion_counter: Arc<AtomicU64>,
    /// Per-session execution identity sequence (never reset).
    shell_exec_seq: u64,
    /// Per-session native shell batch identity sequence.
    native_batch_seq: u64,
    /// Per-turn provider request sequence, independent of logging.
    turn_request_seq: u64,
    invocation_seq: u64,
    /// Per-turn statistics accumulator, independent of recording.
    turn_summary: TurnSummary,
    turn_summary_started: Option<Instant>,
    turn_summary_active: bool,
    /// The session's one active-time counter (see `ActiveClock`).
    active: ActiveClock,
    /// Session-wide round count: every provider round the session has
    /// started, across turns and resumes. The round-status cadence counts
    /// on this number, so a configured interval keeps its rhythm across
    /// turns, interruptions and resumes.
    session_round: u64,
    /// The timing snapshot sampled for the round whose request is being
    /// built, when one was due. Replaced (or cleared) at every round
    /// boundary: it is the only timing instruction in the model context,
    /// and the transcript keeps the history instead.
    round_status: Option<RoundStatus>,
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
        segments::register_live_session(&id);
        let started_at = SystemTime::now();
        Session {
            id,
            started_at,
            segments: segments::Tracker::new(),
            tool_trims: tool_trims::Tracker::new(),
            segment_retention: SegmentRetention::Keep,
            state_persistence: false,
            job: crate::session::state::PersistedJobMeta::default(),
            last_active: started_at,
            pinned_session_dir: None,
            _session_lock: None,
            log_dir_cfg: None,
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
            turn_config: None,
            context_detection: None,
            context_detection_identity: None,
            context_detection_attempted: false,
            pending_context_note: None,
            context_note_reported: false,
            request_projected_bytes: None,
            round_recovery_attempted: false,
            textual_tool_nudges: 0,
            textual_tool_executions: 0,
            inflight_consumes: Vec::new(),
            advertised_tools: native::AdvertisedTools::default(),
            embedded_cli_edits: false,
            schedule_submitter: None,
            schedule_in_flight: None,
            pending_batch: None,
            replay_blocked: false,
            sent_invalid_arguments: false,
            last_turn_provider: None,
            last_turn_model: None,
            last_turn_profile: None,
            shell_env_allow: None,
            last_turn_summary: None,
            last_answer: None,
            pending_notice: None,
            pending_outcomes: Vec::new(),
            cap_warned: false,
            store: None,
            log: None,
            system_prompt: None,
            log_turn: None,
            log_req_started: None,
            log_first_event: None,
            log_turn_error: false,
            executor: None,
            exec_scope: None,
            execution_environment: None,
            start_cwd: std::env::current_dir().unwrap_or_default(),
            exec_sink: Arc::new(NullSink),
            spool: exec::spool::SpoolManager::new(),
            secrets: SecretSet::new(),
            protect_shell_credentials: false,
            last_request: None,
            #[cfg(feature = "test-support")]
            worker_gate: None,
            #[cfg(feature = "test-support")]
            fail_spawn: false,
            #[cfg(feature = "test-support")]
            fail_waiter: false,
            #[cfg(feature = "test-support")]
            return_gate: None,
            #[cfg(test)]
            waiter_exit: None,
            #[cfg(test)]
            entry_gate: None,
            exec_live: Vec::new(),
            execution_transition: None,
            last_hold: None,
            terminals: Vec::new(),
            transferred: Vec::new(),
            held_custody: Vec::new(),
            exec_unconfirmed: Vec::new(),
            shell_start_seq: 0,
            shell_start_order: Arc::new(ShellStartOrder::new()),
            shell_completion_counter: Arc::new(AtomicU64::new(0)),
            shell_exec_seq: 0,
            native_batch_seq: 0,
            turn_request_seq: 0,
            invocation_seq: 0,
            turn_summary: TurnSummary::default(),
            turn_summary_started: None,
            turn_summary_active: false,
            active: ActiveClock::default(),
            session_round: 0,
            round_status: None,
        }
    }

    /// The session identity: the value the session log
    /// and the runtime events carry for this session.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The last committed final answer text, when one exists.
    pub fn last_answer(&self) -> Option<&str> {
        self.last_answer.as_deref()
    }

    /// The session's cumulative active time: provider requests, model
    /// thinking and responses, tool execution and waiting, inter-round
    /// processing, context management and automatic retries — measured as
    /// elapsed active windows, so parallel activity is counted once. Idle
    /// time between turns, waiting for user input, interrupted or paused
    /// turns, the gap between closing and resuming, and detached scheduled
    /// jobs are excluded.
    pub fn active_time(&self) -> Duration {
        self.active.elapsed()
    }

    /// `active_time` in whole milliseconds, the value persisted and shown.
    pub fn active_ms(&self) -> u64 {
        self.active
            .elapsed()
            .as_millis()
            .min(u64::MAX as u128) as u64
    }

    /// The session-wide round count: every provider round the session has
    /// started, across turns and resumes.
    pub fn session_round(&self) -> u64 {
        self.session_round
    }

    /// The timing snapshot sampled for the round being built, when one was
    /// due for it. `None` on rounds where neither timing field is due.
    pub fn round_status(&self) -> Option<&RoundStatus> {
        self.round_status.as_ref()
    }

    /// The last completed turn's summary, when one exists.
    pub fn last_turn_summary(&self) -> Option<&TurnSummary> {
        self.last_turn_summary.as_ref()
    }

    /// The provider recorded with the last committed turn (display data).
    pub fn last_provider(&self) -> Option<&str> {
        self.last_turn_provider.as_deref()
    }

    /// The model recorded with the last committed turn (display data).
    pub fn last_model(&self) -> Option<&str> {
        self.last_turn_model.as_deref()
    }

    /// The profile recorded with the last committed turn, when one
    /// was resolved. Resume re-selects it so the session continues
    /// under the profile it was built with.
    pub fn last_profile(&self) -> Option<&str> {
        self.last_turn_profile.as_deref()
    }

    /// Number of context rounds completed in the session's tracker.
    pub fn rounds(&self) -> u64 {
        self.segments.round_count()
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
        let identity = (cfg.provider_name.clone(), cfg.model.clone());
        if self.context_detection_identity.as_ref() != Some(&identity) {
            self.context_detection_identity = Some(identity);
            self.context_detection_attempted = false;
        }
        self.segment_retention = cfg.segment_retention;
        self.log_dir_cfg = cfg.log_dir.clone();
        if self.shell_env_allow.is_none() {
            self.shell_env_allow = Some(cfg.shell_env_allow.clone());
        }
        segments::setup_segment_retention(self.segment_retention, self.log_dir_cfg.as_deref());
        self.config = Some(cfg);
    }

    /// The shell environment allowlist rules this session started with, when
    /// fixed. Used by resumed hosts so later profile edits cannot change them.
    pub fn shell_env_allow(&self) -> Option<&[String]> {
        self.shell_env_allow.as_deref()
    }

    /// The resolved configuration snapshot, when one
    /// has been handed in.
    pub fn config(&self) -> Option<&AiConfig> {
        self.config.as_ref()
    }

    /// Drop the host's resolved configuration snapshot so
    /// no send can use a configuration that failed to resolve.
    pub fn clear_config(&mut self) {
        self.config = None;
        self.context_detection = None;
        self.context_detection_identity = None;
        self.context_detection_attempted = false;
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
    /// turn is active, a shell execution is live or its transferred
    /// custody/cleanup is outstanding, this returns
    /// `Err` and mutates nothing — the current logger,
    /// the shared secret-set identity, the pending
    /// request and execution ownership stay untouched.
    /// On success, previously registered Session secrets join
    /// the logger's shared scrubbing set.
    pub fn attach_logger(&mut self, log: Arc<AiLogger>) -> Result<(), LoggerAttachRefusal> {
        // Refresh registry custody before deciding refusal: a report
        // that has already reached a releasing phase must not refuse
        // logger attachment merely because no other entry point ran.
        self.refresh_custody_hold();
        if let Some(refusal) = self.logger_attach_refusal() {
            return Err(refusal);
        }
        // Share one registered-secret set between the logger and
        // the Session so provider keys resolved on either side are
        // scrubbed from log records.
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
    /// lifecycle state is reported:
    /// live execution, transferred custody, then the
    /// active turn (provider inference / turn processing).
    fn logger_attach_refusal(&self) -> Option<LoggerAttachRefusal> {
        if let Some(reason) = self.execution_attachment_refusal() { return Some(reason); }
        if self.active_turn.is_some() || self.rx.is_some() {
            return Some(LoggerAttachRefusal::TurnActive);
        }
        None
    }

    /// Register a credential value with the log scrubbing set.
    /// Every non-empty value is registered; there is no
    /// minimum-length restriction.
    pub fn add_secret(&mut self, secret: Option<&str>) {
        self.secrets.add(secret);
    }

    /// Install the host's layer-2 system prompt and
    /// its kind (see the `system_prompt` field). An
    /// empty string is a legitimate host prompt (the
    /// CLI ask's). Hosts that never call this — the
    /// editor, permanently — dispatch with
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
    /// the same rule `turn_system` applies, stated
    /// once for the per-turn effective record (E1):
    /// with a host prompt, layer 1 joins in both
    /// profile regimes except command generation (D6);
    /// with no host prompt the composition is
    /// `system_content`, where layer 1 always joins.
    fn layer1_applied(&self, _cfg: &crate::client::AiConfig) -> bool {
        match &self.system_prompt {
            Some((_, kind)) => *kind != crate::context::HostPromptKind::CliCommand,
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

    /// Keep live provider credentials out of a headless turn's process
    /// inputs and disable raw shell output spill for the turn.
    pub fn protect_shell_credentials(&mut self) {
        self.protect_shell_credentials = true;
    }

    /// Remove registered provider keys from text that a host will persist.
    pub fn redact_provider_credentials(&self, text: &str) -> String {
        crate::ailog::redact_with(&self.secrets.snapshot(), text).0
    }

    /// Grant native edit permission to an ordinary embedded CLI session.
    /// The profile still controls advertisement. This also requires native
    /// calls for shell execution, even when the profile accepts legacy prose.
    /// Permission is runtime-only and must be granted again after resume.
    pub fn enable_embedded_cli_edits(&mut self) {
        self.embedded_cli_edits = true;
    }

    pub fn attach_schedule_submitter(
        &mut self,
        submitter: ScheduleSubmitter,
    ) -> Result<(), LoggerAttachRefusal> {
        if self.active_turn.is_some() {
            return Err(LoggerAttachRefusal::TurnActive);
        }
        self.schedule_submitter = Some(submitter);
        Ok(())
    }

    /// Refusal for executor/scope/sink replacement while an
    /// execution is live or its custody is unresolved (SE2a.3-C1,
    /// B13; decision 1).
    fn execution_attachment_refusal(&self) -> Option<LoggerAttachRefusal> {
        if self.executor_retirement_pending() { return Some(LoggerAttachRefusal::CustodyOutstanding); }
        if !self.exec_live.is_empty() {
            return Some(LoggerAttachRefusal::ExecutionActive);
        }
        if !self.held_custody.is_empty()
            || !self.exec_unconfirmed.is_empty()
            || self.transferred.iter().any(|t| t.watch.outstanding())
        {
            return Some(LoggerAttachRefusal::CustodyOutstanding);
        }
        None
    }

    /// Attach the replaceable shell executor (SE1): the
    /// `attach_logger`/`attach_store` pattern. An enabled
    /// A scope authorizes advertisement only with an attached executor.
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
        if exec::executor_failed(&exec) { return Err(LoggerAttachRefusal::CustodyOutstanding); }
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

    /// Install the environment snapshot a daemon client sent when it
    /// created this session. The snapshot is fixed for the session's
    /// life (a later call is ignored) and is never logged or recorded;
    /// scope resolution sanitizes it like any local environment.
    pub fn set_execution_environment(&mut self, env: Vec<(OsString, OsString)>) {
        if self.execution_environment.is_none() {
            self.execution_environment = Some(env);
        }
    }

    /// Re-apply the host secret-name filter to stored environment snapshots and
    /// any attached shell scope. Used on daemon resume so a snapshot retained
    /// earlier cannot bypass the server-side filter. Provider credential names
    /// in `credential_vars` are always excluded regardless of `allowlist`.
    pub fn filter_shell_environment(
        &mut self,
        allowlist: &[String],
        credential_vars: &[OsString],
    ) {
        if let Some(env) = self.execution_environment.as_mut() {
            *env = exec::filter_secret_environment(env, allowlist, credential_vars);
        }
        if let Some(scope) = self.exec_scope.as_mut() {
            scope.env = exec::filter_secret_environment(
                &scope.env,
                allowlist,
                credential_vars,
            );
        }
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
    /// for each shell redispatch — and the value it
    /// returns is the value dispatched and the value
    /// registered with the logger's scrubbing set.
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
    pub fn history(&self) -> &[Message] {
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
        self.absorb_context_detection();
        let Some(cfg) = self.config.clone() else {
            return SendOutcome::Refused(Refusal::NoConfig);
        };
        self.refresh_custody_hold();
        // B1 (policy ruling 5): a new turn is refused while an
        // execution remains active, without mutating the active
        // turn's history, identity, budgets, provider receiver or
        // execution ownership.
        if self.execution_active() || self.pending_batch.is_some() {
            return SendOutcome::Refused(Refusal::ExecutionActive);
        }
        if self.active_turn.is_some() || self.rx.is_some() {
            return SendOutcome::Refused(Refusal::TurnActive);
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
        // registered with the logger's scrubbing set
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
        let advertised = self.tools_available(&cfg);
        if self.replay_blocked {
            return SendOutcome::Refused(Refusal::ReplayRequiresReset);
        }
        let user = messages.into_iter().last().map(|last| Message::user(last.content));
        let (outbound, round_sample) = match self.build_round_outbound_deferred(&cfg, advertised, user.iter()) {
            Ok(built) => built,
            Err(refusal) => return SendOutcome::Refused(refusal),
        };
        self.cap_warned = false;
        self.textual_tool_nudges = 0;
        self.textual_tool_executions = 0;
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
        self.begin_turn_summary();
        // The turn is committed work: the session's active window opens here
        // and closes when the turn ends (answered, failed, cancelled or
        // reset).
        self.active.start();
        // The title is established once, from the first
        // accepted question (not a refused or cap-warned
        // submission, which returned above). It is logged
        // before the turn starts so a sequential log
        // reader sees the title change before the turn it
        // belongs to; later turns leave it alone.
        self.establish_title(question);
        if let Some(log) = &self.log {
            let tid = committed;
            self.log_turn = Some(tid);
            self.log_turn_error = false;
            // C1 (§9.6): every turn records the
            // effective resolution it commits under —
            // the config in force at THIS turn commit,
            // so a profile edit between turns is
            // visible as a changed record, never as a
            // silent mid-session drift.
            log.configured_turn(
                tid,
                question,
                target,
                &cfg,
                self.host_prompt_kind(),
                self.layer1_applied(&cfg),
            );
        }
        // The round boundary completes here, after the turn is committed: the
        // transcript event carries this turn, not the previous one.
        self.commit_round_status(round_sample);
        if !self.history.is_empty() {
            if let Some(previous) = self.last_turn_provider.as_deref() {
                if previous != cfg.provider_name {
                    self.pending_notice = Some(format!(
                        "warning — the session history was built under a different provider ({previous}); continuing with {}",
                        cfg.provider_name
                    ));
                }
            }
        }
        self.last_turn_provider = Some(cfg.provider_name.clone());
        self.last_turn_model = Some(cfg.model.clone());
        self.last_turn_profile = Some(cfg.profile_name.clone());
        let mut projection_outcomes = Vec::new();
        self.record_projection(&outbound, &mut projection_outcomes);
        let trim_notice = (!outbound.trim.is_empty()).then(|| outbound.trim.notice());
        for outcome in projection_outcomes {
            match outcome {
                Outcome::Notice(text) if Some(&text) == trim_notice.as_ref() => {
                    self.queue_pending_notice(text);
                }
                other => self.pending_outcomes.push(other),
            }
        }
        self.history.extend(user);
        let detection_cfg = cfg.clone();
        self.turn_config = Some(cfg);
        self.advertised_tools = advertised;
        self.turn_request_seq = 0;
        self.start_context_detection_if_needed(&detection_cfg, dispatch_key.clone());
        self.dispatch_with(dispatch_key, outbound, &[], false);
        SendOutcome::Dispatched
    }

    fn start_context_detection_if_needed(&mut self, cfg: &AiConfig, key: Option<String>) {
        // No cache target means no lazily detected window to keep: hosts
        // hand in config_path only for file-backed configurations, while
        // in-memory/test configs leave it unset.
        if cfg.context_window.is_some() || cfg.config_path.is_none() {
            return;
        }
        let identity = (cfg.provider_name.clone(), cfg.model.clone());
        if self.context_detection_identity.as_ref() != Some(&identity) {
            self.context_detection_identity = Some(identity.clone());
            self.context_detection_attempted = false;
        }
        if self.context_detection_attempted {
            return;
        }
        self.context_detection_attempted = true;
        let cfg = cfg.clone();
        let (provider, model) = identity;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = crate::context_window::detect_context_window(&cfg, key.as_deref());
            if let Ok(window) = result {
                if let Some(path) = cfg.config_path.as_deref() {
                    let _ = crate::settings::SettingsStore::from_ai_path(path)
                        .cache_detected_context_window(&cfg.provider_name, &cfg.model, window);
                }
                let _ = tx.send(Ok(window));
            } else {
                let _ = tx.send(result);
            }
        });
        self.context_detection = Some(PendingContextDetection {
            provider,
            model,
            rx,
        });
    }

    /// Non-blocking delivery of the lazy context-window detection result.
    /// The result is tagged with the provider+model it was fetched for and
    /// applies only while the current config still names that pair. Success
    /// updates the session's effective window and lets the segment tracker
    /// arm from the next round; failure records one stats note and leaves
    /// the window inactive (no retry until the config identity changes).
    fn absorb_context_detection(&mut self) {
        let Some(pending) = self.context_detection.as_ref() else {
            return;
        };
        let provider = pending.provider.clone();
        let model = pending.model.clone();
        let received = match pending.rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err("detection worker stopped".to_string()))
            }
        };
        let Some(result) = received else {
            return;
        };
        self.context_detection = None;
        let matches = |cfg: &AiConfig| cfg.provider_name == provider && cfg.model == model;
        let current_matches = self.config.as_ref().is_some_and(matches)
            || self.turn_config.as_ref().is_some_and(matches);
        match result {
            Ok(window) => {
                let mut matched = false;
                if let Some(cfg) = self.config.as_mut() {
                    if matches(cfg) && cfg.context_window.is_none() {
                        cfg.context_window = Some(window);
                        matched = true;
                    }
                }
                if let Some(cfg) = self.turn_config.as_mut() {
                    if matches(cfg) && cfg.context_window.is_none() {
                        cfg.context_window = Some(window);
                        matched = true;
                    }
                }
                if matched {
                    self.segments.observe_detected_window(self.context_window());
                }
            }
            Err(reason) => {
                if current_matches
                    && !self.context_note_reported
                    && self.pending_context_note.is_none()
                {
                    self.pending_context_note = Some(format!(
                        "context window not detected: {reason}"
                    ));
                }
            }
        }
    }

    fn begin_turn_summary(&mut self) {
        self.turn_summary = TurnSummary::default();
        self.turn_summary_started = None;
        self.turn_summary_active = true;
    }

    fn reset_turn_summary(&mut self) {
        self.turn_summary = TurnSummary::default();
        self.turn_summary_started = None;
        self.turn_summary_active = false;
    }

    fn completed_turn_summary(&self) -> TurnSummary {
        let mut summary = self.turn_summary.clone();
        summary.duration_ms = self
            .turn_summary_started
            .map(|started| started.elapsed().as_millis().min(u64::MAX as u128) as u64)
            .unwrap_or(0);
        summary.session_active_ms = self.active_ms();
        summary
    }

    fn record_trim(&mut self, trim: &native::TrimSummary) {
        if !self.turn_summary_active {
            return;
        }
        let (count, bytes) = trim.turn_stats();
        self.turn_summary.trim_count = self.turn_summary.trim_count.saturating_add(count);
        self.turn_summary.trim_bytes = self.turn_summary.trim_bytes.saturating_add(bytes);
    }

    fn record_round_usage(&mut self, usage: Option<&Usage>) {
        if !self.turn_summary_active {
            return;
        }
        let Some(usage) = usage else {
            return;
        };
        let raw = usage.recording_value();
        let round = UsageSums::from_value(raw.as_ref());
        if let Some(input) = round.input {
            self.turn_summary.peak_prompt_tokens =
                self.turn_summary.peak_prompt_tokens.max(input);
        }
        self.turn_summary.usage.absorb(&round);
    }

    fn prompt_tokens(usage: Option<&Usage>) -> Option<u64> {
        let usage = usage?;
        usage.prompt_tokens.or_else(|| {
            UsageSums::from_value(usage.recording_value().as_ref()).input
        })
    }

    fn context_window(&self) -> Option<u64> {
        self.turn_config
            .as_ref()
            .and_then(|cfg| cfg.context_window)
            .or_else(|| self.config.as_ref().and_then(|cfg| cfg.context_window))
    }

    fn segment_policy(&self) -> segments::SegmentPolicy {
        self.turn_config
            .as_ref()
            .or(self.config.as_ref())
            .map(segments::SegmentPolicy::from_config)
            .unwrap_or_default()
    }

    fn session_base_dir(&self) -> Result<PathBuf, String> {
        if let Some(dir) = &self.pinned_session_dir {
            return Ok(dir.clone());
        }
        let base = if let Some(log) = &self.log {
            log.session_dir().to_path_buf()
        } else {
            let root = crate::paths::sessions_dir_with(&|name| std::env::var_os(name))
                .ok_or_else(|| "no sessions directory resolved".to_string())?;
            root.join(format!(
                "{}-{}",
                ailog::dir_stamp(self.started_at),
                self.id
            ))
        };
        Ok(base)
    }

    fn segment_dir(&self) -> Result<PathBuf, String> {
        Ok(self.session_base_dir()?.join("segments"))
    }

    fn trimmed_results_dir(&self) -> Result<PathBuf, String> {
        Ok(self.session_base_dir()?.join("trimmed-results"))
    }

    /// Finish a segment close: write its reading copy, record the
    /// checkpoint event when recording is on, retain metadata, and emit
    /// the CLI outcome. A write failure never fails the close.
    fn finish_segment_close(
        &mut self,
        close: segments::SegmentClose,
        boundary_index: Option<usize>,
        outcomes: &mut Vec<Outcome>,
    ) {
        let start = self.segments.history_start().min(self.history.len());
        let history_len = self.history.len();
        let content = self.segments.begin_close(close, boundary_index, history_len);
        let history = &self.history[start..history_len];
        let dir = self.segment_dir();
        let write_result = match dir {
            Ok(dir) => {
                let hhmm = segments::local_hhmm(SystemTime::now());
                segments::write_segment_file(&dir, &hhmm, &content, history)
            }
            Err(error) => Err(error),
        };
        let (file, bytes, error) = match write_result {
            Ok((path, bytes)) => (Some(path), bytes, None),
            Err(error) => (None, 0, Some(error)),
        };
        let index_entry = file
            .as_ref()
            .map(|path| segments::index_entry(path, &content));
        if let Some(log) = &self.log {
            let turn = self.active_turn.unwrap_or(self.turn_seq);
            let path_value = match &file {
                Some(path) => serde_json::json!(path.display().to_string()),
                None => serde_json::Value::Null,
            };
            let error_value = match &error {
                Some(error) => serde_json::json!(error),
                None => serde_json::Value::Null,
            };
            let fields = serde_json::json!({
                "segment": content.segment_number,
                "first_round": content.first_round,
                "last_round": content.last_round,
                "path": path_value,
                "error": error_value,
                "text": content.text.clone(),
                "bytes": bytes,
            });
            log.native_activity(turn, "checkpoint", &fields);
        }
        self.segments.record_closed(segments::ClosedSegment {
            segment_number: content.segment_number,
            first_round: content.first_round,
            last_round: content.last_round,
            text: content.text.clone(),
            file,
            error,
            bytes,
            boundary_index,
            history_start: start,
            history_end: history_len,
            index_entry,
        });
        outcomes.push(Outcome::Checkpoint {
            first_round: content.first_round,
            last_round: content.last_round,
            text: content.text,
        });
    }

    fn canonical_tool_result(&self, call_id: &str) -> Option<(String, Option<PathBuf>)> {
        for message in &self.history {
            if let Message::ToolResults(results) = message {
                if let Some(result) = results
                    .iter()
                    .find(|result| result.provider_call_id == call_id)
                {
                    return Some((
                        result.bounded_text.clone(),
                        result.artifact.as_ref().map(|artifact| artifact.path.clone()),
                    ));
                }
            }
        }
        None
    }

    /// Resolve any pending first-presentation calls against the committed
    /// response text. Cancelled, dropped or non-committed responses never
    /// reach this method, so their pending calls survive untouched.
    fn resolve_tool_result_trims(
        &mut self,
        text: &str,
        assistant_index: Option<usize>,
        outcomes: &mut Vec<Outcome>,
    ) {
        let Some(batch) = self.tool_trims.take_presented() else {
            return;
        };
        if !self.segment_policy().trim_enabled() {
            return;
        }
        let pending: Vec<String> = batch
            .pending
            .into_iter()
            .filter(|call_id| self.tool_trims.is_unresolved(call_id))
            .collect();
        if pending.is_empty() {
            return;
        }
        let parsed = tool_trims::parse_response(text);
        let mut known_results: HashSet<String> = self.known_call_ids();
        known_results.extend(batch.aliases.keys().cloned());
        known_results.extend(batch.aliases.values().cloned());
        let mut grouped: HashMap<String, Vec<&tool_trims::Block>> = HashMap::new();
        let mut inferable: Vec<&tool_trims::Block> = Vec::new();
        for block in &parsed.blocks {
            if pending.iter().any(|id| id == &block.call_id) {
                grouped.entry(block.call_id.clone()).or_default().push(block);
            } else if let Some(real) = batch.aliases.get(&block.call_id) {
                if pending.iter().any(|id| id == real) {
                    grouped.entry(real.clone()).or_default().push(block);
                }
                // A known alias for a non-pending result must never be
                // rebound to the sole pending result.
            } else if !block.call_id.is_empty() && known_results.contains(&block.call_id) {
                // A known result ID that is not pending must never be
                // rebound to the sole pending result.
            } else {
                inferable.push(block);
            }
        }
        if pending.len() == 1 && !grouped.contains_key(&pending[0]) && !inferable.is_empty() {
            grouped.insert(pending[0].clone(), inferable);
        }
        let pending_count = pending.len();
        let mut consumed_spans: Vec<std::ops::Range<usize>> = Vec::new();
        for call_id in pending {
            let blocks: &[&tool_trims::Block] = grouped
                .get(&call_id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if blocks.len() > 1 {
                self.tool_trims
                    .set_state(&call_id, tool_trims::State::Declined);
                continue;
            }
            let Some(block) = blocks.first().copied() else {
                if pending_count == 1 {
                    if let Some(standalone) = parsed.standalone_keep_all.clone() {
                        self.tool_trims.set_state(&call_id, tool_trims::State::KeptAll);
                        consumed_spans.push(standalone);
                        continue;
                    }
                }
                self.tool_trims
                    .set_state(&call_id, tool_trims::State::Declined);
                continue;
            };
            if !block.valid {
                self.tool_trims
                    .set_state(&call_id, tool_trims::State::Declined);
                continue;
            }
            let Some((bounded_text, artifact_path)) = self.canonical_tool_result(&call_id) else {
                self.tool_trims
                    .set_state(&call_id, tool_trims::State::Declined);
                continue;
            };
            let keep_ranges: Vec<(usize, usize)> = Vec::new();
            let summary = block.summary.clone();
            let Ok(dir) = self.trimmed_results_dir() else {
                self.tool_trims
                    .set_state(&call_id, tool_trims::State::Declined);
                continue;
            };
            let candidate = tool_trims::candidate_saved_path(&dir, &call_id);
            let prospective = tool_trims::replacement(
                &call_id,
                &bounded_text,
                &summary,
                &keep_ranges,
                &candidate,
            );
            if prospective.len() >= bounded_text.len() {
                self.tool_trims
                    .set_state(&call_id, tool_trims::State::Declined);
                continue;
            }
            let content = match artifact_path {
                Some(path) => std::fs::read(&path)
                    .unwrap_or_else(|_| bounded_text.as_bytes().to_vec()),
                None => bounded_text.as_bytes().to_vec(),
            };
            let saved = match tool_trims::write_trimmed_result(&dir, &call_id, &content) {
                Ok(path) => path,
                Err(_) => {
                    self.tool_trims
                        .set_state(&call_id, tool_trims::State::Declined);
                    continue;
                }
            };
            let rendered = tool_trims::replacement(
                &call_id,
                &bounded_text,
                &summary,
                &keep_ranges,
                &saved,
            );
            if rendered.len() >= bounded_text.len() {
                let _ = std::fs::remove_file(&saved);
                self.tool_trims
                    .set_state(&call_id, tool_trims::State::Declined);
                continue;
            }
            self.tool_trims.set_state(
                &call_id,
                tool_trims::State::Trimmed {
                    summary: summary.clone(),
                    keep: keep_ranges,
                    saved: saved.clone(),
                },
            );
            consumed_spans.push(tool_trims::consume_block_span(text, &block.span));
            if let Some(log) = &self.log {
                let turn = self.active_turn.unwrap_or(self.turn_seq);
                let fields = serde_json::json!({
                    "call_id": call_id,
                    "provider_call_id": call_id,
                    "path": saved.display().to_string(),
                });
                log.native_activity(turn, "tool_result_trim", &fields);
            }
            outcomes.push(Outcome::ToolResultTrim {
                call_id,
                path: saved,
                summary,
            });
        }
        if let Some(index) = assistant_index {
            self.tool_trims.record_consumed(index, consumed_spans);
        }
    }

    /// Account for and report a successfully built outbound projection:
    /// trim/collapse statistics, recording events, collapse outcomes and
    /// file-less segment warnings.
    fn record_projection(&mut self, outbound: &native::Outbound, outcomes: &mut Vec<Outcome>) {
        self.record_trim(&outbound.trim);
        if self.turn_summary_active {
            let segments = u64::try_from(outbound.collapses.len()).unwrap_or(u64::MAX);
            let collapsed_bytes = outbound
                .collapses
                .iter()
                .fold(0usize, |total, collapse| {
                    total.saturating_add(collapse.removed_bytes)
                });
            self.turn_summary.trim_segments =
                self.turn_summary.trim_segments.saturating_add(segments);
            self.turn_summary.trim_bytes = self.turn_summary.trim_bytes.saturating_add(
                u64::try_from(collapsed_bytes).unwrap_or(u64::MAX),
            );
        }
        if let Some(log) = &self.log {
            let turn = self.active_turn.unwrap_or(self.turn_seq);
            for collapse in &outbound.collapses {
                let fields = serde_json::json!({
                    "segment": collapse.segment_number,
                    "first_round": collapse.first_round,
                    "last_round": collapse.last_round,
                    "path": collapse.path.display().to_string(),
                    "removed_bytes": collapse.removed_bytes,
                });
                log.native_activity(turn, "collapsed", &fields);
            }
        }
        for collapse in &outbound.collapses {
            outcomes.push(Outcome::Collapse {
                first_round: collapse.first_round,
                last_round: collapse.last_round,
                path: collapse.path.clone(),
            });
        }
        for warning in &outbound.fileless_warnings {
            outcomes.push(Outcome::Notice(segments::fileless_warning(
                warning.first_round,
                warning.last_round,
            )));
        }
        if !outbound.trim.is_empty() {
            outcomes.push(Outcome::Notice(outbound.trim.notice()));
        }
    }

    fn record_recovery_event(
        &self,
        error: &str,
        segments_collapsed: u64,
        bytes_shortened: usize,
    ) {
        let Some(log) = &self.log else {
            return;
        };
        let turn = self.active_turn.unwrap_or(self.turn_seq);
        let status = segments::error_http_status(error);
        let fields = serde_json::json!({
            "status": status,
            "error": error,
            "segments_collapsed": segments_collapsed,
            "bytes_shortened": bytes_shortened,
        });
        log.native_activity(turn, "context_recovery", &fields);
    }

    fn queue_pending_notice(&mut self, text: String) {
        match &mut self.pending_notice {
            Some(existing) => {
                existing.push('\n');
                existing.push_str(&text);
            }
            None => self.pending_notice = Some(text),
        }
    }

    /// Render one actionable error notice through the shared
    /// diagnostic projection: redact registered secrets, escape
    /// controls and bound the text before any host can print it.
    fn error_notice(&self, detail: &str) -> String {
        const LIMIT: usize = 1024;
        format!("error — {}", self.diagnostic_field(detail, LIMIT).text)
    }

    fn shell_available(&self, cfg: &AiConfig) -> bool {
        cfg.capabilities.shell
            && !matches!(
                self.system_prompt,
                Some((_, crate::context::HostPromptKind::CliCommand))
            )
    }

    fn tools_available(&self, cfg: &AiConfig) -> native::AdvertisedTools {
        native::AdvertisedTools {
            shell: self.shell_available(cfg),
            schedule: cfg.schedule_tool && self.schedule_submitter.is_some(),
            edit: self.embedded_cli_edits
                && cfg.edit_tool
                && !matches!(
                    self.system_prompt,
                    Some((_, crate::context::HostPromptKind::CliCommand))
                ),
        }
    }

    fn turn_system(&self, cfg: &AiConfig) -> String {
        let base = match &self.system_prompt {
            Some((content, kind)) => {
                if *kind == crate::context::HostPromptKind::CliCommand {
                    content.clone()
                } else {
                    crate::context::compose_layers(&cfg.system_prompt_extra, content)
                }
            }
            None => system_content(cfg),
        };
        // This round's timing snapshot, when one is due, rides on the system
        // layer as delimited harness metadata. It is sampled per round and
        // replaced at the next round boundary, so the model context never
        // accumulates obsolete timing instructions. The command-generation
        // contract (`gev -c`) takes no extra layer at all.
        let command_only = matches!(
            &self.system_prompt,
            Some((_, crate::context::HostPromptKind::CliCommand))
        );
        match (&self.round_status, command_only) {
            (Some(status), false) if !status.is_empty() => {
                format!("{base}\n\n{}", status.harness_block())
            }
            _ => base,
        }
    }

    /// Sample the timing snapshot for the round about to be built, without
    /// touching the session's round count yet: a round that never dispatches
    /// (a refused projection) must not consume a round number or report a
    /// status. The sample is installed so `turn_system` can carry it into this
    /// round's request; `commit_round_status` completes the boundary.
    fn sample_round_status(&mut self, cfg: &AiConfig) -> Option<RoundStatus> {
        let round = self.session_round.saturating_add(1);
        let active_due = RoundStatus::due(
            round,
            cfg.session_active_time,
            cfg.session_active_time_rounds,
        );
        let clock_due = RoundStatus::due(
            round,
            cfg.wall_clock_timestamp,
            cfg.wall_clock_timestamp_rounds,
        );
        if !(active_due || clock_due) {
            self.round_status = None;
            return None;
        }
        // One sample per due round, shared by every consumer: the model
        // context (through `turn_system`), the transcript event and the
        // host-visible outcome below all carry this one value.
        let status = RoundStatus {
            round,
            active_ms: active_due.then(|| self.active_ms()),
            timestamp: clock_due.then(round_status::local_now),
        };
        self.round_status = Some(status.clone());
        Some(status)
    }

    /// Complete a round boundary: count the round (durably, so an
    /// interruption before the next state save cannot repeat it) and, when a
    /// snapshot was sampled for it, record it in the transcript and hand the
    /// same value to the host.
    fn commit_round_status(&mut self, sample: Option<RoundStatus>) {
        self.session_round = self.session_round.saturating_add(1);
        self.persist_session_round();
        let Some(status) = sample else {
            return;
        };
        if let Some(log) = &self.log {
            log.round_status(self.turn_seq, &status);
        }
        self.pending_outcomes.push(Outcome::RoundStatus(status));
    }

    /// Build one provider round's outbound request with its timing sample
    /// installed but not yet committed: the caller commits it
    /// (`commit_round_status`) once the turn it belongs to is committed, so
    /// the transcript event carries that turn instead of the previous one.
    fn build_round_outbound_deferred<'a>(
        &mut self,
        cfg: &AiConfig,
        advertised: native::AdvertisedTools,
        tail: impl IntoIterator<Item = &'a Message>,
    ) -> Result<(native::Outbound, Option<RoundStatus>), Refusal> {
        let sample = self.sample_round_status(cfg);
        match self.build_outbound(cfg, advertised, tail, native::ProjectionMode::Normal) {
            Ok(outbound) => Ok((outbound, sample)),
            Err(refusal) => {
                self.round_status = None;
                Err(refusal)
            }
        }
    }

    /// Build one provider round's outbound request together with its timing
    /// sample: the sample is installed for the build and committed only when
    /// the projection succeeds, so one round yields exactly one snapshot and
    /// a refused one yields none. Used where the turn is already committed.
    fn build_round_outbound<'a>(
        &mut self,
        cfg: &AiConfig,
        advertised: native::AdvertisedTools,
        tail: impl IntoIterator<Item = &'a Message>,
    ) -> Result<native::Outbound, Refusal> {
        let (outbound, sample) = self.build_round_outbound_deferred(cfg, advertised, tail)?;
        self.commit_round_status(sample);
        Ok(outbound)
    }

    /// SE2a.3: refresh every tracked registry custody hold from the
    /// executor's current status (non-blocking). Called from `poll` and
    /// from the `&mut self` entry points that consult the barrier, so a
    /// barrier release is observed at the first consultation after the
    /// registry confirms it — never on elapsed time, and a missing entry
    /// is never treated as reclaimed.
    fn refresh_custody_hold(&mut self) {
        let held = std::mem::take(&mut self.held_custody);
        for mut item in held {
            let row = Self::held_token_report(&item);
            item.token_backed = row.is_some();
            match row {
                Some(report) if report.phase.releases_barrier() => {
                    item.executor.acknowledge_custody(item.custody_id);
                }
                _ => self.held_custody.push(item),
            }
        }
        let unconfirmed = std::mem::take(&mut self.exec_unconfirmed);
        for item in unconfirmed {
            if let Some(report) = item.recover() {
                let executor = item.executor.clone();
                if report.phase.releases_barrier() {
                    executor.acknowledge_custody(report.custody_id);
                } else {
                    self.held_custody.push(HeldCustody {
                        origin: item.origin,
                        executor,
                        execution_id: item.execution_id,
                        dispatch_id: item.dispatch_id,
                        custody_id: report.custody_id,
                        token_backed: true,
                    });
                }
            } else {
                self.exec_unconfirmed.push(item);
            }
        }
        let transferred = std::mem::take(&mut self.transferred);
        for item in transferred {
            if item.watch.outstanding() {
                self.transferred.push(item);
            } else {
                if let Some(summary) = item.watch.summary() {
                    self.terminals.push(summary);
                }
            }
        }
    }

    fn held_token_report(item: &HeldCustody) -> Option<CustodyReport> {
        item.executor.custody_status(item.custody_id).filter(|r| {
            (r.execution_id, r.dispatch_id, r.custody_id)
                == (item.execution_id, item.dispatch_id, item.custody_id)
        })
    }

    fn custody_owner_executor(&self) -> Option<Arc<dyn ShellExecutor>> {
        if let Some(item) = self.held_custody.first() {
            return Some(item.executor.clone());
        }
        if let Some(item) = self.exec_unconfirmed.first() {
            return Some(item.executor.clone());
        }
        if let Some(worker) = self.exec_live.first() {
            if let Some(executor) = worker.handle.executor.as_ref() {
                return Some(executor.clone());
            }
        }
        if let Some(executor) = self.transferred.iter().find_map(|t| t.watch.executor()) {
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
        self.executor.as_ref().is_some_and(exec::executor_failed)
            || !self.exec_live.is_empty()
            || !self.held_custody.is_empty()
            || !self.exec_unconfirmed.is_empty()
            || self.transferred.iter().any(|t| t.watch.outstanding())
    }

    /// Start a validated request. The logger and worker receive the same bytes.
    fn dispatch_with(
        &mut self,
        key: Option<String>,
        outbound: native::Outbound,
        consumes: &[ailog::ToolConsumption],
        retry: bool,
    ) {
        let cfg = self.turn_config.clone().expect("committed turn");
        self.segments
            .set_policy(segments::SegmentPolicy::from_config(&cfg));
        if !retry {
            self.segments.begin_dispatch();
            self.round_recovery_attempted = false;
        }
        self.tool_trims.begin_dispatch(
            outbound.presented_pending.clone(),
            outbound.trim_aliases.clone(),
        );
        self.turn_request_seq += 1;
        if self.turn_summary_active {
            self.turn_summary.requests = self.turn_summary.requests.saturating_add(1);
            if self.turn_summary_started.is_none() {
                self.turn_summary_started = Some(Instant::now());
            }
        }
        self.sent_invalid_arguments = outbound.invalid_arguments;
        let body = outbound.body;
        self.request_projected_bytes = Some(body.len());
        self.inflight_consumes = consumes.to_vec();
        let trace = match (self.log.clone(), self.log_turn) {
            (Some(log), Some(_)) => {
                let origin = self.request_origin();
                let (tid, rid) = (origin.turn, origin.request);
                self.secrets.add(key.as_deref());
                log.typed_request(tid, rid, &body, &outbound.typed, &cfg, consumes);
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
        self.cur_reasoning.clear();
        self.cur_answer.clear();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let facts = RequestFacts::new();
        self.worker = Some(spawn_native_request(
            cfg,
            key,
            body,
            tx,
            cancel.clone(),
            self.advertised_tools.any(),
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
        self.disconnect_provider(RequestEndKind::Reset);
        self.transfer_execution_to_custody();
        self.close_turn_cancelled();
        self.spool.reset();
        self.history.clear();
        self.segments.reset();
        self.tool_trims.reset();
        self.replay_blocked = false;
        self.last_turn_provider = None;
        self.last_turn_model = None;
        self.last_turn_profile = None;
        self.last_turn_summary = None;
        self.last_answer = None;
        self.pending_notice = None;
        self.pending_outcomes.clear();
        self.request_projected_bytes = None;
        self.round_recovery_attempted = false;
        self.inflight_consumes.clear();
        self.cur_reasoning.clear();
        self.cur_answer.clear();
        self.cap_warned = false;
        self.turn_request_seq = 0;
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

    /// Signal and invalidate the current receiver before any logger or
    /// custody callback. A shell round has no live provider to end.
    fn disconnect_provider(&mut self, end: RequestEndKind) -> bool {
        if !self.signal_and_disconnect() { return false; }
        self.end_request(end, None);
        true
    }

    /// Drop has no consumer for a facts snapshot or history edits. In
    /// particular it must not wait behind worker delivery to the logger.
    fn signal_and_disconnect(&mut self) -> bool {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.rx.take().is_some()
    }

    fn close_turn_cancelled(&mut self) {
        self.active.stop();
        self.round_status = None;
        self.cancel_native_batch();
        self.tool_trims.fail_dispatch();
        self.active_turn = None;
        self.turn_config = None;
        self.advertised_tools = native::AdvertisedTools::default();
        if let (Some(log), Some(tid)) = (self.log.clone(), self.log_turn.take()) {
            log.turn_end(tid, "cancelled");
        }
        self.reset_turn_summary();
    }

    /// Retire active work once. Signal the provider and invalidate its
    /// receiver before snapshotting partial facts or touching the logger.
    /// The logger's claim set arbitrates with a worker that ends concurrently.
    /// Keep a partial assistant answer; otherwise remove the pending user
    /// message of a live request, never a previous shell observation just
    /// because an already-ended turn received another cancellation.
    pub fn cancel(&mut self) -> CancelReport {
        let facts = self.log.as_ref().and(self.request_facts.clone());
        let in_flight = self.disconnect_provider(RequestEndKind::Cancelled);
        if in_flight {
            self.segments.fail_dispatch();
            self.tool_trims.fail_dispatch();
        }
        if !in_flight && self.active_turn.is_none() && self.exec_live.is_empty() {
            return CancelReport { answer_had_text: false };
        }
        self.transfer_execution_to_custody();
        if let (true, Some(log), Some(tid)) = (in_flight, self.log.clone(), self.log_turn) {
            let duration_ms = self
                .log_req_started
                .map(|t| t.elapsed().as_millis() as u64)
                .unwrap_or(0);
            let ttft_ms = self
                .log_req_started
                .zip(self.log_first_event)
                .map(|(a, b)| b.duration_since(a).as_millis() as u64);
            let usage = self.last_request.as_ref()
                .and_then(|r| r.usage.as_ref())
                .map(Usage::recording_value);
            let narration = facts.as_ref().map(RequestFacts::narration);
            log.record_end(ailog::BorrowedEnd {
                host_timing: true,
                turn_id: tid,
                request_id: self.turn_request_seq,
                outcome: "cancelled",
                status: self.last_request.as_ref().and_then(|r| r.status),
                duration_ms,
                time_to_first_token_ms: ttft_ms,
                usage: usage.as_deref(),
                error: None,
                native: self.advertised_tools.any().then_some(None),
                narration: narration.as_ref(),
                response: Some((&self.cur_answer, &self.cur_reasoning, true)),
            });
        }
        let answer_had_text = in_flight && self.pending_batch.is_none() && !self.cur_answer.is_empty();
        self.close_turn_cancelled();
        if answer_had_text {
            let text = std::mem::take(&mut self.cur_answer);
            self.history.push(Message::assistant(Some(text), None, Vec::new()));
        } else if matches!(self.history.last(), Some(Message::User(_))) {
            self.history.pop();
        }
        self.cur_answer.clear();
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

    #[cfg(test)]
    pub(crate) fn with_test_worker(handle: ExecHandle, ticket: exec::WaiterTicket) -> Session {
        let mut session = Session::new();
        let executor = handle.executor.clone();
        session.executor = executor.clone();
        let origin = session.request_origin();
        let execution_id = handle.execution_id;
        let dispatch_id = handle.dispatch_id;
        session.last_hold = Some((origin.clone(), execution_id, dispatch_id));
        let description = DispatchDescription {
            origin,
            execution_id,
            dispatch_id,
            dialect: ExecDialect::Bash,
            command: DisplayField { text: String::new(), truncated: false, withheld: false },
            cwd: DisplayField { text: String::new(), truncated: false, withheld: false },
        };
        let progress = ExecProgress {
            executor: executor.unwrap_or_else(|| Arc::new(exec::mock::MockExecutor::new())),
            dispatch_id,
            mailbox: Arc::new(Mutex::new(None)),
            sink: Arc::new(NullSink),
        };
        session.exec_live.push(LiveWorker {
            handle,
            ticket,
            rx: mpsc::channel().1,
            progress,
            description,
            completion_order: Arc::new(AtomicU64::new(0)),
        });
        session
    }

    fn next_execution_id(&mut self) -> ExecutionId {
        self.shell_exec_seq += 1;
        ExecutionId(self.shell_exec_seq)
    }

    /// Hand every live execution to the custody joiner: set its cancel
    /// flag, then move each handle to the exec module's joiner, which joins
    /// the worker and writes `execution_end`. Works with or without an
    /// attached logger. Each returned watch becomes the Session's completion
    /// barrier until cleanup and joining complete.
    fn transfer_execution_to_custody(&mut self) {
        let live = std::mem::take(&mut self.exec_live);
        for worker in live {
            let LiveWorker {
                handle,
                ticket,
                rx,
                description,
                ..
            } = worker;
            handle.control.cancel();
            let origin = description.origin.clone();
            let execution_id = handle.execution_id;
            let dispatch_id = handle.dispatch_id;
            let watch = ticket.offer(handle, Some(rx));
            self.transferred.push(TransferredExecution {
                watch,
                origin,
                execution_id,
                dispatch_id,
                description,
            });
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_spool_counts(&self) -> (usize, usize, usize) {
        self.spool.counts()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_shell_environment_snapshots(
        &self,
    ) -> (
        Option<&[(OsString, OsString)]>,
        Option<&[(OsString, OsString)]>,
    ) {
        (
            self.execution_environment.as_deref(),
            self.exec_scope.as_ref().map(|scope| scope.env.as_slice()),
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_set_spool_fault(&mut self, fault: exec::SpoolFault) {
        self.spool.set_fault(fault);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_set_spool_limits(
        &mut self,
        artifact_bytes: usize,
        session_bytes: usize,
        session_files: usize,
        writer_deadline: Duration,
    ) {
        self.spool
            .set_limits(artifact_bytes, session_bytes, session_files, writer_deadline);
    }

    #[cfg(feature = "test-support")]
    pub fn gate_next_worker(&mut self, gate: Receiver<()>) {
        self.worker_gate = Some(gate);
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_worker_spawn(&mut self) {
        self.fail_spawn = true;
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_waiter_spawn(&mut self) { self.fail_waiter = true; }

    #[cfg(feature = "test-support")]
    pub fn gate_worker_return(&mut self, sent: mpsc::Sender<()>, release: Receiver<()>) {
        self.return_gate = Some((sent, release));
    }

    fn parallel_limit(&self) -> usize {
        self.turn_config
            .as_ref()
            .map(|cfg| cfg.max_parallel_shell_calls)
            .unwrap_or(crate::client::DEFAULT_MAX_PARALLEL_SHELL_CALLS)
            .clamp(1, crate::client::HARD_MAX_PARALLEL_SHELL_CALLS)
    }

    fn start_execution(
        &mut self,
        request: PreparedExecRequest,
        executor: Arc<dyn ShellExecutor>,
        invocation: Option<InvocationId>,
    ) -> Result<DispatchDescription, &'static str> {
        self.refresh_custody_hold();
        if self.exec_live.len() >= self.parallel_limit() {
            return Err("parallel execution limit reached");
        }
        let id = request.execution_id;
        let producer = self.request_origin();
        let origin = (producer.turn, producer.request);
        let description = DispatchDescription::new(producer.clone(), &request);
        let control = ExecControl::new();
        let (tx, rx) = mpsc::channel();
        let logger = self.log.clone();
        let sink: Arc<dyn ExecutionSink> = self.exec_sink.clone();
        let mailbox: Arc<std::sync::Mutex<Option<OutputSnapshot>>> =
            Arc::new(std::sync::Mutex::new(None));
        let worker_sink: Arc<dyn ExecutionSink> = Arc::new(MailboxSink {
            mailbox: mailbox.clone(),
        });
        let worker_control = control.clone();
        let worker_logger = logger.clone();
        let dispatch_id = request.dispatch_id;
        let timeout_clamped = request.timeout_clamped;
        let limits = request.output_limits;
        // SE2a.3-C1: pin the executor and dispatch identity for
        // custody queries and progress pulls for this dispatch.
        let pinned_executor = executor.clone();
        let progress = ExecProgress {
            executor: pinned_executor.clone(),
            dispatch_id: request.dispatch_id,
            mailbox,
            sink,
        };
        let context = exec::terminal::Context {
            request: description.origin.request,
            invocation,
            dialect: request.shell.dialect,
            cwd: request.cwd.clone(),
            spill: request.spill.clone(),
        };
        let worker_request = request;
        let start_seq = self.shell_start_seq;
        self.shell_start_seq += 1;
        let start_order = self.shell_start_order.clone();
        let completion_order = Arc::new(AtomicU64::new(0));
        let completion_counter = self.shell_completion_counter.clone();
        #[cfg(feature = "test-support")]
        let gate = self.worker_gate.take();
        const SPAWN_FAILURE: &str = "could not start shell execution worker";
        #[cfg(feature = "test-support")]
        if std::mem::take(&mut self.fail_waiter) { return Err("could not start shell custody waiter"); }
        #[cfg(feature = "test-support")]
        let return_gate = self.return_gate.take();
        let ticket = exec::WaiterTicket::arm(id, dispatch_id, pinned_executor.clone(), #[cfg(test)] self.waiter_exit.take())
            .map_err(|_| "could not start shell custody waiter")?;
        let registration = |rollback| {
            if let Some(log) = &logger {
                log.scheduled(origin.0, (id.0, dispatch_id.0, origin.1), rollback);
            }
        };
        registration(false);
        #[cfg(feature = "test-support")]
        if std::mem::take(&mut self.fail_spawn) {
            registration(true);
            return Err(SPAWN_FAILURE);
        }
        #[cfg(test)]
        let entry_gate = self.entry_gate.take();
        let worker_completion_order = completion_order.clone();
        let run = move || {
            #[cfg(test)]
            if let Some(gate) = entry_gate {
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            // Committed execution dispatch: written at worker start,
            // before the executor is called; process_started is false.
            // Publication waits for earlier admissions so execution_start
            // records stay in admission order under concurrency.
            start_order.publish(start_seq, || {
                exec::write_native_execution_start(
                    worker_logger.as_deref(),
                    origin.0,
                    origin,
                    &worker_request,
                    invocation,
                );
            });
            #[cfg(feature = "test-support")]
            if let Some(gate) = gate {
                let _ = gate.recv();
            }
            let started = Instant::now();
            let execution_id = worker_request.execution_id;
            let timeout_clamped = worker_request.timeout_clamped;
            let mut result = if worker_control.is_cancelled() {
                let mut r = ExecResult::new(execution_id, ExecOutcome::Cancelled);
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
            // Stamp at the point the executor hands back its result,
            // before any post-completion bookkeeping or test return gate,
            // so execution_end ordering follows completion, not worker
            // teardown timing.
            let next = completion_counter.fetch_add(1, Ordering::SeqCst) + 1;
            worker_completion_order.store(next, Ordering::SeqCst);
            // Session owns execution identity and timeout-clamp
            // metadata: never trust arbitrary executor-returned values.
            result.execution_id = execution_id;
            result.timeout_clamped = timeout_clamped;
            let _ = tx.send(result.clone());
            #[cfg(feature = "test-support")]
            if let Some((sent, release)) = return_gate {
                let _ = sent.send(());
                let _ = release.recv_timeout(Duration::from_secs(10));
            }
            result
        };
        let worker = std::thread::Builder::new()
            .spawn(run)
            .map_err(|_| {
                registration(true);
                SPAWN_FAILURE
            })?;
        let handle = ExecHandle::new(
                worker,
                control,
                id,
                timeout_clamped,
                limits,
                logger,
                origin.0,
            )
            .with_context(context)
            .with_executor(pinned_executor)
            .with_dispatch_id(dispatch_id);
        if self.exec_live.is_empty() && self.transferred.is_empty() {
            self.terminals.clear();
        }
        let started = description.clone();
        self.exec_live.push(LiveWorker {
            handle,
            ticket,
            rx,
            progress,
            description,
            completion_order,
        });
        self.execution_transition = Some(ExecutionTransition::Installed(Instant::now()));
        self.last_hold = Some((producer, id, dispatch_id));
        Ok(started)
    }

    /// Signal only the matching live execution. Stale IDs are inert.
    pub fn cancel_execution(&mut self, id: ExecutionId) -> bool {
        if let Some(worker) = self.exec_live.iter().find(|w| w.handle.execution_id == id) {
            worker.handle.control.cancel();
            self.spool.cancel_execution(id);
            return true;
        }
        false
    }

    /// SE2a.3: the custody report for the dispatch whose
    /// unresolved custody currently holds this Session's
    /// barrier, if any. Status inspection stays possible while
    /// the barrier is held; this never blocks on cleanup.
    pub fn custody_status(&self) -> Option<CustodyReport> {
        for item in &self.held_custody {
            if let Some(report) = Self::held_token_report(item) {
                return Some(report);
            }
        }
        for item in &self.exec_unconfirmed {
            if let Some(report) = item.recover() {
                return Some(report);
            }
            return Some(Self::unconfirmed_pending_report(item));
        }
        for item in &self.transferred {
            if let Some(report) = item.watch.custody_report() {
                return Some(report);
            }
        }
        None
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
        for unconfirmed in &self.exec_unconfirmed {
            if let Some(report) = unconfirmed.recover() {
                if !report.phase.releases_barrier() {
                    push_unique(&mut reports, report);
                }
            } else {
                push_unique(&mut reports, Self::unconfirmed_pending_report(unconfirmed));
            }
        }
        for item in &self.transferred {
            if let Some(report) = item.watch.custody_report() {
                if !report.phase.releases_barrier() {
                    push_unique(&mut reports, report);
                }
            }
        }
        for item in &self.held_custody {
            if let Some(report) = Self::held_token_report(item) {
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
        let drained = matches!(local, ShutdownOutcome::Drained);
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
        // Even a reportless Outstanding is a negative shutdown decision.
        if drained && outstanding.is_empty() {
            Some(ShutdownOutcome::Drained)
        } else {
            Some(ShutdownOutcome::Outstanding(outstanding))
        }
    }

    #[cfg(feature = "test-support")]
    pub fn disconnect_fixture(&mut self) {
        self.rx = Some(mpsc::channel().1);
    }

    #[cfg(feature = "test-support")]
    pub fn attached_to(&self, expected: &Arc<dyn ShellExecutor>) -> bool {
        self.executor.as_ref().is_some_and(|e| Arc::ptr_eq(e, expected))
    }

    /// Exercise the real handoff with a failing producer and no native row.
    #[cfg(feature = "test-support")]
    pub fn transfer_unconfirmed_fixture(&mut self, token: Option<CustodyId>) {
        let executor = self.executor.clone().unwrap();
        let id = ExecutionId(17);
        let dispatch = DispatchId::mint();
        let ticket = exec::WaiterTicket::arm(id, dispatch, executor.clone(), #[cfg(test)] None).unwrap();
        let worker = std::thread::spawn(move || {
            let Some(token) = token else { panic!("injected worker failure") };
            let mut result = ExecResult::new(id, ExecOutcome::Exited(7));
            result.custody_id = Some(token);
            result
        });
        let handle = ExecHandle::new(worker, ExecControl::new(), id, false, Default::default(), None, 1)
            .with_dispatch_id(dispatch).with_executor(executor);
        let origin = self.request_origin();
        self.last_hold = Some((origin.clone(), id, dispatch));
        let description = DispatchDescription {
            origin: origin.clone(),
            execution_id: id,
            dispatch_id: dispatch,
            dialect: ExecDialect::Bash,
            command: DisplayField { text: String::new(), truncated: false, withheld: false },
            cwd: DisplayField { text: String::new(), truncated: false, withheld: false },
        };
        self.transferred.push(TransferredExecution {
            watch: ticket.offer(handle, None),
            origin,
            execution_id: id,
            dispatch_id: dispatch,
            description,
        });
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
        let mut first_report = None;
        let held = std::mem::take(&mut self.held_custody);
        for item in held {
            let Some(held_report) = Self::held_token_report(&item) else {
                self.held_custody.push(item);
                continue;
            };
            let report = exec::abandon_matching(&item.executor, &held_report);
            match &report {
                Some(r) if r.phase.releases_barrier() => {
                    item.executor.acknowledge_custody(item.custody_id);
                }
                _ => self.held_custody.push(item),
            }
            if first_report.is_none() {
                first_report = report;
            }
        }
        let unconfirmed = std::mem::take(&mut self.exec_unconfirmed);
        for item in unconfirmed {
            if let Some(report) = item.recover() {
                let mut held = HeldCustody {
                    origin: item.origin.clone(),
                    executor: item.executor.clone(),
                    execution_id: item.execution_id,
                    dispatch_id: item.dispatch_id,
                    custody_id: report.custody_id,
                    token_backed: true,
                };
                let result = exec::abandon_matching(&item.executor, &report);
                if result.as_ref().is_some_and(|r| r.phase.releases_barrier()) {
                    item.executor.acknowledge_custody(report.custody_id);
                } else {
                    held.token_backed = true;
                    self.held_custody.push(held);
                }
                if first_report.is_none() {
                    first_report = result;
                }
            } else {
                let report = Self::unconfirmed_abandonment_report(&item);
                if first_report.is_none() {
                    first_report = Some(report);
                }
            }
        }
        let transferred = std::mem::take(&mut self.transferred);
        for item in transferred {
            let report = item.watch.abandon_custody();
            if report.is_some() {
                if first_report.is_none() {
                    first_report = report.clone();
                }
                if !item.watch.outstanding() {
                    if let Some(summary) = item.watch.summary() {
                        self.terminals.push(summary);
                    }
                } else {
                    self.transferred.push(item);
                }
            } else {
                self.transferred.push(item);
            }
        }
        self.refresh_custody_hold();
        first_report
    }

    /// Process every finished live execution's terminal result once,
    /// in completion order, non-blocking.
    fn poll_execution_result(&mut self, outcomes: &mut Vec<Outcome>) {
        loop {
            let Some((index, finished)) = self
                .exec_live
                .iter()
                .enumerate()
                .filter(|(_, w)| {
                    w.completion_order.load(Ordering::SeqCst) != 0
                        || w.handle.worker.is_finished()
                })
                .min_by_key(|(index, w)| (w.completion_order.load(Ordering::SeqCst), *index))
                .map(|(index, w)| (index, w.handle.worker.is_finished()))
            else {
                break;
            };
            if !finished {
                // Wait for the earliest completed execution to finish
                // worker teardown before recording any later completion.
                break;
            }
            let spool_pending = self.exec_live[index]
                .handle
                .context
                .as_ref()
                .and_then(|context| context.spill.as_ref())
                .is_some_and(|spill| {
                    spill
                        .poll_settle(spill.deadline())
                        .is_none()
                });
            if spool_pending {
                // Writer settlement is checked without blocking the poll
                // path; finish this worker once it settles or its deadline
                // expires.
                break;
            }
            let worker = self.exec_live.remove(index);
            self.finish_live_worker(worker, outcomes);
        }
    }

    fn finish_live_worker(&mut self, worker: LiveWorker, outcomes: &mut Vec<Outcome>) {
        let LiveWorker {
            handle,
            ticket,
            rx,
            description,
            ..
        } = worker;
        let origin = description.origin.clone();
        let ExecHandle { worker, execution_id: exec_id, logger, turn_id, timeout_clamped,
            output_limits: limits, executor: result_executor,
            dispatch_id, context, .. } = handle;
        let mut obligation = exec::PollObligation { id: exec_id, dispatch: dispatch_id, executor: result_executor.clone(), summary: None };
        drop(ticket); // disconnected empty slot: poll alone owns the join
        let mut result = exec::join_result(worker, exec_id, Some(rx));
        self.execution_transition = Some(ExecutionTransition::Consumed(Instant::now()));
        let summary = exec::RetirementSummary::new(exec_id, dispatch_id, &result);
        obligation.summary = Some(summary.clone());
        self.terminals.push(summary);
        // SE2a.3-C1 custody barrier: the worker has been joined and
        // the result is about to be delivered. A non-Complete result
        // with no token recovers custody by the globally unique
        // dispatch identity; with no recoverable evidence it keeps a
        // fail-closed unconfirmed barrier rather than silently
        // releasing. A token follows the registry until a
        // barrier-releasing phase (Confirmed Reclaimed or recorded
        // Abandoned) is observed.
        if let Some(executor) = result_executor {
            if result.custody_id.is_none() {
                if result.cleanup != CleanupStatus::Complete {
                    if let Some(report) = exec::recover_dispatch_custody(&executor, exec_id, dispatch_id) {
                        result.custody_id = Some(report.custody_id);
                    } else {
                        self.exec_unconfirmed.push(UnconfirmedCustody {
                            origin: origin.clone(),
                            executor: executor.clone(),
                            dispatch_id,
                            execution_id: exec_id,
                            started: Instant::now(),
                        });
                    }
                } else if let Some(report) =
                    exec::recover_dispatch_custody(&executor, exec_id, dispatch_id)
                {
                    // The holder consumed a clean result whose terminal
                    // report was reclaimed inline; acknowledge it so
                    // bounded retention cannot fill with observed
                    // completions.
                    if report.phase.releases_barrier() {
                        executor.acknowledge_custody(report.custody_id);
                    } else {
                        result.custody_id = Some(report.custody_id);
                    }
                }
            }
            if let Some(custody_id) = result.custody_id {
                let row = executor.custody_status(custody_id).filter(|r| {
                    (r.execution_id, r.dispatch_id, r.custody_id)
                        == (exec_id, dispatch_id, custody_id)
                });
                let token_backed = row.is_some();
                if row.is_some_and(|r| r.phase.releases_barrier()) {
                    executor.acknowledge_custody(custody_id);
                } else {
                    self.held_custody.push(HeldCustody {
                        origin: origin.clone(),
                        executor,
                        execution_id: exec_id,
                        dispatch_id,
                        custody_id,
                        token_backed,
                    });
                }
            }
        }
        let finished = exec::terminal::finish(
            &mut result,
            context.as_ref(),
            exec_id,
            dispatch_id,
            timeout_clamped,
            limits,
            logger.as_deref(),
            turn_id,
        );
        outcomes.push(Outcome::ExecutionCompleted {
            execution_id: exec_id,
            result: ExecResultSummary::from_result(&result),
        });
        let status = match &result.outcome {
            ExecOutcome::Cancelled => ToolStatus::Cancelled,
            ExecOutcome::Exited(0) if result.cleanup == CleanupStatus::Complete => ToolStatus::Succeeded,
            _ => ToolStatus::Failed,
        };
        self.settle_live_slot(
            exec_id,
            status,
            finished.text,
            finished.artifact,
            finished.artifact_status,
            outcomes,
        );
    }

    // ---- The drain (A5c) ------------------------------
    // `poll` and its finish halves are the
    // panel's old `poll_ai_events` / `ai_on_event` /
    // `ai_finish_done` with the state
    // references re-homed: every decision is made
    // here, and only presentation effects cross back
    // to the host, as `Outcome`s.

    /// Drain the in-flight request once (non-blocking):
    /// consume every event the worker has delivered so
    /// far, run the finish logic on a completion —
    /// including a completed native batch's redispatch,
    /// performed inside this call — and return the
    /// presentation outcomes in the order they occurred. One call resolves at
    /// most one request: a redispatched follow-up's
    /// events are drained by the next call, exactly as
    /// the host's old drain returned after dispatching.
    /// With no request in flight this returns empty.
    /// The host drives the cadence (it calls `poll`
    /// from its event loop); the session has no loop,
    /// timer or thread of its own.
    pub fn poll(&mut self) -> Vec<Outcome> {
        self.execution_transition = None;
        let mut outcomes = Vec::new();
        self.absorb_context_detection();
        if let Some(text) = self.pending_notice.take() {
            outcomes.push(Outcome::Notice(text));
        }
        outcomes.extend(self.pending_outcomes.drain(..));
        // SE2a.3-C1 progress forwarding: pull the latest snapshot
        // from each execution's session mailbox (populated by
        // MailboxSink for every executor, including the mock) or the
        // executor's dispatch-keyed mailbox, and forward it to the host
        // sink here, on the host's poll thread — host sink code never
        // runs on a supervisor or worker thread.
        for worker in &self.exec_live {
            let progress = &worker.progress;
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
                outcomes.push(Outcome::ExecutionOutput {
                    execution_id: worker.handle.execution_id,
                    snapshot,
                });
            }
        }
        // SE2a.3 custody barrier refresh: if the registry now
        // reports a barrier-releasing phase for any held token,
        // the barrier clears. This only *queries* status —
        // poll never waits on cleanup.
        self.refresh_custody_hold();
        // Live execution terminal results and follow-up dispatch
        // can complete even with no provider request streaming.
        self.poll_execution_result(&mut outcomes);
        self.poll_schedule_result(&mut outcomes);
        if self.pending_batch.is_some()
            && self.advance_native_batch(&mut outcomes) == PollEnd::Finished
        {
            self.finish_turn(&mut outcomes);
        }
        if !outcomes.is_empty() {
            return outcomes;
        }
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
                    self.end_request(RequestEndKind::Error, None);
                    if segments::is_length_rejection(&msg)
                        && !self.round_recovery_attempted
                        && self.segment_policy().enabled()
                        && self.attempt_length_recovery(&msg, &mut outcomes)
                    {
                        end = PollEnd::Redispatched;
                    } else {
                        self.segments.fail_dispatch();
                        self.tool_trims.fail_dispatch();
                        self.replay_blocked |= self.sent_invalid_arguments;
                        self.log_turn_error = true;
                        outcomes.push(Outcome::Notice(self.error_notice(&msg)));
                        end = PollEnd::Finished;
                    }
                    break;
                }
                Ok(AiEvent::Done { usage }) => {
                    self.record_round_usage(usage.as_ref());
                    self.end_request(RequestEndKind::Done, usage.clone());
                    end = self.finish_done(usage, None, None, &mut outcomes);
                    break;
                }
                Ok(AiEvent::Completed(response)) => {
                    self.record_round_usage(response.usage.as_ref());
                    self.end_request(RequestEndKind::Done, response.usage.clone());
                    end = self.accept_native_response(response, &mut outcomes);
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The worker vanished without a Done
                    // (a panic): surface it, never hang.
                    self.end_request(RequestEndKind::Disconnected, None);
                    self.segments.fail_dispatch();
                    self.tool_trims.fail_dispatch();
                    self.log_turn_error = true;
                    outcomes.push(Outcome::Disconnected);
                    end = PollEnd::Finished;
                    break;
                }
            }
        }
        match end {
            PollEnd::Streaming => self.rx = Some(rx),
            PollEnd::Finished => self.finish_turn(&mut outcomes),
            // A follow-up request was dispatched during
            // the drain; its receiver is already in
            // place and the taken one is spent.
            PollEnd::Redispatched => {}
            PollEnd::Running => {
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

    /// One reactive recovery attempt for a provider length rejection: resolve
    /// the key, rebuild the projection in Recovery mode (collapse every
    /// eligible closed segment and force the shortening pass), report it, and
    /// redispatch the same round. Returns true only when the retry is
    /// dispatched; the caller runs the ordinary error path otherwise.
    fn attempt_length_recovery(&mut self, error: &str, outcomes: &mut Vec<Outcome>) -> bool {
        self.absorb_context_detection();
        let Some(cfg) = self.turn_config.clone() else {
            return false;
        };
        if !cfg.context_management.is_enabled() {
            return false;
        }
        self.round_recovery_attempted = true;
        let key = match self.resolve_request_key(&cfg) {
            KeyResolution::Key(value) => {
                self.secrets.add(Some(&value));
                Some(value)
            }
            KeyResolution::NoKey => None,
            _ => return false,
        };
        let outbound = match self.build_outbound(
            &cfg,
            self.advertised_tools,
            [],
            native::ProjectionMode::Recovery,
        ) {
            Ok(outbound) => outbound,
            Err(_) => return false,
        };
        self.record_projection(&outbound, outcomes);
        let segments_collapsed = u64::try_from(outbound.collapses.len()).unwrap_or(u64::MAX);
        let bytes_shortened = outbound.trim.trimmed_bytes();
        self.record_recovery_event(error, segments_collapsed, bytes_shortened);
        let consumes: Vec<ailog::ToolConsumption> = self
            .inflight_consumes
            .iter()
            .map(|consumption| ailog::ToolConsumption {
                origin_turn: consumption.origin_turn,
                origin_request: consumption.origin_request,
                invocation_id: consumption.invocation_id,
                provider_call_id: consumption.provider_call_id.clone(),
                message_index: outbound
                    .result_message_index(consumption.invocation_id)
                    .unwrap_or(consumption.message_index),
            })
            .collect();
        outcomes.push(Outcome::Notice(
            "the provider rejected the request as too long, gev compacted the history and retried"
                .to_string(),
        ));
        self.dispatch_with(key, outbound, &consumes, true);
        true
    }

    fn finish_turn(&mut self, outcomes: &mut Vec<Outcome>) {
        self.active.stop();
        self.round_status = None;
        self.cancel = None;
        self.tool_trims.fail_dispatch();
        self.turn_config = None;
        self.advertised_tools = native::AdvertisedTools::default();
        self.active_turn = None;
        self.request_projected_bytes = None;
        self.round_recovery_attempted = false;
        self.inflight_consumes.clear();
        self.cur_answer.clear();
        self.cur_reasoning.clear();
        if let (Some(log), Some(tid)) = (&self.log, self.log_turn.take()) {
            if self.log_turn_error {
                log.turn_end(tid, "error");
            } else {
                log.turn_answered(tid, self.turn_request_seq);
            }
        }
        self.log_turn_error = false;
        self.reset_turn_summary();
        if self.state_persistence {
            self.save_state_best_effort();
        }
        outcomes.push(Outcome::TurnEnded);
    }

    fn finish_done(
        &mut self,
        usage: Option<Usage>,
        replay: Option<ReasoningReplay>,
        response_text: Option<String>,
        outcomes: &mut Vec<Outcome>,
    ) -> PollEnd {
        let text = std::mem::take(&mut self.cur_answer);
        self.cur_reasoning.clear();
        let observed = response_text.as_deref().unwrap_or(&text);
        let prompt_tokens = Self::prompt_tokens(usage.as_ref());
        self.absorb_context_detection();
        let policy = self.segment_policy();
        self.segments.set_policy(policy);
        self.segments
            .observe_usage(prompt_tokens, self.request_projected_bytes);
        let close = self.segments.on_response(
            observed,
            prompt_tokens,
            self.context_window(),
        );
        if text.trim().is_empty() {
            self.log_turn_error = true;
            if let Some(close) = close {
                self.finish_segment_close(close, None, outcomes);
            }
            self.resolve_tool_result_trims(observed, None, outcomes);
            outcomes.push(Outcome::AnswerCompleted {
                usage,
                disposition: AnswerDisposition::Empty,
            });
            outcomes.push(Outcome::Notice("the model returned an empty answer".into()));
            return PollEnd::Finished;
        }
        let trim_text = text.clone();
        self.last_answer = Some(text.clone());
        self.history.push(Message::assistant(Some(text), replay, Vec::new()));
        let boundary_index = self.history.len().saturating_sub(1);
        outcomes.push(Outcome::AnswerCompleted {
            usage,
            disposition: AnswerDisposition::Final,
        });
        if let Some(close) = close {
            self.finish_segment_close(close, Some(boundary_index), outcomes);
        }
        self.resolve_tool_result_trims(&trim_text, Some(boundary_index), outcomes);
        if self.turn_summary_active {
            self.absorb_context_detection();
            let mut summary = self.completed_turn_summary();
            if let Some(note) = self.pending_context_note.take() {
                if !self.context_note_reported {
                    summary.context_note = Some(note);
                    self.context_note_reported = true;
                }
            }
            self.last_turn_summary = Some(summary.clone());
            outcomes.push(Outcome::TurnSummary(summary));
        }
        PollEnd::Finished
    }

    // ---- Test seam ----------------------------------
    // Not part of the host interface: the suite
    // stages mid-conversation states (a bare channel
    // for a streaming or vanished worker, a seeded
    // history) that the production paths reach only
    // through a live dispatch.

    #[cfg(test)]
    pub(crate) fn stage_logged_request(&mut self, turn: u64, request: u64) {
        self.log_turn = Some(turn);
        self.turn_request_seq = request;
        self.cur_answer = "partial".into();
    }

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
        self.history.push(match message.role {
            "assistant" => Message::assistant(Some(message.content), None, Vec::new()),
            "system" => Message::system(message.content),
            _ => Message::user(message.content),
        });
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.schedule_in_flight.take());
        if self.state_persistence && self.active_turn.is_none() && self.rx.is_none() {
            self.save_state_best_effort();
        }
        if self.segment_retention == SegmentRetention::WithSession {
            if let Ok(base) = self.session_base_dir() {
                if !base.join("state.json").is_file() {
                    segments::remove_segment_files_in(&base.join("segments"));
                    segments::remove_segment_files_in(&base.join("trimmed-results"));
                    segments::remove_segment_files_in(&base.join("artifacts"));
                }
            }
        }
        self.signal_and_disconnect();
        self.transfer_execution_to_custody();
        self.spool.close();
        let held = std::mem::take(&mut self.held_custody);
        for item in held {
            if !item.token_backed {
                let summary = self
                    .terminals
                    .iter()
                    .rev()
                    .find(|s| {
                        s.execution_id == item.execution_id
                            && s.dispatch_id == item.dispatch_id
                    })
                    .cloned();
                exec::retain_unconfirmed(
                    item.execution_id,
                    item.dispatch_id,
                    Some(item.executor),
                    "missing registry token",
                    summary,
                );
            }
        }
        let unconfirmed = std::mem::take(&mut self.exec_unconfirmed);
        for u in unconfirmed {
            let summary = self
                .terminals
                .iter()
                .rev()
                .find(|s| {
                    s.execution_id == u.execution_id && s.dispatch_id == u.dispatch_id
                })
                .cloned();
            exec::retain_unconfirmed(
                u.execution_id,
                u.dispatch_id,
                Some(u.executor),
                "unconfirmed session drop",
                summary,
            );
        }
        segments::unregister_live_session(&self.id);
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
            AnswerDisposition::ToolBatch,
        ] {
            let mut sink = AnswerSink::new();
            sink.apply(&Outcome::AnswerDelta("shell request".to_string()));
            sink.apply(&completed(disposition));
            assert_eq!(sink.committed(), None, "{disposition:?} commits nothing");
            assert_eq!(sink.pending(), "", "{disposition:?} clears the buffer");
            // The turn continues (a shell or cap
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
        sink.apply(&Outcome::Disconnected);
        sink.apply(&Outcome::Notice("second".to_string()));
        sink.apply(&Outcome::TurnEnded);
        assert_eq!(sink.notices(), ["first", "second"]);
        assert_eq!(sink.committed(), None);
        assert_eq!(sink.pending(), "");
    }
}

#[cfg(test)]
mod notice_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;

    #[test]
    fn provider_error_notices_are_redacted_bounded_and_actionable() {
        let mut session = Session::new();
        session.add_secret(Some("canary-secret"));
        let (tx, rx) = mpsc::channel();
        tx.send(AiEvent::Error(format!(
            "HTTP 400: bad key canary-secret {}",
            "x".repeat(4000)
        )))
        .unwrap();
        drop(tx);
        session.install_request(rx, Arc::new(AtomicBool::new(false)));
        let outcomes = session.poll();
        let notice = outcomes
            .iter()
            .find_map(|outcome| match outcome {
                Outcome::Notice(text) => Some(text),
                _ => None,
            })
            .expect("a provider error notice is emitted");
        assert!(notice.contains("HTTP 400"), "{notice}");
        assert!(notice.contains("bad key"), "{notice}");
        assert!(notice.contains("[redacted]"), "{notice}");
        assert!(!notice.contains("canary-secret"), "{notice}");
        assert!(notice.chars().count() <= 1040, "bounded: {}", notice.len());
        assert!(!notice.contains('\n') && !notice.contains('\u{1b}'), "{notice}");
    }

    #[test]
    fn whitespace_only_answer_is_an_empty_failure_not_a_final() {
        let mut session = Session::new();
        let (tx, rx) = mpsc::channel();
        tx.send(AiEvent::Token(" \n\t ".to_string())).unwrap();
        tx.send(AiEvent::Done { usage: None }).unwrap();
        drop(tx);
        session.install_request(rx, Arc::new(AtomicBool::new(false)));
        let outcomes = session.poll();
        assert!(outcomes.iter().any(|outcome| matches!(
            outcome,
            Outcome::AnswerCompleted {
                disposition: AnswerDisposition::Empty,
                ..
            }
        )));
        assert!(!outcomes.iter().any(|outcome| matches!(
            outcome,
            Outcome::AnswerCompleted {
                disposition: AnswerDisposition::Final,
                ..
            }
        )));
        assert!(outcomes.iter().any(|outcome| matches!(
            outcome,
            Outcome::Notice(text) if text.contains("empty answer")
        )));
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
                spill: None,
            };
            match case {
                "reclaim" => test_seams::arm_job_query_failure(5, usize::MAX),
                "panic" => {
                    test_seams::arm_job_query_failure(5, usize::MAX);
                    test_seams::arm_panic_after_acquisition_success();
                }
                _ => test_seams::arm_panic_before_arming(),
            }
            session.start_execution(request, executor.clone(), None).unwrap();
            let mut outcomes = vec![];
            let end = Instant::now() + Duration::from_secs(12);
            while !session.exec_live.is_empty() {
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

    #[cfg(feature = "test-support")]
    #[test]
    fn worker_launch_failure_and_poll_winner_disarm_their_waiter() {
        for fail in [true, false] {
            let mut s = Session::new();
            let mock = Arc::new(exec::mock::MockExecutor::new());
            let weak = Arc::downgrade(&mock);
            let (ack, exit) = mpsc::channel();
            s.waiter_exit = Some(ack);
            s.fail_spawn = fail;
            let dispatch = DispatchId::mint();
            let req = PreparedExecRequest {
                execution_id: ExecutionId(7), dispatch_id: dispatch, command: "echo x".into(),
                shell: ResolvedShell { dialect: ExecDialect::Bash, executable: std::env::current_exe().unwrap() },
                cwd: std::env::current_dir().unwrap(), env: vec![], timeout: Duration::from_secs(1), timeout_clamped: false,
                output_limits: OutputLimits::default(), spill: None,
            };
            assert_eq!(s.start_execution(req, mock.clone(), None).is_err(), fail);
            let mut outcomes = vec![];
            let deadline = Instant::now() + Duration::from_secs(5);
            while !s.exec_live.is_empty() {
                s.poll_execution_result(&mut outcomes);
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            assert_eq!(mock.calls(), usize::from(!fail));
            assert_eq!(outcomes.iter().filter(|o| matches!(o, Outcome::ExecutionCompleted { .. })).count(), usize::from(!fail));
            exit.recv_timeout(Duration::from_secs(5)).expect("disarmed waiter exits");
            assert!(s.execution_hold().is_none());
            drop(s);
            drop(mock);
            assert!(weak.upgrade().is_none());
            assert!(exec::custody_failure(dispatch).is_none());
        }
    }

    #[test]
    fn receiver_only_cancel_retires_once_and_drop_signals_without_joining() {
        let mut s = Session::new();
        s.history.push(Message::user("prior question"));
        s.history.push(Message::user("pending question"));
        let (tx, rx) = mpsc::channel();
        s.rx = Some(rx);
        s.cancel();
        s.cancel();
        assert_eq!(s.history.len(), 1);
        assert!(tx.send(AiEvent::Done { usage: None }).is_err());
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        s.cancel = Some(cancel.clone());
        let (tx, rx) = mpsc::channel();
        s.rx = Some(rx);
        drop(s);
        assert!(cancel.load(Ordering::Acquire));
        assert!(tx.send(AiEvent::Done { usage: None }).is_err());
    }

    #[test]
    fn dispatch_refuses_to_overwrite_live_execution_handle_and_receiver() {
        let mut session = Session::new();
        session.turn_config = Some(crate::client::AiConfig {
            max_parallel_shell_calls: 1,
            ..Default::default()
        });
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
        let executor = Arc::new(exec::mock::MockExecutor::new());
        let ticket = exec::WaiterTicket::arm(handle.execution_id, handle.dispatch_id, executor.clone(), None).unwrap();
        let origin = session.request_origin();
        let dispatch_id = handle.dispatch_id;
        let description = DispatchDescription {
            origin,
            execution_id: ExecutionId(1),
            dispatch_id,
            dialect: ExecDialect::Bash,
            command: DisplayField { text: String::new(), truncated: false, withheld: false },
            cwd: DisplayField { text: String::new(), truncated: false, withheld: false },
        };
        session.exec_live.push(LiveWorker {
            handle,
            ticket,
            rx,
            progress: ExecProgress {
                executor: executor.clone(),
                dispatch_id,
                mailbox: Arc::new(Mutex::new(None)),
                sink: Arc::new(NullSink),
            },
            description,
            completion_order: Arc::new(AtomicU64::new(0)),
        });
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
            spill: None,
        };
        let control = session.exec_live[0].handle.control.clone();
        assert!(session.start_execution(request, executor.clone(), None).is_err());
        assert_eq!(executor.calls(), 0);
        assert!(session.cancel_execution(ExecutionId(1)));
        assert!(control.is_cancelled());
        assert_eq!(
            session
                .exec_live
                .first()
                .expect("live handle retained").handle
                .execution_id,
            ExecutionId(1)
        );
        tx.send(ExecResult::new(ExecutionId(1), ExecOutcome::Exited(0)))
            .unwrap();
        assert_eq!(
            session.exec_live.first().unwrap().rx
                .recv()
                .unwrap()
                .execution_id,
            ExecutionId(1)
        );
        let handle = session.exec_live.remove(0);
        let _ = handle.handle.worker.join();
    }
}

#[cfg(test)]
mod trim_tests {
    use super::*;
    use crate::client::{ToolResult, ToolResultError};
    use crate::temp::TestDir;

    fn artifact_result(call_id: &str, artifact_path: PathBuf) -> ToolResult {
        ToolResult {
            provider_call_id: call_id.to_string(),
            invocation_id: InvocationId(1),
            status: ToolStatus::Succeeded,
            error: None::<ToolResultError>,
            bounded_text: (1..=100)
                .map(|n| format!("capped line {n:03} {}", "x".repeat(70)))
                .collect::<Vec<_>>()
                .join("\n"),
            artifact: Some(ArtifactReference {
                path: artifact_path,
                status: ArtifactStatus::PartialCap,
                persisted_bytes: 9000,
                persisted_lines: 100,
                available_start_line: 1,
                available_end_line: 100,
                last_line_partial: false,
                omitted_start_line: None,
                omitted_end_line: None,
                omitted_bytes: 0,
                omitted_lines: 0,
                total_bytes: 9000,
                total_lines: 100,
            }),
        }
    }

    #[test]
    fn replacement_no_smaller_than_original_declines_without_saving() {
        let tmp = TestDir::new("trim-no-smaller");
        let logger = AiLogger::create(&tmp.path().join("logs")).unwrap();
        let mut session = Session::new();
        let mut cfg = AiConfig::default();
        cfg.intelligent_tool_result_trim_threshold_bytes = 16;
        session.set_config(cfg.clone());
        session.attach_logger(logger.clone()).unwrap();
        session.turn_config = Some(cfg);
        session.active_turn = Some(1);
        session.turn_seq = 1;
        session.history.push(Message::tool_results(vec![ToolResult {
            provider_call_id: "call_small".to_string(),
            invocation_id: InvocationId(1),
            status: ToolStatus::Succeeded,
            error: None::<ToolResultError>,
            bounded_text: "tiny output".to_string(),
            artifact: None,
        }]));
        session.tool_trims.mark_pending("call_small");
        session
            .tool_trims
            .begin_dispatch(vec!["call_small".to_string()], Vec::new());
        let mut outcomes = Vec::new();
        session.resolve_tool_result_trims(
            &format!(
                "<tool_result_sum call=\"call_small\">{}</tool_result_sum>",
                "very long summary ".repeat(40)
            ),
            None,
            &mut outcomes,
        );
        assert!(outcomes.is_empty(), "{outcomes:?}");
        assert_eq!(
            session.tool_trims.state("call_small"),
            Some(&tool_trims::State::Declined)
        );
        assert!(!logger.session_dir().join("trimmed-results").exists());
    }

    #[test]
    fn known_non_pending_alias_or_id_never_summarizes_sole_pending_result() {
        for (tag, block_call) in [("alias", "trim_1"), ("real", "call_other")] {
            let tmp = TestDir::new(&format!("trim-known-other-{tag}"));
            let logger = AiLogger::create(&tmp.path().join("logs")).unwrap();
            let mut session = Session::new();
            let mut cfg = AiConfig::default();
            cfg.intelligent_tool_result_trim_threshold_bytes = 16;
            session.set_config(cfg.clone());
            session.attach_logger(logger.clone()).unwrap();
            session.turn_config = Some(cfg);
            session.active_turn = Some(1);
            session.turn_seq = 1;
            let long_text = (1..=100)
                .map(|n| format!("line {n:03} {}", "x".repeat(70)))
                .collect::<Vec<_>>()
                .join("\n");
            let result = |call_id: &str| ToolResult {
                provider_call_id: call_id.to_string(),
                invocation_id: InvocationId(1),
                status: ToolStatus::Succeeded,
                error: None::<ToolResultError>,
                bounded_text: long_text.clone(),
                artifact: None,
            };
            session.history.push(Message::tool_results(vec![
                result("call_other"),
                result("call_real"),
            ]));
            session.tool_trims.mark_pending("call_real");
            session.tool_trims.begin_dispatch(
                vec!["call_real".to_string()],
                vec![("trim_1".to_string(), "call_other".to_string())],
            );
            let mut outcomes = Vec::new();
            session.resolve_tool_result_trims(
                &format!("<tool_result_sum call=\"{block_call}\">Wrong summary.</tool_result_sum>"),
                None,
                &mut outcomes,
            );
            assert!(outcomes.is_empty(), "{tag}: {outcomes:?}");
            assert_eq!(
                session.tool_trims.state("call_real"),
                Some(&tool_trims::State::Declined),
                "{tag}"
            );
            assert!(
                !logger.session_dir().join("trimmed-results").exists(),
                "{tag}: summary must not replace the pending result"
            );
        }
    }

    #[test]
    fn artifact_backed_result_saves_artifact_bytes_not_bounded_text() {
        let tmp = TestDir::new("trim-artifact");
        let artifact_path = tmp.path().join("spool-artifact.txt");
        let artifact_bytes = b"FULL ARTIFACT BYTES\nline two\nline three\n";
        std::fs::write(&artifact_path, artifact_bytes).unwrap();
        let logger = AiLogger::create(&tmp.path().join("logs")).unwrap();
        let mut session = Session::new();
        let mut cfg = AiConfig::default();
        cfg.intelligent_tool_result_trim_threshold_bytes = 64;
        session.set_config(cfg.clone());
        session.attach_logger(logger.clone()).unwrap();
        session.turn_config = Some(cfg);
        session.active_turn = Some(1);
        session.turn_seq = 1;
        session
            .history
            .push(Message::tool_results(vec![artifact_result("call_art", artifact_path)]));
        session.tool_trims.mark_pending("call_art");
        session
            .tool_trims
            .begin_dispatch(vec!["call_art".to_string()], Vec::new());
        let mut outcomes = Vec::new();
        session.resolve_tool_result_trims(
            "<tool_result_sum call=\"call_art\">Artifact summary.</tool_result_sum>",
            None,
            &mut outcomes,
        );
        let trims: Vec<_> = outcomes
            .iter()
            .filter_map(|outcome| match outcome {
                Outcome::ToolResultTrim {
                    call_id,
                    path,
                    summary,
                } => Some((call_id.clone(), path.clone(), summary.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(trims.len(), 1, "{outcomes:?}");
        assert_eq!(trims[0].0, "call_art");
        assert_eq!(trims[0].2, "Artifact summary.");
        assert_eq!(std::fs::read(&trims[0].1).unwrap(), artifact_bytes);
        assert!(matches!(
            session.tool_trims.state("call_art"),
            Some(tool_trims::State::Trimmed { .. })
        ));
    }
}

#[cfg(all(test, feature = "test-support"))]
mod recording_tests;
#[cfg(test)]
mod active_tests;
#[cfg(test)]
mod detection_tests;
