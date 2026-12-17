//! A6e-E4 — the second-host proof for the live
//! credential store: the A5e standalone host shape
//! (no panel, no Model, no viewer code) driving a
//! `stored` provider end-to-end now that the
//! resolver is live.
//!
//! Three proofs:
//! 1. The full path: a credential stored through
//!    the E3 setup surface (file backend, explicit
//!    plaintext consent), the store installed from
//!    the persisted policy (`installed_store`), a
//!    Session send whose requests — the first AND
//!    the NEED follow-up — arrive at the stub
//!    carrying the stored credential, and research
//!    log artifacts (events + payload sidecars)
//!    that contain no trace of the secret. The
//!    question itself contains the secret verbatim:
//!    its `turn_start` record shows `[redacted]`,
//!    which pins the ordering — the resolved value
//!    joined the logger's redaction set BEFORE the
//!    turn's first record was written.
//! 2. Resolve-once: a store double that answers a
//!    different secret per read (and panics on the
//!    resolver-facing read) proves the request is
//!    dispatched with the FIRST read's value, the
//!    store is read exactly once for the request,
//!    and the redaction set holds exactly that
//!    value — the response sidecar shows
//!    `[redacted]` where the reply echoes the
//!    first value and the second value in clear.
//! 3. The refusal matrix, identical to the
//!    editor's outcomes: blocked selection,
//!    unavailable backend (no store installed, and
//!    a store reporting Unavailable), absent
//!    credential, store integrity, origin
//!    mismatch, and a remote-HTTP destination —
//!    each refuses with its typed class and zero
//!    requests leave the machine.

use gev_ai::client::{
    AiProviders, ChatMessage, CredentialEnvelope, CredentialError, CredentialStore,
    StoreError,
};
use gev_ai::retrieval::{HostDocument, SectionEntry};
use gev_ai::session::{Outcome, Refusal, SendOutcome, Session};
use gev_ai::gevcard::{
    installed_store, setup_store_credential, FileCredentialStore, PlaintextConsent,
    SetupOutcome, SetupStores,
};
use gev_ai::ailog::{AiLogger, TargetInfo};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SECRET: &str = "sk-e4-stored-secret";

// ---- Stub server (the ai_session.rs pattern, -----
// ---- recording heads AND bodies) ------------------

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
    heads: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<Vec<u8>>>>,
}

fn start_stub(script: Vec<String>) -> Stub {
    scrub_proxy_env();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen_heads = heads.clone();
    let seen_bodies = bodies.clone();
    std::thread::spawn(move || {
        for response in script {
            let (mut stream, _) = listener.accept().expect("stub: accepting a connection");
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut body_at = None;
            while body_at.is_none() {
                let n = stream.read(&mut chunk).expect("stub: reading the request head");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find(&buf, b"\r\n\r\n") {
                    body_at = Some(pos + 4);
                }
            }
            let Some(body_at) = body_at else { continue };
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
                let n = stream.read(&mut chunk).expect("stub: reading the request body");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            lock_unpoisoned(&seen_heads).push(head);
            lock_unpoisoned(&seen_bodies).push(buf[body_at..body_at + len].to_vec());
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
        }
    });
    Stub {
        base_url: format!("http://{addr}/v1"),
        heads,
        bodies,
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn sse_response(events: &[serde_json::Value]) -> String {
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

fn reply(parts: &[&str], usage: (u64, u64)) -> String {
    let mut events: Vec<serde_json::Value> = parts
        .iter()
        .map(|p| serde_json::json!({"choices": [{"delta": {"content": p}}]}))
        .collect();
    events.push(serde_json::json!({
        "choices": [],
        "usage": {"prompt_tokens": usage.0, "completion_tokens": usage.1}
    }));
    sse_response(&events)
}

// ---- Temp dirs --------------------------------------

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gev-e4-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // The file store judges its directory's
        // posture: put the staging directory under
        // the controlled fixture descriptor (the
        // test-support surface) on every platform,
        // so the judgment is of a descriptor the
        // test chose — on Unix the 0o755 fixture
        // mode, on Windows the intended directory
        // descriptor — not of whatever the host's
        // temp folder bequeathed it.
        gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(&dir)
            .unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- The test host (the A5e shapes) -----------------

fn pending(session: &Session, cfg: &gev_ai::client::AiConfig, question: &str) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::system(gev_ai::context::system_content(cfg))];
    messages.extend(session.history().iter().cloned());
    messages.push(ChatMessage::user(question.to_string()));
    messages
}

fn document_target() -> TargetInfo {
    TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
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

struct FixtureDoc {
    lines: Vec<String>,
}

fn fixture_doc() -> FixtureDoc {
    FixtureDoc {
        lines: ["fn alpha() {", "    let needle = 1;", "}"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
    }
}

impl HostDocument for FixtureDoc {
    fn source_lines(&self) -> &[String] {
        &self.lines
    }

    fn section_entries(&self) -> Vec<SectionEntry> {
        Vec::new()
    }

    fn find_match_lines(&self, _term: &str) -> Vec<usize> {
        Vec::new()
    }
}

struct EmptyDoc;

impl HostDocument for EmptyDoc {
    fn source_lines(&self) -> &[String] {
        &[]
    }

    fn section_entries(&self) -> Vec<SectionEntry> {
        Vec::new()
    }

    fn find_match_lines(&self, _term: &str) -> Vec<usize> {
        Vec::new()
    }
}

/// Every file under a directory, recursively, as
/// lossy text: the log-artifact sweep.
fn read_tree(dir: &std::path::Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push((
                    path.clone(),
                    String::from_utf8_lossy(&std::fs::read(&path).unwrap()).to_string(),
                ));
            }
        }
    }
    out
}

/// Write the host's ai.toml: the `[gevcard]`
/// policy plus one stored provider aimed at the
/// stub, and return its path.
fn write_stored_ai_toml(dir: &TempDir, base_url: &str) -> PathBuf {
    let path = dir.0.join("ai.toml");
    std::fs::write(
        &path,
        format!(
            "[gevcard]\nstorage = \"file\"\n\n[[providers]]\nname = \"Stub\"\nbase_url = \"{base_url}\"\nauth = \"stored\"\ncredential = \"stub-main\"\nmodel = \"stub/model\"\n"
        ),
    )
    .unwrap();
    path
}

// ---- Proof 1: the full stored path ------------------
//
// Fixture note: this proof stages a real file
// store in a fresh temp directory. On Windows
// such a directory inherits the host %TEMP%
// folder's ACLs, which can carry outsider write
// ACEs the store's directory rule rightly
// refuses (the E1 follow-up finding) — so the
// staging directory is put under the controlled
// fixture descriptor, via the test-support
// surface, on every platform (see TempDir), and
// the proof runs everywhere.
#[test]
fn stored_provider_runs_the_full_path_in_a_second_host() {
    let tmp = TempDir::new("full");
    let stub = start_stub(vec![
        reply(&["NEED: lines 1-2"], (11, 3)),
        reply(&["Alpha builds the widget."], (50, 7)),
    ]);
    let ai_path = write_stored_ai_toml(&tmp, &stub.base_url);

    // Store the credential through the E3 setup
    // surface: the file backend candidate at the
    // store's real location beside ai.toml,
    // plaintext consent given explicitly.
    let file_store = FileCredentialStore::new(tmp.0.join("gevcard.toml"));
    let stores = SetupStores {
        keyring: None,
        file: Some(&file_store),
    };
    let envelope = CredentialEnvelope::new(stub.base_url.clone(), SECRET).unwrap();
    let outcome = setup_store_credential(
        &ai_path,
        &stores,
        PlaintextConsent::Approved,
        "stub-main",
        &envelope,
    );
    assert!(
        matches!(outcome, SetupOutcome::Complete { .. }),
        "the E3 setup completes: {outcome:?}"
    );

    // Install the store from the persisted policy —
    // the host's one E4 act — and resolve the
    // provider through the engine.
    let store = installed_store(&ai_path)
        .expect("the policy loads")
        .expect("the file backend is in force");
    let cfg = AiProviders::load_from(&ai_path).resolve(Some("Stub"), None);
    assert_eq!(cfg.auth, gev_ai::client::AuthMethod::Stored);
    assert!(cfg.wants_key());

    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_store(store);
    // The host creates the research logger. It
    // registers NO secrets: the only registration
    // of the stored value is the session's own, at
    // resolution — which is what the artifact
    // assertions below pin.
    let logger = AiLogger::create(&tmp.0.join("logs")).expect("the log session creates");
    logger.session_start(serde_json::json!({
        "host": "e4-test",
        "provider": cfg.provider_name,
        "base_url": cfg.base_url,
        "model": cfg.model,
        "auth": "stored",
    }));
    let session_dir = logger.session_dir().to_path_buf();
    session.attach_logger(logger).expect("idle session accepts logger");

    // The question carries the secret verbatim:
    // if registration preceded the turn's first
    // record, the turn_start event shows it
    // scrubbed.
    let doc = fixture_doc();
    let question = format!("Is {SECRET} the right key for alpha?");
    let outcome = session.send(&question, pending(&session, &cfg, &question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    let outcomes = drive(&mut session, &doc);
    let mut host = CleanHost::default();
    host.apply(&outcomes);
    assert_eq!(host.stdout, "Alpha builds the widget.");
    let final_usage = outcomes.iter().find_map(|o| match o {
        Outcome::AnswerCompleted {
            usage,
            disposition: gev_ai::session::AnswerDisposition::Final,
        } => usage.clone(),
        _ => None,
    });
    let final_usage = final_usage.expect("the final completion carries usage");
    assert_eq!(final_usage.prompt_tokens, Some(50));

    // Both requests — the first and the NEED
    // follow-up — arrived carrying the stored
    // credential.
    let heads = lock_unpoisoned(&stub.heads);
    assert_eq!(heads.len(), 2, "the initial request and the NEED follow-up");
    for head in heads.iter() {
        assert!(
            head.to_ascii_lowercase()
                .contains(&format!("authorization: bearer {SECRET}").to_ascii_lowercase()),
            "every request carries the stored credential: {head}"
        );
    }
    drop(heads);

    // The log artifacts: no file in the session
    // directory — events or payload sidecars —
    // contains the secret; and the turn_start
    // record's question shows the scrub, pinning
    // registration before the turn's first record.
    let files = read_tree(&session_dir);
    assert!(files.len() >= 3, "events plus payload sidecars: {files:?}");
    for (path, text) in &files {
        assert!(
            !text.contains(SECRET),
            "no secret in the log artifact {}",
            path.display()
        );
    }
    let events = files
        .iter()
        .find(|(p, _)| p.ends_with("events.jsonl"))
        .map(|(_, t)| t.clone())
        .expect("the events file exists");
    let turn_start = events
        .lines()
        .find(|l| l.contains("\"turn_start\""))
        .expect("a turn_start event was recorded");
    assert!(
        turn_start.contains("[redacted]"),
        "the question's secret is scrubbed in the turn's first record: {turn_start}"
    );
    // The recorded request bodies (sidecars) are
    // scrubbed too — the question rides in them.
    let request_sidecars: Vec<&(PathBuf, String)> = files
        .iter()
        .filter(|(p, _)| p.to_string_lossy().contains("request"))
        .collect();
    assert_eq!(request_sidecars.len(), 2, "one request sidecar per request");
    for (_, text) in request_sidecars {
        assert!(text.contains("[redacted]"), "the request body is scrubbed");
    }
}

// ---- Proof 2: resolve once per request --------------

/// A store double whose every envelope read
/// answers a DIFFERENT secret, and whose
/// resolver-facing read panics: the live path
/// must read the envelope exactly once per
/// request and never touch the A6d shape.
struct RotatingStore {
    reads: Mutex<usize>,
    origin: String,
}

impl CredentialStore for RotatingStore {
    fn resolve_credential(&self, _: &str) -> Result<String, StoreError> {
        panic!("the live path reads envelopes, not the resolver-facing shape")
    }

    fn get_credential(&self, _: &str) -> Result<CredentialEnvelope, CredentialError> {
        let mut reads = self.reads.lock().unwrap();
        *reads += 1;
        let n = *reads;
        Ok(CredentialEnvelope::new(self.origin.clone(), format!("sk-rot-{n}")).unwrap())
    }
}

#[test]
fn stored_resolution_reads_the_store_once_and_redacts_that_value() {
    let tmp = TempDir::new("once");
    // The reply echoes both rotation values: the
    // response sidecar will show which of them the
    // logger's redaction set holds.
    let stub = start_stub(vec![reply(&["first sk-rot-1 second sk-rot-2"], (9, 4))]);
    let ai_path = write_stored_ai_toml(&tmp, &stub.base_url);
    let cfg = AiProviders::load_from(&ai_path).resolve(Some("Stub"), None);

    let store = Arc::new(RotatingStore {
        reads: Mutex::new(0),
        origin: stub.base_url.clone(),
    });
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_store(store.clone());
    let logger = AiLogger::create(&tmp.0.join("logs")).expect("the log session creates");
    logger.session_start(serde_json::json!({"host": "e4-test-once"}));
    let session_dir = logger.session_dir().to_path_buf();
    session.attach_logger(logger).expect("idle session accepts logger");

    let doc = EmptyDoc;
    let question = "Which key is yours?";
    let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
    assert_eq!(outcome, SendOutcome::Dispatched);
    let outcomes = drive(&mut session, &doc);
    let mut host = CleanHost::default();
    host.apply(&outcomes);
    assert_eq!(host.stdout, "first sk-rot-1 second sk-rot-2");

    // Exactly one store read served the request,
    // and the wire carried the FIRST value.
    assert_eq!(
        *store.reads.lock().unwrap(),
        1,
        "one request, one store read"
    );
    let heads = lock_unpoisoned(&stub.heads);
    assert_eq!(heads.len(), 1);
    assert!(
        heads[0]
            .to_ascii_lowercase()
            .contains("authorization: bearer sk-rot-1"),
        "the dispatched value is the first read's: {}",
        heads[0]
    );
    drop(heads);

    // The redaction set holds exactly the resolved
    // (first) value: the response sidecar scrubs
    // sk-rot-1 and leaves sk-rot-2 — a value the
    // store would have answered on a second read
    // that never happened — in clear.
    let files = read_tree(&session_dir);
    let response_sidecar = files
        .iter()
        .find(|(p, _)| p.to_string_lossy().contains("response"))
        .expect("a response sidecar exists");
    assert!(
        !response_sidecar.1.contains("sk-rot-1"),
        "the resolved value is scrubbed from the response sidecar: {}",
        response_sidecar.1
    );
    assert!(
        response_sidecar.1.contains("[redacted]"),
        "the scrub marker stands where the resolved value was"
    );
    assert!(
        response_sidecar.1.contains("sk-rot-2"),
        "the never-resolved second value is untouched: {}",
        response_sidecar.1
    );
}

// ---- Proof 3: the refusal matrix --------------------

/// A store double answering one fixed envelope
/// outcome.
struct FixedStore(Result<CredentialEnvelope, CredentialError>);

impl CredentialStore for FixedStore {
    fn resolve_credential(&self, _: &str) -> Result<String, StoreError> {
        panic!("the live path reads envelopes, not the resolver-facing shape")
    }

    fn get_credential(&self, _: &str) -> Result<CredentialEnvelope, CredentialError> {
        self.0.clone()
    }
}

fn stored_cfg(dir: &TempDir, base_url: &str) -> gev_ai::client::AiConfig {
    let ai_path = write_stored_ai_toml(dir, base_url);
    AiProviders::load_from(&ai_path).resolve(Some("Stub"), None)
}

#[test]
fn stored_refusals_match_the_editor_outcomes() {
    let doc = EmptyDoc;
    let question = "What does alpha do?";

    // (a) No store installed at all: the pre-E4
    // world — unavailable, nothing transmitted.
    {
        let tmp = TempDir::new("refuse-none");
        let stub = start_stub(vec![]);
        let cfg = stored_cfg(&tmp, &stub.base_url);
        let mut session = Session::new();
        session.set_config(cfg.clone());
        let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
        assert_eq!(outcome, SendOutcome::Refused(Refusal::StoreUnavailable));
        assert!(session.poll(&doc).is_empty(), "nothing is in flight");
        assert_eq!(lock_unpoisoned(&stub.bodies).len(), 0);
    }

    // (b–f) One installed store per case; the
    // refusal class is the store outcome's own,
    // and nothing is transmitted in any case.
    let cases: Vec<(&str, Result<CredentialEnvelope, CredentialError>, Refusal)> = vec![
        (
            "unavailable",
            Err(CredentialError::Unavailable),
            Refusal::StoreUnavailable,
        ),
        (
            "absent",
            Err(CredentialError::Absent),
            Refusal::CredentialAbsent,
        ),
        (
            "integrity",
            Err(CredentialError::Integrity),
            Refusal::StoreIntegrity,
        ),
    ];
    for (tag, answer, refusal) in cases {
        let tmp = TempDir::new(&format!("refuse-{tag}"));
        let stub = start_stub(vec![]);
        let cfg = stored_cfg(&tmp, &stub.base_url);
        let mut session = Session::new();
        session.set_config(cfg.clone());
        session.attach_store(Arc::new(FixedStore(answer)));
        let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
        assert_eq!(
            outcome,
            SendOutcome::Refused(refusal),
            "case {tag}: the refusal names its class"
        );
        assert_eq!(
            lock_unpoisoned(&stub.bodies).len(),
            0,
            "case {tag}: nothing was transmitted"
        );
    }

    // (g) Origin mismatch: the credential is bound
    // to another origin; the provider's endpoint
    // (the stub) never sees a request.
    {
        let tmp = TempDir::new("refuse-origin");
        let stub = start_stub(vec![]);
        let cfg = stored_cfg(&tmp, &stub.base_url);
        let mut session = Session::new();
        session.set_config(cfg.clone());
        session.attach_store(Arc::new(FixedStore(Ok(CredentialEnvelope::new(
            "https://elsewhere.example",
            SECRET,
        )
        .unwrap()))));
        let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
        assert_eq!(outcome, SendOutcome::Refused(Refusal::OriginMismatch));
        assert_eq!(lock_unpoisoned(&stub.bodies).len(), 0);
    }

    // (h) A remote-HTTP destination: bound origin
    // and destination agree, and the send still
    // refuses — a stored credential is never
    // released over plain HTTP off-loopback. (No
    // stub: the refusal precedes any network use,
    // and the named host is never contacted.)
    {
        let tmp = TempDir::new("refuse-http");
        let cfg = stored_cfg(&tmp, "http://provider.example/v1");
        let mut session = Session::new();
        session.set_config(cfg.clone());
        session.attach_store(Arc::new(FixedStore(Ok(CredentialEnvelope::new(
            "http://provider.example",
            SECRET,
        )
        .unwrap()))));
        let outcome = session.send(question, pending(&session, &cfg, question), &document_target());
        assert_eq!(
            outcome,
            SendOutcome::Refused(Refusal::InsecureDestination)
        );
    }

    // (i) The blocked selection: a rejected
    // explicit pick refuses in the engine, exactly
    // as in the editor — the stored stage changes
    // nothing about the block.
    {
        let tmp = TempDir::new("refuse-blocked");
        let stub = start_stub(vec![]);
        let path = tmp.0.join("ai.toml");
        std::fs::write(
            &path,
            format!(
                "[[providers]]\nname = \"Broken\"\nbase_url = \"{}\"\nauth = \"bogus\"\ncredential = \"stub-main\"\nmodel = \"stub/broken\"\n",
                stub.base_url
            ),
        )
        .unwrap();
        let providers = AiProviders::load_from(&path);
        let blocked = providers.resolve(Some("Broken"), None);
        assert!(blocked.selection_block.is_some());
        let mut session = Session::new();
        session.set_config(blocked.clone());
        let outcome = session.send(
            question,
            pending(&session, &blocked, question),
            &document_target(),
        );
        assert_eq!(
            outcome,
            SendOutcome::Refused(Refusal::SelectedProviderRejected)
        );
        assert_eq!(lock_unpoisoned(&stub.bodies).len(), 0);
    }
}
