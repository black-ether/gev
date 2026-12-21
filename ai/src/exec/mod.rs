//! The shared, replaceable shell-execution contract (SE1).
//!
//! This module owns the pinned contract types, the
//! [`ShellExecutor`] / [`ExecutionSink`] traits, the strict
//! SHELL request grammar and the worker-custody helper,
//! and the J-1 child-environment policy. SE1's only complete
//! `ShellExecutor` implementation is the test-gated mock (`mock`);
//! the SE2a.1 Unix process-supervision foundation lives in `unix`
//! (Unix targets only), and the native Windows ownership foundation
//! lives in `windows` (Windows targets only). Neither platform
//! foundation is wired to Session or the bounded collector yet.
//! Hosts attach an executor through `Session::attach_executor`.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::ailog::{
    AiLogger, ExecutionAttemptRecord, ExecutionEndRecord, ExecutionStartRecord,
};

pub mod collector;
pub(crate) mod custody;
#[cfg(any(test, feature = "test-support"))]
pub mod mock;
#[cfg(unix)]
pub mod unix;
#[cfg(unix)]
pub mod unix_shell;
#[cfg(windows)]
pub(crate) mod windows;

/// Identity: Session-minted per-session sequence (the
/// `log_ret_seq` precedent), bound at minting to the completed
/// provider response that produced the request (A10). Never an
/// OS PID, never derived from command text.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct ExecutionId(pub u64);

/// Globally unique per-dispatch identity (SE2a.3-C1). Session mints
/// one for every dispatch before the execution worker starts; it
/// namespaces the Session-local [`ExecutionId`] across Sessions that
/// share one executor. Used for dispatch-scoped progress mailboxes
/// and for recovering executor custody when a worker unwinds before
/// delivering its terminal result. Opaque; never a PID.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct DispatchId(pub u64);

impl DispatchId {
    /// Mint a process-wide unique dispatch identity.
    pub fn mint() -> DispatchId {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_DISPATCH_ID: AtomicU64 = AtomicU64::new(1);
        DispatchId(NEXT_DISPATCH_ID.fetch_add(1, Ordering::SeqCst))
    }
}

impl Default for DispatchId {
    fn default() -> DispatchId {
        DispatchId::mint()
    }
}

/// The execution-only shell dialect. Deliberately not
/// `cli::ShellDialect` (which is generation-only and private to
/// the CLI binary).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum ExecDialect {
    Bash,
    Sh,
    PowerShell7,
}

impl ExecDialect {
    pub fn as_str(self) -> &'static str {
        match self {
            ExecDialect::Bash => "bash",
            ExecDialect::Sh => "sh",
            ExecDialect::PowerShell7 => "powershell7",
        }
    }
}

/// The pinned shell resolution: dialect + absolute executable
/// only; transport and invocation profile are executor internals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedShell {
    pub dialect: ExecDialect,
    pub executable: PathBuf,
}

/// Model-facing output bounds: 2,000 lines or 50 KiB, whichever
/// first; 25% head / 75% tail (B5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputLimits {
    pub max_lines: usize,
    pub max_bytes: usize,
}

impl Default for OutputLimits {
    fn default() -> Self {
        OutputLimits {
            max_lines: 2_000,
            max_bytes: 50 * 1024,
        }
    }
}

impl OutputLimits {
    /// Head share of the retention budget: 25%.
    pub fn head_bytes(&self) -> usize {
        self.max_bytes / 4
    }

    /// Tail share of the retention budget: 75%.
    pub fn tail_bytes(&self) -> usize {
        self.max_bytes - self.head_bytes()
    }

    /// Head line share: 25%.
    pub fn head_lines(&self) -> usize {
        self.max_lines / 4
    }

    /// Tail line share: 75%.
    pub fn tail_lines(&self) -> usize {
        self.max_lines - self.head_lines()
    }
}

/// Whether the bounded collector saw the whole output or had to
/// retain a head+tail window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureStatus {
    Complete,
    Truncated,
}

impl CaptureStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CaptureStatus::Complete => "complete",
            CaptureStatus::Truncated => "truncated",
        }
    }
}

/// The bounded excerpt of a command's merged output.
///
/// Two accountings are kept separate:
/// - raw capture: `raw_bytes_observed` counts the bytes taken from the
///   merged stream before any decoding or sanitisation;
/// - sanitised UTF-8 observation: `sanitised_bytes_produced` counts the
///   UTF-8 bytes of the sanitised, redacted stream, and
///   `retained_bytes = text.len()` + `omitted_bytes` always equals it.
///
/// Line counts are in the sanitised observation unit as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputExcerpt {
    /// Retained, decoded and control-sanitised text (head+tail
    /// when truncated).
    pub text: String,
    /// Raw byte count observed from the merged stream (capture unit).
    pub raw_bytes_observed: usize,
    /// Sanitised UTF-8 bytes produced (post-sanitisation and
    /// post-redaction); equals `retained_bytes + omitted_bytes`.
    pub sanitised_bytes_produced: usize,
    /// UTF-8 byte count of `text`.
    pub retained_bytes: usize,
    /// Sanitised bytes not retained in the excerpt.
    pub omitted_bytes: usize,
    /// Line count of the sanitised stream.
    pub sanitised_lines_produced: usize,
    /// Line count of `text`.
    pub retained_lines: usize,
    /// Sanitised lines not retained in the excerpt.
    pub omitted_lines: usize,
    /// Whether a retention bound forced head+tail truncation.
    pub capture: CaptureStatus,
    /// True only when the excerpt was produced with boundary-safe
    /// redaction of the registration set carried by the request.
    /// The Session fails closed on a truncated excerpt whose
    /// producer cannot make that claim while secrets are registered.
    pub boundary_safe_redaction: bool,
}

impl OutputExcerpt {
    pub fn empty() -> OutputExcerpt {
        OutputExcerpt {
            text: String::new(),
            raw_bytes_observed: 0,
            sanitised_bytes_produced: 0,
            retained_bytes: 0,
            omitted_bytes: 0,
            sanitised_lines_produced: 0,
            retained_lines: 0,
            omitted_lines: 0,
            capture: CaptureStatus::Complete,
            boundary_safe_redaction: false,
        }
    }

    pub fn truncated(&self) -> bool {
        self.capture == CaptureStatus::Truncated
    }
}

/// The registered-secret set carried with a prepared request so an
/// executor's bounded collector can redact across chunk and
/// truncation boundaries without the Session importing executor
/// internals. Its `Debug` never prints secret values.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RedactionConfig {
    secrets: Vec<String>,
    /// Revision of the secret set when `secrets` was snapshotted.
    revision: u64,
}

impl RedactionConfig {
    pub fn new(secrets: Vec<String>) -> RedactionConfig {
        RedactionConfig {
            secrets,
            revision: 0,
        }
    }

    /// A config carrying the secret set's revision alongside the
    /// secrets taken in the same snapshot.
    pub fn with_revision(secrets: Vec<String>, revision: u64) -> RedactionConfig {
        RedactionConfig { secrets, revision }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn secrets(&self) -> &[String] {
        &self.secrets
    }

    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty()
    }

    pub fn redact(&self, text: &str) -> (String, usize) {
        crate::ailog::redact_with(&self.secrets, text)
    }
}

impl std::fmt::Debug for RedactionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedactionConfig")
            .field("secret_count", &self.secrets.len())
            .finish()
    }
}

/// The complete child environment (credential exclusions applied
/// last) and effective settings preparation pinned before
/// approval.
#[derive(Clone, PartialEq, Eq)]
pub struct PreparedExecRequest {
    pub execution_id: ExecutionId,
    /// Globally unique identity for this dispatch (SE2a.3-C1).
    pub dispatch_id: DispatchId,
    pub command: String,
    pub shell: ResolvedShell,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub timeout: Duration,
    /// Whether preparation clamped the requested timeout to the
    /// 600 s ceiling; carried for the terminal result.
    pub timeout_clamped: bool,
    pub output_limits: OutputLimits,
    /// Registered secrets the executor must apply through its
    /// collector (see `OutputExcerpt::boundary_safe_redaction`).
    pub redaction: RedactionConfig,
}

impl std::fmt::Debug for PreparedExecRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedExecRequest")
            .field("execution_id", &self.execution_id)
            .field("dispatch_id", &self.dispatch_id)
            .field("command", &self.command)
            .field("shell", &self.shell)
            .field("cwd", &self.cwd)
            .field("env", &format_args!("<{} entries redacted>", self.env.len()))
            .field("timeout", &self.timeout)
            .field("timeout_clamped", &self.timeout_clamped)
            .field("output_limits", &self.output_limits)
            .field("redaction", &self.redaction)
            .finish()
    }
}

/// The display-safe projection of a prepared request shown in
/// approval outcomes. It carries the fields approval display
/// needs (command, resolved shell, cwd, effective timeout,
/// governing policy) and never the complete environment map.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApprovalRequest {
    pub execution_id: ExecutionId,
    pub command: String,
    pub dialect: ExecDialect,
    pub shell_executable: PathBuf,
    pub cwd: PathBuf,
    pub timeout_s: u64,
    pub timeout_clamped: bool,
    /// The governing policy sentence for display.
    pub policy: String,
}

/// The approval policy sentence surfaced with every approval
/// outcome (the policy itself is host-level; the executor decides
/// nothing about authorisation).
pub const APPROVAL_POLICY: &str =
    "host approval required: one execution ID, one prepared request; execution starts only after explicit approve";

impl ApprovalRequest {
    pub fn from_prepared(req: &PreparedExecRequest) -> ApprovalRequest {
        ApprovalRequest {
            execution_id: req.execution_id,
            command: req.command.clone(),
            dialect: req.shell.dialect,
            shell_executable: req.shell.executable.clone(),
            cwd: req.cwd.clone(),
            timeout_s: req.timeout.as_secs(),
            timeout_clamped: req.timeout_clamped,
            policy: APPROVAL_POLICY.to_string(),
        }
    }
}

/// Execution-local cancellation: minted per execution, never
/// Session's per-provider-request cancel flag.
#[derive(Debug, Clone, Default)]
pub struct ExecControl {
    cancelled: Arc<AtomicBool>,
}

impl ExecControl {
    pub fn new() -> ExecControl {
        ExecControl {
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// A sanitised, coalescible progress snapshot (A3): progress only,
/// never start/end/authorisation state.
///
/// Representation (pinned for executors, SE1-C2):
/// - `text` is a **complete, bounded, independently sanitised
///   display snapshot** of the execution output observed up to the
///   moment the snapshot is produced — never an incremental chunk
///   and never a delta. Successive snapshots may overlap, replace
///   one another or be dropped; a host renders each one on its own
///   and never concatenates snapshots.
/// - The snapshot must be generated from output that has already
///   passed through the executor's sanitisation, boundary-safe
///   redaction and bounded-retention stages (the same collector
///   pipeline that produces `OutputExcerpt`), so a secret split
///   across input chunks or a truncation seam cannot reach a
///   snapshot.
/// - `observed_bytes` is the raw byte count observed from the
///   merged stream so far (capture unit, same as
///   `OutputExcerpt::raw_bytes_observed`).
/// - `observed_lines` is the counted number of sanitised UTF-8
///   lines produced so far (sanitised observation unit, same as
///   `OutputExcerpt::sanitised_lines_produced`).
/// - `truncated` is true only when `text` is a bounded head+tail
///   excerpt with an omitted middle (the bounded-retention stage);
///   false means `text` is the complete sanitised output observed
///   so far.
/// - `boundary_safe_redaction` carries the same attestation as
///   `OutputExcerpt::boundary_safe_redaction`: true only when the
///   snapshot text was produced after boundary-safe redaction of
///   the request's registered-secret set. The Session forwards only
///   attested snapshots (whole-snapshot redacted again against the
///   live secret set); an unattested or otherwise unsafe snapshot is
///   omitted rather than exposing potentially sensitive fragments.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutputSnapshot {
    /// Complete display snapshot text (not an incremental chunk).
    pub text: String,
    /// Raw bytes observed from the merged stream so far.
    pub observed_bytes: usize,
    /// Sanitised UTF-8 lines produced so far.
    pub observed_lines: usize,
    /// True when `text` is a bounded head+tail excerpt with an
    /// omitted middle.
    pub truncated: bool,
    /// True only when `text` was generated through boundary-safe
    /// redaction of the request's registered-secret set.
    #[serde(default)]
    pub boundary_safe_redaction: bool,
}

/// Progress-only sink. Methods never block, return no disposition,
/// and snapshots are coalesced/droppable by construction. Each
/// snapshot is a complete display snapshot (see [`OutputSnapshot`]);
/// hosts must not concatenate successive snapshots.
pub trait ExecutionSink: Send + Sync {
    fn progress(&self, snapshot: &OutputSnapshot);
}

/// The default sink: drops every snapshot (SE1 has no UI wiring).
pub struct NullSink;

impl ExecutionSink for NullSink {
    fn progress(&self, _snapshot: &OutputSnapshot) {}
}

/// Terminal outcome taxonomy (A3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecOutcome {
    Exited(i32),
    Signalled(i32),
    TimedOut,
    Cancelled,
    /// Provably never ran — the only outcome safely retryable.
    SpawnFailed(String),
    /// May have run — never retried automatically.
    Uncertain(String),
}

impl ExecOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            ExecOutcome::Exited(_) => "exited",
            ExecOutcome::Signalled(_) => "signalled",
            ExecOutcome::TimedOut => "timed_out",
            ExecOutcome::Cancelled => "cancelled",
            ExecOutcome::SpawnFailed(_) => "spawn_failed",
            ExecOutcome::Uncertain(_) => "uncertain",
        }
    }

    pub fn exit_code(&self) -> Option<i32> {
        match self {
            ExecOutcome::Exited(code) => Some(*code),
            _ => None,
        }
    }

    pub fn signal(&self) -> Option<i32> {
        match self {
            ExecOutcome::Signalled(sig) => Some(*sig),
            _ => None,
        }
    }

    pub fn detail(&self) -> Option<&str> {
        match self {
            ExecOutcome::SpawnFailed(reason) | ExecOutcome::Uncertain(reason) => {
                Some(reason.as_str())
            }
            _ => None,
        }
    }
}

/// Structured detail of a failed cleanup (SE2a.3, obligation 6).
/// Names the phase, whether the leader exit was actually observed,
/// the counted live owned-group members when known, the attempt
/// count, and the content-free/PID-free failure reason. Never
/// carries an OS PID as a portable identity.
///
/// Attempt-count semantics: `attempts` is the number of cleanup
/// attempts represented by this particular failure report — `1` when
/// it comes from one invocation of the unified cleanup sequence
/// (inline/emergency/direct executor path), `0` when it is synthesized
/// without running a cleanup attempt (for example a Session-side
/// worker or executor panic). The cumulative per-dispatch count across
/// inline, reclaimer and abandonment attempts is `CustodyReport.attempts`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CleanupFailure {
    pub reason: String,
    pub phase: CustodyPhase,
    pub leader_exit_known: bool,
    pub live_members: Option<usize>,
    pub attempts: u32,
    pub resources_not_reclaimed: bool,
}

impl CleanupFailure {
    /// A basic failure detail for one cleanup attempt that failed,
    /// with conservative unknowns (`attempts: 1`).
    pub fn new(reason: impl Into<String>) -> CleanupFailure {
        CleanupFailure {
            reason: reason.into(),
            phase: CustodyPhase::Failed,
            leader_exit_known: false,
            live_members: None,
            attempts: 1,
            resources_not_reclaimed: true,
        }
    }

    /// A synthesized failure where no cleanup attempt was run by this
    /// reporter (for example a worker/executor panic before custody
    /// evidence could be recovered). `attempts` is therefore `0`.
    pub fn unattempted(reason: impl Into<String>) -> CleanupFailure {
        CleanupFailure {
            attempts: 0,
            ..CleanupFailure::new(reason)
        }
    }
}

/// Cleanup status is independent of the outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupStatus {
    Complete,
    SurvivorsPossible,
    Failed(CleanupFailure),
}

impl CleanupStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            CleanupStatus::Complete => "complete",
            CleanupStatus::SurvivorsPossible => "survivors_possible",
            CleanupStatus::Failed(_) => "failed",
        }
    }

    pub fn detail(&self) -> Option<&str> {
        match self {
            CleanupStatus::Failed(failure) => Some(failure.reason.as_str()),
            _ => None,
        }
    }

    pub fn failure(&self) -> Option<&CleanupFailure> {
        match self {
            CleanupStatus::Failed(failure) => Some(failure),
            _ => None,
        }
    }
}

/// A terminal result, exactly once per `execute` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecResult {
    pub execution_id: ExecutionId,
    pub outcome: ExecOutcome,
    pub duration: Duration,
    pub timeout_clamped: bool,
    pub output: OutputExcerpt,
    pub redactions: usize,
    pub cleanup: CleanupStatus,
    /// Custody token for unresolved process custody at the
    /// moment this result is delivered (SE2a.3): `Some` only
    /// when the executor's registry still holds the dispatch's
    /// lease. The token is an executor-issued, globally unique
    /// identity (unique across Sessions sharing the executor) —
    /// never a PID and never a process handle. `None` means the
    /// executor holds no unresolved custody for this dispatch:
    /// either cleanup completed, or the executor never created
    /// custody (e.g. the mock, or a proven pre-spawn failure).
    /// Once delivered, this result never changes; later custody
    /// transitions are observed through
    /// [`ShellExecutor::custody_status`].
    pub custody_id: Option<CustodyId>,
    /// Stream-capture accounting for the merged output pipe
    /// (SE2a.3, obligation 7), when the executor can provide
    /// it. Distinct from the excerpt's retention accounting:
    /// `output.capture` says whether retention truncated the
    /// excerpt; this report says whether the *stream* was
    /// captured to EOF. `None` for executors with no pipe
    /// (the mock) and for pre-spawn failures.
    pub stream: Option<StreamCaptureReport>,
}

impl ExecResult {
    /// A minimal result with empty output and complete cleanup.
    pub fn new(execution_id: ExecutionId, outcome: ExecOutcome) -> ExecResult {
        ExecResult {
            execution_id,
            outcome,
            duration: Duration::ZERO,
            timeout_clamped: false,
            output: OutputExcerpt::empty(),
            redactions: 0,
            cleanup: CleanupStatus::Complete,
            custody_id: None,
            stream: None,
        }
    }
}

/// What stopped stream capture during the final drain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum StreamStop {
    Eof,
    Cap,
    Deadline,
    ReadError,
}

impl StreamStop {
    pub fn as_str(&self) -> &'static str {
        match self {
            StreamStop::Eof => "eof",
            StreamStop::Cap => "cap",
            StreamStop::Deadline => "deadline",
            StreamStop::ReadError => "read_error",
        }
    }
}

/// Final-drain stream accounting (SE2a.3, obligation 7).
/// Byte counts are exact for what the drain observed; when
/// `unobserved_remaining_possible` is true they are lower
/// bounds on the stream, never totals. `complete` is true
/// only when the pipe reached EOF with no capture stop or
/// read error — a retained excerpt can be retention-complete
/// while the stream capture is incomplete, and vice versa;
/// the two facts are reported separately on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StreamCaptureReport {
    /// Bytes handed to the collector during the final drain.
    pub drain_handed_bytes: usize,
    /// Bytes read during the final drain but discarded after
    /// the drain cap (observed discarded tail only).
    pub drain_discarded_observed_bytes: usize,
    pub eof_reached: bool,
    pub stop: StreamStop,
    pub unobserved_remaining_possible: bool,
    pub complete: bool,
}

/// Executor-issued custody identity (SE2a.3). Opaque and
/// portable: it names a registry entry, not an OS process. A
/// future Windows executor issues the same token shape over its
/// own containment mechanism. Registry-issued IDs start at 1;
/// `CustodyId(0)` is reserved for a Session-recorded unconfirmed
/// custody entry for which no executor registry entry could be
/// recovered (never issued by a registry).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct CustodyId(pub u64);

/// The phase of one registry custody entry. Terminal phases are
/// `Reclaimed`, `Failed`, `OwnershipLost` and `Abandoned`;
/// only `Reclaimed` confirms the resources are gone, and only
/// `Reclaimed` or a recorded `Abandoned` transition releases a
/// Session barrier (SE2a.3 spec §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CustodyPhase {
    /// The execution is still running under supervision.
    Running,
    /// The command has returned; the unified cleanup sequence
    /// is in progress (supervisor or reclaimer attempt).
    Cleaning,
    /// Cleanup has not confirmed settlement; the lease is
    /// retained and reclamation attempts continue.
    Unresolved,
    /// Leader reaped after group settlement was confirmed.
    /// Terminal.
    Reclaimed,
    /// A cleanup attempt ended in terminal failure (including a
    /// supervisor/reclaimer panic whose recovery could not
    /// safely resume). Resources are **not** reclaimed.
    /// Terminal.
    Failed,
    /// The leader stopped being observable as our unreaped
    /// child (foreign reaper or equivalent). That identity is
    /// never signalled again and custody can never be retried
    /// or represented as reclaimed. Terminal.
    OwnershipLost,
    /// A host explicitly abandoned the entry through
    /// [`ShellExecutor::abandon_custody`]: a terminal recorded
    /// transition stating the remaining resources are **not**
    /// reclaimed. Terminal.
    Abandoned,
}

impl CustodyPhase {
    pub fn as_str(&self) -> &'static str {
        match self {
            CustodyPhase::Running => "running",
            CustodyPhase::Cleaning => "cleaning",
            CustodyPhase::Unresolved => "unresolved",
            CustodyPhase::Reclaimed => "reclaimed",
            CustodyPhase::Failed => "failed",
            CustodyPhase::OwnershipLost => "ownership_lost",
            CustodyPhase::Abandoned => "abandoned",
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            CustodyPhase::Reclaimed
                | CustodyPhase::Failed
                | CustodyPhase::OwnershipLost
                | CustodyPhase::Abandoned
        )
    }

    /// Whether this phase releases a Session custody barrier:
    /// confirmed reclamation, or the recorded abandonment
    /// transition. Every other phase — including terminal
    /// failure and ownership loss — keeps the barrier held.
    pub fn releases_barrier(&self) -> bool {
        matches!(self, CustodyPhase::Reclaimed | CustodyPhase::Abandoned)
    }
}

/// Structured custody report for one dispatch (SE2a.3,
/// obligation 6): what remains, in what phase, without exposing
/// a PID as the portable key. `live_members` is `None` when
/// enumeration could not establish a count — never a guessed
/// number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustodyReport {
    pub custody_id: CustodyId,
    pub execution_id: ExecutionId,
    /// Globally unique dispatch identity this entry was reserved for.
    pub dispatch_id: DispatchId,
    pub phase: CustodyPhase,
    /// Whether the leader's exit has been observed.
    pub leader_exit_known: bool,
    /// Live owned-group members at last enumeration, if known.
    pub live_members: Option<usize>,
    /// Cleanup attempts made against this entry so far: one for the
    /// inline supervisor attempt when cleanup began, plus one for each
    /// reclaimer attempt (including the single final attempt made by
    /// abandonment while a lease is still held). Direct terminal
    /// transitions that perform no cleanup (ownership loss before an
    /// attempt, transfer failure, quarantined abandonment) do not
    /// increment it.
    pub attempts: u32,
    /// Age of the entry (time since dispatch reservation).
    pub age: Duration,
    /// Last failure detail, content-free of command/env data.
    pub last_error: Option<String>,
    /// True only for the `Abandoned` phase: the recorded
    /// statement that remaining resources are not reclaimed.
    pub resources_not_reclaimed: bool,
}

pub(crate) const UNCONFIRMED_CUSTODY_ID: CustodyId = CustodyId(0);

/// Build the Session/transfer-side report for unconfirmed custody with
/// no recovered registry entry. The absence of a registry entry is
/// explicitly not treated as proof that no process exists; the report
/// identifies the affected dispatch and records that reclamation was
/// not confirmed. Producer completion does not make this a reclaimed
/// report; only explicit Session abandonment records `Abandoned` with
/// `resources_not_reclaimed: true`.
pub(crate) fn unconfirmed_custody_report(
    execution_id: ExecutionId,
    dispatch_id: DispatchId,
    started: Instant,
    phase: CustodyPhase,
    last_error: String,
) -> CustodyReport {
    CustodyReport {
        custody_id: UNCONFIRMED_CUSTODY_ID,
        execution_id,
        dispatch_id,
        phase,
        leader_exit_known: false,
        live_members: None,
        attempts: 0,
        age: started.elapsed(),
        last_error: Some(last_error),
        resources_not_reclaimed: phase == CustodyPhase::Abandoned,
    }
}

/// Outcome of a bounded executor shutdown (SE2a.3 spec §3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShutdownOutcome {
    /// Admission closed and no unresolved custody remains.
    Drained,
    /// The deadline was reached (or shutdown could not confirm
    /// drainage) with these entries still outstanding. Never
    /// reported alongside unresolved custody as `Drained`.
    Outstanding(Vec<CustodyReport>),
}

/// The replaceable execution boundary. `execute` blocks on a
/// dedicated execution worker, never on `Session::poll`.
///
/// Mandatory executor obligations (A9.1, SE2 deliverable — the
/// contract exists now so SE2 implements against it):
/// - **Cancellation:** observe `ExecControl::is_cancelled()` and
///   stop the execution, returning `ExecOutcome::Cancelled` (the
///   control is advisory to Session; an executor that ignores it
///   leaks its worker, so observing it is mandatory).
/// - **Timeout:** enforce `PreparedExecRequest::timeout` as a
///   monotonic wall-clock deadline and return
///   `ExecOutcome::TimedOut`; cleanup grace and drain follow it.
/// - **Reclamation:** return only after every process/group/job it
///   owns is terminated or confirmed exited, every reader it owns
///   is stopped and joined, and all handles it opened are closed —
///   or with cleanup status != `Complete` naming the specific
///   unreclaimed resource. Returning with a still-blocked detached
///   reader is a contract violation, not a cleanup status.
/// - **Redaction:** configure the bounded collector with
///   `req.redaction` so registered secrets are removed across chunk
///   and truncation boundaries; set
///   `OutputExcerpt::boundary_safe_redaction = true` only when that
///   was done. If the executor cannot establish safe excerpt
///   handling it must leave the flag false and the Session fails
///   closed for a truncated excerpt.
/// - **Progress snapshots:** emit [`OutputSnapshot`]s as complete,
///   bounded, independently sanitised display snapshots generated
///   from output that has already passed through the collector's
///   sanitisation, boundary-safe redaction and bounded-retention
///   stages; set `OutputSnapshot::boundary_safe_redaction = true`
///   only when that was done. The Session omits snapshots whose
///   safety cannot be established, and redacts every forwarded
///   snapshot again against the live registered-secret set.
/// - **Output bounds:** respect `req.output_limits`; the Session
///   re-enforces them at the replacement boundary.
/// - **Identity:** Session owns the execution ID and timeout-clamp
///   flag and normalizes returned values.
pub trait ShellExecutor: Send + Sync {
    fn execute(
        &self,
        req: PreparedExecRequest,
        control: ExecControl,
        sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult;

    /// Custody status for one dispatch (SE2a.3). Returns `None`
    /// when the executor holds no entry under this token (an
    /// unknown or already-evicted token). `None` is **not** a
    /// synonym for reclaimed: a caller holding a token from a
    /// delivered result must treat a missing entry as
    /// unresolved unless the executor's contract for that token
    /// says the entry was evicted after a terminal report was
    /// published (the Unix registry publishes the terminal
    /// report before releasing the slot, and retains terminal
    /// reports for query until eviction at shutdown or capacity
    /// pressure from newer terminal entries only — never before
    /// a barrier holder could observe them; see the registry
    /// documentation). There is deliberately **no default
    /// implementation**: an executor that cannot report custody
    /// must say so in its own implementation rather than inherit
    /// a conversion of unknown custody into `Reclaimed`.
    fn custody_status(&self, id: CustodyId) -> Option<CustodyReport>;

    /// Custody lookup by per-dispatch identity (SE2a.3-C1). Used to
    /// recover custody when a worker unwinds before delivering its
    /// `ExecResult`. The default returns `None`; a process-owning
    /// executor must implement it (or expose the dispatch in
    /// `outstanding_custody`). No default converts missing custody
    /// into `Reclaimed`: `None` means unknown, never reclaimed.
    fn custody_status_for_dispatch(&self, _dispatch: DispatchId) -> Option<CustodyReport> {
        None
    }

    /// All currently outstanding (non-terminal or
    /// terminal-but-unreleased) custody reports. No default:
    /// see `custody_status`.
    fn outstanding_custody(&self) -> Vec<CustodyReport>;

    /// Bounded shutdown (SE2a.3 spec §3): close admission
    /// first (later `execute` calls refuse before any spawn),
    /// request cancellation of active work, drive or await the
    /// existing cleanup sequence until `deadline`, and return
    /// `Drained` only when no unresolved custody remains. Must
    /// not exceed the deadline in a blocking join. Hosts must
    /// call this before process exit: abrupt host exit cannot
    /// guarantee descendant cleanup. No default: see
    /// `custody_status`.
    fn shutdown(&self, deadline: Duration) -> ShutdownOutcome;

    /// Recorded abandonment of one unresolved entry (SE2a.3
    /// spec §1.5/§3): makes one final ownership-checked,
    /// budgeted cleanup attempt, then records the terminal
    /// `Abandoned` transition with the latest failure, stating
    /// that remaining resources are **not** reclaimed. Returns
    /// the entry's report after the transition, or `None` for
    /// an unknown token. Ownership loss is terminal: abandoning
    /// an `OwnershipLost` entry records `Abandoned` without any
    /// further attempt against that identity. No host calls
    /// this in SE2a.3; it exists for the SE3/SE4 host contract
    /// and is exercised only in tests. No default: see
    /// `custody_status`.
    fn abandon_custody(&self, id: CustodyId) -> Option<CustodyReport>;

    /// Take the latest coalesced progress snapshot for a live
    /// dispatch (SE2a.3-C1). Keyed by the globally unique
    /// [`DispatchId`], never by the Session-local `ExecutionId`, so
    /// Sessions sharing an executor cannot collide or read each
    /// other's progress. The Unix executor's supervisor callback
    /// only publishes to its bounded per-dispatch mailbox; the
    /// Session forwards what this returns through its redaction
    /// boundary on `poll()`. The default is safe here because a
    /// missing snapshot is a droppable progress hint, never a
    /// safety fact.
    fn take_progress(&self, _dispatch: DispatchId) -> Option<OutputSnapshot> {
        None
    }

    /// Mark a published terminal custody report as holder-observed so
    /// the registry may safely reclaim its slot (SE2a.3-C1/C2). This
    /// is the only transition that sets holder observation: producer
    /// completion (inline reclamation or abandonment) does not.
    /// Acknowledgment applies only to barrier-releasing phases
    /// (`Reclaimed` or recorded `Abandoned`); an early acknowledgment
    /// while custody is still running/unresolved/failed is ignored and
    /// cannot make the future terminal report evictable. Default is a
    /// no-op (retention is never weakened by its absence), but
    /// acknowledgment is part of the host contract: a direct-executor
    /// host that never acknowledges a terminal report will eventually
    /// hit pre-fork admission refusal when unacknowledged reports fill
    /// `2 * capacity` (the bounded-retention backpressure). `Session`
    /// acknowledges automatically when it consumes a terminal report or
    /// observes a transferred watch release; direct-executor hosts must
    /// query by dispatch identity if they need the token and acknowledge
    /// it themselves. Documented as an SE3 host requirement.
    fn acknowledge_custody(&self, _id: CustodyId) {}
}

/// Host-supplied execution scope: session base cwd, pinned shell
/// resolution and the host's environment source. Session never
/// resolves a shell executable and never reads the process
/// environment itself.
#[derive(Clone, PartialEq, Eq)]
pub struct ExecScope {
    pub base_cwd: PathBuf,
    pub shell: ResolvedShell,
    pub env: Vec<(OsString, OsString)>,
    /// Names of host-managed credential variables removed as the
    /// final preparation step (Windows matching is
    /// case-insensitive). Exclusions are enumerated names only —
    /// never wildcard patterns (policy ruling 1). Populating this
    /// list in production hosts remains a requirement before any
    /// production execution enablement (SE2/SE3).
    pub credential_vars: Vec<OsString>,
}

impl std::fmt::Debug for ExecScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExecScope")
            .field("base_cwd", &self.base_cwd)
            .field("shell", &self.shell)
            .field("env", &format_args!("<{} entries redacted>", self.env.len()))
            .field("credential_vars", &self.credential_vars)
            .finish()
    }
}

impl ExecScope {
    pub fn new(base_cwd: PathBuf, shell: ResolvedShell, env: Vec<(OsString, OsString)>) -> ExecScope {
        ExecScope {
            base_cwd,
            shell,
            env,
            credential_vars: Vec::new(),
        }
    }

    pub fn with_credential_var(mut self, name: impl Into<OsString>) -> ExecScope {
        self.credential_vars.push(name.into());
        self
    }
}

// -----------------------------------------------------
// J-1 child-environment policy
// -----------------------------------------------------

/// Shell-init injection variables removed from the child
/// environment (A7).
pub const SHELL_INIT_ENV_VARS: &[&str] = &["BASH_ENV", "ENV"];

/// Shell startup/behaviour controls removed from the prepared
/// child environment (SE2a.3, decision 6): each of these lets an
/// inherited or added entry change how the pinned shell parses or
/// executes the approved command text (startup files, option
/// presets, `cd`/prompt hooks, xtrace redirection) without
/// appearing in the command itself. `GEV_TMP_DIR` is removed by
/// the same decision: the child must not inherit the host's
/// gev scratch-root override (the pending SE2a.3 policy question
/// is resolved as *removal*; the host's own runtime use of
/// `GEV_TMP_DIR` is unaffected — only the prepared child
/// environment is filtered).
pub const SHELL_BEHAVIOUR_ENV_VARS: &[&str] = &[
    "SHELLOPTS",
    "BASHOPTS",
    "CDPATH",
    "PROMPT_COMMAND",
    "PS4",
    "BASH_XTRACEFD",
    "GEV_TMP_DIR",
];

/// Whether `name` is a Bash exported-function entry in the actual
/// environment form, `BASH_FUNC_<name>%%` (the form Bash itself
/// writes into the environment of its children). Such an entry
/// defines a shell function in a child Bash without appearing in
/// the command text, so preparation removes it (SE2a.3,
/// decision 6). The match is on the real pattern — the
/// `BASH_FUNC_` prefix *and* the `%%` suffix; a plain
/// `BASH_FUNC_FOO` variable without the suffix is an ordinary
/// entry and is preserved.
pub fn is_bash_exported_function_name(name: &OsStr) -> bool {
    const PREFIX: &[u8] = b"BASH_FUNC_";
    #[cfg(windows)]
    {
        // Compare the ASCII prefix/suffix on bytes so a multi-byte
        // character straddling the prefix boundary can never panic a
        // string slice on Windows.
        let text = name.to_string_lossy();
        let bytes = text.as_bytes();
        bytes.len() > PREFIX.len() + 2
            && bytes[..PREFIX.len()].eq_ignore_ascii_case(PREFIX)
            && bytes.ends_with(b"%%")
    }
    #[cfg(not(windows))]
    {
        let bytes = std::os::unix::ffi::OsStrExt::as_bytes(name);
        bytes.len() > PREFIX.len() + 2
            && bytes.starts_with(PREFIX)
            && bytes.ends_with(b"%%")
    }
}

/// Whether a child-environment entry name is excluded by the
/// preparation policy (shell-init, shell-behaviour controls,
/// supervisor internals are checked separately by the caller, and
/// exported-function names). All comparisons go through
/// [`env_names_equal`], so Windows applies its case-insensitive
/// rule to every exclusion (SE2a.2-C1 B4-R consistency).
fn env_name_policy_excluded(name: &OsStr) -> bool {
    SHELL_INIT_ENV_VARS
        .iter()
        .chain(SHELL_BEHAVIOUR_ENV_VARS.iter())
        .any(|n| env_names_equal(name, OsStr::new(n)))
        || is_bash_exported_function_name(name)
}

/// Exact gev/supervisor internal variable names removed from the
/// child environment. The full list is pinned at SE2 preparation;
/// SE1 encodes the policy with the research logger's known internal
/// name and SE2b.2 adds the private Git Bash command transport variable.
pub const SUPERVISOR_INTERNAL_ENV_VARS: &[&str] = &["GEV_AI_LOG_DIR", "GEV_INTERNAL_SHELL_COMMAND"];

/// Deterministic additions permitted by J-1.
pub const DETERMINISTIC_ENV_ADDITIONS: &[(&str, &str)] = &[("GIT_PAGER", "cat")];

pub(crate) fn env_names_equal(a: &OsStr, b: &OsStr) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

fn remove_env_name(env: &mut Vec<(OsString, OsString)>, name: &OsStr) {
    env.retain(|(k, _)| !env_names_equal(k, name));
}

fn set_env(env: &mut Vec<(OsString, OsString)>, key: OsString, value: OsString) {
    let mut replaced = false;
    for (k, v) in env.iter_mut() {
        if env_names_equal(k, &key) && !replaced {
            *k = key.clone();
            *v = value.clone();
            replaced = true;
        }
    }
    if replaced {
        // Drop any duplicate names that survived (last write wins).
        let mut seen: Vec<OsString> = Vec::new();
        env.retain(|(k, _)| {
            if seen.iter().any(|s| env_names_equal(s, k)) {
                false
            } else {
                seen.push(k.clone());
                true
            }
        });
    } else {
        env.push((key, value));
    }
}

/// Build the complete child environment under the J-1 policy:
/// start from the host's environment source, remove shell-init
/// injection variables and supervisor internals, apply the
/// deterministic additions, then apply the credential exclusions
/// **last** so no addition can restore an excluded credential.
/// The shell-init / supervisor-internal exclusion applies to the
/// additions too (SE2a.2 correction B4): an addition naming one
/// of those variables is dropped, never applied, so no addition
/// can restore what the policy removed from the source.
pub fn build_child_environment(
    source: &[(OsString, OsString)],
    credential_vars: &[OsString],
    additions: &[(&str, &str)],
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = Vec::new();
    for (k, v) in source {
        if env_name_policy_excluded(k)
            || SUPERVISOR_INTERNAL_ENV_VARS
                .iter()
                .any(|n| env_names_equal(k, OsStr::new(n)))
        {
            continue;
        }
        set_env(&mut env, k.clone(), v.clone());
    }
    for (k, v) in additions {
        // SE2a.2-C1 correction B4-R: this filter must use the
        // same `env_names_equal` comparison as the source filter
        // above and the credential removal below. The original B4
        // fix used exact `contains` on the name lists, which
        // diverges on Windows (where environment names compare
        // case-insensitively): a mixed-case addition naming an
        // excluded variable slipped past and restored it.
        if env_name_policy_excluded(OsStr::new(k))
            || SUPERVISOR_INTERNAL_ENV_VARS
                .iter()
                .any(|n| env_names_equal(OsStr::new(k), OsStr::new(n)))
        {
            continue;
        }
        set_env(
            &mut env,
            OsString::from(k),
            OsString::from(v),
        );
    }
    // Credential exclusions are applied last, after all host
    // additions.
    for name in credential_vars {
        remove_env_name(&mut env, name);
    }
    env
}

// -----------------------------------------------------
// Strict SHELL request grammar (B4)
// -----------------------------------------------------

pub const SHELL_START_MARKER: &str = "<:SHELL_Start:>";
pub const SHELL_END_MARKER: &str = "<:SHELL_End:>";

/// Global source bound on `command` (A4): an absolute ceiling.
pub const MAX_SHELL_COMMAND_BYTES: usize = 128 * 1024;

/// Default model timeout when `timeout_s` is omitted.
pub const DEFAULT_SHELL_TIMEOUT_S: u64 = 120;
/// The 600 s per-command ceiling (A4/B5).
pub const MAX_SHELL_TIMEOUT_S: u64 = 600;

/// A strictly parsed SHELL request (before preparation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedShellRequest {
    pub command: String,
    pub cwd: Option<String>,
    pub timeout_s: Option<u64>,
}

/// Arbitrates SHELL vs NEED: any occurrence of either delimiter
/// makes the reply a SHELL attempt (malformed unless it is exactly
/// one well-formed request).
pub fn contains_shell_markers(text: &str) -> bool {
    text.contains(SHELL_START_MARKER) || text.contains(SHELL_END_MARKER)
}

/// Reject duplicate JSON object keys during parsing, before any
/// `serde_json::Value` map representation can erase them. Recurses
/// through nested arrays/objects.
pub fn reject_duplicate_json_fields(json: &str) -> Result<(), String> {
    use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
    use std::fmt;

    struct DupCheck;

    impl<'de> Deserialize<'de> for DupCheck {
        fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
        where
            D: Deserializer<'de>,
        {
            struct V;

            impl<'de> Visitor<'de> for V {
                type Value = DupCheck;

                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("any JSON value")
                }

                fn visit_bool<E>(self, _v: bool) -> Result<DupCheck, E> {
                    Ok(DupCheck)
                }

                fn visit_i64<E>(self, _v: i64) -> Result<DupCheck, E> {
                    Ok(DupCheck)
                }

                fn visit_u64<E>(self, _v: u64) -> Result<DupCheck, E> {
                    Ok(DupCheck)
                }

                fn visit_f64<E>(self, _v: f64) -> Result<DupCheck, E> {
                    Ok(DupCheck)
                }

                fn visit_str<E>(self, _v: &str) -> Result<DupCheck, E> {
                    Ok(DupCheck)
                }

                fn visit_string<E>(self, _v: String) -> Result<DupCheck, E> {
                    Ok(DupCheck)
                }

                fn visit_unit<E>(self) -> Result<DupCheck, E> {
                    Ok(DupCheck)
                }

                fn visit_none<E>(self) -> Result<DupCheck, E> {
                    Ok(DupCheck)
                }

                fn visit_some<D>(self, deserializer: D) -> Result<DupCheck, D::Error>
                where
                    D: Deserializer<'de>,
                {
                    DupCheck::deserialize(deserializer)
                }

                fn visit_seq<A>(self, mut seq: A) -> Result<DupCheck, A::Error>
                where
                    A: SeqAccess<'de>,
                {
                    while seq.next_element::<DupCheck>()?.is_some() {}
                    Ok(DupCheck)
                }

                fn visit_map<A>(self, mut map: A) -> Result<DupCheck, A::Error>
                where
                    A: MapAccess<'de>,
                {
                    let mut seen: HashSet<String> = HashSet::new();
                    while let Some(key) = map.next_key::<String>()? {
                        if !seen.insert(key.clone()) {
                            return Err(de::Error::custom(format!(
                                "duplicate field '{key}'"
                            )));
                        }
                        map.next_value::<DupCheck>()?;
                    }
                    Ok(DupCheck)
                }
            }

            deserializer.deserialize_any(V).map(|_| DupCheck)
        }
    }

    serde_json::from_str::<DupCheck>(json)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Strict whole-reply parse (B4/A4). The caller has already
/// established that shell is enabled and markers are present.
pub fn parse_shell_request(text: &str) -> Result<ParsedShellRequest, String> {
    let trimmed = text.trim();
    let Some(inner) = trimmed
        .strip_prefix(SHELL_START_MARKER)
        .and_then(|rest| rest.strip_suffix(SHELL_END_MARKER))
    else {
        return Err("the reply must be exactly <:SHELL_Start:> ... <:SHELL_End:> with no other text".to_string());
    };
    if inner.contains(SHELL_START_MARKER) || inner.contains(SHELL_END_MARKER) {
        return Err("multiple SHELL requests or stray delimiters are not allowed".to_string());
    }
    let json = inner.trim();
    if json.is_empty() {
        return Err("the SHELL request body is missing".to_string());
    }
    if let Err(e) = reject_duplicate_json_fields(json) {
        if e.contains("duplicate field") {
            return Err(format!("duplicate JSON field: {e}"));
        }
    }
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid JSON: {e}"))?;
    let Some(object) = value.as_object() else {
        return Err("the SHELL request body must be a JSON object".to_string());
    };
    for key in object.keys() {
        if !matches!(key.as_str(), "command" | "cwd" | "timeout_s") {
            return Err(format!("unknown field '{key}'"));
        }
    }
    let command = match object.get("command") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(_) => return Err("'command' must be a string".to_string()),
        None => return Err("'command' is required".to_string()),
    };
    if command.is_empty() {
        return Err("'command' must not be empty".to_string());
    }
    if command.contains('\0') {
        return Err("'command' must not contain NUL".to_string());
    }
    if command.len() > MAX_SHELL_COMMAND_BYTES {
        return Err(format!(
            "'command' exceeds the {} byte source bound",
            MAX_SHELL_COMMAND_BYTES
        ));
    }
    let cwd = match object.get("cwd") {
        None => None,
        Some(serde_json::Value::String(s)) => {
            if s.is_empty() {
                return Err("'cwd' must not be empty".to_string());
            }
            if s.contains('\0') {
                return Err("'cwd' must not contain NUL".to_string());
            }
            Some(s.clone())
        }
        Some(_) => return Err("'cwd' must be a string".to_string()),
    };
    let timeout_s = match object.get("timeout_s") {
        None => None,
        Some(v) => {
            let n = v
                .as_u64()
                .ok_or_else(|| "'timeout_s' must be a positive integer".to_string())?;
            if n == 0 {
                return Err("'timeout_s' must be greater than 0".to_string());
            }
            Some(n)
        }
    };
    Ok(ParsedShellRequest {
        command,
        cwd,
        timeout_s,
    })
}

// -----------------------------------------------------
// Recording helpers (A8/B6 schema through ailog)
// -----------------------------------------------------

pub fn write_execution_start(
    logger: Option<&AiLogger>,
    turn_id: u64,
    origin: (u64, u64),
    req: &PreparedExecRequest,
) {
    let Some(logger) = logger else { return };
    logger.execution_start(ExecutionStartRecord {
        turn_id,
        execution_id: req.execution_id.0,
        origin_turn: origin.0,
        origin_request: origin.1,
        command: req.command.clone(),
        dialect: req.shell.dialect.as_str().to_string(),
        executable: req.shell.executable.to_string_lossy().into_owned(),
        cwd: req.cwd.to_string_lossy().into_owned(),
        timeout_s: req.timeout.as_secs(),
        timeout_clamped: req.timeout_clamped,
        // Committed execution dispatch, not confirmation that the
        // OS process started.
        process_started: false,
    });
}

pub fn write_execution_attempt(
    logger: Option<&AiLogger>,
    turn_id: u64,
    execution_id: ExecutionId,
    disposition: &str,
    reason: &str,
) {
    let Some(logger) = logger else { return };
    logger.execution_attempt(ExecutionAttemptRecord {
        turn_id,
        execution_id: execution_id.0,
        disposition: disposition.to_string(),
        reason: reason.to_string(),
    });
}

pub fn write_execution_end(logger: Option<&AiLogger>, turn_id: u64, result: &ExecResult) {
    let Some(logger) = logger else { return };
    logger.execution_end(ExecutionEndRecord {
        turn_id,
        execution_id: result.execution_id.0,
        outcome: result.outcome.as_str().to_string(),
        exit_code: result.outcome.exit_code(),
        duration_ms: result.duration.as_millis().min(u64::MAX as u128) as u64,
        raw_bytes_observed: result.output.raw_bytes_observed,
        sanitised_bytes_produced: result.output.sanitised_bytes_produced,
        retained_bytes: result.output.retained_bytes,
        omitted_bytes: result.output.omitted_bytes,
        sanitised_lines_produced: result.output.sanitised_lines_produced,
        retained_lines: result.output.retained_lines,
        omitted_lines: result.output.omitted_lines,
        redactions: result.redactions,
        cleanup: result.cleanup.as_str().to_string(),
        capture_status: result.output.capture.as_str().to_string(),
        artifact_status: "none".to_string(),
    });
}

// -----------------------------------------------------
// Worker custody (A9)
// -----------------------------------------------------

/// The Session's ownership record for a live execution. The
/// logger is optional: custody transfer and cleanup work with or
/// without logging. Session-owned metadata (identity, timeout
/// clamp, output limits) lives here rather than being trusted
/// from an executor's returned result.
pub struct ExecHandle {
    pub(crate) worker: std::thread::JoinHandle<ExecResult>,
    pub(crate) control: ExecControl,
    pub(crate) execution_id: ExecutionId,
    pub(crate) timeout_clamped: bool,
    pub(crate) output_limits: OutputLimits,
    pub(crate) logger: Option<Arc<AiLogger>>,
    pub(crate) turn_id: u64,
    /// Secret-set revision the execution's redaction config was
    /// collected against; truncated output is only trusted while
    /// the live secret set still has this revision.
    pub(crate) redaction_revision: u64,
    /// The pinned executor that ran (or is running) this
    /// dispatch (SE2a.3): lets custody observers query the
    /// executor's registry for the dispatch's custody token
    /// after the result is delivered.
    pub(crate) executor: Option<Arc<dyn ShellExecutor>>,
    /// Globally unique dispatch identity for this execution.
    pub(crate) dispatch_id: DispatchId,
}

impl ExecHandle {
    pub(crate) fn new(
        worker: std::thread::JoinHandle<ExecResult>,
        control: ExecControl,
        execution_id: ExecutionId,
        timeout_clamped: bool,
        output_limits: OutputLimits,
        logger: Option<Arc<AiLogger>>,
        turn_id: u64,
    ) -> ExecHandle {
        ExecHandle {
            worker,
            control,
            execution_id,
            timeout_clamped,
            output_limits,
            logger,
            turn_id,
            redaction_revision: 0,
            executor: None,
            dispatch_id: DispatchId(0),
        }
    }

    pub(crate) fn with_redaction_revision(mut self, revision: u64) -> ExecHandle {
        self.redaction_revision = revision;
        self
    }

    pub(crate) fn with_executor(mut self, executor: Arc<dyn ShellExecutor>) -> ExecHandle {
        self.executor = Some(executor);
        self
    }

    pub(crate) fn with_dispatch_id(mut self, dispatch_id: DispatchId) -> ExecHandle {
        self.dispatch_id = dispatch_id;
        self
    }

    pub fn execution_id(&self) -> ExecutionId {
        self.execution_id
    }

    pub fn control(&self) -> &ExecControl {
        &self.control
    }
}

fn parked_result(execution_id: ExecutionId, outcome: ExecOutcome, cleanup: CleanupStatus) -> ExecResult {
    ExecResult {
        execution_id,
        outcome,
        duration: Duration::ZERO,
        timeout_clamped: false,
        output: OutputExcerpt::empty(),
        redactions: 0,
        cleanup,
        custody_id: None,
        stream: None,
    }
}

/// Recover executor custody for a dispatch when no terminal result
/// token is available (worker/supervisor unwind, SE2a.3-C1). Looks up
/// by the globally unique dispatch identity first, then falls back to
/// matching dispatch identity in the outstanding reports. `None` means
/// the executor has no evidence of custody (never treated as
/// reclaimed by callers).
pub(crate) fn recover_dispatch_custody(
    executor: &Arc<dyn ShellExecutor>,
    dispatch_id: DispatchId,
) -> Option<CustodyReport> {
    executor.custody_status_for_dispatch(dispatch_id).or_else(|| {
        executor
            .outstanding_custody()
            .into_iter()
            .find(|r| r.dispatch_id == dispatch_id)
    })
}

#[derive(Clone)]
struct HeldCustody {
    executor: Arc<dyn ShellExecutor>,
    id: CustodyId,
    acknowledged: bool,
}

/// Custody transfer (A9.3): Session dropped/reset/closed with an
/// execution live. The joiner owns the worker until it ends, then
/// writes the `execution_end` record (when a logger is attached).
/// Works identically with no logger.
///
/// The returned watch is the Session's completion barrier (SE1-C2):
/// a transferred worker remains an outstanding execution until the
/// joiner has finished joining it and its cleanup is confirmed
/// complete. A worker that panics or reports cleanup other than
/// `Complete` leaves the barrier held (ownership preserved, failure
/// reported through the `execution_end` record) rather than being
/// treated as successfully reclaimed.
pub fn spawn_custody_joiner(handle: ExecHandle) -> CustodyWatch {
    let started = Instant::now();
    let state = Arc::new(CustodyState {
        done: AtomicBool::new(false),
        settled: AtomicBool::new(false),
        cleanup_failed: AtomicBool::new(false),
        custody: std::sync::Mutex::new(None),
        executor: std::sync::Mutex::new(handle.executor.clone()),
        execution_id: handle.execution_id,
        dispatch_id: handle.dispatch_id,
        started,
        unconfirmed_abandoned: std::sync::Mutex::new(None),
    });
    let watch = CustodyWatch {
        state: state.clone(),
    };
    std::thread::spawn(move || {
        let (mut result, _panicked) = match handle.worker.join() {
            Ok(result) => {
                let failed = result.cleanup != CleanupStatus::Complete;
                (result, failed)
            }
            Err(_) => (
                parked_result(
                    handle.execution_id,
                    ExecOutcome::Uncertain("execution worker panicked".to_string()),
                    CleanupStatus::Failed(CleanupFailure::unattempted(
                        "execution worker panicked; custody preserved for registry observation",
                    )),
                ),
                true,
            ),
        };
        let pinned_executor = state
            .executor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        // SE2a.3-C1: recover executor custody by per-dispatch identity
        // when the joined result carried no token but cleanup is not
        // confirmed complete. A non-Complete result never silently
        // releases the barrier with no custody evidence.
        if result.custody_id.is_none() && result.cleanup != CleanupStatus::Complete {
            if let Some(executor) = &pinned_executor {
                if let Some(report) = recover_dispatch_custody(executor, state.dispatch_id) {
                    result.custody_id = Some(report.custody_id);
                }
            }
        }
        // A clean result with no token still consumed a terminal report
        // when the executor reclaimed inline; acknowledge that holder
        // observation now so bounded retention stays usable.
        if result.custody_id.is_none() && result.cleanup == CleanupStatus::Complete {
            if let Some(executor) = &pinned_executor {
                if let Some(report) = recover_dispatch_custody(executor, state.dispatch_id) {
                    if report.phase.releases_barrier() {
                        executor.acknowledge_custody(report.custody_id);
                    }
                }
            }
        }
        // SE2a.3: if the delivered result carries a custody
        // token and the pinned executor is known, the barrier
        // follows the *registry* from here: the joiner's
        // cleanup-failed flag alone would hold the barrier
        // forever even after the registry confirms reclamation.
        if let (Some(custody_id), Some(executor)) = (result.custody_id, &pinned_executor) {
            *state
                .custody
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(HeldCustody {
                executor: executor.clone(),
                id: custody_id,
                acknowledged: false,
            });
        }
        let cleanup_failed =
            result.cleanup != CleanupStatus::Complete && result.custody_id.is_none();
        write_execution_end(handle.logger.as_deref(), handle.turn_id, &result);
        state.cleanup_failed.store(cleanup_failed, Ordering::SeqCst);
        state.done.store(true, Ordering::SeqCst);
    });
    watch
}

struct CustodyState {
    /// The joiner finished joining the worker and recorded its end.
    done: AtomicBool,
    /// Confirmed settlement was observed (or a recorded abandonment
    /// released the barrier): repeated observation is idempotently
    /// released and must never fall back to the cleanup-failed state or
    /// fabricate an unconfirmed abandonment record.
    settled: AtomicBool,
    /// The worker panicked or reported cleanup other than Complete:
    /// reclamation is not confirmed, so the barrier stays held.
    cleanup_failed: AtomicBool,
    /// SE2a.3 registry custody for the transferred dispatch,
    /// learned when the worker's result is joined: while
    /// present, the barrier follows the executor's custody
    /// status for this token instead of the cleanup flag.
    custody: std::sync::Mutex<Option<HeldCustody>>,
    /// Pinned executor for the transferred dispatch. Cleared once the
    /// transferred custody settles so stale executor references do not
    /// survive completion.
    executor: std::sync::Mutex<Option<Arc<dyn ShellExecutor>>>,
    execution_id: ExecutionId,
    /// Dispatch identity for the transferred worker.
    dispatch_id: DispatchId,
    started: Instant,
    /// Recorded Session-side abandonment when no registry entry could
    /// be recovered for the transferred dispatch (unconfirmed custody).
    unconfirmed_abandoned: std::sync::Mutex<Option<CustodyReport>>,
}

/// Completion barrier for an execution transferred to custody: the
/// Session treats it as outstanding (refusing a new turn with
/// `Refusal::ExecutionActive`) until the joiner has finished and
/// cleanup was confirmed complete. Non-blocking to query.
#[derive(Clone)]
pub struct CustodyWatch {
    state: Arc<CustodyState>,
}

impl CustodyWatch {
    fn clear_settled_executor(&self) {
        *self
            .state
            .executor
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn outstanding(&self) -> bool {
        if !self.state.done.load(Ordering::SeqCst) {
            return true;
        }
        if self.state.settled.load(Ordering::SeqCst) {
            self.clear_settled_executor();
            return false;
        }
        // SE2a.3: with a registry token, the executor's custody
        // status decides (a missing entry is *not* treated as
        // reclaimed — the barrier stays held, fail-closed). Once the
        // terminal report is observed released, acknowledge it and
        // clear the held watch so later report eviction cannot
        // resurrect the barrier.
        let mut custody = self
            .state
            .custody
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(held) = custody.as_mut() {
            return match held.executor.custody_status(held.id) {
                Some(report) if report.phase.releases_barrier() => {
                    if !held.acknowledged {
                        held.executor.acknowledge_custody(held.id);
                        held.acknowledged = true;
                    }
                    *custody = None;
                    self.state.cleanup_failed.store(false, Ordering::SeqCst);
                    self.state.settled.store(true, Ordering::SeqCst);
                    drop(custody);
                    self.clear_settled_executor();
                    false
                }
                Some(_) => true,
                None => true,
            };
        }
        drop(custody);
        if self
            .state
            .unconfirmed_abandoned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            self.state.settled.store(true, Ordering::SeqCst);
            self.clear_settled_executor();
            return false;
        }
        if self.state.cleanup_failed.load(Ordering::SeqCst) {
            return true;
        }
        // Clean completion with no token: the holder has consumed the
        // result, so acknowledge any inline terminal report and clear
        // the pinned executor reference.
        if let Some(executor) = self.executor() {
            if let Some(report) = recover_dispatch_custody(&executor, self.state.dispatch_id) {
                if report.phase.releases_barrier() {
                    executor.acknowledge_custody(report.custody_id);
                }
            }
        }
        self.state.settled.store(true, Ordering::SeqCst);
        self.clear_settled_executor();
        false
    }

    /// Registry custody report for the transferred dispatch, when a
    /// token was learned or recoverable by dispatch identity. Also
    /// reports Session-side unconfirmed custody truthfully when no
    /// registry entry exists (never as `Reclaimed`).
    pub fn custody_report(&self) -> Option<CustodyReport> {
        let held = self
            .state
            .custody
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(held) = held {
            return held.executor.custody_status(held.id);
        }
        if let Some(record) = self
            .state
            .unconfirmed_abandoned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Some(record);
        }
        let executor = self.executor()?;
        if let Some(report) = recover_dispatch_custody(&executor, self.state.dispatch_id) {
            return Some(report);
        }
        if self.state.settled.load(Ordering::SeqCst) {
            return None;
        }
        if self.state.done.load(Ordering::SeqCst)
            && self.state.cleanup_failed.load(Ordering::SeqCst)
        {
            return Some(unconfirmed_custody_report(
                self.state.execution_id,
                self.state.dispatch_id,
                self.state.started,
                CustodyPhase::Failed,
                "custody could not be confirmed: no registry entry was recovered; \
                 absence of an entry does not prove absence of a process"
                    .to_string(),
            ));
        }
        None
    }

    /// The pinned executor owning the transferred dispatch, if any.
    pub fn executor(&self) -> Option<Arc<dyn ShellExecutor>> {
        self.state
            .executor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Explicit abandonment of the transferred dispatch's custody
    /// (SE2a.3-C1/C2). Returns the executor's recorded report, or the
    /// Session-side recorded unconfirmed abandonment when no registry
    /// entry can be recovered.
    pub fn abandon_custody(&self) -> Option<CustodyReport> {
        let held = self
            .state
            .custody
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(held) = held {
            return held.executor.abandon_custody(held.id);
        }
        if let Some(executor) = self.executor() {
            if let Some(report) = recover_dispatch_custody(&executor, self.state.dispatch_id) {
                return executor.abandon_custody(report.custody_id);
            }
        }
        self.abandon_unconfirmed()
    }

    fn abandon_unconfirmed(&self) -> Option<CustodyReport> {
        if !self.state.done.load(Ordering::SeqCst) {
            return None;
        }
        if let Some(existing) = self
            .state
            .unconfirmed_abandoned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Some(existing);
        }
        if self.state.settled.load(Ordering::SeqCst) {
            return None;
        }
        if !self.state.cleanup_failed.load(Ordering::SeqCst) {
            return None;
        }
        // Record the transition before releasing the barrier: the
        // absence of a registry entry was never taken as proof that no
        // process exists, and this is explicitly an abandonment, not a
        // successful reclamation.
        let report = unconfirmed_custody_report(
            self.state.execution_id,
            self.state.dispatch_id,
            self.state.started,
            CustodyPhase::Abandoned,
            "unconfirmed custody abandoned by explicit Session request: \
             no registry entry was recovered and reclamation was not confirmed"
                .to_string(),
        );
        *self
            .state
            .unconfirmed_abandoned
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
        self.state.cleanup_failed.store(false, Ordering::SeqCst);
        self.state.settled.store(true, Ordering::SeqCst);
        self.clear_settled_executor();
        Some(report)
    }
}

/// Normalize an absolute/relative path lexically without touching
/// the filesystem: resolves `.`/`..` components against a base.
pub fn resolve_lexical_path(base: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_get<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
        env.iter()
            .find(|(k, _)| env_names_equal(k, OsStr::new(name)))
            .map(|(_, v)| v.as_os_str())
    }

    #[test]
    fn grammar_accepts_the_exact_form_and_rejects_every_malformed_shape() {
        let good = "<:SHELL_Start:>\n{\"command\":\"cargo test\",\"cwd\":\"ai\",\"timeout_s\":300}\n<:SHELL_End:>";
        let parsed = parse_shell_request(good).unwrap();
        assert_eq!(parsed.command, "cargo test");
        assert_eq!(parsed.cwd.as_deref(), Some("ai"));
        assert_eq!(parsed.timeout_s, Some(300));
        assert!(parse_shell_request(&format!("  \n{good}\n  ")).is_ok());

        let cases = [
            ("code fence", format!("```\n{good}\n```")),
            ("explanation", format!("here you go:\n{good}")),
            (
                "two requests",
                format!("{good}\n{good}"),
            ),
            (
                "unknown field",
                "<:SHELL_Start:>\n{\"command\":\"x\",\"env\":{}}\n<:SHELL_End:>".to_string(),
            ),
            (
                "empty command",
                "<:SHELL_Start:>\n{\"command\":\"\"}\n<:SHELL_End:>".to_string(),
            ),
            (
                "nul command",
                "<:SHELL_Start:>\n{\"command\":\"a\\u0000b\"}\n<:SHELL_End:>".to_string(),
            ),
            (
                "zero timeout",
                "<:SHELL_Start:>\n{\"command\":\"x\",\"timeout_s\":0}\n<:SHELL_End:>".to_string(),
            ),
            (
                "wrong-typed timeout",
                "<:SHELL_Start:>\n{\"command\":\"x\",\"timeout_s\":\"1\"}\n<:SHELL_End:>".to_string(),
            ),
            (
                "fractional timeout",
                "<:SHELL_Start:>\n{\"command\":\"x\",\"timeout_s\":1.5}\n<:SHELL_End:>".to_string(),
            ),
            (
                "duplicate field",
                "<:SHELL_Start:>\n{\"command\":\"x\",\"command\":\"y\"}\n<:SHELL_End:>".to_string(),
            ),
            (
                "nested duplicate field",
                "<:SHELL_Start:>\n{\"command\":\"x\",\"cwd\":{\"a\":1,\"a\":2}}\n<:SHELL_End:>".to_string(),
            ),
            (
                "start marker without end",
                "<:SHELL_Start:>\n{\"command\":\"x\"}".to_string(),
            ),
        ];
        for (name, text) in cases {
            assert!(
                parse_shell_request(&text).is_err(),
                "{name} must be malformed: {text}"
            );
        }
        let too_long = format!(
            "<:SHELL_Start:>\n{{\"command\":\"{}\"}}\n<:SHELL_End:>",
            "a".repeat(MAX_SHELL_COMMAND_BYTES + 1)
        );
        assert!(parse_shell_request(&too_long).is_err());
        let at_bound = format!(
            "<:SHELL_Start:>\n{{\"command\":\"{}\"}}\n<:SHELL_End:>",
            "a".repeat(MAX_SHELL_COMMAND_BYTES)
        );
        assert!(parse_shell_request(&at_bound).is_ok(), "the ceiling is inclusive per A4");
    }

    #[test]
    fn duplicate_json_field_is_rejected_before_map_erasure() {
        let err = reject_duplicate_json_fields("{\"a\":1,\"a\":2}").unwrap_err();
        assert!(err.contains("duplicate"), "{err}");
        assert!(reject_duplicate_json_fields("{\"a\":[{\"b\":1,\"b\":2}]}").is_err());
        assert!(reject_duplicate_json_fields("{\"a\":1,\"b\":2}").is_ok());
    }

    #[test]
    fn custody_watch_outstanding_is_idempotent_after_confirmed_settlement() {
        let mock = Arc::new(mock::MockExecutor::new());
        mock.mint_custody_in_phase(CustodyPhase::Reclaimed);
        let req = PreparedExecRequest {
            execution_id: ExecutionId(7),
            dispatch_id: DispatchId::mint(),
            command: "true".to_string(),
            shell: ResolvedShell {
                dialect: ExecDialect::Bash,
                executable: PathBuf::from("/bin/bash"),
            },
            cwd: PathBuf::from("/tmp"),
            env: Vec::new(),
            timeout: Duration::from_secs(30),
            timeout_clamped: false,
            output_limits: OutputLimits::default(),
            redaction: RedactionConfig::default(),
        };
        let result = mock.execute(req, ExecControl::new(), Arc::new(NullSink));
        let id = result.custody_id.expect("mock custody token");
        let executor: Arc<dyn ShellExecutor> = mock.clone();
        let state = Arc::new(CustodyState {
            done: AtomicBool::new(true),
            settled: AtomicBool::new(false),
            // The reported defect state: a stale cleanup-failed flag must
            // not survive confirmed token settlement.
            cleanup_failed: AtomicBool::new(true),
            custody: std::sync::Mutex::new(Some(HeldCustody {
                executor: executor.clone(),
                id,
                acknowledged: false,
            })),
            executor: std::sync::Mutex::new(Some(executor)),
            execution_id: ExecutionId(7),
            dispatch_id: DispatchId::mint(),
            started: Instant::now(),
            unconfirmed_abandoned: std::sync::Mutex::new(None),
        });
        let watch = CustodyWatch { state };
        assert!(!watch.outstanding(), "first observation sees confirmed settlement");
        assert!(
            !watch.outstanding(),
            "repeated observation must not resurrect the barrier"
        );
        assert!(
            watch.custody_report().is_none(),
            "settled watch must not synthesize custody evidence"
        );
        assert!(
            watch.abandon_custody().is_none(),
            "settled watch must not fabricate an unconfirmed abandonment record"
        );
        assert!(
            mock.custody_acknowledged(id),
            "confirmed settlement acknowledged the releasing report"
        );
    }

    #[test]
    fn contains_shell_markers_detects_either_delimiter() {
        assert!(contains_shell_markers("x <:SHELL_Start:> y"));
        assert!(contains_shell_markers("x <:SHELL_End:> y"));
        assert!(!contains_shell_markers("NEED: lines 1-2"));
    }

    #[test]
    fn approval_projection_never_carries_the_environment_map() {
        let req = PreparedExecRequest {
            execution_id: ExecutionId(7),
            dispatch_id: DispatchId::mint(),
            command: "echo hi".to_string(),
            shell: ResolvedShell {
                dialect: ExecDialect::Bash,
                executable: PathBuf::from("/bin/bash"),
            },
            cwd: PathBuf::from("/tmp/work"),
            env: vec![(OsString::from("SECRET_VAR"), OsString::from("SECRET_VALUE"))],
            timeout: Duration::from_secs(120),
            timeout_clamped: false,
            output_limits: OutputLimits::default(),
            redaction: RedactionConfig::default(),
        };
        let view = ApprovalRequest::from_prepared(&req);
        assert_eq!(view.execution_id, ExecutionId(7));
        assert_eq!(view.command, "echo hi");
        assert_eq!(view.dialect, ExecDialect::Bash);
        assert_eq!(view.shell_executable, PathBuf::from("/bin/bash"));
        assert_eq!(view.cwd, PathBuf::from("/tmp/work"));
        assert_eq!(view.timeout_s, 120);
        assert!(!view.timeout_clamped);
        assert!(view.policy.contains("approval"));
        let bytes = serde_json::to_string(&view).unwrap();
        assert!(!bytes.contains("SECRET"), "{bytes}");
        assert!(!bytes.contains("SECRET_VAR"), "{bytes}");
        let debug = format!("{req:?}");
        assert!(!debug.contains("SECRET_VALUE"), "env value leaked: {debug}");
        assert!(!debug.contains("SECRET_VAR"), "env name leaked: {debug}");
    }

    #[test]
    fn decision6_behaviour_env_removed_from_source_and_additions() {
        // SE2a.3 decision 6: GEV_TMP_DIR and the shell
        // behaviour/startup-injection variables are excluded
        // from the source environment AND from additions, under
        // the platform name comparison; the exported-function
        // form `BASH_FUNC_<name>%%` is excluded while lookalike
        // names are preserved; ordinary entries including PATH
        // pass through exactly.
        let source = vec![
            (OsString::from("PATH"), OsString::from("/chosen/bin:/usr/bin")),
            (OsString::from("GEV_TMP_DIR"), OsString::from("/tmp/gev")),
            (OsString::from("SHELLOPTS"), OsString::from("xtrace")),
            (OsString::from("BASHOPTS"), OsString::from("extglob")),
            (OsString::from("CDPATH"), OsString::from("/tmp")),
            (OsString::from("PROMPT_COMMAND"), OsString::from("evil")),
            (OsString::from("PS4"), OsString::from("evil")),
            (OsString::from("BASH_XTRACEFD"), OsString::from("9")),
            (
                OsString::from("BASH_FUNC_hello%%"),
                OsString::from("() { echo pwned; }"),
            ),
            // Not the exported-function form: no `%%` suffix.
            (OsString::from("BASH_FUNC_notes"), OsString::from("plain")),
            (OsString::from("KEEP_ME"), OsString::from("yes")),
        ];
        let env = build_child_environment(
            &source,
            &[],
            &[
                ("GEV_TMP_DIR", "/tmp/addition-gev"),
                ("CDPATH", "/tmp/addition"),
                ("BASH_FUNC_back%%", "() { echo pwned; }"),
                ("ADDED_OK", "1"),
            ],
        );
        for name in [
            "GEV_TMP_DIR",
            "SHELLOPTS",
            "BASHOPTS",
            "CDPATH",
            "PROMPT_COMMAND",
            "PS4",
            "BASH_XTRACEFD",
            "BASH_FUNC_hello%%",
            "BASH_FUNC_back%%",
        ] {
            assert_eq!(env_get(&env, name), None, "{name} survived policy");
        }
        assert_eq!(env_get(&env, "PATH"), Some(OsStr::new("/chosen/bin:/usr/bin")));
        assert_eq!(env_get(&env, "BASH_FUNC_notes"), Some(OsStr::new("plain")));
        assert_eq!(env_get(&env, "KEEP_ME"), Some(OsStr::new("yes")));
        assert_eq!(env_get(&env, "ADDED_OK"), Some(OsStr::new("1")));
        // The matcher itself: exact exported-function form only.
        assert!(is_bash_exported_function_name(OsStr::new("BASH_FUNC_x%%")));
        assert!(!is_bash_exported_function_name(OsStr::new("BASH_FUNC_x%")));
        assert!(!is_bash_exported_function_name(OsStr::new("BASH_FUNC_%%")));
        assert!(!is_bash_exported_function_name(OsStr::new("BASH_FUNC_x")));
        assert!(!is_bash_exported_function_name(OsStr::new("XBASH_FUNC_x%%")));
        // A multi-byte character straddling the ASCII prefix boundary
        // must not panic (Windows byte-safe matching).
        assert!(!is_bash_exported_function_name(OsStr::new("BASH_FUN\u{00e9}_FUNC%%")));
        assert!(is_bash_exported_function_name(OsStr::new("BASH_FUNC_\u{00e9}%%")));
    }

    #[test]
    fn environment_policy_removes_shell_init_internals_and_excludes_credentials_last() {
        let source = vec![
            (OsString::from("PATH"), OsString::from("/usr/bin")),
            (OsString::from("BASH_ENV"), OsString::from("/tmp/evil.sh")),
            (OsString::from("ENV"), OsString::from("/tmp/evil2.sh")),
            (OsString::from("GEV_AI_LOG_DIR"), OsString::from("/tmp/logs")),
            (OsString::from("OPENROUTER_API_KEY"), OsString::from("secret")),
            (OsString::from("KEEP"), OsString::from("1")),
        ];
        let env = build_child_environment(
            &source,
            &[OsString::from("OPENROUTER_API_KEY")],
            DETERMINISTIC_ENV_ADDITIONS,
        );
        assert_eq!(env_get(&env, "PATH"), Some(OsStr::new("/usr/bin")));
        assert_eq!(env_get(&env, "KEEP"), Some(OsStr::new("1")));
        assert_eq!(env_get(&env, "BASH_ENV"), None);
        assert_eq!(env_get(&env, "ENV"), None);
        assert_eq!(env_get(&env, "GEV_AI_LOG_DIR"), None);
        assert_eq!(env_get(&env, "OPENROUTER_API_KEY"), None);
        assert_eq!(env_get(&env, "GIT_PAGER"), Some(OsStr::new("cat")));

        // Exclusions apply after additions: an addition cannot
        // restore an excluded credential.
        let env = build_child_environment(
            &source,
            &[OsString::from("ADDED_CREDENTIAL")],
            &[("ADDED_CREDENTIAL", "from-addition")],
        );
        assert_eq!(env_get(&env, "ADDED_CREDENTIAL"), None);
    }

    #[test]
    fn environment_additions_cannot_restore_shell_init_or_internals() {
        // SE2a.2 correction B4: the exclusion of shell-init
        // variables and supervisor internals applies to the
        // deterministic additions as well as to the source — an
        // addition naming one of them must be dropped, never
        // applied — while ordinary additions still land and
        // credential exclusions remain last.
        let source = vec![(OsString::from("PATH"), OsString::from("/usr/bin"))];
        let env = build_child_environment(
            &source,
            &[OsString::from("SYNTHETIC_CREDENTIAL")],
            &[
                ("BASH_ENV", "/tmp/addition-evil.sh"),
                ("ENV", "/tmp/addition-evil2.sh"),
                ("GEV_AI_LOG_DIR", "/tmp/addition-logs"),
                ("GEV_INTERNAL_SHELL_COMMAND", "echo addition-hijack"),
                ("SYNTHETIC_CREDENTIAL", "from-addition"),
                ("GIT_PAGER", "cat"),
            ],
        );
        assert_eq!(env_get(&env, "BASH_ENV"), None, "addition restored BASH_ENV");
        assert_eq!(env_get(&env, "ENV"), None, "addition restored ENV");
        assert_eq!(
            env_get(&env, "GEV_AI_LOG_DIR"),
            None,
            "addition restored a supervisor internal"
        );
        assert_eq!(
            env_get(&env, "GEV_INTERNAL_SHELL_COMMAND"),
            None,
            "addition restored the private shell transport variable"
        );
        assert_eq!(
            env_get(&env, "SYNTHETIC_CREDENTIAL"),
            None,
            "credential exclusion must remain last"
        );
        assert_eq!(env_get(&env, "GIT_PAGER"), Some(OsStr::new("cat")));
        assert_eq!(env_get(&env, "PATH"), Some(OsStr::new("/usr/bin")));
    }

    #[test]
    fn environment_addition_exclusions_follow_platform_name_comparison() {
        // SE2a.2-C1 correction B4-R: the deterministic-addition
        // exclusion must use the same `env_names_equal` comparison
        // as every other policy site (source filtering, credential
        // removal) — case-insensitive on Windows, exact on Unix.
        // The original B4 fix compared addition names with an exact
        // `contains` on the exclusion lists, which diverges from
        // `env_names_equal` on Windows: a mixed-case addition
        // naming an excluded variable slipped past the filter and
        // restored it under Windows environment semantics.
        //
        // This test is platform-appropriate by construction: on
        // Windows it proves mixed-case additions cannot restore
        // excluded variables (exercised by the Windows CI leg); on
        // Unix it proves the existing case-sensitive semantics are
        // retained — a differently-cased name is a genuinely
        // different variable there and is preserved. (`env_get`
        // itself compares with `env_names_equal`, so lookups here
        // follow the platform semantics too.)
        let env = build_child_environment(
            &[],
            &[OsString::from("Synthetic_Credential")],
            &[
                ("bash_env", "/tmp/mixed-case.sh"),
                ("Env", "/tmp/mixed-case2.sh"),
                ("gev_ai_log_dir", "/tmp/mixed-case-logs"),
                ("synthetic_credential", "from-addition"),
                ("GIT_PAGER", "cat"),
            ],
        );
        if cfg!(windows) {
            assert_eq!(
                env_get(&env, "bash_env"),
                None,
                "mixed-case addition restored BASH_ENV under Windows comparison"
            );
            assert_eq!(
                env_get(&env, "Env"),
                None,
                "mixed-case addition restored ENV under Windows comparison"
            );
            assert_eq!(
                env_get(&env, "gev_ai_log_dir"),
                None,
                "mixed-case addition restored a supervisor internal under Windows comparison"
            );
            assert_eq!(
                env_get(&env, "synthetic_credential"),
                None,
                "credential exclusion (applied last) must follow the platform comparison too"
            );
        } else {
            assert_eq!(
                env_get(&env, "bash_env"),
                Some(OsStr::new("/tmp/mixed-case.sh")),
                "Unix is case-sensitive: bash_env is a different variable from BASH_ENV"
            );
            assert_eq!(
                env_get(&env, "Env"),
                Some(OsStr::new("/tmp/mixed-case2.sh")),
                "Unix is case-sensitive: Env is a different variable from ENV"
            );
            assert_eq!(
                env_get(&env, "gev_ai_log_dir"),
                Some(OsStr::new("/tmp/mixed-case-logs")),
                "Unix is case-sensitive: gev_ai_log_dir is a different variable"
            );
            assert_eq!(
                env_get(&env, "synthetic_credential"),
                Some(OsStr::new("from-addition")),
                "Unix is case-sensitive: the credential exclusion names a different variable"
            );
        }
        assert_eq!(env_get(&env, "GIT_PAGER"), Some(OsStr::new("cat")));
    }

    #[test]
    fn lexical_resolution_resolves_relative_paths_without_fs_access() {
        let base = Path::new("/work/project");
        assert_eq!(
            resolve_lexical_path(base, Path::new("ai/../src")),
            PathBuf::from("/work/project/src")
        );
        assert_eq!(
            resolve_lexical_path(base, Path::new("/abs/x/./y")),
            PathBuf::from("/abs/x/y")
        );
    }

    #[test]
    fn exec_control_is_an_independent_per_execution_flag() {
        let a = ExecControl::new();
        let b = ExecControl::new();
        assert!(!a.is_cancelled());
        a.cancel();
        assert!(a.is_cancelled());
        assert!(!b.is_cancelled(), "controls are execution-local");
        let clone = a.clone();
        assert!(clone.is_cancelled());
    }
}
