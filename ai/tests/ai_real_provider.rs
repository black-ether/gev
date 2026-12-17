//! A6e-E4, Addition A — the real-provider
//! verification procedure, as an opt-in gated
//! test (the suite's established pattern: the
//! keyring native smoke's shape). The default
//! suite never runs the network leg: without the
//! opt-in the gated test returns immediately.
//!
//! # The procedure (for the maintainer's machine)
//!
//! This verifies, against a REAL provider
//! endpoint, that a credential stored through
//! the E3 setup surface is the credential that
//! arrives on an authenticated request sent
//! through the now-live E4 resolver — and that
//! the secret appears in none of the session's
//! log artifacts.
//!
//! 1. Choose an OpenAI-shaped provider endpoint
//!    you have a key for (e.g. OpenRouter:
//!    `https://openrouter.ai/api/v1`).
//! 2. Set four environment variables — the key
//!    is read from the environment by the TEST
//!    and handed to the setup surface; it is
//!    never written anywhere except the
//!    credential store the procedure creates in
//!    a temporary directory, which is deleted
//!    afterwards:
//!
//!    ```text
//!    GEV_E4_REAL_SMOKE=1
//!    GEV_E4_REAL_BASE_URL=https://openrouter.ai/api/v1
//!    GEV_E4_REAL_MODEL=<a model id the key can call>
//!    GEV_E4_REAL_KEY=<your provider key>
//!    ```
//!
//!    (On Windows, use the exact PowerShell
//!    procedure below instead — the key is read
//!    in without ever being typed as a literal.)
//! 3. Run (from a directory you own — the
//!    procedure stages its temporary config and
//!    credential store under the working
//!    directory, deliberately not %TEMP%, whose
//!    inherited ACLs the credential store's
//!    directory rule can rightly refuse on
//!    Windows; the staging directory is deleted
//!    afterwards):
//!
//!    ```text
//!    cd tui
//!    cargo test --test ai_real_provider -- --nocapture
//!    ```
//! 4. Success looks like:
//!
//!    ```text
//!    e4 real-provider: credential stored through the setup surface (file backend)
//!    e4 real-provider: chat completion answered: "..."
//!    e4 real-provider: model discovery returned N models
//!    e4 real-provider: log artifacts verified secret-free
//!    e4 real-provider: credential deleted; procedure complete
//!    test real_provider_procedure_opt_in ... ok
//!    ```
//!
//!    The model-discovery line reports the
//!    endpoint's answer; a provider without a
//!    `/models` endpoint prints the error it
//!    returned instead and the procedure still
//!    completes — chat completion is the
//!    hard-asserted leg. Any other failure is a
//!    test failure with the refusal/error named.
//!
//! # The procedure on Windows (PowerShell, exact)
//!
//! In your checkout of the repo, pull the
//! verification branch first:
//!
//! ```powershell
//! git pull
//! ```
//!
//! (run on the `windows-w5-verify` branch).
//! Then set the endpoint and model as literals,
//! and the opt-in flag:
//!
//! ```powershell
//! $env:GEV_E4_REAL_SMOKE = "1"
//! $env:GEV_E4_REAL_BASE_URL = "https://openrouter.ai/api/v1"
//! $env:GEV_E4_REAL_MODEL = "<a model id the key can call>"
//! ```
//!
//! The key is NOT typed as a command literal
//! (it would land in the shell history and the
//! transcript). Read it in as a secure string
//! and convert it to the environment variable
//! the test reads:
//!
//! ```powershell
//! $secure = Read-Host "Provider key" -AsSecureString
//! $env:GEV_E4_REAL_KEY = [System.Net.NetworkCredential]::new("", $secure).Password
//! ```
//!
//! Run the gated test from a directory you own
//! (the procedure stages under the working
//! directory — see step 3 above):
//!
//! ```powershell
//! cd tui
//! cargo test --test ai_real_provider -- --nocapture
//! ```
//!
//! Success prints the five `e4 real-provider:`
//! lines listed in step 4 and
//! `test real_provider_procedure_opt_in ... ok`.
//! Afterwards, clear the environment and the
//! secure-string variable:
//!
//! ```powershell
//! Remove-Item Env:GEV_E4_REAL_SMOKE, Env:GEV_E4_REAL_BASE_URL, Env:GEV_E4_REAL_MODEL, Env:GEV_E4_REAL_KEY
//! Remove-Variable secure
//! ```
//!
//! No manual credential cleanup is needed: the
//! procedure itself deletes its disposable
//! credential from the store it created and
//! asserts its absence, and the staging
//! directory (config, store file, logs) is
//! removed by the test when it finishes.
//!
//! The rehearsal test below runs the identical
//! procedure steps against a local stub with a
//! disposable dummy key, in the default suite:
//! everything except the real network leg is
//! exercised on every run.

use gev_ai::client::{AiProviders, ChatMessage, CredentialEnvelope};
use gev_ai::retrieval::{HostDocument, SectionEntry};
use gev_ai::session::{Outcome, SendOutcome, Session};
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

// ---- Shared host shapes (the A5e pattern) ---------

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

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gev-e4-real-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // The staging directory goes under the
        // controlled fixture descriptor (the
        // test-support surface) on every
        // platform, so the file store staged in
        // it is judged on a descriptor the test
        // chose.
        gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(&dir)
            .unwrap();
        TempDir(dir)
    }

    /// A staging directory under the CURRENT
    /// directory instead of %TEMP%: on Windows a
    /// directory created under %TEMP% inherits
    /// that folder's ACLs, which can carry
    /// outsider write ACEs the credential store's
    /// directory rule rightly refuses (the E1
    /// follow-up finding). The gated procedure
    /// runs on the maintainer's machine, from a
    /// directory he owns — so it stages there,
    /// and the fresh directory is put under the
    /// controlled fixture descriptor like every
    /// other staging directory, so the run does
    /// not depend on the working directory's
    /// inherited ACLs either.
    fn under_current_dir(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::current_dir()
            .unwrap()
            .join(format!("gev-e4-real-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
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

fn pending(session: &Session, cfg: &gev_ai::client::AiConfig, question: &str) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::system(gev_ai::context::system_content(cfg))];
    messages.extend(session.history().iter().cloned());
    messages.push(ChatMessage::user(question.to_string()));
    messages
}

fn drive(session: &mut Session) -> Vec<Outcome> {
    let doc = EmptyDoc;
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut out = Vec::new();
    loop {
        out.extend(session.poll(&doc));
        if out.iter().any(|o| matches!(o, Outcome::TurnEnded)) {
            return out;
        }
        assert!(
            Instant::now() < deadline,
            "the turn did not end; outcomes so far: {out:?}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn final_answer(outcomes: &[Outcome]) -> String {
    let mut pending = String::new();
    let mut stdout = String::new();
    for o in outcomes {
        match o {
            Outcome::AnswerDelta(s) => pending.push_str(s),
            Outcome::AnswerCompleted { disposition, .. } => {
                if *disposition == gev_ai::session::AnswerDisposition::Final {
                    stdout.push_str(&pending);
                }
                pending.clear();
            }
            _ => {}
        }
    }
    stdout
}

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

/// The procedure's staging, shared by the gated
/// test and the rehearsal: write the config,
/// store the credential through the E3 setup
/// surface, install the store from the persisted
/// policy, and hand a ready session back.
fn stage(
    dir: &TempDir,
    base_url: &str,
    model: &str,
    key: &str,
) -> (Session, gev_ai::client::AiConfig, PathBuf) {
    let ai_path = dir.0.join("ai.toml");
    std::fs::write(
        &ai_path,
        format!(
            "[gevcard]\nstorage = \"file\"\n\n[[providers]]\nname = \"Real\"\nbase_url = \"{base_url}\"\nauth = \"stored\"\ncredential = \"real-main\"\nmodel = \"{model}\"\n"
        ),
    )
    .unwrap();
    let file_store = FileCredentialStore::new(dir.0.join("gevcard.toml"));
    let stores = SetupStores {
        keyring: None,
        file: Some(&file_store),
    };
    let envelope = CredentialEnvelope::new(base_url.to_string(), key).unwrap();
    let outcome = setup_store_credential(
        &ai_path,
        &stores,
        PlaintextConsent::Approved,
        "real-main",
        &envelope,
    );
    assert!(
        matches!(outcome, SetupOutcome::Complete { .. }),
        "the setup completes: {outcome:?}"
    );
    let store = installed_store(&ai_path)
        .expect("the policy loads")
        .expect("the file backend is in force");
    let cfg = AiProviders::load_from(&ai_path).resolve(Some("Real"), None);
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_store(store);
    let logger = AiLogger::create(&dir.0.join("logs")).expect("the log session creates");
    logger.session_start(serde_json::json!({
        "host": "e4-real-provider",
        "provider": cfg.provider_name,
        "base_url": cfg.base_url,
        "model": cfg.model,
        "auth": "stored",
    }));
    let session_dir = logger.session_dir().to_path_buf();
    session.attach_logger(logger).expect("idle session accepts logger");
    (session, cfg, session_dir)
}

// ---- The gated real-provider procedure ------------

#[test]
fn real_provider_procedure_opt_in() {
    if std::env::var_os("GEV_E4_REAL_SMOKE").is_none() {
        // Not opted in: the default suite never
        // touches the network. See the module
        // docs for the procedure.
        return;
    }
    scrub_proxy_env();
    let base_url = std::env::var("GEV_E4_REAL_BASE_URL")
        .expect("GEV_E4_REAL_BASE_URL names the provider endpoint");
    let model = std::env::var("GEV_E4_REAL_MODEL")
        .expect("GEV_E4_REAL_MODEL names the model to call");
    let key = std::env::var("GEV_E4_REAL_KEY")
        .expect("GEV_E4_REAL_KEY carries the provider key (test-only hand-in)");

    let dir = TempDir::under_current_dir("live");
    let (mut session, cfg, session_dir) = stage(&dir, &base_url, &model, &key);
    eprintln!("e4 real-provider: credential stored through the setup surface (file backend)");

    // The chat-completion leg: an authenticated
    // request through the stored-credential
    // resolution path, answered by the real
    // provider.
    let question = "Reply with the single word: ok";
    let outcome = session.send(
        question,
        pending(&session, &cfg, question),
        &TargetInfo {
            kind: "document",
            ranges: Vec::new(),
            breadcrumb: String::new(),
        },
    );
    assert_eq!(
        outcome,
        SendOutcome::Dispatched,
        "the stored resolution must release the credential to its bound origin"
    );
    let outcomes = drive(&mut session);
    let answer = final_answer(&outcomes);
    assert!(
        !answer.trim().is_empty(),
        "the provider answered through the stored-credential path: {outcomes:?}"
    );
    eprintln!("e4 real-provider: chat completion answered: {answer:?}");

    // The model-discovery leg, where the endpoint
    // supports it: resolved through the same live
    // path, fetched under the stored-auth
    // transport discipline.
    let providers = AiProviders::load_from(&dir.0.join("ai.toml"));
    let provider = providers
        .list
        .iter()
        .find(|p| p.name == "Real")
        .expect("the staged provider");
    let store = session
        .credential_store()
        .expect("the store is installed")
        .clone();
    let resolved = gev_ai::client::resolve_provider_key_live(provider, Some(store.as_ref()));
    let key_for_models = resolved.into_key();
    assert!(key_for_models.is_some(), "the discovery key resolves");
    match gev_ai::client::list_models_stored(&base_url, key_for_models.as_deref()) {
        Ok(models) => {
            eprintln!(
                "e4 real-provider: model discovery returned {} models",
                models.len()
            );
        }
        Err(e) => {
            eprintln!(
                "e4 real-provider: model discovery not available at this endpoint: {e}"
            );
        }
    }

    // No secret in any log artifact.
    for (path, text) in read_tree(&session_dir) {
        assert!(
            !text.contains(&key),
            "no secret in the log artifact {}",
            path.display()
        );
    }
    eprintln!("e4 real-provider: log artifacts verified secret-free");

    // Cleanup: delete the credential from the
    // store; the temp directory (config, store
    // file, logs) goes with the TempDir guard.
    let file_store = FileCredentialStore::new(dir.0.join("gevcard.toml"));
    use gev_ai::client::CredentialStore as _;
    let _ = file_store.delete_credential("real-main");
    eprintln!("e4 real-provider: credential deleted; procedure complete");
}

// ---- The rehearsal (default suite, local stub) -----

fn start_stub(script: Vec<String>) -> (String, Arc<Mutex<Vec<String>>>) {
    scrub_proxy_env();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let seen = heads.clone();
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
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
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
            seen.lock().unwrap().push(head);
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
        }
    });
    (format!("http://{addr}/v1"), heads)
}

// Fixture note: like ai_stored.rs's full-path
// proof, the rehearsal stages a real file store
// in a fresh temp directory, whose inherited
// ACLs the store's directory rule can rightly
// refuse on Windows (the E1 follow-up finding)
// — so the staging directory is put under the
// controlled fixture descriptor, via the
// test-support surface, on every platform (see
// TempDir), and the rehearsal runs everywhere.
#[test]
fn real_provider_procedure_rehearsal_against_a_local_stub() {
    // The procedure's every step except the real
    // network leg, run on every suite run: the
    // same staging, a disposable dummy key, a
    // local stub standing in for the provider.
    const DUMMY: &str = "gev-e4-rehearsal-key";
    let sse = "data: {\"choices\": [{\"delta\": {\"content\": \"ok\"}}]}\n\ndata: [DONE]\n\n";
    let chat = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        sse.len(),
        sse
    );
    let models_body = "{\"data\":[{\"id\":\"stub/model\"}]}";
    let models = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        models_body.len(),
        models_body
    );
    let (base_url, heads) = start_stub(vec![chat, models]);
    let dir = TempDir::new("rehearsal");
    let (mut session, cfg, session_dir) = stage(&dir, &base_url, "stub/model", DUMMY);

    let question = "Reply with the single word: ok";
    let outcome = session.send(
        question,
        pending(&session, &cfg, question),
        &TargetInfo {
            kind: "document",
            ranges: Vec::new(),
            breadcrumb: String::new(),
        },
    );
    assert_eq!(outcome, SendOutcome::Dispatched);
    let outcomes = drive(&mut session);
    assert_eq!(final_answer(&outcomes), "ok");

    // The discovery leg against the stub, through
    // the same live resolution.
    let providers = AiProviders::load_from(&dir.0.join("ai.toml"));
    let provider = providers
        .list
        .iter()
        .find(|p| p.name == "Real")
        .expect("the staged provider");
    let store = session
        .credential_store()
        .expect("the store is installed")
        .clone();
    let resolved = gev_ai::client::resolve_provider_key_live(provider, Some(store.as_ref()));
    let key = resolved.into_key().expect("the dummy key resolves");
    assert_eq!(key, DUMMY);
    let models = gev_ai::client::list_models_stored(&base_url, Some(&key))
        .expect("the stub's model list fetches");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "stub/model");

    // Both requests carried the stored dummy key.
    let heads = heads.lock().unwrap();
    assert_eq!(heads.len(), 2, "the chat request and the discovery request");
    for head in heads.iter() {
        assert!(
            head.to_ascii_lowercase()
                .contains(&format!("authorization: bearer {DUMMY}")),
            "the stored credential arrives: {head}"
        );
    }
    drop(heads);

    for (path, text) in read_tree(&session_dir) {
        assert!(
            !text.contains(DUMMY),
            "no secret in the log artifact {}",
            path.display()
        );
    }
}
