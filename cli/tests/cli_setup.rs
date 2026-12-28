//! A8b — binary-level tests for the lightweight
//! `gev` executable's first-run/setup behaviour
//! that does NOT need a terminal: setup refusals
//! in a non-TTY invocation (the child process's
//! stdin is a pipe, never a terminal) and the
//! editor→CLI interoperability direction (a
//! provider + credential staged through gev-ai's
//! management layer — the editor's own operations —
//! is asked against by the real binary with no
//! further setup).
//!
//! The interactive dialogue itself is covered
//! in-process through the Prompt seam (see the
//! `a8b_*` unit tests in `src/main.rs`): a pipe
//! cannot answer a masked prompt, by design.
//!
//! The stub follows the standing blocking-socket
//! discipline (docs/archive/checkpoints/A7B-WINDOWS-FAILURE-RECORD.md).

use gev_ai::client::{AuthMethod, CredentialEnvelope, Provider};
use gev_ai::gevcard::{PlaintextConsent, SetupOutcome};
use gev_ai::manage::{AddDefinition, SelectionHalf};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
        "data: {{\"choices\": [{{\"delta\": {{\"content\": \"{}\"}}}}]}}\n\n",
        json_escape(text)
    ) + "data: {\"choices\": [], \"usage\": {\"prompt_tokens\": 42, \"completion_tokens\": 6}}\n\ndata: [DONE]\n\n";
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
            Ok(0) => return true,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find(&buf, b"\r\n\r\n") {
                    body_at = Some(pos + 4);
                }
            }
            Err(_) => return true,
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
    if head.lines().next().is_some_and(|line| line.contains("/models")) {
        let body = "{\"data\":[]}";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        return true;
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

struct TempHome {
    root: gev_ai::temp::TestDir,
    home: PathBuf,
}

impl TempHome {
    fn new(tag: &str) -> TempHome {
        let root = gev_ai::temp::TestDir::new(&format!("gev-a8b-{tag}"));
        let home = root.join("home");
        let cfg = home.join(".config").join("gev");
        std::fs::create_dir_all(&cfg).unwrap();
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

    /// Run the real binary. `Command::output`
    /// gives the child a non-TTY stdin — the
    /// non-interactive shape under test.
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
const REPLY: &str = "Alpha answers from the binary.";

#[test]
fn a_clean_home_without_a_terminal_refuses_setup() {
    let home = TempHome::new("nontty-clean");
    let output = home.run(&["hello", "there"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("First-run setup needs a terminal"),
        "the refusal names the terminal requirement: {}",
        stderr(&output)
    );
    assert_eq!(stdout(&output), "");
    assert!(
        !home.ai().exists(),
        "no configuration was created by a non-interactive run"
    );
}

#[test]
fn a_missing_credential_without_a_terminal_refuses_with_zero_requests() {
    let stub = start_stub(REPLY);
    let home = TempHome::new("nontty-absent");
    std::fs::write(home.ai(), "[gevcard]\nstorage = \"file\"\n").unwrap();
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
    // No credential stored: at a terminal the
    // binary would prompt; through a pipe it must
    // refuse instead — and send nothing.
    let output = home.run(&["What does alpha do?"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("stored credential is not in the credential store"),
        "the refusal names the credential class: {}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("terminal"),
        "the refusal names the remedy: {}",
        stderr(&output)
    );
    assert!(stub.heads().is_empty(), "zero requests were made");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn an_editor_staged_home_is_asked_against_without_further_setup() {
    // Interoperability, editor → CLI direction:
    // the provider and credential are staged
    // through gev-ai's management layer (the
    // operations the editor drives) and the real
    // binary answers against that home as-is —
    // same ai.toml/state.toml/gevcard bytes, no
    // translation, no prompt (the child's stdin
    // is not a terminal, so any prompt attempt
    // would refuse instead).
    let stub = start_stub(REPLY);
    let home = TempHome::new("interop-in");
    std::fs::write(home.ai(), "[gevcard]\nstorage = \"file\"\n").unwrap();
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
    let envelope = CredentialEnvelope::new(stub.base_url.clone(), SECRET).unwrap();
    let outcome = gev_ai::manage::setup_credential(
        &ai,
        PlaintextConsent::Approved,
        &id,
        &envelope,
    )
    .expect("the setup wrapper runs");
    assert!(matches!(outcome, SetupOutcome::Complete { .. }));

    let output = home.run(&["What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let heads = stub.heads();
    assert_eq!(heads.len(), 1);
    assert!(
        heads[0]
            .to_ascii_lowercase()
            .contains(&format!("bearer {SECRET}")),
        "the binary sent the editor-staged credential"
    );
    assert_eq!(stub.dropped(), 0);
}
