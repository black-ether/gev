//! A6h — the independent-host proof (A5e-style):
//! the shared provider-management, configuration,
//! credential-storage and authentication systems
//! driven end-to-end by a second host that is NOT
//! the editor.
//!
//! The proof property is in the imports: this file
//! names only `gev_ai` modules (`manage`, `client`,
//! `session`, `aistate`, `gevcard`, …). It never
//! names the host crate `gev` at all — since A7d
//! the proof lives in gev-ai's own test tree, so
//! the test target compiles and runs against the
//! crate's public surface alone, with no editor or
//! panel component initialized; the boundary is
//! enforced by the manifest, not by discipline.
//! Everything the host does — provider
//! CRUD, selection, credential setup and retrieval,
//! model discovery, authenticated requests, restart
//! persistence, security enforcement — goes through
//! the same public operations the panel calls.
//!
//! Scenario (one coherent lifecycle, then the
//! security cases as their own tests):
//! 1. CRUD through `manage`: two providers added
//!    (one Stored with a management-generated
//!    credential id, one Env), one edited (model),
//!    one converted Env → Stored by edit, one
//!    removed at the end.
//! 2. Selection through `manage::select_provider`
//!    plus a per-provider model pick written through
//!    the AI-owner state transaction surface (`AiStateOp::
//!    SetAiModel` — the same state the panel's picks
//!    land in), resolved through
//!    `AiProviders::resolve` over the merged set a
//!    host builds from the two config homes.
//! 3. Credentials through `manage::setup_credential`
//!    under the file backend: plaintext consent
//!    withheld stores nothing; approved stores;
//!    retrieval through `installed_store` +
//!    `resolve_provider_key_live` returns the key
//!    for the right provider only.
//! 4. Model discovery (`list_models_stored`)
//!    against a local stub, carrying the stored key.
//! 5. An authenticated `Session` request whose
//!    Authorization header the stub verifies.
//! 6. Restart persistence: every in-memory object
//!    dropped, the host rebuilt from the temp home's
//!    files alone, retrieval and an authenticated
//!    request repeated.
//! 7. Security cases, each its own test: origin
//!    mismatch (nothing reaches the repointed
//!    endpoint), no env fallback for a Stored
//!    provider (a set, decoy variable is never
//!    consulted), still-referenced credential
//!    deletion refused by name, and a removed
//!    selected provider blocking resolution instead
//!    of substituting another provider.

use gev_ai::client::{
    AiProviders, AuthMethod, ChatMessage, CredentialEnvelope, KeyResolution, Provider,
    SelectionBlock,
};
use gev_ai::gevcard::{installed_store, PlaintextConsent, SetupOutcome, SetupRefusal};
use gev_ai::persist::TransactOpts;
use gev_ai::manage::{
    AddDefinition, CredentialDeleteOutcome, EditDefinition, ProviderEdit, RemoveDefinition,
    SelectOutcome, SelectionHalf,
};
use gev_ai::aistate::{self, AddedProvider, AiSlice, AiStateOp};
use gev_ai::retrieval::HostDocument;
use gev_ai::session::{Outcome, Refusal, SendOutcome, Session};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ALPHA_SECRET: &str = "sk-a6h-alpha-secret";
const SHARED_SECRET: &str = "sk-a6h-shared-secret";
const DECOY: &str = "sk-a6h-decoy-env-value";
const CHAT_REPLY: &str = "Alpha answers from the second host.";

// ---- Stub server ------------------------------------
//
// A dispatching stub: it serves until dropped,
// answering `/models` with a fixed JSON list and
// `/chat/completions` with one SSE reply, and
// records every request head and body it receives
// — including any connection a refusal case should
// never make.
//
// Connection discipline (see
// A7B-WINDOWS-FAILURE-RECORD.md): the listener is
// BLOCKING and accepted streams are read with
// blocking reads, exactly as in the ai_client /
// ai_session / ai_stored fixtures. The earlier
// shape — a non-blocking listener polled in a
// loop, with read errors swallowed by a silent
// `break` — could abandon a connection whose
// request bytes had not arrived yet: on Windows
// an accepted socket inherits the listening
// socket's non-blocking mode, so the first read
// could return WouldBlock, the head was never
// completed, and the connection was dropped with
// no response and nothing recorded. A connection
// that still dies before a complete request is
// read is now COUNTED (`Stub::dropped`), never
// silently swallowed, so a recurrence is asserted
// on by the stub's own name.

fn scrub_proxy_env() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for var in [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "NO_PROXY",
            "no_proxy",
        ] {
            std::env::remove_var(var);
        }
    });
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Stub {
    base_url: String,
    addr: std::net::SocketAddr,
    heads: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<Vec<u8>>>>,
    dropped: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn sse_reply(text: &str) -> String {
    let events = [
        serde_json::json!({"choices": [{"delta": {"content": text}}]}),
        serde_json::json!({
            "choices": [],
            "usage": {"prompt_tokens": 42, "completion_tokens": 6}
        }),
    ];
    let mut body = String::new();
    for e in events {
        body.push_str("data: ");
        body.push_str(&e.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

/// Serve one accepted connection: read the whole
/// request (head, then the body per
/// Content-Length), record it, and write the
/// dispatched response. Returns false when the
/// connection died before a complete request was
/// read or the response could not be written —
/// the caller counts it as dropped rather than
/// letting it pass silently.
fn serve_connection(
    stream: &mut std::net::TcpStream,
    models_body: &str,
    chat_response: &str,
    seen_heads: &Mutex<Vec<String>>,
    seen_bodies: &Mutex<Vec<Vec<u8>>>,
) -> bool {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut body_at = None;
    while body_at.is_none() {
        match stream.read(&mut chunk) {
            Ok(0) => return false,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find(&buf, b"\r\n\r\n") {
                    body_at = Some(pos + 4);
                }
            }
            Err(_) => return false,
        }
    }
    let body_at = body_at.unwrap();
    let head = String::from_utf8_lossy(&buf[..body_at]).to_string();
    let len: usize = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse().ok())
        })
        .unwrap_or(0);
    while buf.len() < body_at + len {
        match stream.read(&mut chunk) {
            Ok(0) => return false,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return false,
        }
    }
    lock_unpoisoned(seen_bodies).push(buf[body_at..body_at + len].to_vec());
    lock_unpoisoned(seen_heads).push(head.clone());
    let response = if head.contains("/models") {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            models_body.len(),
            models_body
        )
    } else {
        chat_response.to_string()
    };
    stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
}

fn start_stub(reply_text: &str, model_ids: &[&str]) -> Stub {
    scrub_proxy_env();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let dropped = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let seen_heads = heads.clone();
    let seen_bodies = bodies.clone();
    let dropped_count = dropped.clone();
    let stop_flag = stop.clone();
    let models_body = {
        let data: Vec<serde_json::Value> = model_ids
            .iter()
            .map(|id| serde_json::json!({"id": id}))
            .collect();
        serde_json::json!({"data": data}).to_string()
    };
    let chat_response = sse_reply(reply_text);
    let handle = std::thread::spawn(move || {
        while !stop_flag.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(_) => break,
            };
            // The Drop wake-up connection: accepted
            // after the stop flag was set, never read.
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            // A genuinely blocking stream (the
            // listener above is blocking), so the
            // read timeout works as a bound on a
            // stalled client — never as a race
            // against a request still in flight.
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            if !serve_connection(
                &mut stream,
                &models_body,
                &chat_response,
                &seen_heads,
                &seen_bodies,
            ) {
                dropped_count.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    Stub {
        base_url: format!("http://{addr}/v1"),
        addr,
        heads,
        bodies,
        dropped,
        stop,
        handle: Some(handle),
    }
}

impl Stub {
    fn heads(&self) -> Vec<String> {
        lock_unpoisoned(&self.heads).clone()
    }

    fn chat_heads(&self) -> Vec<String> {
        self.heads()
            .into_iter()
            .filter(|h| h.contains("/chat/completions"))
            .collect()
    }

    fn models_heads(&self) -> Vec<String> {
        self.heads()
            .into_iter()
            .filter(|h| h.contains("/models"))
            .collect()
    }

    /// Connections the stub abandoned before a
    /// complete request was read (or whose
    /// response could not be written). A healthy
    /// run drops none; the lifecycle test asserts
    /// on this so a stub-side failure is named as
    /// one instead of surfacing as a client error.
    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the blocking accept with a throwaway
        // connection so the stub thread can see the
        // stop flag and exit; the thread accepts it
        // and breaks without reading it.
        let _ = std::net::TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

// ---- Temp config home --------------------------------
//
// The A6g fixture discipline: the controlled
// directory descriptor is applied to the empty
// directory BEFORE any file is written into it, on
// every platform, so the file credential store's
// posture judgment is of a descriptor the test
// chose — not of the host temp folder's inherited
// ACLs.

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gev-a6h-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(&dir)
            .unwrap();
        TempDir(dir)
    }

    fn ai(&self) -> PathBuf {
        self.0.join("ai.toml")
    }

    fn state(&self) -> PathBuf {
        self.0.join("state.toml")
    }

    /// The home every A6h scenario starts from: a
    /// gevcard policy selecting the file backend,
    /// and no providers yet.
    fn write_file_policy(&self) {
        std::fs::write(self.ai(), "[gevcard]\nstorage = \"file\"\n").unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Set an environment variable for a test's scope
/// and remove it on drop (panic-safe). The names
/// are unique to this file, which no other test
/// target shares a process with.
struct EnvGuard(&'static str);

impl EnvGuard {
    fn set(name: &'static str, value: &str) -> EnvGuard {
        std::env::set_var(name, value);
        EnvGuard(name)
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        std::env::remove_var(self.0);
    }
}

// ---- The second host ---------------------------------

fn provider_from_added(added: &AddedProvider) -> Provider {
    Provider {
        name: added.name.clone(),
        base_url: added.base_url.clone(),
        model: added.model.clone(),
        api_key_env: added.api_key_env.clone(),
        auth: added.auth,
        credential: added.credential.clone(),
    }
}

/// The effective provider set, assembled exactly
/// as a host assembles it: the file's set merged
/// with the state fallbacks under the one merge
/// implementation, with the removal blocks the
/// state slice records threaded into resolution.
fn effective_set(ai: &std::path::Path, state_path: &std::path::Path) -> AiProviders {
    let slice = aistate::load_from_path(state_path);
    effective_set_with_slice(ai, &slice)
}

fn effective_set_with_slice(ai: &std::path::Path, slice: &AiSlice) -> AiProviders {
    let fallbacks: Vec<Provider> = slice.providers.iter().map(provider_from_added).collect();
    let mut merged = AiProviders::load_from(ai).merged_with_fallbacks(&fallbacks);
    merged.selection_blocks = slice
        .blocked
        .iter()
        .map(|b| SelectionBlock {
            provider_name: b.name.clone(),
            reason: b.reason.clone(),
        })
        .collect();
    merged
}

/// Resolve the effective config from the persisted
/// selection alone: the state pick and the
/// per-provider model override the state slice
/// remembers.
fn host_cfg(ai: &std::path::Path, state_path: &std::path::Path) -> gev_ai::client::AiConfig {
    let slice = aistate::load_from_path(state_path);
    let merged = effective_set_with_slice(ai, &slice);
    merged.resolve(
        slice.provider.as_deref(),
        slice.provider.as_deref().and_then(|p| slice.model_for(p)),
    )
}

fn provider_named(set: &AiProviders, name: &str) -> Provider {
    set.list
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("provider {name} is in the effective set"))
        .clone()
}

fn pending(session: &Session, cfg: &gev_ai::client::AiConfig, question: &str) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::system(gev_ai::context::system_content(cfg))];
    messages.extend(session.history().iter().cloned());
    messages.push(ChatMessage::user(question.to_string()));
    messages
}

fn document_target() -> gev_ai::ailog::TargetInfo {
    gev_ai::ailog::TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
    }
}

struct EmptyDoc;

impl HostDocument for EmptyDoc {
    fn source_lines(&self) -> &[String] {
        &[]
    }

    fn section_entries(&self) -> Vec<gev_ai::retrieval::SectionEntry> {
        Vec::new()
    }

    fn find_match_lines(&self, _term: &str) -> Vec<usize> {
        Vec::new()
    }
}

/// A host that renders only committed final
/// answers (the A5e clean-output shape).
#[derive(Default)]
struct CleanHost {
    stdout: String,
    pending: String,
}

impl CleanHost {
    fn apply(&mut self, outcomes: &[Outcome]) {
        for o in outcomes {
            match o {
                Outcome::AnswerDelta(s) => self.pending.push_str(s),
                Outcome::AnswerCompleted { disposition, .. } => {
                    if *disposition == gev_ai::session::AnswerDisposition::Final {
                        self.stdout.push_str(&self.pending);
                    }
                    self.pending.clear();
                }
                _ => {}
            }
        }
    }
}

fn drive(session: &mut Session, doc: &dyn HostDocument) -> Vec<Outcome> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut out = Vec::new();
    loop {
        out.extend(session.poll(doc));
        if out.iter().any(|o| matches!(o, Outcome::TurnEnded)) {
            return out;
        }
        assert!(
            Instant::now() < deadline,
            "the turn did not end; outcomes so far: {out:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Summarise a turn's outcomes for a failure
/// message: every non-delta outcome in order —
/// the notices carry the session's own error text
/// (a failed request surfaces as `error — …` with
/// no completion at all) — with the provisional
/// delta volume counted beside them. Deltas are
/// answer material in flight, not diagnostics.
fn outcome_summary(outcomes: &[Outcome]) -> String {
    let mut parts = Vec::new();
    let mut delta_bytes = 0usize;
    for o in outcomes {
        match o {
            Outcome::AnswerDelta(s) | Outcome::ReasoningDelta(s) => {
                delta_bytes += s.len();
            }
            other => parts.push(format!("{other:?}")),
        }
    }
    format!(
        "[{}] (plus {delta_bytes} provisional delta bytes)",
        parts.join(", ")
    )
}

/// One authenticated conversation with the stub:
/// send, drive to the committed Final, and return
/// what the clean host rendered. A turn that ends
/// without a committed Final — a failed or refused
/// request — panics HERE, naming the session's own
/// outcomes, so an empty render can never again
/// reach a call-site assert without its reason.
fn converse(
    cfg: &gev_ai::client::AiConfig,
    store: Option<Arc<dyn gev_ai::client::CredentialStore>>,
) -> String {
    let mut session = Session::new();
    session.set_config(cfg.clone());
    if let Some(store) = store {
        session.attach_store(store);
    }
    let question = "What does alpha do?";
    let outcome = session.send(
        question,
        pending(&session, cfg, question),
        &document_target(),
    );
    assert_eq!(outcome, SendOutcome::Dispatched, "the send dispatches");
    let outcomes = drive(&mut session, &EmptyDoc);
    let mut host = CleanHost::default();
    host.apply(&outcomes);
    assert!(
        outcomes.iter().any(|o| matches!(
            o,
            Outcome::AnswerCompleted {
                disposition: gev_ai::session::AnswerDisposition::Final,
                ..
            }
        )),
        "the turn produced no committed Final answer; session outcomes: {}",
        outcome_summary(&outcomes)
    );
    host.stdout
}

fn bearer(head: &str) -> String {
    head.lines()
        .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
        .unwrap_or("")
        .to_ascii_lowercase()
}

// ---- The lifecycle: matrix rows 1–6 ------------------

#[test]
fn second_host_drives_the_full_management_lifecycle() {
    let home = TempDir::new("lifecycle");
    let stub = start_stub(CHAT_REPLY, &["stub/alpha-9", "stub/alpha-2"]);
    // Alpha names this variable as its (Stored-
    // ignored) env field, and the variable IS set
    // to a decoy: a stored resolution must never
    // return the decoy.
    let _decoy = EnvGuard::set("GEV_A6H_DECOY_KEY", DECOY);
    home.write_file_policy();
    let (ai, state_path) = (home.ai(), home.state());

    // -- Row 1: CRUD --------------------------------
    let alpha_id = gev_ai::manage::generate_credential_id(&ai, &state_path, "Host Alpha");
    assert_eq!(alpha_id, "host-alpha-main", "the generated id is internal and slug-based");
    let alpha = Provider {
        name: "Host Alpha".to_string(),
        base_url: stub.base_url.clone(),
        model: "stub/alpha-1".to_string(),
        api_key_env: "GEV_A6H_DECOY_KEY".to_string(),
        auth: AuthMethod::Stored,
        credential: alpha_id.clone(),
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state_path, &alpha);
    assert!(
        matches!(
            outcome.definition,
            AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
        ),
        "Alpha's definition lands in a home: {:?}",
        outcome.definition
    );
    assert!(
        matches!(outcome.selection, SelectionHalf::Landed { .. }),
        "the add activates Alpha: {:?}",
        outcome.selection
    );

    let beta = Provider {
        name: "Host Beta".to_string(),
        base_url: stub.base_url.clone(),
        model: "stub/beta-1".to_string(),
        api_key_env: "GEV_A6H_BETA_KEY".to_string(),
        auth: AuthMethod::Env,
        credential: String::new(),
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state_path, &beta);
    assert!(
        matches!(
            outcome.definition,
            AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
        ),
        "Beta's definition lands: {:?}",
        outcome.definition
    );
    let set = effective_set(&ai, &state_path);
    assert_eq!(set.list.len(), 2, "both providers are effective");
    provider_named(&set, "Host Alpha");
    provider_named(&set, "Host Beta");

    // Edit one: Alpha's model.
    let outcome = gev_ai::manage::edit_provider(
        &ai,
        &state_path,
        "Host Alpha",
        None,
        &ProviderEdit {
            model: Some("stub/alpha-2".to_string()),
            ..Default::default()
        },
        None,
    );
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Edited { .. } | EditDefinition::AlreadyApplied { .. }
        ),
        "Alpha's model edit lands: {:?}",
        outcome.definition
    );
    let set = effective_set(&ai, &state_path);
    assert_eq!(provider_named(&set, "Host Alpha").model, "stub/alpha-2");

    // Edit the other: Beta converts Env → Stored,
    // with a generated credential id.
    let beta_id = gev_ai::manage::generate_credential_id(&ai, &state_path, "Host Beta");
    assert_eq!(beta_id, "host-beta-main");
    let outcome = gev_ai::manage::edit_provider(
        &ai,
        &state_path,
        "Host Beta",
        None,
        &ProviderEdit {
            auth: Some("stored".to_string()),
            credential: Some(beta_id.clone()),
            ..Default::default()
        },
        None,
    );
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Edited { .. } | EditDefinition::AlreadyApplied { .. }
        ),
        "Beta's conversion lands: {:?}",
        outcome.definition
    );
    let set = effective_set(&ai, &state_path);
    let beta_now = provider_named(&set, "Host Beta");
    assert_eq!(beta_now.auth, AuthMethod::Stored);
    assert_eq!(beta_now.credential, beta_id);

    // -- Row 2: selection + model pick ---------------
    let outcome = gev_ai::manage::select_provider(&ai, &state_path, "Host Alpha");
    assert!(
        matches!(outcome, SelectOutcome::Landed { .. }),
        "the selection lands: {outcome:?}"
    );
    // The model pick, through the same state
    // transaction surface the panel's picks land in.
    let (commit, ()) = aistate::transact_state_with(
        &state_path,
        &TransactOpts::default(),
        |_fresh| {
            Ok::<_, std::convert::Infallible>((
                vec![AiStateOp::SetAiModel {
                    provider: "Host Alpha".to_string(),
                    model: "stub/alpha-9".to_string(),
                }],
                (),
            ))
        },
    )
    .expect("the model pick transaction commits");
    let _ = commit;
    let cfg = host_cfg(&ai, &state_path);
    assert_eq!(cfg.provider_name, "Host Alpha");
    assert_eq!(cfg.base_url, stub.base_url);
    assert_eq!(cfg.auth, AuthMethod::Stored);
    assert_eq!(cfg.credential, alpha_id);
    assert_eq!(cfg.model, "stub/alpha-9", "the model pick beats the definition's model");

    // -- Row 3: credentials ---------------------------
    let envelope = CredentialEnvelope::new(stub.base_url.clone(), ALPHA_SECRET).unwrap();
    let outcome = gev_ai::manage::setup_credential(
        &ai,
        PlaintextConsent::Withheld,
        &alpha_id,
        &envelope,
    )
    .expect("the setup wrapper runs");
    assert!(
        matches!(outcome, SetupOutcome::Refused(SetupRefusal::PlaintextNotApproved)),
        "withheld consent refuses: {outcome:?}"
    );
    let store = installed_store(&ai)
        .expect("the policy loads")
        .expect("the file backend is in force");
    let alpha_now = provider_named(&effective_set(&ai, &state_path), "Host Alpha");
    assert_eq!(
        gev_ai::client::resolve_provider_key_live(&alpha_now, Some(store.as_ref())),
        KeyResolution::CredentialAbsent,
        "withheld consent stored nothing (security case d)"
    );
    let outcome = gev_ai::manage::setup_credential(
        &ai,
        PlaintextConsent::Approved,
        &alpha_id,
        &envelope,
    )
    .expect("the setup wrapper runs");
    assert!(
        matches!(outcome, SetupOutcome::Complete { .. }),
        "approved setup completes: {outcome:?}"
    );
    assert_eq!(
        gev_ai::client::resolve_provider_key_live(&alpha_now, Some(store.as_ref())),
        KeyResolution::Key(ALPHA_SECRET.to_string()),
        "the stored key resolves for Alpha — and is not the decoy its env field names"
    );
    let beta_now = provider_named(&effective_set(&ai, &state_path), "Host Beta");
    assert_eq!(
        gev_ai::client::resolve_provider_key_live(&beta_now, Some(store.as_ref())),
        KeyResolution::CredentialAbsent,
        "no key resolves for Beta: retrieval is per-provider"
    );

    // -- Row 4: model discovery -----------------------
    let models = gev_ai::client::list_models_stored(&stub.base_url, Some(ALPHA_SECRET))
        .expect("discovery answers");
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["stub/alpha-9", "stub/alpha-2"]);
    let models_heads = stub.models_heads();
    assert_eq!(models_heads.len(), 1, "one discovery request");
    assert!(
        bearer(&models_heads[0]).contains(ALPHA_SECRET),
        "discovery carried the stored key: {}",
        models_heads[0]
    );

    // -- Row 5: authenticated request ------------------
    let rendered = converse(&cfg, Some(store.clone()));
    assert_eq!(rendered, CHAT_REPLY, "the committed Final is the stub's answer");
    let chat_heads = stub.chat_heads();
    assert_eq!(chat_heads.len(), 1);
    assert!(
        bearer(&chat_heads[0]).contains(ALPHA_SECRET),
        "the chat request carried the stored key: {}",
        chat_heads[0]
    );
    assert!(
        lock_unpoisoned(&stub.bodies)
            .iter()
            .any(|b| String::from_utf8_lossy(b).contains("What does alpha do?")),
        "the chat request body carries the host's question"
    );
    assert_eq!(
        stub.dropped(),
        0,
        "the stub dropped no connection on the first host generation"
    );

    // -- Row 6: restart persistence ---------------------
    // Everything in memory is dropped; the host is
    // rebuilt from the temp home's files alone.
    drop(store);
    let cfg2 = host_cfg(&ai, &state_path);
    assert_eq!(cfg2.provider_name, "Host Alpha");
    assert_eq!(cfg2.model, "stub/alpha-9", "the model pick survived the restart");
    assert_eq!(cfg2.credential, alpha_id);
    let store2 = installed_store(&ai)
        .expect("the policy loads after restart")
        .expect("the file backend is in force after restart");
    let alpha2 = provider_named(&effective_set(&ai, &state_path), "Host Alpha");
    assert_eq!(
        gev_ai::client::resolve_provider_key_live(&alpha2, Some(store2.as_ref())),
        KeyResolution::Key(ALPHA_SECRET.to_string()),
        "the key still resolves from files alone"
    );
    let rendered = converse(&cfg2, Some(store2));
    assert_eq!(rendered, CHAT_REPLY);
    let chat_heads = stub.chat_heads();
    assert_eq!(chat_heads.len(), 2, "one chat request per host generation");
    assert!(bearer(&chat_heads[1]).contains(ALPHA_SECRET));
    assert_eq!(
        stub.dropped(),
        0,
        "the stub dropped no connection across the restart either"
    );

    // -- Row 1 (close): removal -------------------------
    let outcome = gev_ai::manage::remove_provider(&ai, &state_path, "Host Beta", None);
    assert!(
        matches!(
            outcome.definition,
            RemoveDefinition::Removed { .. } | RemoveDefinition::AlreadyApplied
        ),
        "Beta's removal lands: {:?}",
        outcome.definition
    );
    let set = effective_set(&ai, &state_path);
    assert_eq!(set.list.len(), 1, "only Alpha remains effective");
    assert_eq!(host_cfg(&ai, &state_path).provider_name, "Host Alpha");
}

// ---- Security: origin mismatch (7a) -------------------

#[test]
fn stored_credential_refuses_a_repointed_endpoint() {
    let home = TempDir::new("origin");
    let bound = start_stub("never used", &[]);
    let repointed = start_stub("never used", &[]);
    home.write_file_policy();
    let (ai, state_path) = (home.ai(), home.state());

    let gamma_id = gev_ai::manage::generate_credential_id(&ai, &state_path, "Gamma");
    let gamma = Provider {
        name: "Gamma".to_string(),
        base_url: repointed.base_url.clone(),
        model: "stub/gamma".to_string(),
        api_key_env: String::new(),
        auth: AuthMethod::Stored,
        credential: gamma_id.clone(),
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state_path, &gamma);
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
    ));
    // The key is stored bound to the FIRST stub's
    // origin; the provider points at the second.
    let envelope = CredentialEnvelope::new(bound.base_url.clone(), ALPHA_SECRET).unwrap();
    let outcome = gev_ai::manage::setup_credential(&ai, PlaintextConsent::Approved, &gamma_id, &envelope)
        .expect("the setup wrapper runs");
    assert!(matches!(outcome, SetupOutcome::Complete { .. }));

    let store = installed_store(&ai).expect("policy loads").expect("store in force");
    let gamma_now = provider_named(&effective_set(&ai, &state_path), "Gamma");
    assert_eq!(
        gev_ai::client::resolve_provider_key_live(&gamma_now, Some(store.as_ref())),
        KeyResolution::OriginMismatch,
        "the repointed endpoint may not draw the key"
    );
    let cfg = host_cfg(&ai, &state_path);
    assert_eq!(cfg.provider_name, "Gamma");
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_store(store);
    let question = "What does gamma do?";
    let outcome = session.send(
        question,
        pending(&session, &cfg, question),
        &document_target(),
    );
    assert_eq!(
        outcome,
        SendOutcome::Refused(Refusal::OriginMismatch),
        "the send refuses with the binding's own class"
    );
    assert!(
        repointed.heads().is_empty(),
        "the repointed endpoint received nothing"
    );
    assert!(bound.heads().is_empty(), "the bound endpoint was not contacted either");
}

// ---- Security: no env fallback (7b) --------------------

#[test]
fn stored_auth_never_falls_back_to_the_env_variable() {
    let home = TempDir::new("nofallback");
    let stub = start_stub("never used", &[]);
    // This test's OWN decoy variable: the lifecycle
    // test sets (and on drop removes) a different
    // one, and two guards on a single name could
    // remove each other's precondition mid-flight
    // when the tests run in parallel.
    let _decoy = EnvGuard::set("GEV_A6H_DECOY_KEY_NOFALLBACK", DECOY);
    home.write_file_policy();
    let (ai, state_path) = (home.ai(), home.state());

    let delta_id = gev_ai::manage::generate_credential_id(&ai, &state_path, "Delta");
    let delta = Provider {
        name: "Delta".to_string(),
        base_url: stub.base_url.clone(),
        model: "stub/delta".to_string(),
        api_key_env: "GEV_A6H_DECOY_KEY_NOFALLBACK".to_string(),
        auth: AuthMethod::Stored,
        credential: delta_id,
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state_path, &delta);
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
    ));
    let delta_now = provider_named(&effective_set(&ai, &state_path), "Delta");

    // No store installed: unavailable — never the
    // decoy the env field names, though it is set.
    assert_eq!(
        gev_ai::client::resolve_provider_key_live(&delta_now, None),
        KeyResolution::StoreUnavailable
    );
    // A store installed, the credential absent:
    // absent — still never the decoy.
    let store = installed_store(&ai).expect("policy loads").expect("store in force");
    assert_eq!(
        gev_ai::client::resolve_provider_key_live(&delta_now, Some(store.as_ref())),
        KeyResolution::CredentialAbsent
    );
    // And a send refuses as absent, transmitting
    // nothing — the decoy never reaches the wire.
    let cfg = host_cfg(&ai, &state_path);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_store(store);
    let question = "What does delta do?";
    let outcome = session.send(
        question,
        pending(&session, &cfg, question),
        &document_target(),
    );
    assert_eq!(outcome, SendOutcome::Refused(Refusal::CredentialAbsent));
    assert!(stub.heads().is_empty(), "nothing was transmitted");
}

// ---- Security: still-referenced deletion (7c) -----------

#[test]
fn still_referenced_credential_deletion_is_refused_by_name() {
    let home = TempDir::new("shared");
    home.write_file_policy();
    let (ai, state_path) = (home.ai(), home.state());

    for name in ["P One", "P Two"] {
        let p = Provider {
            name: name.to_string(),
            base_url: "https://api.example/v1".to_string(),
            model: "m".to_string(),
            api_key_env: String::new(),
            auth: AuthMethod::Stored,
            credential: "shared-main".to_string(),
        };
        let outcome = gev_ai::manage::add_provider(&ai, &state_path, &p);
        assert!(
            matches!(
                outcome.definition,
                AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
            ),
            "{name} lands: {:?}",
            outcome.definition
        );
    }
    let envelope = CredentialEnvelope::new("https://api.example", SHARED_SECRET).unwrap();
    let outcome = gev_ai::manage::setup_credential(
        &ai,
        PlaintextConsent::Approved,
        "shared-main",
        &envelope,
    )
    .expect("the setup wrapper runs");
    assert!(matches!(outcome, SetupOutcome::Complete { .. }));

    // P Two still references the credential: the
    // deletion is refused, naming it.
    let outcome = gev_ai::manage::delete_stored_credential(&ai, &state_path, "shared-main", "P One")
        .expect("the deletion wrapper runs");
    assert!(
        matches!(&outcome, CredentialDeleteOutcome::StillReferenced { by } if by == &vec!["P Two".to_string()]),
        "the refusal names the referencing provider: {outcome:?}"
    );
    // The key survived the refused deletion.
    let store = installed_store(&ai).expect("policy loads").expect("store in force");
    let p1 = provider_named(&effective_set(&ai, &state_path), "P One");
    assert_eq!(
        gev_ai::client::resolve_provider_key_live(&p1, Some(store.as_ref())),
        KeyResolution::Key(SHARED_SECRET.to_string())
    );

    // With the other reference removed, the same
    // deletion lands — and the key is gone.
    let outcome = gev_ai::manage::remove_provider(&ai, &state_path, "P Two", None);
    assert!(matches!(
        outcome.definition,
        RemoveDefinition::Removed { .. } | RemoveDefinition::AlreadyApplied
    ));
    let outcome = gev_ai::manage::delete_stored_credential(&ai, &state_path, "shared-main", "P One")
        .expect("the deletion wrapper runs");
    assert!(
        matches!(outcome, CredentialDeleteOutcome::Deleted(_)),
        "the unreferenced deletion lands: {outcome:?}"
    );
    assert_eq!(
        gev_ai::client::resolve_provider_key_live(&p1, Some(store.as_ref())),
        KeyResolution::CredentialAbsent
    );
}

// ---- Security: removed selection blocks (7e) -------------

#[test]
fn removed_selected_provider_blocks_instead_of_substituting() {
    let home = TempDir::new("blocked");
    let stub = start_stub("never used", &[]);
    home.write_file_policy();
    let (ai, state_path) = (home.ai(), home.state());

    for name in ["Keeper", "Gone"] {
        let p = Provider {
            name: name.to_string(),
            base_url: stub.base_url.clone(),
            model: "stub/m".to_string(),
            api_key_env: String::new(),
            auth: AuthMethod::None,
            credential: String::new(),
        };
        let outcome = gev_ai::manage::add_provider(&ai, &state_path, &p);
        assert!(matches!(
            outcome.definition,
            AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
        ));
    }
    let outcome = gev_ai::manage::select_provider(&ai, &state_path, "Gone");
    assert!(matches!(outcome, SelectOutcome::Landed { .. }));
    let outcome = gev_ai::manage::remove_provider(&ai, &state_path, "Gone", None);
    assert!(
        matches!(
            outcome.definition,
            RemoveDefinition::Removed { .. } | RemoveDefinition::AlreadyApplied
        ),
        "the removal lands: {:?}",
        outcome.definition
    );
    assert!(
        outcome.selection_blocked,
        "removing the selected provider records its block"
    );

    // Resolution stops at the block: the config
    // names the removed provider and can send
    // nothing — Keeper is NOT substituted.
    let cfg = host_cfg(&ai, &state_path);
    assert_eq!(cfg.provider_name, "Gone");
    assert!(cfg.selection_block.is_some(), "the block rides the config");
    assert!(cfg.base_url.is_empty(), "the blocked stand-in has no endpoint");
    let mut session = Session::new();
    session.set_config(cfg.clone());
    let question = "What does keeper do?";
    let outcome = session.send(
        question,
        pending(&session, &cfg, question),
        &document_target(),
    );
    assert_eq!(
        outcome,
        SendOutcome::Refused(Refusal::SelectedProviderRejected)
    );
    assert!(stub.heads().is_empty(), "nothing reached Keeper's endpoint");

    // An explicit selection of another provider is
    // what unblocks sends — through manage, as in
    // the editor. The lift is name-scoped: no block
    // names Keeper, so the selection reports no
    // lift; the block on "Gone" itself stands (it
    // lifts only when THAT name is explicitly
    // selected or re-added), but resolution's walk
    // reaches Keeper first and never consults it.
    let outcome = gev_ai::manage::select_provider(&ai, &state_path, "Keeper");
    assert!(
        matches!(outcome, SelectOutcome::Landed { lifted_block: false, .. }),
        "the selection lands, lifting nothing it does not name: {outcome:?}"
    );
    let cfg = host_cfg(&ai, &state_path);
    assert_eq!(cfg.provider_name, "Keeper");
    assert!(cfg.selection_block.is_none());
    // And the removed name, named as a selection
    // again, still refuses: the block record stood.
    let slice = aistate::load_from_path(&state_path);
    let merged = effective_set_with_slice(&ai, &slice);
    let cfg = merged.resolve(Some("Gone"), None);
    assert_eq!(cfg.provider_name, "Gone");
    assert!(cfg.selection_block.is_some(), "Gone's block still stands");
}
