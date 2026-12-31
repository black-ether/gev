//! Local transport for the experimental one-shot CLI backend.
//!
//! The daemon is the executing runtime and the sole configuration
//! authority for daemon-mode asks (PG2): the client sends selection
//! names, the question, and the document acquisition outputs, and the
//! daemon resolves the current configuration at dispatch, assembles
//! the first message under its resolved context policy, and executes.
//! Network configuration likewise belongs to the executing runtime:
//! the daemon's own process environment drives its HTTP transport's
//! proxy handling, and no proxy state is compared across the IPC
//! boundary. Changing proxy variables in a frontend shell therefore
//! does not affect an already-running daemon — restart it to pick up
//! new network settings.
//!
//! # Lifecycle protocol (version 5)
//!
//! Consumer completion, execution release, and session
//! closure are three distinct, separately observable
//! points, in a defined order. For every admitted
//! connection that submits a request frame, the daemon
//! writes the turn's terminal events, then `Finished`
//! (consumer completion: the turn's terminal state has
//! been delivered), then `Released` (execution
//! release), and then closes the connection (session
//! closure, observed as EOF after `Released` —
//! distinguishable from daemon death, which shows EOF
//! without `Released`, for a consumer that stays
//! connected). EOF may lag `Released` by the control
//! watcher's poll interval (<=100 ms).
//!
//! `Finished` is attempted before the daemon waits for
//! the request worker, on normal, interrupted,
//! timed-out, and refusal paths alike, so completion
//! always precedes release on the wire. `Released` is
//! attempted only after, in order: the request worker
//! has terminated (which implies the local transport
//! socket is closed), the driver is dropped (the
//! session log is finalized, `session_end` last and
//! exactly once), and the execution permit is dropped
//! — and only when `Finished` was delivered, so
//! `Released` never precedes `Finished` and release is
//! never reported before transport termination and
//! resource reclamation. Release is never inferred
//! from admission.
//!
//! Runtime cleanup — worker wait, log finalization,
//! permit release — is unconditional and never depends
//! on `Finished` or `Released` delivery. `Released`
//! delivery is best-effort: a disconnect or write error
//! makes it unobservable to that consumer and does not
//! fail the session or delay cleanup.
//!
//! Scoped invariant: `Busy` admission is pre-admission
//! (that connection holds no session, turn, or permit)
//! and carries only the `Busy` admission frame. A
//! connection that disconnects or times out before
//! submitting a request frame carries no event
//! envelope; its permit is released by drop. Refusals
//! after a request frame (stale version, invalid
//! request, resolution/freshness refusal, driver
//! refusal) follow the same `Failed` -> `Finished` ->
//! `Released` -> EOF order with nothing held.
//!
//! The version-4 client consumes `Finished` as the
//! outcome decision, then waits bounded (5 s) for
//! `Released`/EOF before returning the decided
//! outcome; EOF or timeout without `Released` after
//! `Finished` is release-unobserved, not outcome
//! failure, and never hangs for the turn timeout. EOF
//! before `Finished`, or `Released` before `Finished`,
//! is protocol failure. Stale version combinations
//! refuse cleanly at admission and at the request
//! version pre-check, with zero provider requests.
//!
//! Embedded mode has no wire; the correspondence is:
//! turn-ended consumed = completion, the driver
//! worker-wait returning = release, logger drop =
//! closure.
//!
//! # Persistent sessions (PG4, version 5)
//!
//! The default stays stateless: a request with no
//! `session` field is the one-shot lifecycle above,
//! unchanged. Persistence is an explicitly selected
//! per-session property of daemon asks:
//!
//! - **Retention.** A request with `session.create`
//!   mints a session the daemon retains — session and
//!   logger, keyed by the session id — after the
//!   connection ends, once at least one turn has been
//!   committed (a create whose first turn is refused
//!   before commit retains nothing). The daemon-issued
//!   id is reported to the client as a diagnostic
//!   before dispatch. Retention is in-memory, across
//!   client invocations while the daemon lives; it is
//!   not durable storage. At most 64 sessions are
//!   retained; creation beyond the cap is refused.
//! - **Resume.** A request with `session.id` names the
//!   retained session: the daemon takes it out of the
//!   store for the turn and hands it back on every exit
//!   path after the worker has been waited on, so its
//!   history, turn sequence (never reused), and logger
//!   continue. A resume sends only the new question and
//!   a fresh document snapshot — documents are per-turn
//!   data, never retained state. Resuming an unknown,
//!   expired, or closed id refuses before dispatch
//!   (`Failed` -> `Finished` -> `Released`, no provider
//!   request, nothing created). Sessions are isolated:
//!   a request names at most one session and can
//!   observe only its history.
//! - **Provider changes within a session.** Resolution
//!   is per connection (PG2), so a resume may select a
//!   different provider or model than earlier turns
//!   used. The session's history belongs to the
//!   session, not to the provider that produced it:
//!   the full history is transmitted to the newly
//!   selected provider, including user messages that
//!   carry previously attached document context (the
//!   assembled first message and retained history).
//!   This is deliberate and preserved: switching
//!   providers mid-conversation never truncates or
//!   re-assembles history.
//! - **Expiry.** A retained session expires 1800 s
//!   after its last turn's release (overridable at
//!   daemon startup with `GEV_SESSION_TTL_SECS`).
//!   Expiry is decided at lookup — a resume naming an
//!   expired id reaps it and refuses — and expired idle
//!   sessions are also reaped opportunistically as new
//!   connections are admitted. Reaping drops the
//!   session and its logger (`session_end` last,
//!   exactly once).
//! - **Explicit closure.** A `{ "version": 6,
//!   "close_session": "<id>" }` frame (no turn, no
//!   envelope) drops the named retained session and is
//!   answered `{ "closed_session": "<id>" }`; an
//!   unknown or expired id is answered
//!   `{ "error": … }` and changes nothing beyond
//!   reaping that expired entry. Close connections are
//!   admitted under the same execution slot as asks.
//! - **Execution and drain.** The global single
//!   execution slot is unchanged: one turn at a time
//!   daemon-wide, so a second connection of any kind
//!   is `Busy` while a turn is in flight. Turns remain
//!   connection-bound — disconnect cancels the
//!   in-flight turn exactly as one-shot, with the same
//!   transport termination. A cancelled or failed
//!   turn's effect on retained history is the shared
//!   session semantics (the editor's): partial answer
//!   text keeps the user message and the partial
//!   assistant entry; no answer text pops the pending
//!   user message; a provider error leaves the
//!   dangling user message. For a persistent
//!   connection, `Released` keeps its order and its
//!   per-connection meaning (worker terminated,
//!   transport terminated, this turn's log records
//!   written, permit dropped) except that the driver
//!   is handed back to the store rather than dropped:
//!   the session does not end, and `session_end` is
//!   deferred to closure, expiry, or daemon shutdown.
//!   Daemon shutdown drops the store with `serve()`'s
//!   frame; the daemon has no signal handling, so a
//!   killed daemon does not guarantee `session_end`
//!   for retained sessions — the same guarantee scope
//!   one-shot in-flight turns have.
//!
//! Detached execution (PG5, protocol version 7) is a
//! per-turn opt-in layered on the above; nothing in
//! this section changes any behavior when it is not
//! selected.
//!
//! - **Ownership.** A request with `detach: true`
//!   dispatches its turn to a daemon-owned execution,
//!   registered by turn id in an execution registry
//!   (capacity 64). The execution owns the driver, the
//!   permit, its event buffer and sequence, and its
//!   completion; the dispatching connection is only
//!   its first consumer. The daemon emits the turn id
//!   as a diagnostic (`gev: turn <id>`) at dispatch —
//!   the first buffered event — so the user learns the
//!   id before detaching. The turn identity is
//!   reserved at registration (the session's
//!   `reserve_turn_id`): the number is burned whether
//!   or not the turn commits, so a pre-commit refusal
//!   or preset cancellation can never let a later turn
//!   reuse the id, and registration never replaces an
//!   existing registry entry.
//! - **Detachment is not cancellation.** For a
//!   detached execution, any consumer connection
//!   ending (EOF, write error, client death) merely
//!   detaches that consumer; the turn runs to
//!   completion. Cancellation happens only through the
//!   explicit operation: a `{ "version": 9,
//!   "cancel_turn": "<turn_id>" }` frame on the
//!   control endpoint (below), answered
//!   `{ "cancel_requested": "<turn_id>" }`, which sets
//!   the execution's cancel flag; the drive observes
//!   it through the same `cancelled` closure as a
//!   connection-bound turn, and the PG3 release
//!   sequence (worker terminated, transport
//!   terminated, session handed back or dropped, turn
//!   log finalized, then `Released`) runs unchanged.
//!   A cancellation observed before the drive begins
//!   emits an explicit `Cancelled` outcome, as one
//!   observed mid-drive does.
//! - **Reattachment and replay.** A detached
//!   execution's events are sequenced per execution
//!   and buffered in order. A `{ "version": 9,
//!   "attach": { "turn_id": …, "after_sequence": n } }`
//!   frame on the control endpoint attaches a new
//!   consumer: buffered events after `n` replay in
//!   order, then live events stream as they are
//!   appended, so a consumer that loses its connection
//!   mid-attach re-attaches with its last seen
//!   sequence and resumes exactly there. At most one
//!   consumer is attached at a time; attaching while
//!   one is attached, or to an unknown, collected, or
//!   expired execution, is refused with
//!   `{ "error": … }`, as is an `after_sequence`
//!   beyond the buffered end. A consumer that has
//!   closed its connection is released from the slot
//!   when the daemon reads that closure, so a client
//!   attaching immediately after closing its previous
//!   consumer can still meet the "already has an
//!   attached consumer" refusal once: it is a
//!   transient admission answer (never a lost event),
//!   and such a client retries within its own bound.
//!   An attach never cancels,
//!   re-dispatches, or re-resolves anything. Each
//!   consumer claim carries a generation; a connection
//!   watcher can detach only its own generation, never
//!   a subsequent consumer.
//! - **Collection and expiry.** A completed record is
//!   collected only on an explicit collection
//!   acknowledgement — a `{ "version": 9,
//!   "collect": "<turn_id>" }` frame the consumer sends
//!   on its own connection after receiving `Released`
//!   and deciding the outcome from `Finished` — never
//!   on socket writes alone. A consumer that
//!   disconnects before acknowledging, at any point,
//!   leaves the record in place for a later attach.
//!   An uncollected completed
//!   record is retained until the session TTL (above)
//!   measured from completion, judged at lookup with
//!   opportunistic sweeping; expiry drops the buffered
//!   events, after which the outcome survives only in
//!   the turn's log. A running execution never
//!   expires. The execution holds the global permit
//!   from dispatch until its release sequence
//!   completes, so admission and the single-execution
//!   rule are unchanged while it runs.
//! - **Control endpoint.** Attach and cancel frames
//!   must work while an execution holds the slot, so
//!   they are served on a second endpoint (a key
//!   derived from the same config root) whose
//!   connections are never `Busy`-gated and carry no
//!   admission frame: the client sends its frame
//!   first and reads the reply or the event stream.
//!   The main endpoint's admission, `Busy` behavior,
//!   and close handling are unchanged.
//!
//! Process lifecycle (PG6) is a management layer over
//! the same daemon:
//!
//! - **Metadata.** After both endpoints are bound and
//!   before readiness is announced, the daemon writes
//!   `daemon.json` in its configuration root
//!   (atomically, temp + rename): pid, a freshly minted
//!   instance id, start time (Unix seconds), protocol
//!   version, config root. Process identification is
//!   the tuple (pid, instance, config root) — a pid
//!   alone is never trusted; metadata whose daemon
//!   does not answer on the control endpoint, or whose
//!   pid is dead, is stale and is reported and removed
//!   as such, never reported as running.
//! - **Background start.** `gev daemon start` spawns
//!   this same binary with `--serve-ai`, stdin from
//!   null, stdout/stderr appended to `daemon.log` in
//!   the config root (operational diagnostics only —
//!   AI session logs are separate — and a regular
//!   file, so the daemon can never block on an
//!   abandoned terminal or an unread pipe), inheriting
//!   the invoking environment. Unix children call
//!   `setsid()` (new session, no controlling terminal);
//!   Windows children are created with
//!   `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`.
//!   Start returns only after the control endpoint
//!   answers a status request naming the instance the
//!   child wrote to the metadata (bounded, 10 s); a
//!   daemon already answering for the root is a
//!   duplicate refusal for explicit start. A cold ask
//!   can use the same launcher and accept a compatible
//!   daemon that won the bind.
//! - **Status.** A versioned `daemon_status: true`
//!   control frame, answered with pid,
//!   instance, uptime (daemon-measured), protocol
//!   version, config root and whether the execution
//!   permit is occupied — served on the never-Busy
//!   control endpoint, so status works during an
//!   execution. No session/execution listings.
//! - **Shutdown.** A versioned `daemon_shutdown: true`
//!   control frame. While
//!   an execution holds the permit it REFUSES —
//!   an active execution is never terminated by a
//!   stop. When idle it replies first, naming the
//!   retained-session, uncollected-execution and pending-job
//!   counts it is about to discard (an explicit stop never
//!   discards silently), then drains the session
//!   store (each session removed before its drop, so
//!   `session_end` is written exactly once), drops the
//!   registry, removes the metadata, logs the shutdown
//!   and exits 0. Shutdown is claimed exactly once;
//!   connections accepted after the claim are answered
//!   `Busy` and never dispatched. `gev daemon stop`
//!   is bounded (10 s) and confirms the endpoint and
//!   pid are gone before reporting stopped.
//! - **Cross-version upgrade (C1.4, corrected in E1).**
//!   There is NO cross-version shutdown: a client
//!   whose protocol differs from the running daemon's
//!   cannot stop it, and no diagnostic may suggest
//!   otherwise (an earlier text told users to run the
//!   NEW binary's `gev daemon stop` against the old
//!   daemon — which refuses — or to stop the process
//!   directly; both instructions were wrong and are
//!   removed). The supported procedure is: (1) stop
//!   the daemon with the gev version that started it —
//!   that version's `gev daemon stop` speaks the
//!   running protocol, refuses while busy, and names
//!   the retained sessions it discards; (2) install
//!   the new version; (3) start the new daemon (the
//!   first `--backend daemon` ask or `gev daemon
//!   start`). Incompatible asks refuse at admission
//!   with zero provider requests in both directions.
//! - **Foreground.** `gev --serve-ai` runs the same `serve()`
//!   and competes for the same endpoints as the background launcher.
//! - **Jobs.** Versioned `job` control frames schedule or query jobs
//!   in a daemon-owned registry independent of the execution permit.

mod jobs;
pub(crate) use jobs::command::{run as jobs_command, submitter as schedule_submitter};

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "daemon/unix.rs"]
mod local;
#[cfg(windows)]
#[path = "daemon/windows.rs"]
mod local;

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use gev_ai::ailog::{new_session_id, sha256_hex, TargetInfo};
use gev_ai::client::{AiConfig, AiProviders, AuthMethod};
use gev_ai::session::Session;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::embedded::{daemon_executor, ProcessExecutor};
use crate::session_driver::{Driver, Event, LogSetting, Output, TURN_TIMEOUT};
use crate::{Selection, Turn};

/// Protocol version 2 (PG2 + G3/E1): version 1 requests carried
/// client-resolved fields (expected_config, expected_proxy,
/// initial_message); version 2 carries selection names, the host
/// system prompt, and acquisition outputs instead. The bump matters
/// because a daemon outlives the binary that started it — stale
/// client/daemon combinations meet at the admission check and at
/// the request version pre-check, and refuse cleanly in both
/// directions instead of silently misinterpreting each other.
/// Protocol version: 2 was PG2's daemon-authority
/// schema; 3 adds the turn identity to the daemon's
/// event envelope (PG3); 4 adds the `Released`
/// execution-release event and the Finished ->
/// Released -> EOF lifecycle order (PG3 G7) — a
/// version-3 client would stop at `Finished` and could
/// not deserialize `Released`, so the bump keeps stale
/// combinations refusing cleanly at admission and at
/// the request-frame check, per the G3 rule that a
/// schema change bumps the version. 5 adds the
/// request's optional `session` selection and the
/// close frame (PG4 persistent sessions): a version-4
/// client could not express either, and a version-4
/// daemon would deny the new field, so stale
/// combinations refuse cleanly the same way. 6 adds
/// the request's `detach` field and the control
/// endpoint's attach / cancel-turn frames (PG5
/// detached execution), with the same refusal story.
/// 7 was PG6's daemon lifecycle (no frame changes).
/// 8 adds the request selection's optional `profile`
/// name (C1): the daemon resolves the named profile
/// under its own configuration authority — the name
/// is all that crosses the wire; a profile's layer-1
/// prompt text never does — and a retained session
/// binds the profile identity it was created under.
/// 9 removes the NEED-only document `sections` field
/// and the retired answer/outcome NEED variants.
/// 10 was the post-R1 daemon protocol. 11 adds the
/// session-create request's optional client environment
/// snapshot; the snapshot is sent only when opening a
/// new daemon session and is never logged or retained
/// on disk.
/// 12 adds job operations and the pending-job count on shutdown.
/// 13 makes submission schedule playback and defines list and cancel.
/// 14 makes scheduled jobs durable across daemon restarts.
/// 15 adds repeat triggers and shell jobs to the job control protocol.
/// 16 adds agent jobs and report locations. 17 adds the originating session
/// ID on job submissions and records job run sessions and usage.
const VERSION: u16 = 17;
const VERSION_REFUSAL: &str = "incompatible AI daemon protocol version";
const MAX_FRAME: usize = 64 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const BUSY: &str = "the AI daemon is busy with another session";
/// The second-daemon refusal, shared by the Unix and
/// Windows bind paths so the message cannot drift
/// between platforms (PG3 G7 S7: it previously
/// surfaced the generic file-lock text).
pub(crate) const ALREADY_RUNNING: &str =
    "another gev AI daemon is already running for this config root";
/// Interactive daemon requests accept keyless providers only.
/// Scheduled agent jobs can separately use the daemon's local store.
pub(crate) const KEYLESS_ONLY: &str = "the AI daemon supports only providers with auth = \"none\"";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backend {
    Embedded,
    Daemon,
}

#[derive(Serialize, Deserialize)]
enum Admission {
    Ready { version: u16 },
    Busy,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u16,
    selection: Selection,
    system_prompt: String,
    question: String,
    ranges: Vec<(usize, usize)>,
    breadcrumb: String,
    document: Document,
    assembly: Option<Assembly>,
    logging: LogSetting,
    /// The PG4 session selection: absent = the
    /// stateless one-shot default; present = create or
    /// resume a daemon-retained session.
    session: Option<SessionSel>,
    /// The PG5 detachment selection: false (the
    /// default) keeps the turn connection-bound; true
    /// dispatches it to a daemon-owned execution that
    /// survives its consumer connections.
    detach: bool,
    /// Full client environment snapshot, sent only when
    /// opening a new session (one-shot or create). It is
    /// decoded into the Session in memory and never logged.
    environment: Option<EncodedEnvironment>,
}

/// Lossless wire form of an OsString pair list: each name/value is
/// hex-encoded platform bytes (Unix raw bytes; Windows UTF-16LE code
/// units), so non-UTF-8 entries survive the JSON frame intact.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EncodedEnvironment {
    entries: Vec<EncodedEnvironmentEntry>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EncodedEnvironmentEntry {
    name: String,
    value: String,
}

impl EncodedEnvironment {
    #[allow(dead_code)]
    fn capture() -> Self {
        Self::capture_filtered(&[], &[])
    }

    fn capture_filtered(
        allowlist: &[String],
        credential_vars: &[std::ffi::OsString],
    ) -> Self {
        let source: Vec<(std::ffi::OsString, std::ffi::OsString)> =
            std::env::vars_os().collect();
        Self::from_source(&source, allowlist, credential_vars)
    }

    fn from_source(
        source: &[(std::ffi::OsString, std::ffi::OsString)],
        allowlist: &[String],
        credential_vars: &[std::ffi::OsString],
    ) -> Self {
        let source = gev_ai::exec::filter_secret_environment(
            source,
            allowlist,
            credential_vars,
        );
        Self {
            entries: source
                .into_iter()
                .map(|(name, value)| EncodedEnvironmentEntry {
                    name: encode_environment_os(&name),
                    value: encode_environment_os(&value),
                })
                .collect(),
        }
    }

    fn decode(&self) -> Result<Vec<(OsString, OsString)>, ()> {
        self.entries
            .iter()
            .map(|entry| {
                Ok((
                    decode_environment_os(&entry.name)?,
                    decode_environment_os(&entry.value)?,
                ))
            })
            .collect()
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[(byte >> 4) as usize]));
        out.push(char::from(HEX[(byte & 0x0f) as usize]));
    }
    out
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn hex_decode(text: &str) -> Result<Vec<u8>, ()> {
    let bytes = text.as_bytes();
    if bytes.len() % 2 != 0 {
        return Err(());
    }
    bytes
        .chunks_exact(2)
        .map(|pair| {
            let high = hex_nibble(pair[0]).ok_or(())?;
            let low = hex_nibble(pair[1]).ok_or(())?;
            Ok((high << 4) | low)
        })
        .collect()
}

#[cfg(unix)]
fn encode_environment_os(value: &OsStr) -> String {
    use std::os::unix::ffi::OsStrExt;
    hex_encode(value.as_bytes())
}

#[cfg(unix)]
fn decode_environment_os(text: &str) -> Result<OsString, ()> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(hex_decode(text)?))
}

#[cfg(windows)]
fn encode_environment_os(value: &OsStr) -> String {
    use std::os::windows::ffi::OsStrExt;
    let mut bytes = Vec::new();
    for unit in value.encode_wide() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    hex_encode(&bytes)
}

#[cfg(windows)]
fn decode_environment_os(text: &str) -> Result<OsString, ()> {
    use std::os::windows::ffi::OsStringExt;
    let bytes = hex_decode(text)?;
    if bytes.len() % 2 != 0 {
        return Err(());
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    Ok(OsString::from_wide(&units))
}

/// A request's session selection (PG4). Exactly one of
/// the two shapes is valid: `create` with no `id`
/// (mint and retain a new session), or an `id` with
/// `create` false (resume the retained session of that
/// id). Any other combination is refused before
/// dispatch.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionSel {
    pub(crate) create: bool,
    pub(crate) id: Option<String>,
}

impl SessionSel {
    pub(crate) fn create() -> Self {
        Self {
            create: true,
            id: None,
        }
    }

    pub(crate) fn resume(id: String) -> Self {
        Self {
            create: false,
            id: Some(id),
        }
    }
}

/// A session the daemon retains between connections
/// (PG4): the executing session itself — history, turn
/// sequence, logger — plus when its last turn released,
/// which the idle TTL is measured from.
struct RetainedSession {
    session: Session,
    last_used: Instant,
    /// The C1 profile identity this session is bound
    /// to (D5/C1.5): fixed at creation from the
    /// resolved config. A resume resolves under this
    /// profile whatever the frontend's current
    /// assignment says; only an explicit conflicting
    /// per-invocation profile selection refuses.
    profile_name: String,
    /// Shell environment rules fixed when the session started. A resumed
    /// session keeps these even if the profile's allowlist later changes.
    shell_env_allow: Vec<String>,
    shell_env_credential_vars: Vec<std::ffi::OsString>,
}

impl RetainedSession {
    fn expired(&self, ttl: Duration) -> bool {
        self.last_used.elapsed() > ttl
    }
}

/// The daemon's retained sessions, keyed by session id.
/// The global execution slot serializes turns, so the
/// lock is never contended across a turn: a session is
/// taken out for its turn's duration and handed back
/// before the permit drops.
type SessionStore = Mutex<HashMap<String, RetainedSession>>;

const MAX_RETAINED_SESSIONS: usize = 64;
const DEFAULT_SESSION_TTL: Duration = Duration::from_secs(1800);

/// The idle TTL for retained sessions: the
/// `GEV_SESSION_TTL_SECS` startup override when it
/// parses as a positive integer, else the default.
fn session_ttl() -> Duration {
    match std::env::var("GEV_SESSION_TTL_SECS") {
        Ok(text) => match text.parse::<u64>() {
            Ok(secs) if secs > 0 => Duration::from_secs(secs),
            _ => DEFAULT_SESSION_TTL,
        },
        Err(_) => DEFAULT_SESSION_TTL,
    }
}

/// Drop every expired retained session (closure
/// semantics: each drop writes its `session_end`).
fn sweep_expired(store: &SessionStore, ttl: Duration) {
    let mut map = store.lock().unwrap();
    map.retain(|_, retained| !retained.expired(ttl));
}

/// A daemon-owned detached execution (PG5): the
/// turn's buffered event payloads in sequence order,
/// its consumer slot, and its completion record. The
/// executing thread appends; consumer pumps read.
struct Execution {
    state: Mutex<ExecState>,
    changed: Condvar,
    cancel: AtomicBool,
}

struct ExecState {
    /// Serialized `SessionEvent` payloads, in order;
    /// index + 1 is the event's sequence number.
    frames: Vec<Vec<u8>>,
    /// A consumer pump currently holds the consumer
    /// slot (at most one, contract D3).
    consumer: bool,
    /// The generation of the current consumer claim
    /// (amendment D5′): incremented at every claim, so
    /// a watcher belonging to an obsolete claim cannot
    /// detach a subsequent consumer.
    consumer_generation: u64,
    /// The attached consumer's connection ended; the
    /// pump observing this detaches (never cancels).
    consumer_gone: bool,
    /// The current consumer sent the collection
    /// acknowledgement (amendment D3′): it received
    /// `Released` and decided the outcome. Only then
    /// may a pump collect the record — never on
    /// socket writes alone.
    acked: bool,
    /// The release sequence has completed and the
    /// `Released` payload has been appended.
    completed: bool,
    completed_at: Option<Instant>,
    /// A consumer acknowledged collection after
    /// receiving the full stream; the registry entry
    /// is removed by that consumer and later attaches
    /// refuse as unknown.
    collected: bool,
}

impl Execution {
    fn new() -> Self {
        Self {
            state: Mutex::new(ExecState {
                frames: Vec::new(),
                consumer: true,
                consumer_generation: 1,
                consumer_gone: false,
                acked: false,
                completed: false,
                completed_at: None,
                collected: false,
            }),
            changed: Condvar::new(),
            cancel: AtomicBool::new(false),
        }
    }

    /// Claim the consumer slot for a new attach,
    /// returning its generation, or `None` when a
    /// consumer is attached or the record is
    /// collected. The caller holds no lock; claiming
    /// is atomic here.
    fn claim(&self) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        if state.consumer || state.collected {
            return None;
        }
        state.consumer = true;
        state.consumer_gone = false;
        state.acked = false;
        state.consumer_generation += 1;
        Some(state.consumer_generation)
    }

    /// Append one serialized event payload and wake
    /// any attached consumer.
    fn append(&self, payload: Vec<u8>) {
        self.state.lock().unwrap().frames.push(payload);
        self.changed.notify_all();
    }

    /// Mark the release sequence complete (the
    /// `Released` payload has already been appended).
    fn complete(&self) {
        let mut state = self.state.lock().unwrap();
        state.completed = true;
        state.completed_at = Some(Instant::now());
        drop(state);
        self.changed.notify_all();
    }

    /// The attached consumer's connection ended: wake
    /// its pump so it detaches. Only the watcher of
    /// the CURRENT consumer generation may report
    /// this (amendment D5′): an obsolete watcher's
    /// late report must not detach a subsequent
    /// consumer. A consumer that already acknowledged
    /// collection has nothing to detach.
    fn note_consumer_gone(&self, generation: u64) {
        let mut state = self.state.lock().unwrap();
        if state.consumer
            && state.consumer_generation == generation
            && !state.acked
        {
            state.consumer_gone = true;
            drop(state);
            self.changed.notify_all();
        }
    }

    /// The consumer of the given generation sent the
    /// collection acknowledgement (amendment D3′):
    /// wake its pump so it can collect the record.
    fn note_ack(&self, generation: u64) {
        let mut state = self.state.lock().unwrap();
        if state.consumer_generation == generation {
            state.acked = true;
            drop(state);
            self.changed.notify_all();
        }
    }

    /// A completed record expires under the session
    /// TTL measured from completion; a running
    /// execution never expires.
    fn expired(&self, ttl: Duration) -> bool {
        let state = self.state.lock().unwrap();
        state.completed
            && state
                .completed_at
                .is_some_and(|at| at.elapsed() > ttl)
    }
}

/// Detached executions by turn id. The global
/// execution slot serializes dispatch, so at most one
/// entry is ever running; the rest are completed
/// records awaiting collection or expiry.
type ExecRegistry = Mutex<HashMap<String, Arc<Execution>>>;

const MAX_EXECUTIONS: usize = 64;

/// Drop every expired completed execution record.
fn sweep_executions(registry: &ExecRegistry, ttl: Duration) {
    registry
        .lock()
        .unwrap()
        .retain(|_, exec| !exec.expired(ttl));
}

/// The document acquisition outputs the executing runtime needs to
/// assemble the first message under its own resolved context policy:
/// the document's identity fields and the rendered view the client
/// derived from its snapshot. The policy choice itself — which builder,
/// which combination — happens in the daemon; no pre-assembled message
/// crosses IPC.
#[derive(Serialize, Deserialize)]
struct Assembly {
    name: String,
    lang: String,
    header: String,
    view_text: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    lines: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct SessionEvent {
    session_id: String,
    turn_id: String,
    sequence: u64,
    event: Event,
}

/// The executing session supplies the event identities,
/// independently of IPC framing: the sequence is created
/// with the connection's session id and the pending
/// turn's identity, and the driver — whose session
/// adopted the same id — confirms the turn identity
/// once it exists. Every event on the connection
/// carries the one session identity and the turn
/// identity of the turn it belongs to (PG3).
struct EventSequence {
    session_id: String,
    turn_id: String,
    next: u64,
}

impl EventSequence {
    fn new(session_id: String) -> Self {
        Self {
            turn_id: format!("{session_id}/1"),
            session_id,
            next: 1,
        }
    }

    fn write(&mut self, stream: &mut impl Write, event: Event) -> io::Result<()> {
        let payload = self.build(event)?;
        write_frame_bytes(stream, &payload)
    }

    /// Serialize the next event in this sequence
    /// without writing it anywhere (PG5: a detached
    /// execution buffers its events for replay; the
    /// payload bytes are the frame body verbatim, so a
    /// replay is byte-identical to the live stream).
    fn build(&mut self, event: Event) -> io::Result<Vec<u8>> {
        let payload = serde_json::to_vec(&SessionEvent {
            session_id: self.session_id.clone(),
            turn_id: self.turn_id.clone(),
            sequence: self.next,
            event,
        })?;
        self.next += 1;
        Ok(payload)
    }
}

fn write_frame(stream: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    write_frame_bytes(stream, &bytes)
}

/// Write one length-prefixed frame from a serialized
/// payload (the frame body `write_frame` produces).
fn write_frame_bytes(stream: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_FRAME {
        return Err(invalid("AI daemon message exceeds the 64 MiB frame limit"));
    }
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(bytes)
}

fn read_frame<T: DeserializeOwned>(stream: &mut impl Read) -> io::Result<T> {
    let bytes = read_frame_bytes(stream)?;
    serde_json::from_slice(&bytes).map_err(io::Error::from)
}

fn read_frame_bytes(stream: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut header = [0; 4];
    stream.read_exact(&mut header)?;
    let length = u32::from_be_bytes(header) as usize;
    if length == 0 || length > MAX_FRAME {
        return Err(invalid("invalid AI daemon frame length"));
    }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Arm the IO timeouts on a freshly connected stream,
/// best-effort. macOS rejects SO_RCVTIMEO/SO_SNDTIMEO
/// on a peer-closed socket with EINVAL, and the daemon
/// answers Busy then closes immediately — so a client
/// that loses that race must still read the Busy frame
/// already in its buffer instead of failing with
/// "Invalid argument (os error 22)". Returns whether
/// the read timeout is armed; when it is not, the
/// admission read falls back to a deadline poll so the
/// wait stays bounded either way.
fn arm_io_timeouts(stream: &mut local::Stream) -> bool {
    let read_armed = stream.set_read_timeout(Some(IO_TIMEOUT)).is_ok();
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    read_armed
}

/// Read the admission frame with a bounded wait even
/// when arming the socket read timeout failed.
fn read_admission(stream: &mut local::Stream, read_armed: bool) -> io::Result<Admission> {
    read_admission_within(stream, read_armed, IO_TIMEOUT)
}

fn read_admission_within(
    stream: &mut local::Stream,
    read_armed: bool,
    timeout: Duration,
) -> io::Result<Admission> {
    if read_armed {
        return read_frame(stream);
    }
    #[cfg(unix)]
    {
        // Deadline poll over a nonblocking socket: the
        // peer has usually already sent Busy and closed,
        // so this returns at once; a silent peer times
        // out at IO_TIMEOUT instead of hanging forever.
        stream.set_nonblocking(true)?;
        let deadline = std::time::Instant::now() + timeout;
        let mut buffer: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        let result = loop {
            if buffer.len() >= 4 {
                let length = u32::from_be_bytes(buffer[..4].try_into().unwrap()) as usize;
                if length == 0 || length > MAX_FRAME {
                    break Err(invalid("invalid AI daemon frame length"));
                }
                if buffer.len() >= 4 + length {
                    break serde_json::from_slice(&buffer[4..4 + length]).map_err(io::Error::from);
                }
            }
            match stream.read(&mut chunk) {
                Ok(0) => {
                    break Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "AI daemon closed before admission",
                    ))
                }
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        break Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "AI daemon did not answer admission",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => break Err(error),
            }
        };
        let _ = stream.set_nonblocking(false);
        result
    }
    #[cfg(not(unix))]
    {
        // The Windows stream stores timeouts on the
        // handle wrapper; arming cannot fail there.
        let _ = timeout;
        read_frame(stream)
    }
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

pub(crate) fn report_error(error: io::Error) -> i32 {
    eprintln!("gev: AI daemon: {error}");
    1
}

fn config_root(path: &Path) -> io::Result<PathBuf> {
    path.parent()
        .ok_or_else(|| invalid("no AI configuration root"))?
        .canonicalize()
}

fn endpoint_key(root: &Path) -> String {
    sha256_hex(root.as_os_str().as_encoded_bytes())[..24].to_string()
}

/// The control endpoint's key (PG5): derived from the
/// same config root, distinctly from the ask endpoint,
/// so attach/cancel clients find the same daemon.
fn control_endpoint_key(root: &Path) -> String {
    let mut bytes = root.as_os_str().as_encoded_bytes().to_vec();
    bytes.extend_from_slice(b"|gev-control");
    sha256_hex(&bytes)[..24].to_string()
}

// ---------------------------------------------------------------------
// PG6: daemon process lifecycle (contracts L1–L8 in
// tasks/2026-12-13-pg6-daemon-lifecycle.md)
// ---------------------------------------------------------------------

/// The daemon's ONE synchronized lifecycle state
/// (PG6 corrective contract L6''): a mutex-guarded
/// phase shared by execution admission, shutdown and
/// status. The execution permit is issued only by an
/// atomic transition of this state, and shutdown is
/// claimed only by an atomic transition of the same
/// state, so dispatch and shutdown are mutually
/// exclusive by construction — no interleaving of
/// separate flag loads/stores can admit an execution
/// after shutdown commits, and no shutdown can commit
/// while a permit is outstanding.
struct Lifecycle {
    phase: Mutex<Phase>,
    jobs: std::sync::Weak<jobs::Queue>,
    #[cfg(test)]
    admission_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    admission_attempts: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    execution_check_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    execution_checks: std::sync::atomic::AtomicUsize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Accepting { busy: bool },
    ShuttingDown,
}

enum ShutdownClaim {
    Claimed,
    Busy,
    PlayingSound,
    Already,
}

impl Lifecycle {
    fn new() -> Self {
        Lifecycle {
            phase: Mutex::new(Phase::Accepting { busy: false }),
            jobs: std::sync::Weak::new(),
            #[cfg(test)]
            admission_hook: Mutex::new(None),
            #[cfg(test)]
            admission_attempts: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            execution_check_hook: Mutex::new(None),
            #[cfg(test)]
            execution_checks: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn with_jobs(jobs: &Arc<jobs::Queue>) -> Self {
        Self { jobs: Arc::downgrade(jobs), ..Self::new() }
    }

    /// Issue the execution permit by atomic
    /// transition; `None` when an execution already
    /// holds it or shutdown has been claimed (both
    /// are answered Busy at admission).
    fn try_admit(self: &Arc<Self>) -> Option<Permit> {
        #[cfg(test)]
        {
            self.admission_attempts.fetch_add(1, Ordering::SeqCst);
            let hook = self.admission_hook.lock().unwrap().take();
            if let Some(hook) = hook {
                hook();
            }
        }
        let mut phase = self.phase.lock().unwrap();
        match *phase {
            Phase::Accepting { busy: false } => {
                *phase = Phase::Accepting { busy: true };
                Some(Permit(Arc::clone(self)))
            }
            _ => None,
        }
    }

    /// Claim shutdown by atomic transition of the
    /// same state admission uses: busy refuses with
    /// the state unchanged; a second claim reports
    /// `Already`; only an idle Accepting state moves
    /// to ShuttingDown.
    fn claim_shutdown(&self) -> ShutdownClaim {
        let mut phase = self.phase.lock().unwrap();
        match *phase {
            Phase::ShuttingDown => ShutdownClaim::Already,
            Phase::Accepting { busy: true } => ShutdownClaim::Busy,
            Phase::Accepting { busy: false } => {
                *phase = Phase::ShuttingDown;
                ShutdownClaim::Claimed
            }
        }
    }

    fn execution_active(&self) -> bool {
        #[cfg(test)]
        {
            self.execution_checks.fetch_add(1, Ordering::SeqCst);
            let hook = self.execution_check_hook.lock().unwrap().take();
            if let Some(hook) = hook {
                hook();
            }
        }
        matches!(
            *self.phase.lock().unwrap(),
            Phase::Accepting { busy: true }
        )
    }

    /// Release the permit: the same state transitions
    /// back to not-busy. In ShuttingDown there is
    /// nothing to release into (the process is
    /// exiting); the transition is a no-op there.
    fn release(&self) {
        let mut phase = self.phase.lock().unwrap();
        if let Phase::Accepting { busy } = &mut *phase {
            *busy = false;
        }
        // The scheduler takes the registry lock before checking admission.
        drop(phase);
        if let Some(queue) = self.jobs.upgrade() {
            queue.wake_scheduler();
        }
    }
}

#[cfg(test)]
impl Lifecycle {
    fn set_admission_hook(&self, hook: impl FnOnce() + Send + 'static) {
        *self.admission_hook.lock().unwrap() = Some(Box::new(hook));
    }

    fn admission_attempts(&self) -> usize {
        self.admission_attempts.load(Ordering::SeqCst)
    }

    fn set_execution_check_hook(&self, hook: impl FnOnce() + Send + 'static) {
        *self.execution_check_hook.lock().unwrap() = Some(Box::new(hook));
    }

    fn clear_execution_check_hook(&self) {
        self.execution_check_hook.lock().unwrap().take();
    }

    fn execution_checks(&self) -> usize {
        self.execution_checks.load(Ordering::SeqCst)
    }
}

/// Shared daemon state for the PG6 lifecycle
/// operations: identity, start instant, and the one
/// synchronized lifecycle state (L6'') that admission,
/// shutdown and status all share.
struct DaemonState {
    pid: u32,
    instance: String,
    started: Instant,
    started_unix: u64,
    root: PathBuf,
    lifecycle: Arc<Lifecycle>,
    jobs: Arc<jobs::Queue>,
}

impl DaemonState {
    fn status(&self) -> DaemonStatus {
        DaemonStatus {
            pid: self.pid,
            instance: self.instance.clone(),
            uptime_secs: self.started.elapsed().as_secs(),
            version: VERSION,
            config_root: self.root.to_string_lossy().into_owned(),
            busy: self.lifecycle.execution_active(),
        }
    }
}

/// The status a live daemon reports about itself
/// (L4), also the shape persisted in the metadata
/// file in part (L1).
#[derive(Clone, Serialize, Deserialize)]
struct DaemonStatus {
    pid: u32,
    instance: String,
    uptime_secs: u64,
    version: u16,
    config_root: String,
    busy: bool,
}

/// The on-disk process metadata (L1): written by the
/// daemon itself after both endpoints are bound.
#[derive(Clone, Serialize, Deserialize)]
struct DaemonMetadata {
    pid: u32,
    instance: String,
    started_unix: u64,
    version: u16,
    config_root: String,
}

fn metadata_path(root: &Path) -> PathBuf {
    root.join("daemon.json")
}

fn log_path(root: &Path) -> PathBuf {
    root.join("daemon.log")
}

// Foreground daemons can publish metadata while the launcher lock is held.
fn lock_metadata(root: &Path) -> io::Result<gev_ai::persist::LockGuard> {
    gev_ai::persist::acquire_lock_guard(&metadata_path(root), IO_TIMEOUT)
        .map_err(|error| io::Error::other(format!("cannot lock daemon metadata: {error}")))
}

fn write_metadata(root: &Path, metadata: &DaemonMetadata) -> io::Result<()> {
    let _lock = lock_metadata(root)?;
    let temp = root.join(format!(".daemon.json.tmp-{}", metadata.pid));
    let result = std::fs::write(&temp, serde_json::to_vec_pretty(metadata)?)
        .and_then(|()| std::fs::rename(&temp, metadata_path(root)));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn read_metadata(root: &Path) -> Option<DaemonMetadata> {
    let bytes = std::fs::read(metadata_path(root)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn remove_metadata(root: &Path) {
    let _ = std::fs::remove_file(metadata_path(root));
}

/// Is `pid` a process that exists AND has not
/// terminated (PG6 corrective contract L6')? Used
/// only together with the instance id and the control
/// endpoint (L1) — never as identification on its
/// own, and never as PID existence alone: a zombie
/// (Unix) or a terminated process object (Windows)
/// counts as NOT running.
#[cfg(unix)]
fn process_running(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: signal 0 performs error checking only.
    let exists = (unsafe { libc::kill(pid as libc::pid_t, 0) } == 0)
        || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    if !exists {
        return false;
    }
    // L6': existence is not running — a terminated but
    // unreaped process (a zombie) still answers
    // signal 0. Linux exposes the state in /proc.
    #[cfg(target_os = "linux")]
    {
        if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            // The state is the first field after the
            // parenthesised comm, which may itself
            // contain parentheses — anchor on the LAST
            // closing parenthesis.
            if let Some(close) = stat.rfind(')') {
                let state = stat[close + 1..].trim_start().chars().next();
                return !matches!(state, Some('Z') | Some('X'));
            }
        }
        // /proc unreadable (e.g. hidepid): fall back to
        // the existence answer rather than inventing
        // a termination.
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        // No /proc on macOS: `ps` reports the same
        // state distinction (Z = zombie).
        let output = std::process::Command::new("/bin/ps")
            .args(["-o", "state=", "-p", &pid.to_string()])
            .output();
        return match output {
            Ok(out) if out.status.success() => {
                !String::from_utf8_lossy(&out.stdout).trim_start().starts_with('Z')
            }
            Ok(_) => false,
            Err(_) => true,
        };
    }
    #[allow(unreachable_code)]
    true
}

#[cfg(windows)]
fn process_running(pid: u32) -> bool {
    use std::os::windows::io::FromRawHandle as _;
    if pid == 0 {
        return false;
    }
    // SAFETY: a read-only process query with an owned
    // result handle, closed on drop.
    let handle = unsafe {
        windows_sys::Win32::System::Threading::OpenProcess(
            windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return false;
    }
    let owned = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle) };
    // L6': the process OBJECT persists while any
    // handle is open, terminated or not — running
    // means the exit code is still STILL_ACTIVE
    // (259).
    let mut exit_code: u32 = 0;
    let ok = unsafe {
        windows_sys::Win32::System::Threading::GetExitCodeProcess(handle, &mut exit_code)
    };
    drop(owned);
    ok != 0 && exit_code == 259
}

#[cfg(not(any(unix, windows)))]
fn process_running(_pid: u32) -> bool {
    false
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The config root the lifecycle commands operate on
/// (the same resolution `serve()` uses), when it can
/// be resolved and exists.
fn config_path() -> io::Result<PathBuf> {
    gev_ai::paths::config_file_path_with(&crate::env_get, "ai.toml")
        .ok_or_else(|| invalid("no AI configuration root"))
}

fn lifecycle_root() -> io::Result<PathBuf> {
    config_root(&config_path()?)
}

/// Connect to the control endpoint for an explicit
/// root (the lifecycle commands' form of
/// `connect_control`).
fn connect_control_for(root: &Path) -> io::Result<local::Stream> {
    #[allow(unused_mut)] // Windows stores the timeouts on this handle wrapper.
    let mut stream = local::connect(&control_endpoint_key(root))?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    Ok(stream)
}

/// What a status query to the control endpoint found
/// (L1/L4, classification per corrective contract
/// L3'(d)): "stopped"/"not running" may only be
/// reported for NotRunning — a daemon that is present
/// but incompatible or silent is never misreported as
/// absent.
enum DaemonQuery {
    Running(DaemonStatus),
    /// A daemon answers the endpoint but predates the
    /// PG6 status operation (protocol v7).
    OldDaemon,
    /// A daemon answered with a protocol-version
    /// refusal: present, but not this protocol.
    Incompatible,
    /// The endpoint accepted a connection but did not
    /// produce a usable answer (timeout or an
    /// unreadable reply): presence is uncertain, and
    /// absence must not be asserted.
    Unresponsive,
    Busy,
    Unavailable(io::Error),
    NotRunning,
}

fn endpoint_absent(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
        || (cfg!(unix) && error.kind() == io::ErrorKind::ConnectionRefused)
}

fn classify_status_connect_error(error: io::Error) -> DaemonQuery {
    if endpoint_absent(&error) {
        return DaemonQuery::NotRunning;
    }
    match error.kind() {
        io::ErrorKind::WouldBlock => DaemonQuery::Busy,
        io::ErrorKind::ConnectionAborted
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::NotConnected
        | io::ErrorKind::TimedOut => DaemonQuery::Unresponsive,
        _ => DaemonQuery::Unavailable(error),
    }
}

fn query_status(root: &Path) -> DaemonQuery {
    query_status_until(root, Instant::now() + 2 * IO_TIMEOUT)
}

fn query_status_until(root: &Path, deadline: Instant) -> DaemonQuery {
    let mut stream = match local::connect(&control_endpoint_key(root)) {
        Ok(stream) => stream,
        Err(error) => return classify_status_connect_error(error),
    };
    let remaining = || {
        Some(deadline.saturating_duration_since(Instant::now())
            .clamp(Duration::from_millis(1), IO_TIMEOUT))
    };
    let frame = serde_json::json!({ "version": VERSION, "daemon_status": true });
    if stream.set_write_timeout(remaining()).is_err()
        || write_frame(&mut stream, &frame).is_err()
        || stream.set_read_timeout(remaining()).is_err()
    {
        return DaemonQuery::Unresponsive;
    }
    read_status_reply(&mut stream)
}

fn read_status_reply(stream: &mut impl Read) -> DaemonQuery {
    match read_frame(stream) {
        Ok(reply) => classify_status_reply(reply),
        Err(_) => DaemonQuery::Unresponsive,
    }
}

fn classify_status_reply(reply: serde_json::Value) -> DaemonQuery {
    if let Some(status) = reply.get("status") {
        return match serde_json::from_value::<DaemonStatus>(status.clone()) {
            Ok(status) if status.version == VERSION => DaemonQuery::Running(status),
            Ok(_) => DaemonQuery::Incompatible,
            Err(_) => DaemonQuery::Unresponsive,
        };
    }
    match reply.get("error").and_then(serde_json::Value::as_str) {
        Some("invalid AI daemon control request") => DaemonQuery::OldDaemon,
        Some("incompatible AI daemon protocol version") => DaemonQuery::Incompatible,
        _ => DaemonQuery::Unresponsive,
    }
}

/// The metadata-mismatch note (L3'(c)): when readable
/// metadata disagrees with the endpoint's own answer,
/// the endpoint is authoritative and the disagreement
/// is said out loud. Returns the note, if any.
fn metadata_mismatch_note(root: &Path, status: &DaemonStatus) -> Option<String> {
    let metadata = read_metadata(root)?;
    if metadata.pid != status.pid || metadata.instance != status.instance {
        Some(format!(
            "note: daemon metadata disagrees (it names pid {}); the endpoint daemon (pid {}) is authoritative",
            metadata.pid, status.pid
        ))
    } else {
        None
    }
}

/// If metadata exists but its daemon is not the one
/// answering (the NotRunning path establishes that),
/// classify it: a dead pid is provably stale and is
/// removed; a live pid with no answering endpoint is
/// reported as uncertain and left in place (L1).
/// Returns a note for the caller's output, if any.
fn report_stale_metadata(root: &Path) -> Option<String> {
    read_metadata(root)?;
    let _lock = launcher_lock(root).ok()?;
    if matches!(query_status(root), DaemonQuery::NotRunning) {
        stale_metadata_note(root)
    } else {
        None
    }
}

fn stale_metadata_note(root: &Path) -> Option<String> {
    read_metadata(root)?;
    let _lock = lock_metadata(root).ok()?;
    let metadata = read_metadata(root)?;
    if process_running(metadata.pid) {
        Some(format!(
            "note: daemon metadata names pid {} but its endpoint does not answer; leaving the metadata in place",
            metadata.pid
        ))
    } else {
        remove_metadata(root);
        Some(format!(
            "note: removed stale daemon metadata (pid {} is not running)",
            metadata.pid
        ))
    }
}

const LIFECYCLE_BOUND: Duration = Duration::from_secs(10);

/// `gev daemon …` (PG6): the lifecycle command
/// surface. Each subcommand takes no further
/// arguments; anything else is a usage error.
pub(crate) fn daemon_command(args: &[std::ffi::OsString]) -> i32 {
    let sub = args.first().and_then(|arg| arg.to_str());
    match (sub, args.len()) {
        (Some("start"), 1) => daemon_start(),
        (Some("stop"), 1) => daemon_stop(),
        (Some("restart"), 1) => daemon_restart(),
        (Some("status"), 1) => daemon_status(),
        (Some("logs"), 1) => daemon_logs(),
        _ => {
            eprintln!("Usage: gev daemon start|stop|restart|status|logs");
            2
        }
    }
}

fn daemon_status() -> i32 {
    let root = match lifecycle_root() {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            println!("gev daemon: stopped (no configuration root)");
            return 1;
        }
        Err(error) => return report_error(error),
    };
    match query_status(&root) {
        DaemonQuery::Running(status) => {
            println!("gev daemon: running");
            println!("  pid: {}", status.pid);
            println!("  uptime: {}s", status.uptime_secs);
            println!("  protocol: {}", status.version);
            println!("  config root: {}", status.config_root);
            println!(
                "  execution: {}",
                if status.busy { "active" } else { "idle" }
            );
            if let Some(note) = metadata_mismatch_note(&root, &status) {
                println!("  {note}");
            }
            0
        }
        DaemonQuery::OldDaemon => {
            println!(
                "gev daemon: running (pre-PG6 daemon without a status operation; restart it to manage it)"
            );
            println!("  config root: {}", root.display());
            0
        }
        DaemonQuery::Incompatible => {
            println!(
                "gev daemon: running (incompatible daemon — it speaks a different protocol and refused this protocol's status request; only the gev version that started it can manage it: stop it with that version's `gev daemon stop`, then start this version's daemon)"
            );
            println!("  config root: {}", root.display());
            1
        }
        DaemonQuery::Unresponsive => {
            println!(
                "gev daemon: not responding (the endpoint accepts connections but does not answer; a daemon may be running but unresponsive — not reported as stopped)"
            );
            println!("  config root: {}", root.display());
            1
        }
        DaemonQuery::Busy => report_error(control_busy()),
        DaemonQuery::Unavailable(error) => report_error(error),
        DaemonQuery::NotRunning => {
            println!("gev daemon: stopped");
            if let Some(note) = report_stale_metadata(&root) {
                println!("  {note}");
            }
            1
        }
    }
}

fn daemon_logs() -> i32 {
    let root = match lifecycle_root() {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            eprintln!("gev: no daemon log (no configuration root)");
            return 1;
        }
        Err(error) => return report_error(error),
    };
    // L5': the log must be a regular file, and it is
    // streamed in chunks — memory never grows with
    // log size (rotation remains deferred).
    let path = log_path(&root);
    match std::fs::metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            eprintln!("gev: the daemon log at {} is not a regular file", path.display());
            return 1;
        }
        Err(_) => {
            eprintln!("gev: no daemon log yet at {}", path.display());
            return 1;
        }
    }
    match std::fs::File::open(&path) {
        Ok(mut file) => {
            let stdout = io::stdout();
            let mut lock = stdout.lock();
            match io::copy(&mut file, &mut lock) {
                Ok(_) => 0,
                Err(error) => {
                    eprintln!("gev: daemon logs: {error}");
                    1
                }
            }
        }
        Err(error) => {
            eprintln!("gev: daemon logs: {error}");
            1
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StartMode {
    Manual,
    EnsureRunning,
}

fn daemon_start() -> i32 {
    match config_path().and_then(|path| start_daemon(&path, StartMode::Manual)) {
        Ok(status) => {
            println!(
                "gev: AI daemon started (pid {}, config root {})",
                status.pid, status.config_root
            );
            0
        }
        Err(error) => {
            eprintln!("gev: daemon start: {error}");
            1
        }
    }
}

fn startup_root(path: &Path) -> io::Result<PathBuf> {
    match config_root(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let dir = path.parent().ok_or_else(|| invalid("no AI configuration root"))?;
            std::fs::create_dir_all(dir)?;
            config_root(path)
        }
        result => result,
    }
}

fn launcher_lock(root: &Path) -> io::Result<gev_ai::persist::LockGuard> {
    gev_ai::persist::acquire_lock_guard(&root.join("daemon-start"), LIFECYCLE_BOUND)
        .map_err(|error| io::Error::other(format!("cannot lock the daemon launcher: {error}")))
}

fn control_busy() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "the AI daemon control endpoint is busy")
}

fn incompatible_daemon() -> io::Error {
    invalid(
        "an incompatible AI daemon is already running for this config root; \
         stop it with the gev version that started it (that version's `gev daemon stop`), \
         then start this version's daemon",
    )
}

fn existing_daemon(status: DaemonStatus, mode: StartMode) -> io::Result<DaemonStatus> {
    match mode {
        StartMode::EnsureRunning => Ok(status),
        StartMode::Manual => Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            format!("an AI daemon is already running for this config root (pid {})", status.pid),
        )),
    }
}

fn metadata_matches(root: &Path, status: &DaemonStatus) -> bool {
    status.config_root == root.to_string_lossy()
        && read_metadata(root).is_some_and(|metadata| {
            metadata.pid == status.pid
                && metadata.instance == status.instance
                && metadata.version == status.version
                && metadata.config_root == status.config_root
        })
}

fn start_daemon(path: &Path, mode: StartMode) -> io::Result<DaemonStatus> {
    let root = startup_root(path)?;
    let _lock = launcher_lock(&root)?;
    match query_status(&root) {
        DaemonQuery::Running(status) => {
            if mode == StartMode::Manual || metadata_matches(&root, &status) {
                return existing_daemon(status, mode);
            }
            return Err(invalid("the running AI daemon does not match its metadata"));
        }
        DaemonQuery::OldDaemon | DaemonQuery::Incompatible => return Err(incompatible_daemon()),
        DaemonQuery::Unresponsive => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the AI daemon control endpoint does not answer",
            ));
        }
        DaemonQuery::Busy => return Err(control_busy()),
        DaemonQuery::Unavailable(error) => return Err(error),
        DaemonQuery::NotRunning => {
            let _ = stale_metadata_note(&root);
        }
    }

    let mut child = launch_daemon(&root)?;
    let child_pid = child.id();
    let ready = await_daemon(&root, &mut child);
    if ready.as_ref().is_ok_and(|status| status.pid == child_pid) {
        return ready;
    }

    // A foreground daemon can win the transport bind while we hold the
    // launcher lock. Clean up only our child before accepting the winner.
    let _ = child.kill();
    if child.wait().is_ok() {
        if let Ok(_lock) = lock_metadata(&root) {
            if read_metadata(&root).is_some_and(|metadata| {
                metadata.pid == child_pid
                    && metadata.version == VERSION
                    && metadata.config_root == root.to_string_lossy()
            }) {
                remove_metadata(&root);
            }
            let _ = std::fs::remove_file(root.join(format!(".daemon.json.tmp-{child_pid}")));
        }
    }
    existing_daemon(ready?, mode)
}

fn launch_daemon(root: &Path) -> io::Result<std::process::Child> {
    let log_path = log_path(root);
    match std::fs::metadata(&log_path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            return Err(invalid(&format!(
                "the daemon log at {} is not a regular file",
                log_path.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match std::fs::symlink_metadata(&log_path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(error),
            }
        }
        Err(error) => return Err(error),
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    let log_err = log.try_clone()?;
    let exe = std::env::current_exe()?;
    // L2' (Windows): clear the inherit flag on this
    // process's standard handles before spawning, so
    // the daemon cannot inherit them. Without this, a
    // start process whose output is captured through
    // pipes (a test harness, CI) hands the daemon the
    // write ends of those pipes, and the parent's
    // read-for-exit never sees EOF while the daemon
    // lives — the invoking command appears to hang
    // inside `daemon start` itself (the suspected
    // primary path of the E1 B4 Windows CI hang).
    #[cfg(windows)]
    {
        // SAFETY: handle queries/flag updates on this
        // process's own standard handles only.
        unsafe {
            use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
            use windows_sys::Win32::System::Console::{
                GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
            };
            for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                let handle = GetStdHandle(which);
                if !handle.is_null() && handle != -1isize as *mut std::ffi::c_void {
                    SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
    }
    let mut command = std::process::Command::new(exe);
    command
        .arg("--serve-ai")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(log_err));
    // Detachment (L2): the child must survive its
    // launching terminal. Unix: a new session via
    // setsid in pre_exec. Windows: a detached process
    // with its own process group and no console.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // SAFETY: setsid has no preconditions; the
        // closure runs in the child before exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn()
}

fn await_daemon(root: &Path, child: &mut std::process::Child) -> io::Result<DaemonStatus> {
    let deadline = Instant::now() + LIFECYCLE_BOUND;
    loop {
        let exited = child.try_wait()?;
        match query_status_until(root, deadline) {
            DaemonQuery::Running(status)
                if metadata_matches(root, &status)
                    && (status.pid != child.id() || exited.is_none()) =>
            {
                return Ok(status);
            }
            DaemonQuery::OldDaemon | DaemonQuery::Incompatible => return Err(incompatible_daemon()),
            DaemonQuery::Unavailable(error) => return Err(error),
            _ => {}
        }
        if Instant::now() >= deadline {
            let reason = match exited {
                Some(exit) => format!("the daemon exited during startup ({exit})"),
                None => format!("the daemon did not confirm readiness within {}s", LIFECYCLE_BOUND.as_secs()),
            };
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{reason}; daemon log tail:\n{}", log_tail(root)),
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The bounded log tail for startup diagnostics
/// (L5'): at most the last 8 KiB, read by seeking from
/// the end, and only from a regular file — a device
/// or fifo named `daemon.log` is never read (an
/// unbounded read there could block or grow without
/// limit).
fn log_tail(root: &Path) -> String {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let path = log_path(root);
    let Ok(meta) = std::fs::metadata(&path) else {
        return "  (no daemon log)\n".to_string();
    };
    if !meta.is_file() {
        return "  (the daemon log is not a regular file)\n".to_string();
    }
    let Ok(mut file) = std::fs::File::open(&path) else {
        return "  (no daemon log)\n".to_string();
    };
    const TAIL_BYTES: u64 = 8192;
    let start = meta.len().saturating_sub(TAIL_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return "  (the daemon log could not be read)\n".to_string();
    }
    let mut bytes = Vec::new();
    if file
        .take(TAIL_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return "  (the daemon log could not be read)\n".to_string();
    }
    let tail = String::from_utf8_lossy(&bytes).into_owned();
    if tail.is_empty() {
        "  (daemon log is empty)\n".to_string()
    } else {
        tail
    }
}

/// Ask the daemon to shut down (L6) and confirm it
/// is gone. Returns 0 only on a confirmed stop.
fn daemon_stop() -> i32 {
    let root = match lifecycle_root() {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            eprintln!("gev: daemon stop: the AI daemon is not running (no configuration root)");
            return 1;
        }
        Err(error) => return report_error(error),
    };
    let status = match query_status(&root) {
        DaemonQuery::Running(status) => status,
        DaemonQuery::OldDaemon => {
            eprintln!(
                "gev: daemon stop: the running daemon predates PG6 and has no shutdown operation, so no gev version can stop it over this endpoint; nothing was stopped"
            );
            return 1;
        }
        DaemonQuery::Incompatible => {
            eprintln!(
                "gev: daemon stop: the running daemon is protocol-incompatible with this gev and cannot be shut down by it. Stop it with the gev version that started it (that version's `gev daemon stop` matches the running protocol), then run this gev; nothing was stopped"
            );
            return 1;
        }
        DaemonQuery::Unresponsive => {
            eprintln!(
                "gev: daemon stop: the daemon endpoint does not answer, so nothing was stopped; the daemon may be running but unresponsive"
            );
            return 1;
        }
        DaemonQuery::Busy => return report_error(control_busy()),
        DaemonQuery::Unavailable(error) => return report_error(error),
        DaemonQuery::NotRunning => {
            eprintln!("gev: daemon stop: the AI daemon is not running");
            if let Some(note) = report_stale_metadata(&root) {
                eprintln!("  {note}");
            }
            return 1;
        }
    };
    let mut stream = match connect_control_for(&root) {
        Ok(stream) => stream,
        Err(error) => return report_error(error),
    };
    let frame = serde_json::json!({ "version": VERSION, "daemon_shutdown": true });
    if let Err(error) = write_frame(&mut stream, &frame) {
        return report_error(error);
    }
    let reply: serde_json::Value = match read_frame(&mut stream) {
        Ok(reply) => reply,
        Err(error) => return report_error(error),
    };
    if let Some(reason) = reply.get("error").and_then(serde_json::Value::as_str) {
        eprintln!("gev: daemon stop: {reason}");
        return 1;
    }
    let sessions = reply
        .get("retained_sessions")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let executions = reply
        .get("uncollected_executions")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let pending_jobs = reply
        .get("retained_pending_jobs")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    // Bounded confirmation: the endpoint stops
    // answering and the process is no longer running
    // (L6/L6' — termination-aware, so a zombie whose
    // parent has not reaped it still confirms: the
    // daemon HAS exited).
    let deadline = Instant::now() + LIFECYCLE_BOUND;
    loop {
        let gone = matches!(query_status(&root), DaemonQuery::NotRunning)
            && !process_running(status.pid);
        if gone {
            if read_metadata(&root).is_some() {
                let _ = report_stale_metadata(&root);
            }
            println!(
                "gev: AI daemon stopped (pid {}; discarded {sessions} retained session(s), {executions} uncollected execution record(s); retained {pending_jobs} pending job(s))",
                status.pid
            );
            return 0;
        }
        if Instant::now() >= deadline {
            eprintln!(
                "gev: daemon stop: the daemon accepted shutdown but was still running after {}s",
                LIFECYCLE_BOUND.as_secs()
            );
            return 1;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn daemon_restart() -> i32 {
    // Stop only when something is running; a refusal
    // (e.g. an active execution) stops the restart
    // too. The start below inherits this process's
    // environment, as every start does (L2).
    match lifecycle_root() {
        Ok(root) if matches!(query_status(&root), DaemonQuery::NotRunning) => {}
        Ok(_) => {
            let code = daemon_stop();
            if code != 0 {
                return code;
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return report_error(error),
    }
    daemon_start()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ask(
    turn: &Turn,
    selection: &Selection,
    system_prompt: &str,
    ai_path: &Path,
    log: bool,
    log_dir: Option<&str>,
    session: Option<SessionSel>,
    detach: bool,
) -> Result<String, i32> {
    ask_over_ipc(
        turn,
        selection,
        system_prompt,
        ai_path,
        log,
        log_dir,
        session,
        detach,
    )
    .map_err(report_error)?
}

#[allow(clippy::too_many_arguments)]
fn ask_over_ipc(
    turn: &Turn,
    selection: &Selection,
    system_prompt: &str,
    ai_path: &Path,
    log: bool,
    log_dir: Option<&str>,
    session: Option<SessionSel>,
    detach: bool,
) -> io::Result<Result<String, i32>> {
    let wake = session.as_ref().is_none_or(|selection| selection.create);
    let mut stream = connect_request_endpoint(ai_path, endpoint_key, wake)?;
    admit_request(&mut stream)?;
    let logging = LogSetting::resolve(log, log_dir).unwrap_or_else(|error| {
        eprintln!("gev: --log: {error} — asking without logging");
        LogSetting::Off
    });
    let (allowlist, credential_vars) =
        crate::prepare::shell_scope::daemon_client_filter_policy(ai_path, selection);
    let request = request_from_turn_filtered(
        turn,
        selection,
        system_prompt,
        logging,
        session,
        detach,
        &allowlist,
        &credential_vars,
    );
    write_frame(&mut stream, &request)?;
    // The environment snapshot is no longer needed on the client once the
    // create frame is on the wire.
    drop(request);
    stream.set_read_timeout(Some(TURN_TIMEOUT + IO_TIMEOUT))?;
    let mut output = Output::default();
    let mut session_id = String::new();
    // Consumer completion (`Finished`) decides the
    // outcome; execution release (`Released`) is then
    // observed with a bounded wait before returning
    // (protocol v5 lifecycle, module doc). EOF or
    // timeout without `Released` after `Finished` is
    // release-unobserved — the decided outcome still
    // returns, never hanging for the turn timeout —
    // while EOF before `Finished` or `Released`
    // before `Finished` is protocol failure.
    let mut finished: Option<Result<String, i32>> = None;
    for sequence in 1.. {
        let frame: SessionEvent = match read_frame::<SessionEvent>(&mut stream) {
            Ok(frame) => {
                if finished.is_some() && !matches!(frame.event, Event::Released) {
                    return Err(invalid(
                        "AI daemon sent an event after Finished that is not Released",
                    ));
                }
                frame
            }
            Err(error) => {
                if let Some(outcome) = finished {
                    return Ok(outcome);
                }
                // EOF from this process also stops the server-side turn.
                return Err(io::Error::new(
                    error.kind(),
                    format!("session ended before completion ({error})"),
                ));
            }
        };
        if sequence == 1 {
            session_id.clone_from(&frame.session_id);
        }
        if frame.sequence != sequence || session_id.is_empty() || frame.session_id != session_id {
            return Err(invalid("AI daemon session event identity changed"));
        }
        match frame.event {
            Event::Finished => {
                finished = Some(output.finish());
                output = Output::default();
                // Best-effort (E1 B1): the outcome is
                // decided; the release wait below
                // already tolerates EOF and timeout.
                // Shrinking the timeout must never fail
                // the turn — macOS rejects SO_RCVTIMEO
                // on a peer-closed socket with EINVAL.
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
            }
            Event::Released => match finished {
                Some(outcome) => {
                    if detach {
                        // Collection acknowledgement
                        // (amendment D3′/D4′): sent only
                        // now — `Released` received and
                        // the outcome decided — so the
                        // daemon may collect the record.
                        let _ = write_frame(
                            &mut stream,
                            &serde_json::json!({
                                "version": VERSION,
                                "collect": frame.turn_id,
                            }),
                        );
                    }
                    return Ok(outcome);
                }
                None => return Err(invalid("AI daemon sent Released before Finished")),
            },
            event => output.apply(event),
        }
    }
    unreachable!("event sequences are unbounded within a one-shot turn")
}

/// Build the daemon request from the client's turn: selection names,
/// the host system prompt, question, target, the document snapshot,
/// and the acquisition outputs for runtime assembly. No resolved
/// configuration, no fingerprints, and no pre-assembled message are
/// included.
#[allow(dead_code)]
fn request_from_turn(
    turn: &Turn,
    selection: &Selection,
    system_prompt: &str,
    logging: LogSetting,
    session: Option<SessionSel>,
    detach: bool,
) -> Request {
    request_from_turn_filtered(
        turn,
        selection,
        system_prompt,
        logging,
        session,
        detach,
        &[],
        &[],
    )
}

#[allow(clippy::too_many_arguments)]
fn request_from_turn_filtered(
    turn: &Turn,
    selection: &Selection,
    system_prompt: &str,
    logging: LogSetting,
    session: Option<SessionSel>,
    detach: bool,
    allowlist: &[String],
    credential_vars: &[std::ffi::OsString],
) -> Request {
    let sends_environment = session.as_ref().is_none_or(|sel| sel.create);
    Request {
        version: VERSION,
        selection: Selection {
            provider: selection.provider.clone(),
            model: selection.model.clone(),
            profile: selection.profile.clone(),
            shell: None,
        },
        system_prompt: system_prompt.to_string(),
        question: turn.question.clone(),
        ranges: turn.target.ranges.clone(),
        breadcrumb: turn.target.breadcrumb.clone(),
        document: turn
            .doc
            .as_ref()
            .map_or_else(Document::default, |doc| Document {
                lines: doc.lines.clone(),
            }),
        assembly: turn.doc.as_ref().map(|doc| Assembly {
            name: doc.name.clone(),
            lang: doc.lang.clone(),
            header: doc.header.clone(),
            view_text: doc.view_text(),
        }),
        logging,
        session,
        detach,
        environment: sends_environment
            .then(|| EncodedEnvironment::capture_filtered(allowlist, credential_vars)),
    }
}

/// Explicitly close a daemon-retained session (PG4):
/// connect like an ask, send the close frame, and
/// report the daemon's answer. The outcome is reported
/// on stderr; the exit code is the result.
pub(crate) fn close_session(id: &str) -> i32 {
    match close_session_over_ipc(id) {
        Ok(()) => {
            eprintln!("gev: session {id} closed");
            0
        }
        Err(error) => report_error(error),
    }
}

fn close_session_over_ipc(id: &str) -> io::Result<()> {
    let mut stream = connect_request_endpoint(&config_path()?, endpoint_key, false)?;
    admit_request(&mut stream)?;
    write_frame(
        &mut stream,
        &serde_json::json!({ "version": VERSION, "close_session": id }),
    )?;
    let reply: serde_json::Value = read_frame(&mut stream)?;
    if reply.get("closed_session").and_then(serde_json::Value::as_str) == Some(id) {
        return Ok(());
    }
    match reply.get("error").and_then(serde_json::Value::as_str) {
        Some(reason) => Err(invalid(reason)),
        None => Err(invalid("unexpected AI daemon reply to a session close")),
    }
}

fn connect_request_endpoint(
    path: &Path,
    key: fn(&Path) -> String,
    wake: bool,
) -> io::Result<local::Stream> {
    let connect = || local::connect(&key(&config_root(path)?));
    let result = match connect() {
        Err(error) if wake && endpoint_absent(&error) => {
            start_daemon(path, StartMode::EnsureRunning)?;
            connect()
        }
        result => result,
    };
    result.map_err(|error| {
        if endpoint_absent(&error) {
            io::Error::new(
                error.kind(),
                format!("could not connect ({error}). Start `gev --serve-ai` under the same config root"),
            )
        } else {
            error
        }
    })
}

fn admit_request(stream: &mut local::Stream) -> io::Result<()> {
    let read_armed = arm_io_timeouts(stream);
    match read_admission(stream, read_armed)? {
        Admission::Ready { version: VERSION } => {}
        Admission::Ready { .. } => {
            return Err(invalid(
                "incompatible AI daemon protocol version — the running daemon speaks a \
                 different protocol than this gev, and this gev cannot stop it. To upgrade: \
                 stop the daemon with the gev version that started it (that version's \
                 `gev daemon stop` matches the running protocol, and counts and names any \
                 retained sessions it discards), then ask again with this gev",
            ))
        }
        Admission::Busy => return Err(io::Error::new(io::ErrorKind::WouldBlock, BUSY)),
    }
    Ok(())
}

/// The control endpoint receives a request without an admission frame.
fn connect_control() -> io::Result<local::Stream> {
    connect_control_request(&config_path()?, false)
}

fn connect_control_request(path: &Path, wake: bool) -> io::Result<local::Stream> {
    #[allow(unused_mut)] // Windows stores the timeouts on this handle wrapper.
    let mut stream = connect_request_endpoint(path, control_endpoint_key, wake)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    Ok(stream)
}

/// Attach to a detached execution (PG5) and consume
/// its event stream — replayed from the start, then
/// live — exactly as the dispatching consumer would:
/// the answer is reconstructed from the replayed
/// events, `Finished` decides the outcome, `Released`
/// confirms the execution's release.
pub(crate) fn attach(turn_id: &str) -> Result<String, i32> {
    attach_over_ipc(turn_id).map_err(report_error)?
}

fn attach_over_ipc(turn_id: &str) -> io::Result<Result<String, i32>> {
    let mut stream = connect_control()?;
    write_frame(
        &mut stream,
        &serde_json::json!({
            "version": VERSION,
            "attach": { "turn_id": turn_id, "after_sequence": 0 },
        }),
    )?;
    stream.set_read_timeout(Some(TURN_TIMEOUT + IO_TIMEOUT))?;
    // The first frame is either an error reply or the
    // first buffered event.
    let raw = read_frame_bytes(&mut stream)?;
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&raw) {
        if let Some(reason) = value.get("error").and_then(serde_json::Value::as_str) {
            return Err(invalid(reason));
        }
    }
    let first: SessionEvent = serde_json::from_slice(&raw).map_err(io::Error::from)?;
    let mut output = Output::default();
    let session_id = first.session_id.clone();
    let mut finished: Option<Result<String, i32>> = None;
    let mut sequence = 0u64;
    let mut frame = Some(first);
    loop {
        let current = match frame.take() {
            Some(current) => current,
            None => match read_frame::<SessionEvent>(&mut stream) {
                Ok(current) => current,
                Err(error) => {
                    if let Some(outcome) = finished {
                        return Ok(outcome);
                    }
                    return Err(io::Error::new(
                        error.kind(),
                        format!("session ended before completion ({error})"),
                    ));
                }
            },
        };
        sequence += 1;
        if current.sequence != sequence
            || current.session_id != session_id
            || current.turn_id != turn_id
        {
            return Err(invalid("AI daemon session event identity changed"));
        }
        match current.event {
            Event::Finished => {
                finished = Some(output.finish());
                output = Output::default();
                // Best-effort (E1 B1): see the ask
                // client's note — the decided outcome
                // must never fail on the timeout shrink.
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
            }
            Event::Released => match finished {
                Some(outcome) => {
                    // Collection acknowledgement
                    // (amendment D3′/D4′): `Released`
                    // received and the outcome decided —
                    // only now may the daemon collect
                    // the record.
                    let _ = write_frame(
                        &mut stream,
                        &serde_json::json!({
                            "version": VERSION,
                            "collect": turn_id,
                        }),
                    );
                    return Ok(outcome);
                }
                None => return Err(invalid("AI daemon sent Released before Finished")),
            },
            event => output.apply(event),
        }
    }
}

/// Explicitly cancel a detached execution (PG5): the
/// cancel-turn frame on the control endpoint. The
/// daemon confirms the request was delivered to the
/// execution; the release follows on the executing
/// thread.
pub(crate) fn cancel_turn(turn_id: &str) -> i32 {
    match cancel_turn_over_ipc(turn_id) {
        Ok(()) => {
            eprintln!("gev: cancel requested for turn {turn_id}");
            0
        }
        Err(error) => report_error(error),
    }
}

fn cancel_turn_over_ipc(turn_id: &str) -> io::Result<()> {
    let mut stream = connect_control()?;
    write_frame(
        &mut stream,
        &serde_json::json!({ "version": VERSION, "cancel_turn": turn_id }),
    )?;
    let reply: serde_json::Value = read_frame(&mut stream)?;
    if reply.get("cancel_requested").and_then(serde_json::Value::as_str) == Some(turn_id) {
        return Ok(());
    }
    match reply.get("error").and_then(serde_json::Value::as_str) {
        Some(reason) => Err(invalid(reason)),
        None => Err(invalid("unexpected AI daemon reply to a turn cancel")),
    }
}

pub(crate) fn serve() -> io::Result<()> {
    let path = gev_ai::paths::config_file_path_with(&crate::env_get, "ai.toml")
        .ok_or_else(|| invalid("no AI configuration root"))?;
    let root = config_root(&path)?;
    if let Ok(providers) = AiProviders::load_from_checked(&root.join("ai.toml")) {
        gev_ai::session::segments::setup_segment_retention(
            providers.segment_retention,
            providers.log_dir.as_deref(),
        );
    }
    let mut listener = local::Listener::bind(&endpoint_key(&root))?;
    let root = Arc::new(root);
    // Retained sessions (PG4) live and die with the
    // daemon: the store drops with this frame, which
    // ends every retained session (each logger's drop
    // writes its `session_end`).
    let store = Arc::new(SessionStore::default());
    // Detached executions (PG5) live in the registry,
    // owned by their executing threads; the registry
    // drops with this frame too.
    let registry = Arc::new(ExecRegistry::default());
    let ttl = session_ttl();
    // One process-owned shell executor for every daemon session. Each
    // fresh Session gets this Arc; retained sessions keep theirs with
    // the session across connections.
    let executor: ProcessExecutor = daemon_executor().map_err(|reason| invalid(&reason))?;
    // PG6 lifecycle state (L1/L4/L6''): identity and
    // start instant for status and metadata, plus the
    // one synchronized lifecycle state the accept
    // loop's admission, the shutdown claim and status
    // all share.
    let jobs = Arc::new(jobs::Queue::open(&root)?);
    let lifecycle = Arc::new(Lifecycle::with_jobs(&jobs));
    let state = Arc::new(DaemonState {
        pid: std::process::id(),
        instance: new_session_id(),
        started: Instant::now(),
        started_unix: unix_now(),
        root: (*root).clone(),
        lifecycle: Arc::clone(&lifecycle),
        jobs,
    });
    // The control endpoint (PG5) serves attach and
    // cancel-turn frames; it is never Busy-gated, so
    // those operations work while an execution holds
    // the slot. The listener is bound inside its own
    // thread — the Windows listener type is not `Send`
    // (it owns a raw security-descriptor pointer), so
    // it must never cross a thread boundary; the bind
    // result is reported back before the daemon
    // announces readiness.
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    {
        let control_key = control_endpoint_key(&root);
        let registry = Arc::clone(&registry);
        let state = Arc::clone(&state);
        let store = Arc::clone(&store);
        let (bound_tx, bound_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut control = match local::Listener::bind(&control_key) {
                Ok(listener) => {
                    let _ = bound_tx.send(Ok(()));
                    listener
                }
                Err(error) => {
                    let _ = bound_tx.send(Err(error));
                    return;
                }
            };
            if ready_rx.recv().is_err() {
                return;
            }
            loop {
                match control.accept() {
                    Ok(mut stream) => {
                        let registry = Arc::clone(&registry);
                        let state = Arc::clone(&state);
                        let store = Arc::clone(&store);
                        std::thread::spawn(move || {
                            let _ = serve_control(&mut stream, &registry, ttl, &state, &store);
                        });
                    }
                    Err(_) => continue,
                }
            }
        });
        bound_rx.recv().map_err(|_| invalid("AI daemon control endpoint failed"))??;
    }
    // Metadata (L1): both endpoints are bound, so the
    // daemon writes its identity before announcing
    // readiness. A failed write fails startup — a
    // daemon that cannot record its identity cannot
    // be managed honestly.
    let jobs_ready = state.jobs.start_jobs(Arc::clone(&lifecycle), Arc::clone(&executor))?;
    write_metadata(
        &root,
        &DaemonMetadata {
            pid: state.pid,
            instance: state.instance.clone(),
            started_unix: state.started_unix,
            version: VERSION,
            config_root: root.to_string_lossy().into_owned(),
        },
    )?;
    println!("gev: AI daemon ready");
    io::stdout().flush()?;
    jobs_ready.send(()).map_err(|_| invalid("AI daemon job scheduler failed"))?;
    ready_tx.send(()).map_err(|_| invalid("AI daemon control endpoint failed"))?;
    loop {
        let mut stream = listener.accept()?;
        // Admission is an atomic transition of the one
        // lifecycle state (L6''): after a shutdown
        // claim, and while another execution holds the
        // permit, the connection is answered Busy and
        // dropped — an execution can never be admitted
        // once shutdown has committed, by construction.
        let Some(permit) = lifecycle.try_admit() else {
            // Best-effort: a client that already
            // disconnected must not kill the daemon —
            // macOS rejects the timeout set on a
            // peer-closed socket with EINVAL, and the
            // Busy write is already best-effort.
            let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
            let _ = write_frame(&mut stream, &Admission::Busy);
            continue;
        };
        let root = Arc::clone(&root);
        let store = Arc::clone(&store);
        let registry = Arc::clone(&registry);
        let executor = Arc::clone(&executor);
        std::thread::spawn(move || {
            let _ = serve_client(stream, &root, permit, &store, &registry, ttl, &executor);
        });
    }
}

/// The execution permit: issued only by
/// `Lifecycle::try_admit`'s atomic transition and
/// released back into the same state on drop (L6'').
struct Permit(Arc<Lifecycle>);

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.release();
    }
}

fn resolve(root: &Path, request: &Request) -> Result<AiConfig, String> {
    if request.version != VERSION {
        return Err("incompatible AI daemon protocol version".into());
    }
    let (config, _) = resolve_configuration(root, &request.selection)?;
    if config.auth != AuthMethod::None {
        return Err(KEYLESS_ONLY.into());
    }
    Ok(config)
}

fn resolve_configuration(root: &Path, selection: &Selection) -> Result<(AiConfig, bool), String> {
    let ai = root.join("ai.toml");
    if !ai.is_file() {
        return Err("the daemon needs an existing provider configuration".into());
    }
    let slice =
        gev_ai::aistate::load_from_path_checked(&root.join("state.toml")).map_err(|error| {
            format!("AI state could not be read reliably ({error}); nothing was sent")
        })?;
    let providers = AiProviders::load_from_checked(&ai)
        .map_err(|error| format!("ai.toml is invalid: {error}"))?;
    let mut cfg = crate::resolve_selection(
        &providers,
        &slice,
        selection,
        &root.join("profiles"),
    )?;
    cfg.config_path = Some(ai.clone());
    Ok((cfg, providers.daemon_provider_keys))
}

/// Assemble the first user message from the request's acquisition
/// outputs. CLI documents ignore `context_policy` and send one whole-file
/// plain view, the same bytes as the client's own
/// `SnapshotDoc::context_message`, so the provider request bytes are
/// identical whichever runtime executes. A document-free ask sends the
/// bare question.
fn assemble_first_message(request: &Request) -> String {
    let Some(assembly) = &request.assembly else {
        return request.question.clone();
    };
    gev_ai::context::view_context_message(
        &assembly.name,
        &assembly.lang,
        &assembly.view_text,
        &request.question,
    )
}

/// Refuse an admitted connection that submitted a
/// request frame but never dispatched: `Failed`,
/// then `Finished` attempted regardless, then the
/// permit dropped, then `Released` attempted only
/// when `Finished` was delivered (best-effort; its
/// failure does not fail the session). Cleanup — the
/// permit drop — never depends on frame delivery.
fn refuse_before_dispatch(
    stream: &mut local::Stream,
    events: &mut EventSequence,
    permit: Permit,
    reason: String,
) -> io::Result<()> {
    let failed = events.write(stream, Event::Failed(reason));
    let finished = events.write(stream, Event::Finished);
    drop(permit);
    if finished.is_ok() {
        let _ = events.write(stream, Event::Released);
    }
    failed.and(finished)
}

/// How a connection's turn relates to the retained
/// session store (PG4): the stateless default, a
/// creation, or a resume.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    OneShot,
    Create,
    Resume,
}

/// Answer a close frame (PG4): drop the named retained
/// session — closure, so its `session_end` is written
/// by the logger drop before the acknowledgement is
/// sent — and report the outcome as a bare JSON frame
/// (a close is not a turn and carries no event
/// envelope). An expired entry is reaped the same way
/// and reported as unknown; an unknown id changes
/// nothing.
fn close_retained(
    stream: &mut local::Stream,
    store: &SessionStore,
    ttl: Duration,
    id_value: &serde_json::Value,
    permit: Permit,
) -> io::Result<()> {
    let Some(id) = id_value.as_str() else {
        let _ = write_frame(
            stream,
            &serde_json::json!({ "error": "invalid AI daemon close request" }),
        );
        drop(permit);
        return Ok(());
    };
    let removed = {
        let mut map = store.lock().unwrap();
        match map.remove(id) {
            Some(retained) if !retained.expired(ttl) => Some(retained),
            Some(retained) => {
                drop(retained);
                None
            }
            None => None,
        }
    };
    let reply = match removed {
        Some(retained) => {
            drop(retained);
            serde_json::json!({ "closed_session": id })
        }
        None => serde_json::json!({
            "error": format!("no retained session '{id}' (unknown, expired, or already closed)")
        }),
    };
    let result = write_frame(stream, &reply);
    drop(permit);
    result
}

/// How a consumer pump ended: the consumer received
/// the full stream through `Released` and collected
/// the record, or its connection ended (detachment —
/// the execution continues without it).
#[derive(PartialEq, Eq)]
enum PumpEnd {
    Collected,
    Detached,
}

/// Pump an execution's buffered events to one
/// consumer, then follow live appends until the
/// execution completes or the consumer's connection
/// ends. The consumer slot must already be claimed in
/// the execution's state. A watcher on the connection
/// notices its end (EOF, error, or a stray byte) and
/// wakes the pump, which detaches — for a detached
/// execution a consumer leaving is never a
/// cancellation.
fn pump(
    stream: &mut local::Stream,
    exec: &Arc<Execution>,
    turn_id: &str,
    generation: u64,
    mut cursor: usize,
) -> PumpEnd {
    let done = Arc::new(AtomicBool::new(false));
    if let Ok(mut controls) = stream.try_clone() {
        let exec = Arc::clone(exec);
        let done = Arc::clone(&done);
        let turn_id = turn_id.to_string();
        std::thread::spawn(move || {
            // The consumer watcher (PG5, amended by
            // D3′/D5′): it reads FRAMES from the
            // consumer's connection. A collection
            // acknowledgement naming this turn is the
            // one expected inbound frame; EOF or a
            // read error means the consumer is gone;
            // the in-band cancel byte remains a
            // connection-ending signal only. Reports
            // carry this claim's generation, so a
            // watcher outliving its pump cannot detach
            // a later consumer.
            let _ = controls.set_read_timeout(Some(Duration::from_millis(100)));
            let mut buffer: Vec<u8> = Vec::new();
            let mut chunk = [0; 4096];
            while !done.load(Ordering::Acquire) {
                match controls.read(&mut chunk) {
                    Ok(0) => {
                        exec.note_consumer_gone(generation);
                        return;
                    }
                    Ok(n) => {
                        buffer.extend_from_slice(&chunk[..n]);
                        if buffer.first() == Some(&0x03) {
                            exec.note_consumer_gone(generation);
                            return;
                        }
                        loop {
                            if buffer.len() < 4 {
                                break;
                            }
                            let length =
                                u32::from_be_bytes(buffer[..4].try_into().unwrap()) as usize;
                            if length == 0 || length > MAX_FRAME {
                                exec.note_consumer_gone(generation);
                                return;
                            }
                            if buffer.len() < 4 + length {
                                break;
                            }
                            let frame: Vec<u8> = buffer.drain(..4 + length).collect();
                            let value: serde_json::Value =
                                match serde_json::from_slice(&frame[4..]) {
                                    Ok(value) => value,
                                    Err(_) => {
                                        exec.note_consumer_gone(generation);
                                        return;
                                    }
                                };
                            if value.get("collect").and_then(serde_json::Value::as_str)
                                == Some(turn_id.as_str())
                                && value.get("version").and_then(serde_json::Value::as_u64)
                                    == Some(u64::from(VERSION))
                            {
                                exec.note_ack(generation);
                            } else {
                                exec.note_consumer_gone(generation);
                            }
                            return;
                        }
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::TimedOut
                                | io::ErrorKind::WouldBlock
                                | io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => {
                        exec.note_consumer_gone(generation);
                        return;
                    }
                }
            }
        });
    }
    enum Next {
        Frame(Vec<u8>),
        Detached,
        Collected,
    }
    let end = loop {
        let next = {
            let mut state = exec.state.lock().unwrap();
            loop {
                if state.consumer_gone {
                    state.consumer = false;
                    state.consumer_gone = false;
                    break Next::Detached;
                }
                if cursor < state.frames.len() {
                    break Next::Frame(state.frames[cursor].clone());
                }
                if state.completed && state.acked {
                    // Collection happens only here: the
                    // whole stream was delivered AND the
                    // consumer acknowledged it after
                    // deciding the outcome (D3′). A
                    // consumer that disconnects before
                    // acknowledging — even after the
                    // last frame was written — leaves
                    // the record in place.
                    state.consumer = false;
                    state.collected = true;
                    break Next::Collected;
                }
                state = exec.changed.wait(state).unwrap();
            }
        };
        match next {
            Next::Frame(payload) => {
                if write_frame_bytes(stream, &payload).is_err() {
                    let mut state = exec.state.lock().unwrap();
                    if state.consumer_generation == generation {
                        state.consumer = false;
                    }
                    break PumpEnd::Detached;
                }
                cursor += 1;
            }
            Next::Detached => break PumpEnd::Detached,
            Next::Collected => break PumpEnd::Collected,
        }
    };
    done.store(true, Ordering::Release);
    end
}

/// Answer a shutdown frame (PG6, L6/L7): refuse
/// while an execution holds the permit; otherwise
/// claim shutdown exactly once, reply naming the
/// in-memory state about to be discarded, and finish
/// the shutdown on a detached thread after the reply
/// is written — drain the session store (removal
/// before drop, so each `session_end` is written
/// exactly once), drop the registry, remove the
/// metadata, log the shutdown, and exit 0.
fn shutdown_daemon(
    stream: &mut local::Stream,
    registry: &Arc<ExecRegistry>,
    state: &Arc<DaemonState>,
    store: &Arc<SessionStore>,
) -> io::Result<()> {
    // The claim is an atomic transition of the one
    // lifecycle state (L6''): a held permit makes it
    // refuse with the state unchanged, so an active
    // execution is never terminated by shutdown, and
    // once the claim lands no execution can be
    // admitted behind it.
    let (claim, pending_jobs) = state.jobs.claim_shutdown(&state.lifecycle);
    match claim {
        ShutdownClaim::Busy => {
            return write_frame(
                stream,
                &serde_json::json!({
                    "error": "the AI daemon is busy with an active execution; \
                              stop refused — cancel the execution or let it finish, then stop"
                }),
            );
        }
        ShutdownClaim::PlayingSound => {
            return write_frame(
                stream,
                &serde_json::json!({
                    "error": "the AI daemon is playing a scheduled sound; stop refused"
                }),
            );
        }
        ShutdownClaim::Already => {
            return write_frame(
                stream,
                &serde_json::json!({ "error": "daemon shutdown is already in progress" }),
            );
        }
        ShutdownClaim::Claimed => {}
    }
    let sessions = store.lock().unwrap().len();
    let executions = registry.lock().unwrap().len();
    let reply = write_frame(
        stream,
        &serde_json::json!({
            "daemon_shutdown": "accepted",
            "retained_sessions": sessions,
            "uncollected_executions": executions,
            "retained_pending_jobs": pending_jobs,
        }),
    );
    let store = Arc::clone(store);
    let registry = Arc::clone(registry);
    let root = state.root.clone();
    let jobs = Arc::clone(&state.jobs);
    std::thread::spawn(move || {
        // Let the reply reach the stop client before
        // the process goes away.
        std::thread::sleep(Duration::from_millis(150));
        jobs.drain_shell_jobs(Duration::from_secs(2));
        // Drain (L7): take every retained session out
        // of the map first, then drop them — each one
        // ends exactly once, here and nowhere else.
        let drained: Vec<RetainedSession> = {
            let mut map = store.lock().unwrap();
            map.drain().map(|(_, retained)| retained).collect()
        };
        drop(drained);
        registry.lock().unwrap().clear();
        if let Ok(_lock) = lock_metadata(&root) {
            remove_metadata(&root);
        }
        println!(
            "gev: AI daemon stopped (discarded {sessions} retained session(s), \
             {executions} uncollected execution record(s); retained {pending_jobs} pending job(s))"
        );
        let _ = io::stdout().flush();
        std::process::exit(0);
    });
    reply
}

/// Serve one control frame without acquiring the AI execution permit.
fn serve_control(
    stream: &mut local::Stream,
    registry: &Arc<ExecRegistry>,
    ttl: Duration,
    state: &Arc<DaemonState>,
    store: &Arc<SessionStore>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let raw = read_frame_bytes(stream)?;
    let value: serde_json::Value = serde_json::from_slice(&raw)
        .map_err(|error| invalid(&format!("invalid AI daemon control request ({error})")))?;
    if value.get("version").and_then(serde_json::Value::as_u64) != Some(u64::from(VERSION)) {
        return write_frame(
            stream,
            &serde_json::json!({ "error": VERSION_REFUSAL }),
        );
    }
    if let Some(job) = value.get("job") {
        return write_frame(stream, &state.jobs.handle_control(&raw, job));
    }
    sweep_executions(registry, ttl);
    // PG6 lifecycle operations (L4/L6): status and
    // shutdown, served here so both work while the
    // execution permit is occupied.
    if value.get("daemon_status").and_then(serde_json::Value::as_bool) == Some(true) {
        return write_frame(stream, &serde_json::json!({ "status": state.status() }));
    }
    if value.get("daemon_shutdown").and_then(serde_json::Value::as_bool) == Some(true) {
        return shutdown_daemon(stream, registry, state, store);
    }
    if let Some(attach) = value.get("attach") {
        return attach_consumer(stream, registry, ttl, attach);
    }
    if let Some(id) = value.get("cancel_turn") {
        return cancel_execution(stream, registry, id);
    }
    write_frame(
        stream,
        &serde_json::json!({ "error": "invalid AI daemon control request" }),
    )
}

/// Attach a control connection as the consumer of a
/// detached execution (PG5): replay the buffered
/// events after the named sequence, then follow live
/// until completion (collecting the record) or until
/// this consumer detaches.
fn attach_consumer(
    stream: &mut local::Stream,
    registry: &ExecRegistry,
    ttl: Duration,
    attach: &serde_json::Value,
) -> io::Result<()> {
    let Some(turn_id) = attach.get("turn_id").and_then(serde_json::Value::as_str) else {
        return write_frame(
            stream,
            &serde_json::json!({ "error": "invalid AI daemon attach request" }),
        );
    };
    let after = attach
        .get("after_sequence")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0) as usize;
    let exec = registry.lock().unwrap().get(turn_id).cloned();
    let Some(exec) = exec.filter(|exec| !exec.expired(ttl)) else {
        if exec_is_present(registry, turn_id) {
            registry.lock().unwrap().remove(turn_id);
        }
        return write_frame(
            stream,
            &serde_json::json!({
                "error": format!(
                    "no detached execution '{turn_id}' (unknown, collected, or expired)"
                )
            }),
        );
    };
    let generation = {
        let state = exec.state.lock().unwrap();
        if state.collected {
            drop(state);
            return write_frame(
                stream,
                &serde_json::json!({
                    "error": format!(
                        "no detached execution '{turn_id}' (unknown, collected, or expired)"
                    )
                }),
            );
        }
        // A cursor beyond the buffered end is a
        // refusal, never a clamp (amendment D3′): it
        // delivers nothing and collects nothing. A
        // cursor exactly at the end is valid — the
        // consumer follows completion live.
        if after > state.frames.len() {
            drop(state);
            return write_frame(
                stream,
                &serde_json::json!({
                    "error": format!(
                        "sequence {after} is beyond the end of execution '{turn_id}'"
                    )
                }),
            );
        }
        drop(state);
        match exec.claim() {
            Some(generation) => generation,
            None => {
                return write_frame(
                    stream,
                    &serde_json::json!({
                        "error": format!(
                            "execution '{turn_id}' already has an attached consumer"
                        )
                    }),
                );
            }
        }
    };
    if pump(stream, &exec, turn_id, generation, after) == PumpEnd::Collected {
        registry.lock().unwrap().remove(turn_id);
    }
    Ok(())
}

fn exec_is_present(registry: &ExecRegistry, turn_id: &str) -> bool {
    registry.lock().unwrap().contains_key(turn_id)
}

/// Answer a cancel-turn frame (PG5): set the named
/// execution's cancel flag — the only cancellation a
/// detached execution has — and confirm the request
/// was delivered. The release itself follows PG3's
/// sequence on the executing thread.
fn cancel_execution(
    stream: &mut local::Stream,
    registry: &ExecRegistry,
    id_value: &serde_json::Value,
) -> io::Result<()> {
    let Some(id) = id_value.as_str() else {
        return write_frame(
            stream,
            &serde_json::json!({ "error": "invalid AI daemon cancel request" }),
        );
    };
    let exec = registry.lock().unwrap().get(id).cloned();
    let reply = match exec {
        None => serde_json::json!({
            "error": format!("no detached execution '{id}' (unknown, collected, or expired)")
        }),
        Some(exec) if exec.state.lock().unwrap().completed => serde_json::json!({
            "error": format!("execution '{id}' has already completed")
        }),
        Some(exec) => {
            exec.cancel.store(true, Ordering::Release);
            serde_json::json!({ "cancel_requested": id })
        }
    };
    write_frame(stream, &reply)
}

/// Dispatch a detachment-selected turn (PG5): register
/// its execution, spawn the executing thread that owns
/// the driver, the permit, and the PG3 release
/// sequence, and serve this connection as the first
/// consumer. Returns when the consumer detaches or
/// the execution completes; the execution continues
/// regardless.
#[allow(clippy::too_many_arguments)]
fn serve_detached(
    mut stream: local::Stream,
    events: EventSequence,
    driver: Driver,
    request: Request,
    initial_message: String,
    target: TargetInfo,
    provider_name: String,
    model: String,
    mode: Mode,
    shell_env_allow: Vec<String>,
    shell_env_credential_vars: Vec<std::ffi::OsString>,
    store: Arc<SessionStore>,
    registry: &ExecRegistry,
    permit: Permit,
) -> io::Result<()> {
    let turn_id = events.turn_id.clone();
    let session_id = events.session_id.clone();
    let exec = Arc::new(Execution::new());
    {
        // Registration never silently replaces an
        // existing record (amendment D1′): with turn
        // identities reserved before this point the
        // collision cannot occur, and the guard makes
        // that structural — a collision refuses the
        // dispatch instead of overwriting the earlier
        // execution's record.
        let mut map = registry.lock().unwrap();
        if map.contains_key(&turn_id) {
            drop(map);
            let mut stream = stream;
            let mut events = events;
            return refuse_before_dispatch(
                &mut stream,
                &mut events,
                permit,
                format!("detached execution '{turn_id}' is already registered"),
            );
        }
        map.insert(turn_id.clone(), Arc::clone(&exec));
    }
    {
        let exec = Arc::clone(&exec);
        let thread_turn_id = turn_id.clone();
        std::thread::spawn(move || {
            let mut events = events;
            let mut driver = driver;
            // The turn identity was reserved before
            // dispatch (amendment D1′); if the drive
            // ends without committing a turn, the
            // reservation is abandoned — its number
            // stays burned, but no later turn inherits
            // it.
            let seq_before = driver.committed_turns();
            let append = |events: &mut EventSequence, exec: &Execution, event: Event| {
                if let Ok(payload) = events.build(event) {
                    exec.append(payload);
                }
            };
            append(
                &mut events,
                &exec,
                Event::Diagnostic(format!("gev: turn {thread_turn_id}")),
            );
            append(
                &mut events,
                &exec,
                Event::Diagnostic(format!("{provider_name} | {model}")),
            );
            if mode == Mode::Create {
                append(
                    &mut events,
                    &exec,
                    Event::Diagnostic(format!("gev: session {session_id}")),
                );
            }
            let mut timed_out = false;
            driver.drive_daemon_shell(
                &request.question,
                initial_message,
                &target,
                &request.logging,
                || exec.cancel.load(Ordering::Acquire),
                |event| {
                    timed_out |= matches!(&event, Event::TimedOut);
                    if let Ok(payload) = events.build(event) {
                        exec.append(payload);
                    }
                    true
                },
                |_| {},
            );
            if timed_out {
                driver.cancel();
            }
            if driver.committed_turns() == seq_before {
                driver.abandon_turn_reservation();
            }
            // The PG3 release sequence, owned by the
            // execution: `Finished` appended before the
            // worker wait, then the worker terminated,
            // the session handed back or dropped, the
            // permit dropped, and only then `Released`
            // appended and the record marked complete —
            // whether or not a consumer is attached.
            append(&mut events, &exec, Event::Finished);
            driver.wait_for_worker();
            match mode {
                Mode::OneShot => drop(driver),
                Mode::Create if driver.committed_turns() == 0 => drop(driver),
                _ => {
                    let session = driver.into_session();
                    let key = session.id().to_string();
                    let profile_name = session
                        .config()
                        .map(|c| c.profile_name.clone())
                        .unwrap_or_else(|| gev_ai::profile::DEFAULT_PROFILE.to_string());
                    store.lock().unwrap().insert(
                        key,
                        RetainedSession {
                            session,
                            last_used: Instant::now(),
                            profile_name,
                            shell_env_allow,
                            shell_env_credential_vars,
                        },
                    );
                }
            }
            drop(permit);
            append(&mut events, &exec, Event::Released);
            exec.complete();
        });
    }
    if pump(&mut stream, &exec, &turn_id, 1, 0) == PumpEnd::Collected {
        registry.lock().unwrap().remove(&turn_id);
    }
    Ok(())
}

/// Apply the shared shell secret-name filter on the daemon side to both a
/// freshly decoded client snapshot and any snapshot/scope already retained by
/// a resumed session. Provider credential exclusions cannot be allowlisted.
fn filter_server_environments(
    environment: &mut Option<Vec<(std::ffi::OsString, std::ffi::OsString)>>,
    retained: Option<&mut RetainedSession>,
    allowlist: &[String],
    credential_vars: &[std::ffi::OsString],
) {
    if let Some(env) = environment.as_mut() {
        *env = gev_ai::exec::filter_secret_environment(env, allowlist, credential_vars);
    }
    if let Some(retained) = retained {
        retained
            .session
            .filter_shell_environment(allowlist, credential_vars);
    }
}

#[allow(clippy::too_many_arguments)]
fn serve_client(
    mut stream: local::Stream,
    root: &Path,
    permit: Permit,
    store: &Arc<SessionStore>,
    registry: &Arc<ExecRegistry>,
    ttl: Duration,
    executor: &ProcessExecutor,
) -> io::Result<()> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    write_frame(&mut stream, &Admission::Ready { version: VERSION })?;
    // A provisional session identity for the refusals
    // that precede session setup (stale version,
    // unparseable request): an ephemeral id, minted
    // here before the executing session exists, as
    // one-shot connections have always done (PG3). A
    // create or resume replaces it below with the
    // retained session's own identity before any frame
    // is written.
    let mut events = EventSequence::new(new_session_id());
    // The version is checked on the raw frame before deserializing,
    // so a stale client's request is refused cleanly (a Failed
    // event), never silently misread: serde would otherwise ignore
    // the old fields and default the new optional ones.
    let raw = read_frame_bytes(&mut stream)?;
    let value: serde_json::Value = serde_json::from_slice(&raw)
        .map_err(|_| invalid("invalid AI daemon request"))?;
    if value.get("version").and_then(serde_json::Value::as_u64) != Some(u64::from(VERSION)) {
        return refuse_before_dispatch(
            &mut stream,
            &mut events,
            permit,
            "incompatible AI daemon protocol version".into(),
        );
    }
    // The close frame (PG4) is a control frame, not a
    // turn: it is distinguished by its field at this
    // same pre-check, before request deserialization.
    if let Some(id) = value.get("close_session") {
        return close_retained(&mut stream, store, ttl, id, permit);
    }
    let mut request: Request = match serde_json::from_value(value) {
        Ok(request) => request,
        Err(_) => {
            return refuse_before_dispatch(
                &mut stream,
                &mut events,
                permit,
                "invalid AI daemon request".into(),
            );
        }
    };
    // Detached executions (PG5) are capacity-bounded
    // like retained sessions; the check precedes
    // session setup, so a refusal here has taken
    // nothing and commits nothing.
    if request.detach {
        sweep_executions(registry, ttl);
        if registry.lock().unwrap().len() >= MAX_EXECUTIONS {
            return refuse_before_dispatch(
                &mut stream,
                &mut events,
                permit,
                "too many detached executions; collect or cancel some first".into(),
            );
        }
    }
    // Session setup (PG4): pick the mode, and for a
    // resume take the retained session out of the
    // store. From here the connection's events carry
    // the retained session's own identity, so later
    // refusals name that session and its next turn,
    // exactly as one-shot refusals name the would-be
    // turn. A resume is settled before the
    // opportunistic sweep below, so the named
    // session's own expiry is judged at its lookup —
    // reaped and refused as expired — rather than
    // being swept first and reported as unknown.
    let mut mode = Mode::OneShot;
    let mut taken: Option<RetainedSession> = None;
    if let Some(sel) = &request.session {
        if !sel.create && sel.id.is_some() {
            let id = sel.id.as_deref().unwrap();
            events = EventSequence::new(id.to_string());
            let mut map = store.lock().unwrap();
            match map.remove(id) {
                None => {
                    return refuse_before_dispatch(
                        &mut stream,
                        &mut events,
                        permit,
                        format!(
                            "no retained session '{id}' (unknown, expired, or already closed)"
                        ),
                    );
                }
                Some(retained) if retained.expired(ttl) => {
                    events.turn_id = retained.session.next_turn_id();
                    drop(map);
                    // Reaping is closure: the drop writes
                    // the session's `session_end`.
                    drop(retained);
                    return refuse_before_dispatch(
                        &mut stream,
                        &mut events,
                        permit,
                        format!("session '{id}' has expired"),
                    );
                }
                Some(retained) => {
                    events.turn_id = retained.session.next_turn_id();
                    taken = Some(retained);
                    mode = Mode::Resume;
                }
            }
        }
    }
    // Expiry is also reaped opportunistically as
    // connections are admitted (PG4).
    sweep_expired(store, ttl);
    match &request.session {
        None => {}
        Some(sel) if sel.create && sel.id.is_none() => {
            events = EventSequence::new(new_session_id());
            if store.lock().unwrap().len() >= MAX_RETAINED_SESSIONS {
                return refuse_before_dispatch(
                    &mut stream,
                    &mut events,
                    permit,
                    "too many retained sessions; close one or let some expire first".into(),
                );
            }
            mode = Mode::Create;
        }
        Some(sel) if !sel.create && sel.id.is_some() => {
            // Settled above, before the sweep.
        }
        Some(_) => {
            return refuse_before_dispatch(
                &mut stream,
                &mut events,
                permit,
                "invalid session selection".into(),
            );
        }
    }
    // C1 session binding (D5/C1.5): a taken session
    // resolves under ITS bound profile. The frontend's
    // current assignment is irrelevant here — it
    // neither switches nor refuses the session. Only
    // an explicit per-invocation profile selection
    // naming a DIFFERENT profile refuses, naming both.
    if let Some(retained) = &taken {
        match &request.selection.profile {
            Some(want) if *want != retained.profile_name => {
                let reason = format!(
                    "session '{}' is bound to profile '{}'; the invocation named profile '{want}'.                      Nothing was sent. Omit --profile to continue under '{}', or close the session                      and start a new one under '{want}'.",
                    retained.session.id(),
                    retained.profile_name,
                    retained.profile_name
                );
                let key = retained.session.id().to_string();
                let retained = taken.take().unwrap();
                store.lock().unwrap().insert(key, retained);
                return refuse_before_dispatch(&mut stream, &mut events, permit, reason);
            }
            _ => {
                request.selection.profile = Some(retained.profile_name.clone());
            }
        }
    }
    // A new session adopts the client's environment snapshot; a
    // resumed retained session keeps the snapshot fixed at its
    // creation and never replaces it. Decode failures stay generic
    // so malformed frames cannot echo environment content.
    let mut environment = match mode {
        Mode::Resume => None,
        _ => match &request.environment {
            None => None,
            Some(encoded) => match encoded.decode() {
                Ok(env) => Some(env),
                Err(()) => {
                    return refuse_before_dispatch(
                        &mut stream,
                        &mut events,
                        permit,
                        "invalid AI daemon request".into(),
                    );
                }
            },
        },
    };
    // The decoded snapshot lives on the Session only; drop the encoded copy
    // from the request before any dispatch work begins.
    request.environment = None;
    let mut cfg = match resolve(root, &request) {
        Ok(cfg) => cfg,
        Err(reason) => {
            // A resolution refusal commits nothing; a
            // taken session goes back to the store
            // exactly as it was (PG4 hand-back).
            if let Some(retained) = taken {
                let key = retained.session.id().to_string();
                store.lock().unwrap().insert(key, retained);
            }
            return refuse_before_dispatch(&mut stream, &mut events, permit, reason);
        }
    };
    // Server-side defense in depth: filter new client snapshots with the
    // profile's current allowlist and provider credential names. A resumed
    // session keeps the environment rules fixed when it started, and the same
    // stored rules re-filter its retained snapshot/scope against older clients.
    let (allowlist, credential_vars) = if let Some(retained) = taken.as_ref() {
        (
            retained.shell_env_allow.clone(),
            retained.shell_env_credential_vars.clone(),
        )
    } else {
        let allowlist = cfg.shell_env_allow.clone();
        let credential_vars = if cfg.capabilities.shell {
            match crate::prepare::shell_scope::credential_names(
                &root.join("ai.toml"),
                Some(&root.join("state.toml")),
                &cfg,
            ) {
                Ok(names) => names,
                Err(reason) => {
                    if let Some(retained) = taken.take() {
                        let key = retained.session.id().to_string();
                        store.lock().unwrap().insert(key, retained);
                    }
                    return refuse_before_dispatch(&mut stream, &mut events, permit, reason);
                }
            }
        } else {
            Vec::new()
        };
        (allowlist, credential_vars)
    };
    cfg.shell_env_allow = allowlist.clone();
    filter_server_environments(
        &mut environment,
        taken.as_mut(),
        &allowlist,
        &credential_vars,
    );
    let shell_scope = if taken.is_none() && cfg.capabilities.shell {
        let names = credential_vars.clone();
        let source: Vec<(std::ffi::OsString, std::ffi::OsString)> = match &environment {
            Some(env) => env.clone(),
            None => std::env::vars_os().collect(),
        };
        std::env::current_dir().ok().and_then(|cwd| {
            crate::prepare::shell_scope::pin_with_allowlist(
                cwd,
                source,
                names,
                &cfg.api_key_env,
                &allowlist,
            )
            .ok()
        })
    } else {
        None
    };
    let initial_message = assemble_first_message(&request);
    let target = TargetInfo {
        kind: "document",
        ranges: request.ranges.clone(),
        breadcrumb: request.breadcrumb.clone(),
    };
    let cancel = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    #[allow(unused_mut)] // Windows stores the read timeout on this handle wrapper.
    let mut controls = stream.try_clone()?;
    controls.set_read_timeout(Some(Duration::from_millis(100)))?;

    let resolved = cfg.clone();
    // A resumed turn runs the retained session
    // itself — its identity, history, turn sequence
    // and logger continue — under this connection's
    // freshly resolved configuration. A one-shot or
    // created turn mints a fresh session adopting
    // the connection's identity, as before (PG3).
    let mut taken_last_used = None;
    // The host-prompt kind is inferred from the frame
    // exactly as the CLI's two shapes divide: the ask
    // prompt is the empty string, the command prompt
    // never is (C1 composition; the frame carries
    // layer 2 only).
    let host_kind = if request.system_prompt.is_empty() {
        gev_ai::context::HostPromptKind::Cli
    } else {
        gev_ai::context::HostPromptKind::CliCommand
    };
    let mut driver = match taken {
        Some(retained) => {
            taken_last_used = Some(retained.last_used);
            Driver::from_session(retained.session, cfg, None, &request.system_prompt, host_kind)
        }
        None => {
            let mut driver = Driver::new_with_id(
                cfg,
                None,
                &request.system_prompt,
                events.session_id.clone(),
                host_kind,
            );
            if let Some(environment) = environment {
                driver.set_execution_environment(environment);
            }
            if let Some(scope) = shell_scope {
                driver
                    .attach_exec_scope(scope)
                    .map_err(|_| invalid("the daemon shell scope could not be attached"))?;
            }
            driver
                .attach_shell_executor(Arc::clone(executor))
                .map_err(|_| invalid("the daemon shell executor could not be attached"))?;
            driver
        }
    };
    // The executing session adopted the connection's
    // identity; its turn identity is the one the
    // pre-driver events already carried.
    events.turn_id = driver.turn_id();
    if request.detach {
        // PG5: dispatch to a daemon-owned execution and
        // serve this connection as its first consumer.
        // The turn identity is reserved now (amendment D1′):
        // the execution registers under it, and the
        // number is burned even if the turn ends
        // before committing.
        events.turn_id = driver.reserve_turn_id();
        return serve_detached(
            stream,
            events,
            driver,
            request,
            initial_message,
            target,
            resolved.provider_name.clone(),
            resolved.model.clone(),
            mode,
            allowlist,
            credential_vars,
            Arc::clone(store),
            registry,
            permit,
        );
    }

    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut byte = [0];
            while !done.load(Ordering::Acquire) {
                match controls.read(&mut byte) {
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::TimedOut
                                | io::ErrorKind::WouldBlock
                                | io::ErrorKind::Interrupted
                        ) => {}
                    _ => {
                        // v1 accepts a cancel byte. EOF also cancels the turn.
                        cancel.store(true, Ordering::Release);
                        return;
                    }
                }
            }
        });
        let mut send_error;
        let mut timed_out = false;
        let mut drove = false;
        {
            let mut written = events.write(
                &mut stream,
                Event::Diagnostic(format!(
                    "{} | {}",
                    resolved.provider_name, resolved.model
                )),
            );
            // A created session's daemon-issued id
            // is reported before dispatch, on the
            // diagnostic channel (stderr at the
            // client; stdout stays answer-only). If
            // the first turn never commits, nothing
            // is retained under the id (PG4).
            if written.is_ok() && mode == Mode::Create {
                written = events.write(
                    &mut stream,
                    Event::Diagnostic(format!("gev: session {}", events.session_id)),
                );
            }
            send_error = written.err();
        }
        if send_error.is_none() {
            drove = true;
            driver.drive_daemon_shell(
                &request.question,
                initial_message,
                &target,
                &request.logging,
                || cancel.load(Ordering::Acquire),
                |event| {
                    timed_out |= matches!(&event, Event::TimedOut);
                    send_error = events.write(&mut stream, event).err();
                    send_error.is_none()
                },
                |_| {},
            );
            if timed_out {
                driver.cancel();
            }
        }
        // Consumer completion: `Finished` is attempted
        // before waiting for the worker on every path
        // (normal, interrupted, timed-out, refused), so
        // completion always precedes release on the
        // wire and the consumer learns the outcome
        // promptly. An earlier send error does not skip
        // the attempt; whether it was delivered gates
        // the `Released` attempt below.
        let finished = events.write(&mut stream, Event::Finished);
        // Execution release, in order: the request
        // worker has terminated (which, since G7's
        // async transport, implies the local transport
        // socket is closed), the driver is dropped (the
        // session log is finalized, `session_end` last
        // and exactly once), and the permit drop frees
        // the execution slot. Cleanup is unconditional
        // and never depends on `Finished` or `Released`
        // delivery. Session closure is this function
        // returning: the stream drops and the consumer
        // observes EOF after `Released` (lagging by the
        // watcher's <=100 ms poll).
        //
        // For a retained session (PG4) the drop is a
        // hand-back instead: after the same worker wait,
        // the session returns to the store — its log
        // stays open and `session_end` is deferred to
        // closure, expiry, or daemon shutdown — and the
        // rest of the order is unchanged. A created
        // session whose turn never committed is dropped
        // like a one-shot; nothing is retained under its
        // id. Hand-back never depends on `Finished` or
        // `Released` delivery.
        driver.wait_for_worker();
        match mode {
            Mode::OneShot => drop(driver),
            Mode::Create if driver.committed_turns() == 0 => drop(driver),
            _ => {
                let session = driver.into_session();
                let key = session.id().to_string();
                let last_used = if drove {
                    Instant::now()
                } else {
                    taken_last_used.unwrap_or_else(Instant::now)
                };
                let profile_name = session
                    .config()
                    .map(|c| c.profile_name.clone())
                    .unwrap_or_else(|| gev_ai::profile::DEFAULT_PROFILE.to_string());
                store.lock().unwrap().insert(
                    key,
                    RetainedSession {
                        session,
                        last_used,
                        profile_name,
                        shell_env_allow: allowlist,
                        shell_env_credential_vars: credential_vars,
                    },
                );
            }
        }
        drop(permit);
        if finished.is_ok() {
            // Best-effort: a disconnect or write error
            // makes release unobservable to that
            // consumer; it does not fail the session.
            let _ = events.write(&mut stream, Event::Released);
        }
        let result = match send_error {
            Some(error) => Err(error),
            None => finished,
        };
        done.store(true, Ordering::Release);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn daemon_endpoint_classifier_distinguishes_startup_from_errors() {
        use io::ErrorKind;
        let classify = |kind: ErrorKind| classify_status_connect_error(kind.into());
        assert!(matches!(classify(ErrorKind::NotFound), DaemonQuery::NotRunning));
        assert_eq!(
            matches!(classify(ErrorKind::ConnectionRefused), DaemonQuery::NotRunning),
            cfg!(unix)
        );
        assert!(matches!(classify(ErrorKind::WouldBlock), DaemonQuery::Busy));
        assert!(matches!(classify(ErrorKind::ConnectionAborted), DaemonQuery::Unresponsive));
        assert!(matches!(
            classify(ErrorKind::PermissionDenied),
            DaemonQuery::Unavailable(error) if error.kind() == ErrorKind::PermissionDenied
        ));

        let mut frame = Vec::new();
        write_frame(&mut frame, &serde_json::json!({
            "error": "incompatible AI daemon protocol version"
        })).unwrap();
        assert!(matches!(read_status_reply(&mut frame.as_slice()), DaemonQuery::Incompatible));

        assert!(matches!(
            read_status_reply(&mut Cursor::new([])),
            DaemonQuery::Unresponsive
        ));
    }

    /// PG6 contract L6'': admission and shutdown are
    /// transitions of ONE state — a held permit makes
    /// shutdown refuse without changing the state, a
    /// claimed shutdown admits nothing, and a second
    /// claim reports Already.
    /// Admission read with the socket timeout unarmed
    /// (the macOS peer-closed EINVAL race): a Busy frame
    /// already in the buffer is still read, and a silent
    /// peer times out instead of hanging forever.
    #[cfg(unix)]
    #[test]
    fn unarmed_admission_read_is_bounded_and_reads_busy() {
        use std::os::unix::net::UnixStream;
        let (mut client, mut server) = UnixStream::pair().unwrap();
        write_frame(&mut server, &Admission::Busy).unwrap();
        drop(server);
        let admission =
            read_admission_within(&mut client, false, Duration::from_secs(2)).unwrap();
        assert!(matches!(admission, Admission::Busy));

        let (mut client, _server) = UnixStream::pair().unwrap();
        let started = std::time::Instant::now();
        let error = match read_admission_within(&mut client, false, Duration::from_millis(200)) {
            Ok(_) => panic!("silent peer must time out"),
            Err(error) => error,
        };
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn lifecycle_state_makes_dispatch_and_shutdown_mutually_exclusive() {
        let lifecycle = Arc::new(Lifecycle::new());
        let permit = lifecycle.try_admit().expect("first admission succeeds");
        assert!(lifecycle.execution_active());
        assert!(lifecycle.try_admit().is_none(), "second admission is Busy");
        assert!(
            matches!(lifecycle.claim_shutdown(), ShutdownClaim::Busy),
            "shutdown refuses while a permit is outstanding"
        );
        assert!(
            lifecycle.execution_active(),
            "the refused claim left the state unchanged"
        );
        drop(permit);
        assert!(!lifecycle.execution_active());
        assert!(matches!(
            lifecycle.claim_shutdown(),
            ShutdownClaim::Claimed
        ));
        assert!(
            lifecycle.try_admit().is_none(),
            "no execution is admitted after shutdown commits"
        );
        assert!(matches!(
            lifecycle.claim_shutdown(),
            ShutdownClaim::Already
        ));
    }

    #[test]
    fn daemon_event_ids_are_unique_across_sessions_and_ordered_within_each() {
        let mut bytes = Vec::new();
        let mut first = EventSequence::new(new_session_id());
        first.write(&mut bytes, Event::Dispatched).unwrap();
        use gev_ai::session::{AnswerDisposition, Outcome};
        let replay = [
            Event::Engine(Outcome::AnswerCompleted {
                usage: None,
                disposition: AnswerDisposition::ToolBatch,
            }),
            Event::Engine(Outcome::ExecutionRefused {
                execution_id: gev_ai::exec::ExecutionId(1),
                reason: "no shell executor attached".into(),
            }),
            Event::Engine(Outcome::TurnEnded),
            Event::Finished,
            Event::Released,
        ]
        .map(|event| first.build(event).unwrap());
        for payload in &replay {
            write_frame_bytes(&mut bytes, payload).unwrap();
        }
        let mut second = EventSequence::new(new_session_id());
        second.write(&mut bytes, Event::Dispatched).unwrap();
        let mut events = Cursor::new(bytes);
        let start: SessionEvent = read_frame(&mut events).unwrap();
        let mut replayed = Vec::new();
        for seq in 2..=6 {
            let frame: SessionEvent = read_frame(&mut events).unwrap();
            assert_eq!(frame.sequence, seq);
            assert_eq!(frame.session_id, start.session_id);
            assert_eq!(frame.turn_id, start.turn_id);
            replayed.push(frame.event);
        }
        assert!(matches!(
            replayed.as_slice(),
            [
                Event::Engine(Outcome::AnswerCompleted {
                    disposition: AnswerDisposition::ToolBatch,
                    ..
                }),
                Event::Engine(Outcome::ExecutionRefused { .. }),
                Event::Engine(Outcome::TurnEnded),
                Event::Finished,
                Event::Released,
            ]
        ));
        let next: SessionEvent = read_frame(&mut events).unwrap();
        assert_eq!((start.sequence, next.sequence), (1, 1));
        assert_ne!(start.session_id, next.session_id);
        // The turn identity is distinct from the session
        // identity and shared by the turn's events.
        assert_eq!(start.turn_id, format!("{}/1", start.session_id));
        assert_ne!(start.turn_id, next.turn_id);
    }

    #[test]
    fn daemon_assembly_matches_client_assembly_for_every_policy() {
        // The runtime-assembled first message must equal the client's
        // own assembly byte for byte, and ignore context_policy for CLI
        // documents — for piped input and for the bare ask.
        use gev_ai::client::ContextPolicy;
        let doc = crate::SnapshotDoc::from_piped("fn alpha() {\n    alpha_body_marker\n}\n");
        let turn = Turn::with_doc("explain alpha", doc);
        let request = request_from_turn(&turn, &Selection::NONE, "host prompt", LogSetting::Off, None, false);
        for policy in [
            ContextPolicy::View,
            ContextPolicy::Folded,
            ContextPolicy::Full,
        ] {
            assert_eq!(
                assemble_first_message(&request),
                turn.first_message(policy),
                "policy {policy:?}"
            );
        }
        let bare = Turn::bare("ordinary question");
        let request = request_from_turn(&bare, &Selection::NONE, "host prompt", LogSetting::Off, None, false);
        assert_eq!(assemble_first_message(&request), "ordinary question");
    }

    #[test]
    fn daemon_request_rejects_the_version_1_shape() {
        // A version-1 request (client-resolved fields, no
        // system_prompt, no assembly) must not deserialize into the
        // version-2 Request: unknown fields are denied, so a stale
        // shape fails loudly instead of being silently misread.
        let v1 = serde_json::json!({
            "version": 1,
            "selection": {"provider": null, "model": null},
            "expected_config": "abc",
            "expected_proxy": "def",
            "question": "q",
            "initial_message": "assembled elsewhere",
            "ranges": [],
            "breadcrumb": "",
            "document": {"lines": []},
            "logging": "Off",
        });
        assert!(serde_json::from_value::<Request>(v1).is_err());
        // The retired NEED-era document `sections` field is not part of the
        // current contract and is denied like any other unknown field.
        let mut stale_document = serde_json::to_value(
            request_from_turn(&Turn::bare("q"), &Selection::NONE, "", LogSetting::Off, None, false),
        )
        .unwrap();
        stale_document["document"]["sections"] = serde_json::json!([]);
        assert!(serde_json::from_value::<Request>(stale_document).is_err());
        // An unknown field on an otherwise current shape is denied too.
        let mut v2 = serde_json::to_value(
            request_from_turn(&Turn::bare("q"), &Selection::NONE, "", LogSetting::Off, None, false),
        )
        .unwrap();
        v2.as_object_mut().unwrap().insert("surprise".into(), 1.into());
        assert!(serde_json::from_value::<Request>(v2).is_err());
    }

    #[test]
    fn daemon_request_carries_the_host_system_prompt() {
        let request = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "HOST PROMPT PIN",
            LogSetting::Off,
            None,
            false,
        );
        assert_eq!(request.system_prompt, "HOST PROMPT PIN");
        assert_eq!(request.version, VERSION);
    }

    #[test]
    fn daemon_resolution_reads_the_current_configuration() {
        let root = gev_ai::temp::TestDir::new("gev-daemon-current");
        let write = |model: &str| {
            std::fs::write(
                root.join("ai.toml"),
                format!(
                    "[[providers]]\nname = \"Fixture\"\nbase_url = \"http://127.0.0.1:1/v1\"\nmodel = \"{model}\"\nauth = \"none\"\n"
                ),
            )
            .unwrap();
        };
        write("model-a");
        let request = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            None,
            false,
        );
        let first = resolve(&root, &request).expect("initial resolution");
        assert_eq!(first.model, "model-a");
        write("model-b");
        let second = resolve(&root, &request).expect("current resolution");
        assert_eq!(second.model, "model-b");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn daemon_rejects_invalid_sizes_before_reading_the_message() {
        for size in [0, MAX_FRAME as u32 + 1] {
            let error = read_frame::<Request>(&mut Cursor::new(size.to_be_bytes()))
                .err()
                .unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn session_selection_shapes_round_trip_and_reject_unknown_fields() {
        // PG4: the request's session field is absent for
        // the stateless default, and otherwise exactly
        // the create or resume shape.
        let bare = request_from_turn(&Turn::bare("q"), &Selection::NONE, "", LogSetting::Off, None, false);
        let value = serde_json::to_value(&bare).unwrap();
        assert_eq!(value["session"], serde_json::Value::Null);
        assert_eq!(value["detach"], serde_json::json!(false));
        let detached = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            None,
            true,
        );
        let value = serde_json::to_value(&detached).unwrap();
        assert_eq!(value["detach"], serde_json::json!(true));
        let parsed: Request = serde_json::from_value(value).unwrap();
        assert!(parsed.detach);
        let create = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            Some(SessionSel::create()),
            false,
        );
        let value = serde_json::to_value(&create).unwrap();
        assert_eq!(value["session"], serde_json::json!({"create": true, "id": null}));
        let parsed: Request = serde_json::from_value(value).unwrap();
        assert!(parsed.session.is_some_and(|sel| sel.create && sel.id.is_none()));
        let resume = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            Some(SessionSel::resume("sess-x".into())),
            false,
        );
        let value = serde_json::to_value(&resume).unwrap();
        assert_eq!(
            value["session"],
            serde_json::json!({"create": false, "id": "sess-x"})
        );
        // An unknown field inside the selection is denied.
        let mut bad = serde_json::to_value(&bare).unwrap();
        bad["session"] = serde_json::json!({"create": true, "id": null, "extra": 1});
        assert!(serde_json::from_value::<Request>(bad).is_err());
    }

    #[test]
    fn execution_record_completes_and_expires_only_after_completion() {
        // PG5 D5: a running execution never expires; a
        // completed record expires under the TTL from
        // completion, and the registry sweep drops only
        // expired records.
        let registry = ExecRegistry::default();
        let exec = Arc::new(Execution::new());
        exec.append(b"frame-1".to_vec());
        assert!(!exec.expired(Duration::ZERO));
        registry
            .lock()
            .unwrap()
            .insert("s/1".to_string(), Arc::clone(&exec));
        sweep_executions(&registry, Duration::ZERO);
        assert_eq!(registry.lock().unwrap().len(), 1, "running records stay");
        exec.complete();
        assert!(exec.expired(Duration::ZERO));
        sweep_executions(&registry, Duration::ZERO);
        assert_eq!(registry.lock().unwrap().len(), 0, "expired records go");
    }

    #[test]
    fn execution_collection_needs_the_current_generations_ack() {
        // PG5 amendments D3′/D5′: the dispatch claim is
        // generation 1; an acknowledgement from it is
        // what a pump may collect on. A gone-report
        // from an obsolete generation must not mark
        // the current consumer gone, and an ack from a
        // stale generation must not arm collection for
        // the current one.
        let exec = Execution::new();
        assert_eq!(exec.state.lock().unwrap().consumer_generation, 1);
        assert!(exec.claim().is_none(), "the dispatch consumer holds the slot");
        exec.note_ack(1);
        assert!(exec.state.lock().unwrap().acked);
        // Simulate the dispatch pump detaching and a
        // new consumer claiming generation 2.
        {
            let mut state = exec.state.lock().unwrap();
            state.consumer = false;
            state.acked = false;
        }
        let generation = exec.claim().expect("a free slot claims");
        assert_eq!(generation, 2);
        exec.note_consumer_gone(1);
        assert!(
            !exec.state.lock().unwrap().consumer_gone,
            "an obsolete watcher cannot detach the current consumer"
        );
        exec.note_ack(1);
        assert!(
            !exec.state.lock().unwrap().acked,
            "a stale generation's ack does not arm collection"
        );
        exec.note_consumer_gone(2);
        assert!(exec.state.lock().unwrap().consumer_gone);
        // Once the current consumer acknowledges, a
        // gone-report is a no-op (nothing to detach).
        let exec = Execution::new();
        exec.note_ack(1);
        exec.note_consumer_gone(1);
        assert!(!exec.state.lock().unwrap().consumer_gone);
    }

    #[test]
    fn retained_session_expiry_and_sweep() {
        // PG4: expiry is measured from the last turn's
        // release; the sweep drops exactly the expired
        // entries.
        let store = SessionStore::default();
        let old = RetainedSession {
            session: Session::with_id("sess-old".into()),
            last_used: Instant::now() - Duration::from_secs(120),
            profile_name: "default".to_string(),
            shell_env_allow: Vec::new(),
            shell_env_credential_vars: Vec::new(),
        };
        let fresh = RetainedSession {
            session: Session::with_id("sess-fresh".into()),
            last_used: Instant::now(),
            profile_name: "default".to_string(),
            shell_env_allow: Vec::new(),
            shell_env_credential_vars: Vec::new(),
        };
        assert!(old.expired(Duration::from_secs(60)));
        assert!(!fresh.expired(Duration::from_secs(60)));
        {
            let mut map = store.lock().unwrap();
            map.insert("sess-old".into(), old);
            map.insert("sess-fresh".into(), fresh);
        }
        sweep_expired(&store, Duration::from_secs(60));
        let map = store.lock().unwrap();
        assert!(!map.contains_key("sess-old"));
        assert!(map.contains_key("sess-fresh"));
    }

    #[test]
    fn forwarded_environment_transport_round_trips_platform_os_strings_losslessly() {
        #[cfg(unix)]
        let (name, value) = {
            use std::os::unix::ffi::OsStringExt;
            (
                OsString::from_vec(vec![b'G', 0xff, b'_', 0x80]),
                OsString::from_vec(vec![0xfe, b'v', b'a', b'l']),
            )
        };
        #[cfg(windows)]
        let (name, value) = {
            use std::os::windows::ffi::OsStringExt;
            (
                OsString::from_wide(&[0x0047, 0xD800]),
                OsString::from_wide(&[0xDC00, 0x0076]),
            )
        };
        let encoded = EncodedEnvironment {
            entries: vec![EncodedEnvironmentEntry {
                name: encode_environment_os(&name),
                value: encode_environment_os(&value),
            }],
        };
        let frame = serde_json::to_vec(&encoded).unwrap();
        let parsed: EncodedEnvironment = serde_json::from_slice(&frame).unwrap();
        let decoded = parsed.decode().expect("lossless round trip");
        assert_eq!(decoded, vec![(name, value)]);
        assert!(EncodedEnvironment {
            entries: vec![EncodedEnvironmentEntry {
                name: "zz".into(),
                value: "0".into(),
            }],
        }
        .decode()
        .is_err());
    }

    #[test]
    fn environment_is_sent_only_when_opening_a_session() {
        let one_shot =
            request_from_turn(&Turn::bare("q"), &Selection::NONE, "", LogSetting::Off, None, false);
        assert!(one_shot.environment.is_some());
        let create = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            Some(SessionSel::create()),
            false,
        );
        assert!(create.environment.is_some());
        let resume = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            Some(SessionSel::resume("sess-x".into())),
            false,
        );
        assert!(resume.environment.is_none());
    }

    #[test]
    fn daemon_client_snapshot_filter_is_applied_before_encoding() {
        use std::ffi::OsString;
        let source = vec![
            (OsString::from("PATH"), OsString::from("/usr/bin:/bin")),
            (OsString::from("GEV_TEST_KEY"), OsString::from("key")),
            (OsString::from("gev_test_token"), OsString::from("token")),
            (OsString::from("GEV_TEST_MIXED_Secret"), OsString::from("secret")),
            (OsString::from("GEV_TEST_PASSWORD"), OsString::from("password")),
            (OsString::from("GITHUB_TOKEN"), OsString::from("allowed")),
            (OsString::from("OTHER_TOKEN"), OsString::from("dropped")),
            (OsString::from("PROVIDER_KEY"), OsString::from("provider")),
            (OsString::from("ORDINARY"), OsString::from("kept")),
        ];
        let allowlist = vec![
            "GITHUB_TOKEN".to_string(),
            "PROVIDER_KEY".to_string(),
        ];
        let credentials = vec![OsString::from("PROVIDER_KEY")];
        let encoded = EncodedEnvironment::from_source(&source, &allowlist, &credentials);
        let decoded = encoded.decode().expect("encoded snapshot decodes");
        let get = |name: &str| {
            decoded
                .iter()
                .find(|(key, _)| key == std::ffi::OsStr::new(name))
                .map(|(_, value)| value.clone())
        };
        assert_eq!(get("PATH"), Some(OsString::from("/usr/bin:/bin")));
        assert_eq!(get("GITHUB_TOKEN"), Some(OsString::from("allowed")));
        assert_eq!(get("ORDINARY"), Some(OsString::from("kept")));
        for name in [
            "GEV_TEST_KEY", "gev_test_token", "GEV_TEST_MIXED_Secret",
            "GEV_TEST_PASSWORD", "OTHER_TOKEN", "PROVIDER_KEY",
        ] {
            assert_eq!(get(name), None, "{name} crossed the client encoding");
        }
    }

    #[test]
    fn daemon_server_filter_cleans_new_and_retained_snapshots() {
        use std::ffi::OsString;
        let source = vec![
            (OsString::from("PATH"), OsString::from("/bin")),
            (OsString::from("GITHUB_TOKEN"), OsString::from("allowed")),
            (OsString::from("LOCAL_TOKEN"), OsString::from("dropped")),
            (OsString::from("PROVIDER_KEY"), OsString::from("provider")),
            (OsString::from("ORDINARY"), OsString::from("kept")),
        ];
        let allowlist = vec![
            "GITHUB_TOKEN".to_string(),
            "PROVIDER_KEY".to_string(),
        ];
        let credentials = vec![OsString::from("PROVIDER_KEY")];

        let mut fresh = Some(source.clone());
        let mut retained_session = Session::with_id("retained-filter".into());
        retained_session.set_execution_environment(source.clone());
        let scope = gev_ai::exec::ExecScope::new(
            std::path::PathBuf::from("."),
            gev_ai::exec::ResolvedShell {
                dialect: gev_ai::exec::ExecDialect::Bash,
                executable: std::path::PathBuf::from("/bin/bash"),
            },
            source.clone(),
        );
        retained_session.attach_exec_scope(scope).unwrap();
        let mut retained = RetainedSession {
            session: retained_session,
            last_used: Instant::now(),
            profile_name: "default".to_string(),
            shell_env_allow: allowlist.clone(),
            shell_env_credential_vars: credentials.clone(),
        };
        filter_server_environments(
            &mut fresh,
            Some(&mut retained),
            &allowlist,
            &credentials,
        );
        let check = |entries: &[(OsString, OsString)]| {
            let get = |name: &str| {
                entries
                    .iter()
                    .find(|(key, _)| key == std::ffi::OsStr::new(name))
                    .map(|(_, value)| value.clone())
            };
            assert_eq!(get("PATH"), Some(OsString::from("/bin")));
            assert_eq!(get("GITHUB_TOKEN"), Some(OsString::from("allowed")));
            assert_eq!(get("ORDINARY"), Some(OsString::from("kept")));
            assert_eq!(get("LOCAL_TOKEN"), None);
            assert_eq!(get("PROVIDER_KEY"), None);
        };
        check(fresh.as_deref().unwrap());
        let (retained_env, retained_scope) =
            retained.session.test_shell_environment_snapshots();
        check(retained_env.expect("retained snapshot present"));
        check(retained_scope.expect("retained scope present"));
    }

    #[test]
    fn daemon_client_allowlist_comes_only_from_selected_profile_config() {
        let root = gev_ai::temp::TestDir::new("gev-daemon-profile-allow");
        std::fs::write(
            root.join("ai.toml"),
            "shell_env_allow = [\"GLOBAL_TOKEN\"]\n[[providers]]\nname = \"Fixture\"\nbase_url = \"http://127.0.0.1:1/v1\"\nmodel = \"m\"\nauth = \"none\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("profiles")).unwrap();
        std::fs::write(
            root.join("profiles").join("work.toml"),
            "shell_env_allow = [\"GITHUB_TOKEN\"]\n",
        )
        .unwrap();
        let selection = Selection {
            profile: Some("work".to_string()),
            ..Selection::NONE
        };
        let (allowlist, _) = crate::prepare::shell_scope::daemon_client_filter_policy(
            &root.join("ai.toml"),
            &selection,
        );
        assert_eq!(allowlist, vec!["GITHUB_TOKEN".to_string()]);

        let default_selection = Selection::NONE;
        let (allowlist, _) = crate::prepare::shell_scope::daemon_client_filter_policy(
            &root.join("ai.toml"),
            &default_selection,
        );
        assert!(allowlist.is_empty(), "global ai.toml cannot set the allowlist");
    }

    #[test]
    fn nt1_step4_daemon_resolves_profile_inline_output_limits() {
        let root = gev_ai::temp::TestDir::new("gev-daemon-step4-limits");
        std::fs::create_dir_all(root.join("profiles")).unwrap();
        std::fs::write(
            root.join("ai.toml"),
            "[[providers]]\nname = \"Fixture\"\nbase_url = \"http://127.0.0.1:1/v1\"\nmodel = \"model-a\"\nauth = \"none\"\n",
        )
        .unwrap();
        let mut request = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            None,
            false,
        );
        request.selection.profile = Some("work".to_string());
        let profile = root.join("profiles").join("work.toml");
        std::fs::write(
            &profile,
            "provider = \"Fixture\"\nmax_inline_output_bytes = 3000\nmax_inline_output_lines = 23\n",
        )
        .unwrap();
        let cfg = resolve(&root, &request).expect("custom limits resolve");
        assert_eq!(cfg.max_inline_output_bytes, 3000);
        assert_eq!(cfg.max_inline_output_lines, 23);

        std::fs::write(&profile, "provider = \"Fixture\"\n").unwrap();
        let cfg = resolve(&root, &request).expect("omitted limits resolve");
        assert_eq!(
            cfg.max_inline_output_bytes,
            gev_ai::client::DEFAULT_MAX_INLINE_OUTPUT_BYTES
        );
        assert_eq!(
            cfg.max_inline_output_lines,
            gev_ai::client::DEFAULT_MAX_INLINE_OUTPUT_LINES
        );

        for invalid in [
            "provider = \"Fixture\"\nmax_inline_output_bytes = 0\n",
            "provider = \"Fixture\"\nmax_inline_output_lines = true\n",
            "provider = \"Fixture\"\nmax_inline_output_bytes = 1048577\n",
        ] {
            std::fs::write(&profile, invalid).unwrap();
            let error = resolve(&root, &request).expect_err("invalid value rejects");
            assert!(
                error.contains("max_inline_output_"),
                "daemon rejects invalid limits explicitly: {error}"
            );
        }
    }


    #[test]
    fn nt6_daemon_profile_parallel_shell_limit_defaults_and_rejects_invalid_values() {
        let root = gev_ai::temp::TestDir::new("gev-daemon-nt6-limits");
        std::fs::create_dir_all(root.join("profiles")).unwrap();
        std::fs::write(
            root.join("ai.toml"),
            "[[providers]]\nname = \"Fixture\"\nbase_url = \"http://127.0.0.1:1/v1\"\nmodel = \"model-a\"\nauth = \"none\"\n",
        )
        .unwrap();
        let mut request = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            None,
            false,
        );
        request.selection.profile = Some("work".to_string());
        let profile = root.join("profiles").join("work.toml");
        std::fs::write(&profile, "provider = \"Fixture\"\n").unwrap();
        let cfg = resolve(&root, &request).expect("omitted limit resolves");
        assert_eq!(cfg.max_parallel_shell_calls, 10);
        for value in [1usize, 10, 32] {
            std::fs::write(
                &profile,
                format!("provider = \"Fixture\"\nmax_parallel_shell_calls = {value}\n"),
            )
            .unwrap();
            let cfg = resolve(&root, &request).expect("valid parallel limit resolves");
            assert_eq!(cfg.max_parallel_shell_calls, value);
        }
        for invalid in [
            "provider = \"Fixture\"\nmax_parallel_shell_calls = 0\n",
            "provider = \"Fixture\"\nmax_parallel_shell_calls = -1\n",
            "provider = \"Fixture\"\nmax_parallel_shell_calls = \"10\"\n",
            "provider = \"Fixture\"\nmax_parallel_shell_calls = true\n",
            "provider = \"Fixture\"\nmax_parallel_shell_calls = 10.5\n",
            "provider = \"Fixture\"\nmax_parallel_shell_calls = 33\n",
        ] {
            std::fs::write(&profile, invalid).unwrap();
            let error = resolve(&root, &request).expect_err("invalid parallel limit rejects");
            assert!(
                error.contains("max_parallel_shell_calls"),
                "daemon profile load rejects explicitly: {error}"
            );
        }
    }

    #[test]
    fn trim_bypass_lists_resolve_on_daemon_dispatch_path() {
        let root = gev_ai::temp::TestDir::new("gev-daemon-trim-bypass");
        std::fs::create_dir_all(root.join("profiles")).unwrap();
        std::fs::write(
            root.join("ai.toml"),
            "[[providers]]\nname = \"Fixture\"\nbase_url = \"http://127.0.0.1:1/v1\"\nmodel = \"model-a\"\nauth = \"none\"\n",
        )
        .unwrap();
        let mut request = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            None,
            false,
        );
        request.selection.profile = Some("work".to_string());
        let profile = root.join("profiles").join("work.toml");
        std::fs::write(&profile, "provider = \"Fixture\"\n").unwrap();
        let cfg = resolve(&root, &request).expect("omitted bypass lists resolve");
        assert!(cfg.intelligent_tool_result_trim_bypass_extensions.is_empty());
        assert!(cfg.intelligent_tool_result_trim_bypass_paths.is_empty());

        std::fs::write(
            &profile,
            "provider = \"Fixture\"\nintelligent_tool_result_trim_bypass_extensions = \".md,.toml\"\nintelligent_tool_result_trim_bypass_paths = \"docs/A9-PLAN.md,AGENTS.md\"\n",
        )
        .unwrap();
        let cfg = resolve(&root, &request).expect("bypass lists resolve");
        assert_eq!(
            cfg.intelligent_tool_result_trim_bypass_extensions,
            vec![".md".to_string(), ".toml".to_string()]
        );
        assert_eq!(
            cfg.intelligent_tool_result_trim_bypass_paths,
            vec!["docs/A9-PLAN.md".to_string(), "AGENTS.md".to_string()]
        );

        for (field, invalid) in [
            (
                "intelligent_tool_result_trim_bypass_extensions",
                "provider = \"Fixture\"\nintelligent_tool_result_trim_bypass_extensions = \"md\"\n",
            ),
            (
                "intelligent_tool_result_trim_bypass_paths",
                "provider = \"Fixture\"\nintelligent_tool_result_trim_bypass_paths = \"../docs/A9-PLAN.md\"\n",
            ),
        ] {
            std::fs::write(&profile, invalid).unwrap();
            let error = resolve(&root, &request).expect_err("invalid bypass list rejects");
            assert!(error.contains(field), "{error}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn collapse_protect_recent_segments_resolves_on_daemon_dispatch_path() {
        let root = gev_ai::temp::TestDir::new("gev-daemon-collapse-tail");
        std::fs::create_dir_all(root.join("profiles")).unwrap();
        std::fs::write(
            root.join("ai.toml"),
            "[[providers]]\nname = \"Fixture\"\nbase_url = \"http://127.0.0.1:1/v1\"\nmodel = \"model-a\"\nauth = \"none\"\n",
        )
        .unwrap();
        let mut request = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            None,
            false,
        );
        request.selection.profile = Some("work".to_string());
        let profile = root.join("profiles").join("work.toml");
        std::fs::write(&profile, "provider = \"Fixture\"\n").unwrap();
        let cfg = resolve(&root, &request).expect("omitted tail protection resolves");
        assert_eq!(cfg.collapse_protect_recent_segments, 1);

        for value in [0u64, 3] {
            std::fs::write(
                &profile,
                format!(
                    "provider = \"Fixture\"\ncollapse_protect_recent_segments = {value}\n"
                ),
            )
            .unwrap();
            let cfg = resolve(&root, &request).expect("tail protection resolves");
            assert_eq!(cfg.collapse_protect_recent_segments, value);
        }

        for invalid in ["-1", "\"2\""] {
            std::fs::write(
                &profile,
                format!(
                    "provider = \"Fixture\"\ncollapse_protect_recent_segments = {invalid}\n"
                ),
            )
            .unwrap();
            let error = resolve(&root, &request).expect_err("invalid tail protection rejects");
            assert!(
                error.contains("collapse_protect_recent_segments"),
                "{error}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn context_window_resolves_on_daemon_dispatch_path() {
        let root = gev_ai::temp::TestDir::new("gev-daemon-context-window");
        std::fs::create_dir_all(root.join("profiles")).unwrap();
        let provider = "\
[[providers]]
name = \"Fixture\"
base_url = \"http://127.0.0.1:1/v1\"
model = \"model-a\"
auth = \"none\"
";
        std::fs::write(
            root.join("ai.toml"),
            format!(
                "{provider}\n[[models]]\nprovider = \"Fixture\"\nmodel = \"model-a\"\ncontext_window = 128000\n\n\
                 [[models]]\nprovider = \"Fixture\"\nmodel = \"model-b\"\ncontext_window = 64000\n"
            ),
        )
        .unwrap();
        let request = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            None,
            false,
        );
        let cfg = resolve(&root, &request).expect("daemon resolves declared window");
        assert_eq!(cfg.model, "model-a");
        assert_eq!(cfg.context_window, Some(128000));

        // A named profile model override changes which entry matches.
        std::fs::write(
            root.join("profiles").join("work.toml"),
            "provider = \"Fixture\"\nmodel = \"model-b\"\n",
        )
        .unwrap();
        let mut profile_request = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            None,
            false,
        );
        profile_request.selection.profile = Some("work".to_string());
        let cfg = resolve(&root, &profile_request).expect("daemon resolves profile window");
        assert_eq!(cfg.model, "model-b");
        assert_eq!(cfg.context_window, Some(64000));

        // No declared entry yields no window on the daemon path.
        std::fs::write(root.join("ai.toml"), provider).unwrap();
        let cfg = resolve(&root, &request).expect("daemon resolves without metadata");
        assert_eq!(cfg.context_window, None);

        // Strict validation rejects an invalid models entry at daemon config load.
        std::fs::write(
            root.join("ai.toml"),
            format!(
                "{provider}\n[[models]]\nprovider = \"Fixture\"\nmodel = \"model-a\"\ncontext_window = -1\n"
            ),
        )
        .unwrap();
        let error = resolve(&root, &request).expect_err("invalid metadata rejects");
        assert!(error.contains("[[models]] entry 1"), "{error}");
        assert!(error.contains("context_window"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn profile_runtime_settings_resolve_on_daemon_dispatch_path() {
        let root = gev_ai::temp::TestDir::new("gev-daemon-profile-runtime");
        std::fs::create_dir_all(root.join("profiles")).unwrap();
        std::fs::write(
            root.join("ai.toml"),
            "[[providers]]\nname = \"Fixture\"\nbase_url = \"http://127.0.0.1:1/v1\"\nmodel = \"model-a\"\nauth = \"none\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("profiles").join("work.toml"),
            "provider = \"Fixture\"\ntemperature = 0.7\nshell_timeout_seconds = 17\nrecording = \"off\"\nmarkdown = \"off\"\nquiet = \"on\"\n",
        )
        .unwrap();
        let mut request = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            None,
            false,
        );
        request.selection.profile = Some("work".to_string());
        let cfg = resolve(&root, &request).expect("daemon resolves profile runtime settings");
        assert_eq!(cfg.temperature, Some(0.7));
        assert_eq!(cfg.shell_timeout_seconds, 17);
        assert!(!cfg.recording);
        assert!(!cfg.markdown);
        assert!(cfg.quiet);
        let _ = std::fs::remove_dir_all(&root);
    }

}
