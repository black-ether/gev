//! A8a.1 — binary-level tests for the lightweight
//! `gev` executable: the real binary, driven
//! against a temp config home and a local stub
//! provider, in the state_cli / A6h host-proof
//! fixture shape.
//!
//! The stub follows the standing blocking-socket
//! discipline (A7B-WINDOWS-FAILURE-RECORD.md): a
//! BLOCKING listener and blocking reads, exactly
//! as in the ai_client / ai_session / ai_stored /
//! ai_host_proof fixtures, and a connection that
//! dies before a complete request is read is
//! COUNTED, never silently swallowed.

use gev_ai::client::{AuthMethod, CredentialEnvelope, Provider};
use gev_ai::gevcard::{PlaintextConsent, SetupOutcome};
use gev_ai::manage::{AddDefinition, RemoveDefinition, SelectOutcome, SelectionHalf};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ---- Stub server (blocking discipline) -----------

fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Stub {
    base_url: String,
    addr: std::net::SocketAddr,
    heads: Arc<Mutex<Vec<String>>>,
    dropped: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn json_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn sse_reply(text: &str) -> String {
    let body = format!(
        "data: {{\"choices\": [{{\"delta\": {{\"content\": \"{}\"}}}}]}}\n\ndata: {{\"choices\": [], \"usage\": {{\"prompt_tokens\": 42, \"completion_tokens\": 6}}}}\n\ndata: [DONE]\n\n",
        json_escape(text)
    );
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn serve_connection(
    stream: &mut std::net::TcpStream,
    chat_response: &str,
    seen_heads: &Mutex<Vec<String>>,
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
    lock_unpoisoned(seen_heads).push(head);
    stream.write_all(chat_response.as_bytes()).is_ok() && stream.flush().is_ok()
}

fn start_stub(reply_text: &str) -> Stub {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let dropped = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let seen_heads = heads.clone();
    let dropped_count = dropped.clone();
    let stop_flag = stop.clone();
    let chat_response = sse_reply(reply_text);
    let handle = std::thread::spawn(move || {
        while !stop_flag.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(_) => break,
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            if !serve_connection(&mut stream, &chat_response, &seen_heads) {
                dropped_count.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    Stub {
        base_url: format!("http://{addr}/v1"),
        addr,
        heads,
        dropped,
        stop,
        handle: Some(handle),
    }
}

impl Stub {
    fn heads(&self) -> Vec<String> {
        lock_unpoisoned(&self.heads).clone()
    }

    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

// ---- Temp config home ----------------------------

struct TempHome {
    root: PathBuf,
    home: PathBuf,
}

impl TempHome {
    fn new(tag: &str) -> TempHome {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "gev-a8a1-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let home = root.join("home");
        let cfg = home.join(".config").join("gev");
        std::fs::create_dir_all(&cfg).unwrap();
        // The controlled descriptor goes on the
        // config directory BEFORE any file lands in
        // it, so the file credential store's posture
        // judgment is of a descriptor the test chose.
        gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(&cfg)
            .unwrap();
        TempHome { root, home }
    }

    fn ai(&self) -> PathBuf {
        self.home.join(".config").join("gev").join("ai.toml")
    }

    fn state(&self) -> PathBuf {
        self.home.join(".config").join("gev").join("state.toml")
    }

    fn write_file_policy(&self) {
        std::fs::write(self.ai(), "[gevcard]\nstorage = \"file\"\n").unwrap();
    }

    /// Run the real `gev` binary with this temp
    /// home as its HOME, from a neutral working
    /// directory inside the fixture (so the
    /// existing-file shape rule sees only what the
    /// fixture put there).
    fn run(&self, args: &[&str]) -> Output {
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gev"));
        cmd.args(args)
            .current_dir(&workdir)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home);
        for var in [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ] {
            cmd.env_remove(var);
        }
        cmd.output().expect("the gev binary runs")
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const SECRET: &str = "<redacted>";
const REPLY: &str = "Alpha answers from the CLI.";

/// A home whose one Stored provider points at the
/// stub, with its credential stored under the
/// file backend (consent approved, in-fixture).
fn stored_home(tag: &str, stub: &Stub) -> TempHome {
    let home = TempHome::new(tag);
    home.write_file_policy();
    let (ai, state) = (home.ai(), home.state());
    let id = gev_ai::manage::generate_credential_id(&ai, &state, "Cli Alpha");
    let provider = Provider {
        name: "Cli Alpha".to_string(),
        base_url: stub.base_url.clone(),
        model: "stub/alpha-1".to_string(),
        api_key_env: String::new(),
        auth: AuthMethod::Stored,
        credential: id.clone(),
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state, &provider);
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
    ));
    assert!(matches!(outcome.selection, SelectionHalf::Landed { .. }));
    home
        .store_credential(&id, &stub.base_url);
    home
}

impl TempHome {
    fn store_credential(&self, id: &str, base_url: &str) {
        let envelope = CredentialEnvelope::new(base_url.to_string(), SECRET).unwrap();
        let outcome = gev_ai::manage::setup_credential(
            &self.ai(),
            PlaintextConsent::Approved,
            id,
            &envelope,
        )
        .expect("the setup wrapper runs");
        assert!(
            matches!(outcome, SetupOutcome::Complete { .. }),
            "the credential stores: {outcome:?}"
        );
    }
}

// ---- The tests -----------------------------------

#[test]
fn ask_end_to_end_against_a_stored_credential() {
    let stub = start_stub(REPLY);
    let home = stored_home("e2e", &stub);
    let output = home.run(&["What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"), "stdout is exactly the Final answer");
    let heads = stub.heads();
    assert_eq!(heads.len(), 1, "exactly one request reached the stub");
    let auth = heads[0]
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
        .unwrap_or("")
        .to_ascii_lowercase();
    assert!(
        auth.contains(&format!("bearer {SECRET}").to_lowercase()),
        "the stub saw the stored credential as the Bearer key: {auth}"
    );
    assert_eq!(stub.dropped(), 0, "the stub dropped no connection");
}

#[test]
fn the_delimiter_bypasses_the_path_shape_check() {
    let stub = start_stub(REPLY);
    let home = stored_home("bypass", &stub);
    // `main.rs` as an implicit ask would be
    // rejected as path-like; after the `--`
    // delimiter it is the question text, because
    // the user said so explicitly.
    let output = home.run(&["--", "main.rs"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(stub.heads().len(), 1);
}

#[test]
fn path_like_arguments_are_rejected_before_any_request() {
    let stub = start_stub(REPLY);
    let home = stored_home("reject", &stub);
    for arg in ["src/main.rs", "notes.md"] {
        let output = home.run(&[arg]);
        assert_eq!(output.status.code(), Some(2), "{arg} is a usage error");
        assert!(
            stderr(&output).contains("gev open"),
            "the rejection names the remedy: {}",
            stderr(&output)
        );
        assert_eq!(stdout(&output), "", "nothing reaches stdout");
    }
    assert!(stub.heads().is_empty(), "no request was made for either input");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn no_configuration_is_a_named_refusal() {
    let home = TempHome::new("noconfig");
    let output = home.run(&["hello", "there"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("no provider is configured"),
        "stderr names the situation: {}",
        stderr(&output)
    );
    assert_eq!(stdout(&output), "");
}

#[test]
fn a_missing_stored_credential_is_a_named_refusal() {
    let stub = start_stub(REPLY);
    let home = TempHome::new("absent");
    home.write_file_policy();
    let (ai, state) = (home.ai(), home.state());
    let id = gev_ai::manage::generate_credential_id(&ai, &state, "Cli Alpha");
    let provider = Provider {
        name: "Cli Alpha".to_string(),
        base_url: stub.base_url.clone(),
        model: "stub/alpha-1".to_string(),
        api_key_env: String::new(),
        auth: AuthMethod::Stored,
        credential: id,
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state, &provider);
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
    ));
    // No setup_credential: the store holds nothing.
    let output = home.run(&["What does alpha do?"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("stored credential is not in the credential store"),
        "stderr names the credential class: {}",
        stderr(&output)
    );
    assert!(stub.heads().is_empty(), "nothing was sent without a credential");
}

#[test]
fn a_removed_selected_provider_blocks_the_ask() {
    let stub = start_stub(REPLY);
    let home = TempHome::new("blocked");
    home.write_file_policy();
    let (ai, state) = (home.ai(), home.state());
    for name in ["Keeper", "Gone"] {
        let p = Provider {
            name: name.to_string(),
            base_url: stub.base_url.clone(),
            model: "stub/m".to_string(),
            api_key_env: String::new(),
            auth: AuthMethod::None,
            credential: String::new(),
        };
        let outcome = gev_ai::manage::add_provider(&ai, &state, &p);
        assert!(matches!(
            outcome.definition,
            AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
        ));
    }
    let outcome = gev_ai::manage::select_provider(&ai, &state, "Gone");
    assert!(matches!(outcome, SelectOutcome::Landed { .. }));
    let outcome = gev_ai::manage::remove_provider(&ai, &state, "Gone", None);
    assert!(matches!(
        outcome.definition,
        RemoveDefinition::Removed { .. } | RemoveDefinition::AlreadyApplied
    ));
    assert!(outcome.selection_blocked, "the removal records its block");

    let output = home.run(&["What does keeper do?"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("blocked"),
        "stderr names the block: {}",
        stderr(&output)
    );
    assert!(
        stub.heads().is_empty(),
        "Keeper was not substituted: nothing reached the endpoint"
    );
}

#[test]
fn help_and_version_at_binary_level() {
    let home = TempHome::new("help");
    let output = home.run(&["--version"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "gev 0.1.0\n");
    let output = home.run(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).contains("USAGE"));
}
