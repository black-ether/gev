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
//!   assembled first message, fetched NEED content).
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
//! - **Explicit closure.** A `{ "version": 5,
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

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "daemon/unix.rs"]
mod local;
#[cfg(windows)]
#[path = "daemon/windows.rs"]
mod local;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gev_ai::ailog::{new_session_id, sha256_hex, TargetInfo};
use gev_ai::client::{AiConfig, AiProviders, AuthMethod};
use gev_ai::retrieval::{HostDocument, SectionEntry};
use gev_ai::session::Session;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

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
/// combinations refuse cleanly the same way.
const VERSION: u16 = 5;
const MAX_FRAME: usize = 64 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const BUSY: &str = "the AI daemon is busy with another session";
/// The second-daemon refusal, shared by the Unix and
/// Windows bind paths so the message cannot drift
/// between platforms (PG3 G7 S7: it previously
/// surfaced the generic file-lock text).
pub(crate) const ALREADY_RUNNING: &str =
    "another gev AI daemon is already running for this config root";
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

/// The document acquisition outputs the executing runtime needs to
/// assemble the first message under its own resolved context policy:
/// the document's identity fields and the two rendered texts the
/// client derived from its snapshot (folded view and outline). The
/// policy choice itself — which builder, which combination — happens
/// in the daemon; no pre-assembled message crosses IPC.
#[derive(Serialize, Deserialize)]
struct Assembly {
    name: String,
    lang: String,
    header: String,
    view_text: String,
    outline_text: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Document {
    lines: Vec<String>,
    sections: Vec<SectionEntry>,
}

impl HostDocument for Document {
    fn source_lines(&self) -> &[String] {
        &self.lines
    }

    fn section_entries(&self) -> Vec<SectionEntry> {
        self.sections.clone()
    }

    fn find_match_lines(&self, term: &str) -> Vec<usize> {
        crate::find_snapshot_lines(&self.lines, term)
    }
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
        write_frame(
            stream,
            &SessionEvent {
                session_id: self.session_id.clone(),
                turn_id: self.turn_id.clone(),
                sequence: self.next,
                event,
            },
        )?;
        self.next += 1;
        Ok(())
    }
}

fn write_frame(stream: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_FRAME {
        return Err(invalid("AI daemon message exceeds the 64 MiB frame limit"));
    }
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)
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

pub(crate) fn ask(
    turn: &Turn,
    selection: &Selection,
    system_prompt: &str,
    ai_path: &Path,
    log: bool,
    log_dir: Option<&str>,
    session: Option<SessionSel>,
) -> Result<String, i32> {
    ask_over_ipc(turn, selection, system_prompt, ai_path, log, log_dir, session)
        .map_err(report_error)?
}

fn ask_over_ipc(
    turn: &Turn,
    selection: &Selection,
    system_prompt: &str,
    ai_path: &Path,
    log: bool,
    log_dir: Option<&str>,
    session: Option<SessionSel>,
) -> io::Result<Result<String, i32>> {
    let mut stream = local::connect(&endpoint_key(&config_root(ai_path)?)).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "could not connect ({error}). Start `gev --serve-ai` under the same config root"
            ),
        )
    })?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    match read_frame(&mut stream)? {
        Admission::Ready { version: VERSION } => {}
        Admission::Ready { .. } => return Err(invalid("incompatible AI daemon protocol version")),
        Admission::Busy => return Err(io::Error::new(io::ErrorKind::WouldBlock, BUSY)),
    }
    let logging = LogSetting::resolve(log, log_dir).unwrap_or_else(|error| {
        eprintln!("gev: --log: {error} — asking without logging");
        LogSetting::Off
    });
    let request = request_from_turn(turn, selection, system_prompt, logging, session);
    write_frame(&mut stream, &request)?;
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
                stream.set_read_timeout(Some(IO_TIMEOUT))?;
            }
            Event::Released => match finished {
                Some(outcome) => return Ok(outcome),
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
fn request_from_turn(
    turn: &Turn,
    selection: &Selection,
    system_prompt: &str,
    logging: LogSetting,
    session: Option<SessionSel>,
) -> Request {
    Request {
        version: VERSION,
        selection: Selection {
            provider: selection.provider.clone(),
            model: selection.model.clone(),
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
                sections: doc.sections.clone(),
            }),
        assembly: turn.doc.as_ref().map(|doc| Assembly {
            name: doc.name.clone(),
            lang: doc.lang.clone(),
            header: doc.header.clone(),
            view_text: doc.view_text(),
            outline_text: crate::render_outline_text(&doc.tree),
        }),
        logging,
        session,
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
    let ai_path = gev_ai::paths::config_file_path_with(&crate::env_get, "ai.toml")
        .ok_or_else(|| invalid("no AI configuration root"))?;
    let mut stream =
        local::connect(&endpoint_key(&config_root(&ai_path)?)).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "could not connect ({error}). Start `gev --serve-ai` under the same config root"
                ),
            )
        })?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    match read_frame(&mut stream)? {
        Admission::Ready { version: VERSION } => {}
        Admission::Ready { .. } => return Err(invalid("incompatible AI daemon protocol version")),
        Admission::Busy => return Err(io::Error::new(io::ErrorKind::WouldBlock, BUSY)),
    }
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

pub(crate) fn serve() -> io::Result<()> {
    let path = gev_ai::paths::config_file_path_with(&crate::env_get, "ai.toml")
        .ok_or_else(|| invalid("no AI configuration root"))?;
    let root = config_root(&path)?;
    let mut listener = local::Listener::bind(&endpoint_key(&root))?;
    let root = Arc::new(root);
    let busy = Arc::new(AtomicBool::new(false));
    // Retained sessions (PG4) live and die with the
    // daemon: the store drops with this frame, which
    // ends every retained session (each logger's drop
    // writes its `session_end`).
    let store = Arc::new(SessionStore::default());
    let ttl = session_ttl();
    println!("gev: AI daemon ready");
    io::stdout().flush()?;
    loop {
        let mut stream = listener.accept()?;
        if busy.swap(true, Ordering::AcqRel) {
            stream.set_write_timeout(Some(IO_TIMEOUT))?;
            let _ = write_frame(&mut stream, &Admission::Busy);
            continue;
        }
        let permit = Permit(Arc::clone(&busy));
        let root = Arc::clone(&root);
        let store = Arc::clone(&store);
        std::thread::spawn(move || {
            let _ = serve_client(stream, &root, permit, &store, ttl);
        });
    }
}

struct Permit(Arc<AtomicBool>);

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn resolve(root: &Path, request: &Request) -> Result<AiConfig, String> {
    if request.version != VERSION {
        return Err("incompatible AI daemon protocol version".into());
    }
    if request.document.sections.iter().any(|section| {
        section.start_line == 0
            || section.start_line > section.end_line
            || section.end_line > request.document.lines.len()
    }) {
        return Err("the AI daemon was given invalid document section ranges".into());
    }
    let ai = root.join("ai.toml");
    if !ai.is_file() {
        return Err("the daemon needs an existing keyless provider configuration".into());
    }
    let slice =
        gev_ai::aistate::load_from_path_checked(&root.join("state.toml")).map_err(|error| {
            format!("AI state could not be read reliably ({error}); nothing was sent")
        })?;
    let cfg = crate::resolve_selection(&AiProviders::load_from(&ai), &slice, &request.selection)?;
    if let Some(block) = &cfg.selection_block {
        return Err(format!(
            "the selected provider '{}' is blocked: {}",
            block.provider_name, block.reason
        ));
    }
    if cfg.auth != AuthMethod::None {
        return Err(KEYLESS_ONLY.into());
    }
    Ok(cfg)
}

/// Assemble the first user message from the request's acquisition
/// outputs under the daemon-resolved context policy — the same
/// gev-ai builders, in the same combinations, as the client's own
/// `SnapshotDoc::context_message`, so the provider request bytes are
/// identical whichever runtime executes. A document-free ask sends
/// the bare question.
fn assemble_first_message(request: &Request, cfg: &AiConfig) -> String {
    use gev_ai::client::ContextPolicy;
    let Some(assembly) = &request.assembly else {
        return request.question.clone();
    };
    match cfg.context_policy {
        ContextPolicy::View => gev_ai::context::view_context_message(
            &assembly.name,
            &assembly.lang,
            &assembly.view_text,
            &request.question,
        ),
        ContextPolicy::Folded => gev_ai::context::folded_context_message(
            &assembly.name,
            &assembly.lang,
            &assembly.view_text,
            &format!(
                "{} (the whole file, {} lines) — reference only: \
                 no source is attached",
                assembly.header,
                request.document.lines.len()
            ),
            &[],
            &request.question,
        ),
        ContextPolicy::Full => gev_ai::context::context_message(
            &assembly.name,
            &assembly.lang,
            &assembly.outline_text,
            &whole_target(assembly, &request.document.lines),
            &request.question,
        ),
    }
}

/// The document itself as the context target, mirroring the client's
/// `SnapshotDoc::whole_target` from the shipped lines and name.
fn whole_target(assembly: &Assembly, lines: &[String]) -> gev_ai::context::Target {
    let source = lines.join("\n");
    let end = lines.len().max(1);
    gev_ai::context::Target {
        title: assembly.name.clone(),
        breadcrumb: assembly.name.clone(),
        start_line: 1,
        end_line: end,
        source: source.clone(),
        gap: false,
        selection: false,
        blocks: vec![gev_ai::context::TargetBlock {
            start_line: 1,
            end_line: end,
            source,
        }],
        container: None,
    }
}

/// The dispatch-time freshness recheck (G3/E1, placed per E2):
/// re-resolve the request's selection from a fresh checked load
/// immediately before the driver dispatches and compare with the
/// initial resolution using gev-ai's freshness semantics — the
/// daemon-side mirror of embedded mode's
/// verify_fresh_before_dispatch. The comparison covers exactly the
/// fields `freshness_change` compares: the selection block, the
/// provider name, the endpoint, the auth method, the credential
/// reference (credential id or key env var), and the model. A
/// change in one of those landing between resolution and dispatch
/// refuses here, before anything is sent. This restores no client
/// agreement: both resolutions are the daemon's own, from its own
/// current files.
fn recheck_fresh(root: &Path, request: &Request, resolved: &AiConfig) -> Result<(), String> {
    let fresh = resolve(root, request)?;
    if let Some(change) = gev_ai::client::freshness_change(resolved, &fresh) {
        return Err(format!(
            "{} since the daemon resolved the configuration for this ask; nothing was sent",
            crate::freshness_change_text(change, resolved, &fresh)
        ));
    }
    Ok(())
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

fn serve_client(
    mut stream: local::Stream,
    root: &Path,
    permit: Permit,
    store: &SessionStore,
    ttl: Duration,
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
        .map_err(|error| invalid(&format!("invalid AI daemon request ({error})")))?;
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
    let request: Request = match serde_json::from_value(value) {
        Ok(request) => request,
        Err(error) => {
            return refuse_before_dispatch(
                &mut stream,
                &mut events,
                permit,
                format!("invalid AI daemon request ({error})"),
            );
        }
    };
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
    let cfg = match resolve(root, &request) {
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
    let initial_message = assemble_first_message(&request, &cfg);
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
        let resolved = cfg.clone();
        // A resumed turn runs the retained session
        // itself — its identity, history, turn sequence
        // and logger continue — under this connection's
        // freshly resolved configuration. A one-shot or
        // created turn mints a fresh session adopting
        // the connection's identity, as before (PG3).
        let mut taken_last_used = None;
        let mut driver = match taken {
            Some(retained) => {
                taken_last_used = Some(retained.last_used);
                Driver::from_session(retained.session, cfg, None, &request.system_prompt)
            }
            None => Driver::new_with_id(
                cfg,
                None,
                &request.system_prompt,
                events.session_id.clone(),
            ),
        };
        // The executing session adopted the connection's
        // identity; its turn identity is the one the
        // pre-driver events already carried.
        events.turn_id = driver.turn_id();
        let mut send_error = None;
        let mut timed_out = false;
        let mut refused = false;
        let mut drove = false;
        // Dispatch-time freshness (E2 placement): the recheck runs
        // here — after assembly, control-thread setup, and driver
        // construction, immediately before drive — and the asking
        // diagnostic is reported only after it succeeds, so a
        // refusal carries no `asking …` line and the names are the
        // verified resolution's own.
        match recheck_fresh(root, &request, &resolved) {
            Ok(()) => {
                let mut written = events.write(
                    &mut stream,
                    Event::Diagnostic(format!(
                        "gev: asking {} ({})…",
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
            Err(reason) => {
                refused = true;
                send_error = events.write(&mut stream, Event::Failed(reason)).err();
            }
        }
        if !refused && send_error.is_none() {
            drove = true;
            driver.drive(
                &request.question,
                initial_message,
                &target,
                &request.document,
                &request.logging,
                || cancel.load(Ordering::Acquire),
                |event| {
                    timed_out |= matches!(&event, Event::TimedOut);
                    send_error = events.write(&mut stream, event).err();
                    send_error.is_none()
                },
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
                store.lock().unwrap().insert(
                    key,
                    RetainedSession {
                        session,
                        last_used,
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
    fn daemon_event_ids_are_unique_across_sessions_and_ordered_within_each() {
        let mut bytes = Vec::new();
        let mut first = EventSequence::new(new_session_id());
        first.write(&mut bytes, Event::Dispatched).unwrap();
        first.write(&mut bytes, Event::Finished).unwrap();
        let mut second = EventSequence::new(new_session_id());
        second.write(&mut bytes, Event::Dispatched).unwrap();
        let mut events = Cursor::new(bytes);
        let start: SessionEvent = read_frame(&mut events).unwrap();
        let end: SessionEvent = read_frame(&mut events).unwrap();
        let next: SessionEvent = read_frame(&mut events).unwrap();
        assert_eq!((start.sequence, end.sequence, next.sequence), (1, 2, 1));
        assert_eq!(start.session_id, end.session_id);
        assert_ne!(start.session_id, next.session_id);
        // The turn identity is distinct from the session
        // identity and shared by the turn's events.
        assert_eq!(start.turn_id, format!("{}/1", start.session_id));
        assert_eq!(start.turn_id, end.turn_id);
        assert_ne!(start.turn_id, next.turn_id);
        assert!(matches!(end.event, Event::Finished));
    }

    #[test]
    fn daemon_assembly_matches_client_assembly_for_every_policy() {
        // The runtime-assembled first message must equal the client's
        // own assembly byte for byte, under every context policy —
        // for a piped document (no structure) and for the bare ask.
        use gev_ai::client::ContextPolicy;
        let doc = crate::SnapshotDoc::from_piped("fn alpha() {\n    alpha_body_marker\n}\n");
        let turn = Turn::with_doc("explain alpha", doc);
        let request = request_from_turn(&turn, &Selection::NONE, "host prompt", LogSetting::Off, None);
        for policy in [
            ContextPolicy::View,
            ContextPolicy::Folded,
            ContextPolicy::Full,
        ] {
            let mut cfg = AiConfig::default();
            cfg.context_policy = policy;
            assert_eq!(
                assemble_first_message(&request, &cfg),
                turn.first_message(policy),
                "policy {policy:?}"
            );
        }
        let bare = Turn::bare("ordinary question");
        let request = request_from_turn(&bare, &Selection::NONE, "host prompt", LogSetting::Off, None);
        let cfg = AiConfig::default();
        assert_eq!(assemble_first_message(&request, &cfg), "ordinary question");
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
            "document": {"lines": [], "sections": []},
            "logging": "Off",
        });
        assert!(serde_json::from_value::<Request>(v1).is_err());
        // An unknown field on an otherwise current shape is denied too.
        let mut v2 = serde_json::to_value(
            request_from_turn(&Turn::bare("q"), &Selection::NONE, "", LogSetting::Off, None),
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
        );
        assert_eq!(request.system_prompt, "HOST PROMPT PIN");
        assert_eq!(request.version, VERSION);
    }

    #[test]
    fn daemon_freshness_recheck_catches_changes_after_resolution() {
        // Deterministic seam for the resolve→dispatch window: resolve
        // against a temp config root, change the configuration on
        // disk, and the recheck must refuse; unchanged, it must pass.
        let root = std::env::temp_dir().join(format!(
            "gev-daemon-fresh-{}-{}",
            std::process::id(),
            new_session_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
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
        );
        let resolved = resolve(&root, &request).expect("initial resolution");
        assert!(recheck_fresh(&root, &request, &resolved).is_ok());
        write("model-b");
        let error = recheck_fresh(&root, &request, &resolved)
            .expect_err("a model change between resolution and dispatch refuses");
        assert!(error.contains("model-b"), "the change is named: {error}");
        assert!(error.contains("nothing was sent"), "{error}");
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
        let bare = request_from_turn(&Turn::bare("q"), &Selection::NONE, "", LogSetting::Off, None);
        let value = serde_json::to_value(&bare).unwrap();
        assert_eq!(value["session"], serde_json::Value::Null);
        let create = request_from_turn(
            &Turn::bare("q"),
            &Selection::NONE,
            "",
            LogSetting::Off,
            Some(SessionSel::create()),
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
    fn retained_session_expiry_and_sweep() {
        // PG4: expiry is measured from the last turn's
        // release; the sweep drops exactly the expired
        // entries.
        let store = SessionStore::default();
        let old = RetainedSession {
            session: Session::with_id("sess-old".into()),
            last_used: Instant::now() - Duration::from_secs(120),
        };
        let fresh = RetainedSession {
            session: Session::with_id("sess-fresh".into()),
            last_used: Instant::now(),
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
}
