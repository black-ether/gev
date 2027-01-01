//! A8f — binary-level tests for pipes and document
//! context in the lightweight `gev`: stdin as the
//! question, stdin as document context, `--file`
//! document context as plain text, and the
//! invocation-local `--provider`/`--model`
//! overrides. The real binary (or a layout copy of
//! it, where a companion must be planted beside
//! it) runs against a temp config home and a local
//! stub provider.
//!
//! The stub follows the standing blocking-socket
//! discipline (docs/archive/checkpoints/A7B-WINDOWS-FAILURE-RECORD.md): a
//! BLOCKING listener and blocking reads, and a
//! connection that dies before a complete request
//! is read is COUNTED, never silently swallowed.
//! The fake rrg is a small rustc-compiled program
//! that records an invocation and can fail or emit
//! garbage; tests plant it beside gev or on PATH to
//! prove the CLI never invokes it.

use gev_ai::client::{AuthMethod, CredentialEnvelope, Provider};
use gev_ai::gevcard::{PlaintextConsent, SetupOutcome};
use gev_ai::manage::{AddDefinition, SelectionHalf};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

// ---- Stub server (blocking discipline) -----------

fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Stub {
    base_url: String,
    addr: std::net::SocketAddr,
    heads: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<String>>>,
    dropped: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn json_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn sse_response(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn sse_reply(text: &str) -> String {
    let body = format!(
        "data: {{\"choices\": [{{\"delta\": {{\"content\": \"{}\"}}}}]}}\n\ndata: {{\"choices\": [], \"usage\": {{\"prompt_tokens\": 42, \"completion_tokens\": 6}}}}\n\ndata: [DONE]\n\n",
        json_escape(text)
    );
    sse_response(&body)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

struct Served {
    response: bool,
    dropped: bool,
}

fn serve_connection(
    stream: &mut std::net::TcpStream,
    served: usize,
    responses: &[String],
    seen_heads: &Mutex<Vec<String>>,
    seen_bodies: &Mutex<Vec<String>>,
    send: impl FnOnce(usize, &mut std::net::TcpStream, &str) -> bool,
) -> Served {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut body_at = None;
    while body_at.is_none() {
        match stream.read(&mut chunk) {
            // An aborted background context probe is not a dropped provider
            // connection and must not consume a scripted chat response.
            Ok(0) | Err(_) => return Served { response: false, dropped: false },
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find(&buf, b"\r\n\r\n") {
                    body_at = Some(pos + 4);
                }
            }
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
            Ok(0) | Err(_) => return Served { response: false, dropped: true },
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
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
        return Served { response: false, dropped: false };
    }
    lock_unpoisoned(seen_heads).push(head);
    lock_unpoisoned(seen_bodies)
        .push(String::from_utf8_lossy(&buf[body_at..body_at + len]).into_owned());
    let response = &responses[served.min(responses.len() - 1)];
    let ok = send(served, stream, response);
    Served { response: true, dropped: !ok }
}

/// A stub that answers each request with the next
/// scripted reply (the last one repeats).
/// first and the final answer second.
fn start_scripted_stub(replies: &[&str]) -> Stub {
    start_scripted_stub_with(replies, |_, stream, response| {
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    })
}

fn start_scripted_stub_with(
    replies: &[&str],
    send: impl FnMut(usize, &mut std::net::TcpStream, &str) -> bool + Send + 'static,
) -> Stub {
    let responses: Vec<String> = replies.iter().map(|r| sse_reply(r)).collect();
    start_response_stub(responses, send)
}

fn start_response_stub(
    responses: Vec<String>,
    mut send: impl FnMut(usize, &mut std::net::TcpStream, &str) -> bool + Send + 'static,
) -> Stub {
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
    let handle = std::thread::spawn(move || {
        let mut served = 0usize;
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
            let outcome = serve_connection(
                &mut stream,
                served,
                &responses,
                &seen_heads,
                &seen_bodies,
                |served, stream, response| send(served, stream, response),
            );
            if outcome.dropped {
                dropped_count.fetch_add(1, Ordering::SeqCst);
            }
            if outcome.response {
                served += 1;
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

    fn bodies(&self) -> Vec<String> {
        lock_unpoisoned(&self.bodies).clone()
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
    root: gev_ai::temp::TestDir,
    home: PathBuf,
}

impl TempHome {
    fn new(tag: &str) -> TempHome {
        let home = Self::new_without_credentials(tag);
        gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(home.ai().parent().unwrap())
            .unwrap();
        home
    }

    fn new_without_credentials(tag: &str) -> TempHome {
        let root = gev_ai::temp::TestDir::new(&format!("gev-a8f-{tag}"));
        let home = root.join("home");
        let cfg = home.join(".config").join("gev");
        std::fs::create_dir_all(&cfg).unwrap();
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

    /// The persisted configuration bytes (ai.toml
    /// + state.toml): the statelessness pins
    /// compare them across an ask.
    fn config_bytes(&self) -> Vec<u8> {
        let mut out = std::fs::read(self.ai()).unwrap_or_default();
        out.push(0);
        out.extend(std::fs::read(self.state()).unwrap_or_default());
        out
    }

    /// Set a top-level ai.toml key (the context
    /// policy): inserted BEFORE the first table
    /// header, where top-level keys live.
    fn set_top_level(&self, line: &str) {
        let text = std::fs::read_to_string(self.ai()).unwrap();
        std::fs::write(self.ai(), format!("{line}\n{text}")).unwrap();
    }

    fn base_command(&self, exe: &Path) -> Command {
        let mut cmd = Command::new(exe);
        cmd.env("HOME", &self.home).env("USERPROFILE", &self.home);
        // Never inherit the developer's recording/config overrides;
        // fixtures that test overrides set them explicitly per child.
        cmd.env_remove("GEV_AI_LOG_DIR").env_remove("GEV_CONFIG_DIR");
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
            cmd.env_remove(var);
        }
        cmd
    }

    /// Run the real `gev` binary (stdin: null)
    /// with this temp home.
    fn run(&self, args: &[&str]) -> Output {
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut cmd = self.base_command(Path::new(env!("CARGO_BIN_EXE_gev")));
        cmd.args(args).current_dir(&workdir);
        cmd.output_gated().expect("the gev binary runs")
    }

    /// Run the real `gev` binary with piped stdin:
    /// the bytes are written, the pipe is closed,
    /// and the process runs to its end.
    fn run_stdin(
        &self,
        args: &[&str],
        stdin_bytes: &[u8],
        extra_env: &[(&str, &Path)],
    ) -> Output {
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut cmd = self.base_command(Path::new(env!("CARGO_BIN_EXE_gev")));
        cmd.args(args).current_dir(&workdir);
        for (name, value) in extra_env {
            cmd.env(name, value);
        }
        spawn_with_stdin(&mut cmd, stdin_bytes)
    }

    /// Run a layout copy of `gev` (for companion
    /// placement) with this temp home, an explicit
    /// PATH, extra environment, and piped stdin.
    fn run_layout(
        &self,
        layout: &Layout,
        args: &[&str],
        path_dir: &Path,
        extra_env: &[(&str, &str)],
        stdin_bytes: &[u8],
    ) -> Output {
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut cmd = self.base_command(&layout.gev());
        cmd.args(args)
            .current_dir(&workdir)
            .env("PATH", path_dir);
        for var in ["FAKE_RRG_MODE", "FAKE_RRG_RECORD"] {
            cmd.env_remove(var);
        }
        for (name, value) in extra_env {
            cmd.env(name, value);
        }
        spawn_with_stdin(&mut cmd, stdin_bytes)
    }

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

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// SE2-H3b-M-R3 (macOS): std's Darwin pipe creation is not
/// atomic — `pipe()` is followed by a separate CLOEXEC mark — so
/// two ungated spawns in this process can inherit each other's
/// not-yet-marked pipe writers, and a long-lived child (the
/// daemon) can carry one, delaying EOF for a sibling's reader
/// (Codex's SE2-H3b-M-R2 investigation). Every subprocess
/// creation in this binary therefore goes through the shared
/// launch gate on macOS: held across the spawn only, released
/// before any wait, read, drain or cleanup. On other platforms
/// these helpers are the plain std calls, unchanged.
trait GateSpawn {
    fn spawn_gated(&mut self) -> std::io::Result<std::process::Child>;
    fn output_gated(&mut self) -> std::io::Result<Output>;
    fn status_gated(&mut self) -> std::io::Result<std::process::ExitStatus>;
}

impl GateSpawn for Command {
    fn spawn_gated(&mut self) -> std::io::Result<std::process::Child> {
        #[cfg(target_os = "macos")]
        let _gate = gev_ai::spawn_gate::acquire();
        self.spawn()
    }

    fn output_gated(&mut self) -> std::io::Result<Output> {
        // output() configures stdin as null and stdout/stderr as
        // piped when the caller configured none of them; neither
        // call site configures any, so set all three explicitly
        // and the split spawn + wait_with_output is exact.
        self.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        self.spawn_gated()?.wait_with_output()
    }

    fn status_gated(&mut self) -> std::io::Result<std::process::ExitStatus> {
        // status() is spawn + wait with stdio inherited; spawn
        // inherits by default, so nothing to configure.
        self.spawn_gated()?.wait()
    }
}

fn spawn_with_stdin(cmd: &mut Command, stdin_bytes: &[u8]) -> Output {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn_gated().expect("the gev binary spawns");
    child
        .stdin
        .take()
        .expect("the child's stdin is piped")
        .write_all(stdin_bytes)
        .expect("the pipe accepts the fixture bytes");
    child.wait_with_output().expect("the gev binary finishes")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const SECRET: &str = "<redacted>";
const REPLY: &str = "Alpha answers from the CLI.";

/// The daemon protocol version these fixtures speak
/// when they mean the CURRENT protocol: the single
/// mirror of `VERSION` in `cli/src/daemon.rs`. Raw
/// frames and admission assertions use this constant,
/// never a literal, so a protocol bump touches exactly
/// two places (the daemon's constant and this one).
/// Fixtures that deliberately speak a STALE version
/// (3, 5) keep their literals — they pin the refusal
/// of old protocols, not the current one.
const PROTOCOL_VERSION: u64 = 17;

/// A home whose one Stored provider points at the
/// stub, credential stored under the file backend.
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
    home.store_credential(&id, &stub.base_url);
    home
}

// ---- The layout (companion placement) ------------

fn exe_name(stem: &str) -> String {
    format!("{stem}{}", std::env::consts::EXE_SUFFIX)
}

struct Layout {
    root: gev_ai::temp::TestDir,
    bin: PathBuf,
    path_dir: PathBuf,
    empty_dir: PathBuf,
}

impl Layout {
    fn new(tag: &str) -> Layout {
        let root = gev_ai::temp::TestDir::new(&format!("gev-a8f-layout-{tag}"));
        let bin = root.join("bin");
        let path_dir = root.join("on-path");
        let empty_dir = root.join("empty");
        for dir in [&bin, &path_dir, &empty_dir] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::copy(env!("CARGO_BIN_EXE_gev"), bin.join(exe_name("gev")))
            .expect("the gev binary copies into the layout");
        Layout {
            root,
            bin,
            path_dir,
            empty_dir,
        }
    }

    fn gev(&self) -> PathBuf {
        self.bin.join(exe_name("gev"))
    }

    /// Plant the fake rrg beside the gev copy.
    fn plant_rrg_sibling(&self) {
        std::fs::copy(&**fake_rrg_master(), self.bin.join(exe_name("rrg"))).unwrap();
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

// ---- The fake rrg companion ----------------------

const FAKE_RRG_SOURCE: &str = r#"
fn main() {
    if let Ok(record) = std::env::var("FAKE_RRG_RECORD") {
        let _ = std::fs::write(&record, "invoked\n");
    }
    let mode = std::env::var("FAKE_RRG_MODE").unwrap_or_else(|_| "fail".to_string());
    if mode == "fail" {
        eprintln!("fake rrg: boom");
        std::process::exit(3);
    }
    if mode == "garbage" {
        println!("this is not json");
        return;
    }
    println!("this is not json");
}
"#;

struct MasterFixture {
    path: PathBuf,
    _dir: gev_ai::temp::TestDir,
}

impl std::ops::Deref for MasterFixture {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

fn fake_rrg_master() -> Arc<MasterFixture> {
    static MASTER: OnceLock<Mutex<std::sync::Weak<MasterFixture>>> = OnceLock::new();
    let slot = MASTER.get_or_init(|| Mutex::new(std::sync::Weak::new()));
    let mut slot = slot.lock().unwrap();
    if let Some(existing) = slot.upgrade() {
        return existing;
    }
    let guard = gev_ai::temp::TestDir::new("gev-a8f-fake-rrg");
    let dir = guard.path().to_path_buf();
    let source = dir.join("fake_rrg.rs");
    std::fs::write(&source, FAKE_RRG_SOURCE).unwrap();
    let out = dir.join(exe_name("fake-rrg"));
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let status = Command::new(rustc)
        .args(["--edition", "2021", "-O"])
        .arg(&source)
        .arg("-o")
        .arg(&out)
        .status_gated()
        .expect("rustc runs to build the fake rrg");
    assert!(status.success(), "the fake rrg compiles");
    let master = Arc::new(MasterFixture {
        path: out,
        _dir: guard,
    });
    *slot = Arc::downgrade(&master);
    master
}

const ALPHA_DOC: &str = "fn alpha() {\n    alpha_body_marker();\n    fn beta() {\n        beta_body_marker();\n    }\n}\n";

// ---- Stdin modes ---------------------------------

#[test]
fn piped_text_with_no_argument_is_the_question() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("pipeq", &stub);
    let before = home.config_bytes();
    let output = home.run_stdin(&[], b"What is piped alpha?", &[]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"), "stdout is exactly the answer");
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1, "one request reached the stub");
    assert!(
        bodies[0].contains("What is piped alpha?"),
        "the piped text is the question on the wire: {}",
        bodies[0]
    );
    assert_eq!(home.config_bytes(), before, "asking changed no persisted state");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn empty_and_whitespace_pipes_with_no_argument_are_usage_errors() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("pipeempty", &stub);
    for pipe in [&b""[..], b"  \n \t ".as_slice()] {
        let output = home.run_stdin(&[], pipe, &[]);
        assert_eq!(output.status.code(), Some(2), "an empty pipe is a usage error");
        assert_eq!(stdout(&output), "", "nothing reaches stdout");
    }
    assert!(stub.heads().is_empty(), "no request was made for either input");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn piped_text_with_an_argument_is_document_context() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("pipectx", &stub);
    let before = home.config_bytes();
    let output = home.run_stdin(
        &["summarise this"],
        b"line one about kappa\nline two about lambda\n",
        &[],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    // The engine's document framing (contract C9/C10):
    // the default View policy — the document as a
    // view of root lines, no target, the argument as
    // the question.
    assert!(
        bodies[0].contains("File: piped input (text)"),
        "the document is framed as a document: {}",
        bodies[0]
    );
    assert!(bodies[0].contains("    1  line one about kappa"));
    assert!(bodies[0].contains("    2  line two about lambda"));
    assert!(bodies[0].contains("Question: summarise this"));
    assert!(!bodies[0].contains("Target:"), "the View policy has no target");
    assert_eq!(home.config_bytes(), before, "asking changed no persisted state");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a_document_ask_writes_no_log_files_without_the_log_flag() {
    // A chat-only document ask stays unrecorded even with a destination.
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("pipenolog", &stub);
    let logs = home.root.join("logs");
    let output = home.run_stdin(
        &["--no-shell", "--no-log", "summarise this"],
        b"some piped document\n",
        &[("GEV_AI_LOG_DIR", &logs)],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert!(!logs.exists(), "no log directory was created");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn effective_shell_records_file_and_piped_asks() {
    let stub = start_scripted_stub(&[REPLY, REPLY]);
    let home = stored_home("document-recording", &stub);
    write_profile(&home, "quiet", "provider = \"Cli Alpha\"\n[capabilities]\nshell = true\n");
    let logs = home.root.join("logs");
    let file = home.root.join("chart.txt");
    std::fs::write(&file, "document from file").unwrap();
    for (args, input) in [
        (vec!["--profile", "quiet", "summarise this"], &b"piped document\n"[..]),
        (vec!["--profile", "quiet", "--file", file.to_str().unwrap(), "summarise this"], &b""[..]),
    ] {
        let output = home.run_stdin(&args, input, &[("GEV_AI_LOG_DIR", &logs)]);
        assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n"));
    }
    let dirs: Vec<_> = std::fs::read_dir(&logs).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(dirs.len(), 2);
    for dir in dirs {
        let text = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        assert!(text.lines().last().unwrap().contains("\"kind\":\"session_end\""));
    }
    assert_eq!(stub.dropped(), 0);
}

// ---- --file plain-document context ----------------

#[test]
fn a_source_file_asks_as_plain_text_without_invoking_rrg() {
    // Decoupling pin: a fake rrg planted both beside
    // the exe and on PATH — one that would fail and
    // one that would emit garbage — is never invoked,
    // produces no stderr note, and cannot change the
    // plain-document ask.
    let stub = start_scripted_stub(&[REPLY, REPLY]);
    let home = stored_home("plaindecouple", &stub);
    let layout = Layout::new("plaindecouple");
    layout.plant_rrg_sibling();
    std::fs::copy(&**fake_rrg_master(), layout.path_dir.join(exe_name("rrg"))).unwrap();
    let doc = layout.root.join("doc.rs");
    std::fs::write(&doc, ALPHA_DOC).unwrap();
    let record = layout.root.join("rrg-record.txt");
    for (mode, fake_output) in [("fail", "fake rrg: boom"), ("garbage", "this is not json")] {
        let _ = std::fs::remove_file(&record);
        let output = home.run_layout(
            &layout,
            &["--no-shell", "--no-log", "--file", doc.to_str().unwrap(), "what does alpha do"],
            &layout.path_dir,
            &[
                ("FAKE_RRG_MODE", mode),
                ("FAKE_RRG_RECORD", record.to_str().unwrap()),
            ],
            b"",
        );
        assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n"));
        let err = stderr(&output);
        assert!(!err.contains("rrg"), "no rrg note for a plain document: {err}");
        assert!(
            !err.contains(fake_output),
            "fake rrg output never reaches gev: {err}"
        );
        assert!(!record.exists(), "rrg was never invoked from beside gev or PATH");
        let bodies = stub.bodies();
        let body = bodies.last().expect("one request per ask");
        assert!(body.contains("File:"), "the source file is framed as a document: {body}");
        assert!(body.contains("doc.rs (rs)"), "the source extension is the language: {body}");
        assert!(body.contains("View:"), "{body}");
        assert!(body.contains("    1  fn alpha() {"), "{body}");
        assert!(body.contains("    2      alpha_body_marker();"), "{body}");
        assert!(!body.contains("1-6  fn alpha() {"), "no structural outline: {body}");
    }
    assert_eq!(stub.bodies().len(), 2);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn cli_documents_ignore_context_policy_and_send_one_whole_file_framing() {
    // context_policy is editor-only (real folds + cursor target); CLI
    // documents send the whole file content in one plain-view framing
    // under every policy.
    for policy in ["view", "folded", "full"] {
        let stub = start_scripted_stub(&[REPLY]);
        let home = stored_home("docpol", &stub);
        home.set_top_level(&format!("context_policy = \"{policy}\""));
        let layout = Layout::new("docpol");
        let doc = layout.root.join("doc.rs");
        std::fs::write(&doc, ALPHA_DOC).unwrap();
        let output = home.run_layout(
            &layout,
            &["--file", doc.to_str().unwrap(), "what does beta do"],
            &layout.path_dir,
            &[],
            b"",
        );
        assert_eq!(output.status.code(), Some(0), "{policy}: {}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n"));
        assert!(!stderr(&output).contains("rrg"), "{policy}: {}", stderr(&output));
        let bodies = stub.bodies();
        assert_eq!(bodies.len(), 1, "{policy}");
        assert!(bodies[0].contains("View:"), "{policy}: {}", bodies[0]);
        assert!(bodies[0].contains("    1  fn alpha() {"), "{policy}: {}", bodies[0]);
        assert!(
            bodies[0].contains("    3      fn beta() {")
                && bodies[0].contains("beta_body_marker();"),
            "{policy}: the whole file rides in the numbered view: {}",
            bodies[0]
        );
        assert!(
            !bodies[0].contains("reference only"),
            "{policy}: no reference-only note: {}",
            bodies[0]
        );
        assert!(
            !bodies[0].contains("Outline:") && !bodies[0].contains("Target:"),
            "{policy}: no target/outline framing: {}",
            bodies[0]
        );
        assert!(!bodies[0].contains("```"), "{policy}: no extra source fence: {}", bodies[0]);
        assert_eq!(stub.dropped(), 0, "{policy}");
    }
}

#[test]
fn a_source_file_without_rrg_still_sends_the_plain_document() {
    // No companion anywhere: the ask answers with
    // the plain document and no structure note.
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("rrgabsent", &stub);
    let layout = Layout::new("rrgabsent");
    let doc = layout.root.join("doc.rs");
    std::fs::write(&doc, ALPHA_DOC).unwrap();
    let output = home.run_layout(
        &layout,
        &["--no-shell", "--no-log", "--file", doc.to_str().unwrap(), "what does alpha do"],
        &layout.empty_dir,
        &[],
        b"",
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"), "stdout is exactly the answer");
    assert!(!stderr(&output).contains("rrg"), "no structure note: {}", stderr(&output));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].contains("    1  fn alpha() {"),
        "the plain document rides as numbered lines: {}",
        bodies[0]
    );
    assert!(
        bodies[0].contains("    2      alpha_body_marker();"),
        "all source lines ride in the plain view: {}",
        bodies[0]
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a_non_source_file_sends_plain_text_without_rrg() {
    // A .txt document is plain from the start — the
    // planted companion is never invoked and no note
    // is printed.
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("txtdoc", &stub);
    let layout = Layout::new("txtdoc");
    layout.plant_rrg_sibling();
    let doc = layout.root.join("notes.txt");
    std::fs::write(&doc, "plain notes about kappa\n").unwrap();
    let record = layout.root.join("rrg-record.txt");
    let output = home.run_layout(
        &layout,
        &["--file", doc.to_str().unwrap(), "what is this about"],
        &layout.path_dir,
        &[("FAKE_RRG_RECORD", record.to_str().unwrap())],
        b"",
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert!(!record.exists(), "rrg was never invoked for a non-source file");
    assert!(!stderr(&output).contains("rrg"), "no rrg note for a plain document");
    let bodies = stub.bodies();
    assert!(bodies[0].contains("plain notes about kappa"));
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn file_and_piped_stdin_together_are_refused() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("bothrefuse", &stub);
    let doc = home.root.join("doc.rs");
    std::fs::write(&doc, ALPHA_DOC).unwrap();
    let doc = doc.to_str().unwrap();
    for args in [
        vec!["--file", doc, "what does alpha do"],
        vec!["--file", doc],
    ] {
        let output = home.run_stdin(&args, b"piped content here", &[]);
        assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
        assert!(
            stderr(&output).contains("--file"),
            "the refusal names the ambiguity: {}",
            stderr(&output)
        );
        assert_eq!(stdout(&output), "");
    }
    assert!(stub.heads().is_empty(), "no request was made for either shape");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a_missing_file_is_a_named_failure() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("nofile", &stub);
    let missing = home.root.join("nope.rs");
    let output = home.run_stdin(
        &["--file", missing.to_str().unwrap(), "what does it do"],
        b"",
        &[],
    );
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("could not be read"),
        "the failure is named: {}",
        stderr(&output)
    );
    assert_eq!(stdout(&output), "");
    assert!(stub.heads().is_empty(), "nothing was sent");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a_binary_file_is_a_named_failure() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("binaryfile", &stub);
    let doc = home.root.join("blob.rs");
    std::fs::write(&doc, b"fn main() {\0}\n").unwrap();
    let output = home.run_stdin(
        &["--file", doc.to_str().unwrap(), "what does it do"],
        b"",
        &[],
    );
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("looks like a binary file"), "the failure is named: {err}");
    assert!(err.contains("NUL bytes"), "the binary class is named: {err}");
    assert!(err.contains("nothing was sent"), "{err}");
    assert_eq!(stdout(&output), "");
    assert!(stub.heads().is_empty(), "nothing was sent");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn an_invalid_utf8_file_is_a_named_failure() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("badutf8", &stub);
    let doc = home.root.join("bad.rs");
    std::fs::write(&doc, b"fn main() {\n    \xff\n}\n").unwrap();
    let output = home.run_stdin(
        &["--file", doc.to_str().unwrap(), "what does it do"],
        b"",
        &[],
    );
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("is not a text file"), "the failure is named: {err}");
    assert!(err.contains("not valid UTF-8"), "the UTF-8 class is named: {err}");
    assert!(err.contains("nothing was sent"), "{err}");
    assert_eq!(stdout(&output), "");
    assert!(stub.heads().is_empty(), "nothing was sent");
    assert_eq!(stub.dropped(), 0);
}

// ---- Invocation-local overrides ------------------

fn two_provider_home(tag: &str, stub: &Stub) -> TempHome {
    let home = TempHome::new(tag);
    home.write_file_policy();
    let (ai, state) = (home.ai(), home.state());
    for (name, model) in [("Alpha", "stub/alpha-1"), ("Beta", "stub/beta-1")] {
        let p = Provider {
            name: name.to_string(),
            base_url: stub.base_url.clone(),
            model: model.to_string(),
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
    let outcome = gev_ai::manage::select_provider(&ai, &state, "Alpha");
    assert!(matches!(outcome, gev_ai::manage::SelectOutcome::Landed { .. }));
    home
}

fn daemon_fixture(tag: &str, stub: &Stub, auth: &str) -> TempHome {
    let home = TempHome::new_without_credentials(tag);
    std::fs::write(home.ai(), format!(
        "[[providers]]\nname = \"Fixture\"\nbase_url = \"{}\"\nmodel = \"fixture\"\n{auth}\n",
        stub.base_url,
    )).unwrap();
    home
}

struct DaemonChild(Child);

impl DaemonChild {
    fn start(home: &TempHome, exe: &Path) -> Self {
        Self::start_with_env(home, exe, &[])
    }

    fn start_with_env(home: &TempHome, exe: &Path, vars: &[(&str, &str)]) -> Self {
        let mut cmd = home.base_command(exe);
        for (name, value) in vars {
            cmd.env(name, value);
        }
        Self::spawn(cmd)
    }

    fn start_without_env(home: &TempHome, exe: &Path, removed: &[&str]) -> Self {
        let mut cmd = home.base_command(exe);
        for name in removed {
            cmd.env_remove(name);
        }
        Self::spawn(cmd)
    }

    fn spawn(mut cmd: Command) -> Self {
        let mut child = Self(cmd.arg("--serve-ai").stdin(Stdio::null())
            .stdout(Stdio::piped()).spawn_gated().unwrap());
        let mut line = String::new();
        BufReader::new(child.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), "gev: AI daemon ready");
        child
    }
}

impl Drop for DaemonChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn logged_events(root: &Path) -> Vec<Vec<serde_json::Value>> {
    std::fs::read_dir(root).unwrap().map(|dir| {
        let path = dir.unwrap().path().join("events.jsonl");
        std::fs::read_to_string(path).unwrap().lines()
            .map(|line| serde_json::from_str(line).unwrap()).collect()
    }).collect()
}

/// Compare the shared ask behavior across runtimes. The embedded host owns
/// editing and schedule submission, and each runtime pins its own shell cwd.
fn normalize_shared_request(body: &str) -> String {
    let mut request: serde_json::Value = serde_json::from_str(body).unwrap();
    if let Some(tools) = request
        .get_mut("tools")
        .and_then(|tools| tools.as_array_mut())
    {
        tools
            .retain(|tool| !matches!(tool["function"]["name"].as_str(), Some("schedule" | "edit")));
        if tools.is_empty() {
            request.as_object_mut().unwrap().remove("tools");
        }
    }
    let body = request.to_string();
    let marker = "cwd defaults to the pinned invocation directory: ";
    let Some(start) = body.find(marker) else {
        return body;
    };
    let rest = &body[start + marker.len()..];
    let Some(end) = rest.find(". Each command") else {
        return body;
    };
    format!("{}<cwd>{}", &body[..start + marker.len()], &rest[end..])
}

/// The shell search environment used on all three platform resolvers:
/// removing these leaves automatic resolution with nothing to find.
const SHELL_DISCOVERY_VARS: &[&str] = &[
    "PATH",
    "Path",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "LOCALAPPDATA",
];

fn run_without_shell_discovery(home: &TempHome, args: &[&str]) -> Output {
    let workdir = home.root.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let mut cmd = home.base_command(Path::new(env!("CARGO_BIN_EXE_gev")));
    cmd.args(args).current_dir(&workdir);
    for name in SHELL_DISCOVERY_VARS {
        cmd.env_remove(name);
    }
    spawn_with_stdin(&mut cmd, b"")
}

#[test]
fn daemon_shell_resolution_failure_matches_embedded_without_a_guessed_dialect() {
    let stub = start_scripted_stub(&[REPLY, REPLY]);
    let home = daemon_fixture("daemon-unresolved-shell", &stub, "auth = \"none\"");
    // The daemon process keeps a resolvable shell; the client's forwarded
    // environment does not. The daemon must resolve from the forwarded
    // environment and, on failure, neither guess a dialect nor diverge from
    // embedded's tool-error path.
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let embedded = run_without_shell_discovery(&home, &["explain alpha"]);
    assert_eq!(embedded.status.code(), Some(0), "{}", stderr(&embedded));
    let remote = run_without_shell_discovery(&home, &["--backend", "daemon", "explain alpha"]);
    assert_eq!(remote.status.code(), Some(0), "{}", stderr(&remote));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    assert_eq!(normalize_shared_request(&bodies[0]), normalize_shared_request(&bodies[1]));
    let body: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    let daemon_body: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert!(daemon_body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| tool["function"]["name"] != "edit"));
    assert_eq!(body["tools"][0]["function"]["name"], "shell");
    let description = body["tools"][0]["function"]["description"].as_str().unwrap();
    assert!(
        description.contains("Resolved shell: unavailable"),
        "unresolved shell must not claim a dialect: {description}"
    );
    for guessed in ["bash", "powershell7"] {
        assert!(!description.contains(guessed), "guessed {guessed}: {description}");
    }
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn daemon_retained_session_keeps_its_resolved_shell_scope() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-retained-scope", &stub, "auth = \"none\"");
    // Give the daemon itself no shell to resolve so creation must use the
    // forwarded environment, then resume with a stripped client environment;
    // the retained session must still advertise the originally attached scope.
    let _daemon = DaemonChild::start_without_env(
        &home,
        Path::new(env!("CARGO_BIN_EXE_gev")),
        SHELL_DISCOVERY_VARS,
    );
    let created = home.run_stdin(
        &["--backend", "daemon", "--session", "new", "first question"],
        b"",
        &[],
    );
    assert_eq!(created.status.code(), Some(0), "{}", stderr(&created));
    assert_eq!(stdout(&created), format!("{REPLY}\n"));
    let id = stderr(&created)
        .lines()
        .find_map(|line| line.strip_prefix("gev: session "))
        .expect("the daemon-issued session id is printed to stderr")
        .trim()
        .to_string();
    let resumed = run_without_shell_discovery(
        &home,
        &["--backend", "daemon", "--session", &id, "second question"],
    );
    assert_eq!(resumed.status.code(), Some(0), "{}", stderr(&resumed));
    assert_eq!(stdout(&resumed), format!("{REPLY}\n"));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    let created_body: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    let resumed_body: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    let created_description = created_body["tools"][0]["function"]["description"].as_str().unwrap();
    let resumed_description = resumed_body["tools"][0]["function"]["description"].as_str().unwrap();
    assert!(
        !created_description.contains("Resolved shell: unavailable"),
        "creation resolved the forwarded environment's shell: {created_description}"
    );
    assert_eq!(created_description, resumed_description);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn daemon_reuses_gev_with_identical_snapshot_requests_and_logs() {
    let stub = start_scripted_stub(&[REPLY, REPLY, REPLY]);
    let home = daemon_fixture("daemon-equivalence", &stub, "auth = \"none\"");
    let layout = Layout::new("daemon-equivalence");
    let doc = layout.root.join("doc.rs");
    std::fs::write(&doc, ALPHA_DOC).unwrap();
    let embedded = ["--log", "--file", doc.to_str().unwrap(), "explain alpha"];
    let remote = ["--backend", "daemon"].into_iter().chain(embedded).collect::<Vec<_>>();
    let logs = home.root.join("work").join("relative-logs");
    let vars = [("GEV_AI_LOG_DIR", "relative-logs")];
    let before = home.config_bytes();
    let mut daemon = DaemonChild::start(&home, &layout.gev());
    for args in [embedded.as_slice(), remote.as_slice()] {
        let output = home.run_layout(&layout, args, &layout.path_dir, &vars, b"");
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n"));
        assert_eq!(std::fs::read_to_string(&doc).unwrap(), ALPHA_DOC);
    }
    let bare = home.run(&["--backend", "daemon", "ordinary question"]);
    assert_eq!(bare.status.code(), Some(0), "{}", stderr(&bare));
    assert!(daemon.0.try_wait().unwrap().is_none());
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 3);
    // The shell tool declaration names the pinned cwd, which is the
    // client's workdir embedded and the daemon's own cwd remotely;
    // everything else must be byte-identical.
    assert_eq!(normalize_shared_request(&bodies[0]), normalize_shared_request(&bodies[1]));
    assert!(bodies[0].contains("    1  fn alpha() {"));
    assert!(bodies[0].contains("    2      alpha_body_marker();"));
    assert!(!bodies[0].contains("1-6  fn alpha() {"));
    assert!(!bodies[2].contains("alpha_body_marker") && !bodies[2].contains("explain alpha"));
    assert_eq!(stub.dropped(), 0);
    assert_eq!(home.config_bytes(), before);

    let mut logs = logged_events(&logs);
    assert_eq!(logs.len(), 2, "the unlogged ask creates no session log");
    assert_ne!(logs[0][0]["session_id"], logs[1][0]["session_id"]);
    for events in &mut logs {
        assert_eq!(events.last().unwrap()["kind"], "session_end");
        for event in events {
            // record_seq is embedded-recorder only; bytes/sha256
            // cover the request payload, whose tool declaration
            // names the differing pinned cwd (see normalize_shared_request).
            for key in [
                "session_id",
                "ts",
                "duration_ms",
                "time_to_first_token_ms",
                "record_seq",
                "bytes",
                "sha256",
            ] {
                event.as_object_mut().unwrap().remove(key);
            }
        }
    }
    assert_eq!(logs[0], logs[1]);
}

#[test]
fn embedded_and_daemon_logging_default_to_the_persistent_session_root() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-default-root", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));

    let embedded = home.run(&["--log", "embedded question"]);
    assert_eq!(embedded.status.code(), Some(0), "{}", stderr(&embedded));
    assert_eq!(stdout(&embedded), format!("{REPLY}\n"));

    let remote = home.run(&["--backend", "daemon", "--log", "daemon question"]);
    assert_eq!(remote.status.code(), Some(0), "{}", stderr(&remote));
    assert_eq!(stdout(&remote), format!("{REPLY}\n"));

    let root = home.home.join(".gev").join("sessions");
    let sessions = logged_events(&root);
    assert_eq!(sessions.len(), 2, "one isolated session per host: {sessions:?}");
    let ids: Vec<&str> = sessions
        .iter()
        .map(|events| events[0]["session_id"].as_str().unwrap())
        .collect();
    assert_ne!(ids[0], ids[1], "embedded and daemon sessions have distinct identities");
    for events in &sessions {
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds.first(), Some(&"session_start"));
        assert_eq!(kinds.last(), Some(&"session_end"));
        let id = events[0]["session_id"].as_str().unwrap();
        assert!(events.iter().all(|event| event["session_id"] == id));
    }
    // The default root is created only under the fixture home.
    assert!(!home.root.join("logs").exists());
    assert_eq!(stub.bodies().len(), 2);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn daemon_rejects_authentication_before_any_provider_request() {
    let stub = start_scripted_stub(&[REPLY]);
    for auth in ["auth = \"stored\"\ncredential = \"fixture\"", "auth = \"env\"\napi_key_env = \"GEV_FIXTURE_KEY\""] {
        let home = daemon_fixture("daemon-auth", &stub, auth);
        // The refusal is the daemon's own (PG2: it is the sole
        // configuration authority), so a daemon must be running.
        let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
        let output = home.run(&["--backend", "daemon", "--provider", "Fixture", "question"]);
        assert_eq!(output.status.code(), Some(1));
        assert!(stderr(&output).contains("supports only providers with auth"), "{}", stderr(&output));
    }
    assert!(stub.bodies().is_empty());
}

#[test]
fn daemon_assembles_each_context_policy_like_embedded() {
    // PG2: the daemon assembles the first message under its own
    // resolved context policy; the provider request bytes must match
    // embedded execution's for every policy.
    for policy in ["view", "folded", "full"] {
        let stub = start_scripted_stub(&[REPLY]);
        let home = daemon_fixture("daemon-policy", &stub, "auth = \"none\"");
        home.set_top_level(&format!("context_policy = \"{policy}\""));
        let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
        let doc = b"fn alpha() {\n    alpha_body_marker\n}\n";
        let embedded = home.run_stdin(&["explain alpha"], doc, &[]);
        assert_eq!(embedded.status.code(), Some(0), "{policy}: {}", stderr(&embedded));
        let remote = home.run_stdin(&["--backend", "daemon", "explain alpha"], doc, &[]);
        assert_eq!(remote.status.code(), Some(0), "{policy}: {}", stderr(&remote));
        assert_eq!(stdout(&remote), format!("{REPLY}\n"));
        let bodies = stub.bodies();
        assert_eq!(bodies.len(), 2, "{policy}: one request per mode");
        assert_eq!(
            normalize_shared_request(&bodies[0]),
            normalize_shared_request(&bodies[1]),
            "{policy}: daemon assembly == embedded"
        );
        assert_eq!(stub.dropped(), 0);
    }
}

/// A one-shot HTTP proxy fixture (blocking discipline).
/// The G7 reqwest transport forwards plain-http targets
/// through a proxy in absolute form (the recorded delta
/// from ureq, which CONNECT-tunneled even http://
/// targets; https targets CONNECT in both). The fixture
/// records the request head, rewrites an absolute-form
/// request line to origin form for the real stub, and
/// relays the response; a CONNECT head is answered 200
/// and relayed raw, as before.
struct StubProxy {
    url: String,
    heads: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn start_stub_proxy(target: std::net::SocketAddr) -> StubProxy {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let seen = heads.clone();
    let stop_flag = stop.clone();
    let handle = std::thread::spawn(move || {
        while !stop_flag.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(_) => break,
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            // Read the request head.
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut head_end = None;
            while head_end.is_none() {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = find(&buf, b"\r\n\r\n") {
                            head_end = Some(pos + 4);
                        }
                    }
                    Err(_) => break,
                }
            }
            let Some(head_end) = head_end else { continue };
            let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
            lock_unpoisoned(&seen).push(head.clone());
            let Ok(mut upstream) = std::net::TcpStream::connect(target) else {
                continue;
            };
            upstream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            if head.starts_with("CONNECT ") {
                if stream
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .is_err()
                {
                    continue;
                }
                // Any bytes already read past the head belong to the
                // tunnel; forward them, then relay both ways.
                if buf.len() > head_end {
                    let _ = upstream.write_all(&buf[head_end..]);
                }
            } else {
                // Absolute form: rewrite the request line
                // to origin form, forward head + body
                // (reading any body bytes not yet read),
                // then relay the response below.
                let mut lines = head.lines();
                let request_line = lines.next().unwrap_or_default();
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap_or("GET");
                let uri = parts.next().unwrap_or("/");
                let path = uri
                    .strip_prefix("http://")
                    .and_then(|rest| rest.find('/').map(|i| &rest[i..]))
                    .unwrap_or(uri);
                let mut forwarded = format!("{method} {path} HTTP/1.1\r\n");
                for line in lines {
                    if line.to_ascii_lowercase().starts_with("proxy-") {
                        continue;
                    }
                    forwarded.push_str(line);
                    forwarded.push_str("\r\n");
                }
                forwarded.push_str("\r\n");
                let content_length: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0);
                let mut body = buf[head_end..].to_vec();
                while body.len() < content_length {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => body.extend_from_slice(&chunk[..n]),
                    }
                }
                if upstream.write_all(forwarded.as_bytes()).is_err()
                    || upstream.write_all(&body).is_err()
                {
                    continue;
                }
            }
            let Ok(mut client_read) = stream.try_clone() else {
                continue;
            };
            let Ok(mut upstream_read) = upstream.try_clone() else {
                continue;
            };
            let pump = std::thread::spawn(move || {
                let mut byte = [0u8; 8192];
                loop {
                    match client_read.read(&mut byte) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if upstream.write_all(&byte[..n]).is_err() {
                                break;
                            }
                        }
                    }
                }
                let _ = upstream.shutdown(std::net::Shutdown::Write);
            });
            let mut byte = [0u8; 8192];
            loop {
                match upstream_read.read(&mut byte) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if stream.write_all(&byte[..n]).is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = stream.shutdown(std::net::Shutdown::Write);
            let _ = pump.join();
        }
    });
    StubProxy {
        url: format!("http://{addr}"),
        heads,
        stop,
        handle: Some(handle),
    }
}

impl Drop for StubProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.url.trim_start_matches("http://"));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn daemon_executes_through_its_own_proxy_environment() {
    // PG2 contract: network configuration belongs to the executing
    // runtime. The client process has no proxy variables at all (the
    // harness strips them); the daemon has HTTP_PROXY pointing at the
    // fixture proxy and a provider on a non-local host. Before PG2
    // this exact setup was refused as a proxy mismatch; now the
    // daemon's environment governs and the request traverses it.
    let stub = start_scripted_stub(&[REPLY]);
    let proxy = start_stub_proxy(stub.addr);
    let home = TempHome::new_without_credentials("daemon-proxy");
    std::fs::write(
        home.ai(),
        format!(
            "[[providers]]\nname = \"Fixture\"\nbase_url = \"http://provider.test:{}/v1\"\nmodel = \"fixture\"\nauth = \"none\"\n",
            stub.addr.port(),
        ),
    )
    .unwrap();
    let _daemon = DaemonChild::start_with_env(
        &home,
        Path::new(env!("CARGO_BIN_EXE_gev")),
        &[
            ("HTTP_PROXY", proxy.url.as_str()),
            ("http_proxy", proxy.url.as_str()),
            ("NO_PROXY", "127.0.0.1"),
            ("no_proxy", "127.0.0.1"),
        ],
    );
    let output = home.run(&["--backend", "daemon", "ordinary question"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let heads = lock_unpoisoned(&proxy.heads).clone();
    let chat: Vec<&String> = heads
        .iter()
        .filter(|head| head.starts_with("POST http://provider.test:"))
        .collect();
    assert_eq!(chat.len(), 1, "exactly one chat request traversed the proxy");
    assert!(
        chat[0].starts_with("POST http://provider.test:"),
        "plain-http through a proxy is absolute-form under reqwest \
         (the recorded G7 delta from ureq's CONNECT): {}",
        chat[0]
    );
    assert_eq!(stub.bodies().len(), 1, "the proxy forwarded to the stub");
    assert_eq!(stub.dropped(), 0);
}

/// PG3 identity unification, end to end over the raw
/// protocol: every event frame of a daemon ask carries
/// one session identity and the turn identity
/// `<session>/1`, and the session log the daemon wrote
/// for the same ask carries the same session identity —
/// its directory is named with it, every record is
/// stamped with it, its turn record numbers the same
/// turn — and ends with session_end, last and exactly
/// once.
#[cfg(unix)]
#[test]
fn daemon_events_and_log_share_one_session_identity() {
    use std::io::Read as _;
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-identity", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let log_dir = home.root.join("identity-logs");
    let mut stream = std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .unwrap();
    let read_value = |stream: &mut std::os::unix::net::UnixStream| -> serde_json::Value {
        let mut header = [0u8; 4];
        stream.read_exact(&mut header).unwrap();
        let len = u32::from_be_bytes(header) as usize;
        let mut bytes = vec![0u8; len];
        stream.read_exact(&mut bytes).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    };
    let admission = read_value(&mut stream);
    assert_eq!(admission["Ready"]["version"], PROTOCOL_VERSION, "admission: {admission}");
    let request = serde_json::json!({
        "version": PROTOCOL_VERSION,
        "selection": {"provider": null, "model": null},
        "system_prompt": "",
        "question": "what does this do?",
        "ranges": [],
        "breadcrumb": "",
        "document": {"lines": ["fn alpha() {", "}"]},
        "assembly": null,
        "logging": {"Directory": {"path": log_dir, "label": "identity-logs"}},
        "session": null,
        "detach": false,
    });
    let bytes = serde_json::to_vec(&request).unwrap();
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&bytes).unwrap();
    let mut frames = Vec::new();
    loop {
        let frame = read_value(&mut stream);
        let done = frame["event"] == "Released";
        frames.push(frame);
        if done {
            break;
        }
    }
    // Lifecycle order (protocol v5): consumer
    // completion (Finished), then execution release
    // (Released), then session closure (EOF) — three
    // distinct observable points.
    let kinds: Vec<&str> = frames
        .iter()
        .map(|f| f["event"].as_str().unwrap_or("object"))
        .collect();
    let finished_at = kinds.iter().position(|k| *k == "Finished").unwrap();
    assert_eq!(
        kinds.last(),
        Some(&"Released"),
        "Released is the last frame: {kinds:?}"
    );
    assert!(finished_at < kinds.len() - 1, "Finished precedes Released");
    // The session log is already finalized when
    // Released is observed (release precondition).
    let mut byte = [0u8; 1];
    assert_eq!(
        stream.read(&mut byte).unwrap(),
        0,
        "the connection closes after Released"
    );
    let session_id = frames[0]["session_id"].as_str().unwrap().to_string();
    assert!(!session_id.is_empty());
    for frame in &frames {
        assert_eq!(frame["session_id"], session_id, "one session identity: {frame}");
        assert_eq!(
            frame["turn_id"],
            format!("{session_id}/1"),
            "one turn identity, distinct from the session identity: {frame}"
        );
    }
    // The daemon's session log for this ask: one session
    // directory, named with the same identity.
    let sessions: Vec<_> = std::fs::read_dir(&log_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(sessions.len(), 1, "one logged session: {sessions:?}");
    assert!(
        sessions[0].to_string_lossy().ends_with(&session_id),
        "log directory named with the session identity: {:?}",
        sessions[0]
    );
    let events = std::fs::read_to_string(sessions[0].join("events.jsonl")).unwrap();
    let records: Vec<serde_json::Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for record in &records {
        assert_eq!(record["session_id"], session_id, "log record identity: {record}");
    }
    let turn_start = records
        .iter()
        .find(|r| r["kind"] == "turn_start")
        .expect("the turn is logged");
    assert_eq!(turn_start["turn_id"], 1, "the log numbers the same turn");
    let kinds: Vec<&str> = records.iter().map(|r| r["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds.first(), Some(&"session_start"));
    assert_eq!(kinds.last(), Some(&"session_end"), "session_end is last: {kinds:?}");
    assert_eq!(
        kinds.iter().filter(|k| **k == "session_end").count(),
        1,
        "session_end exactly once: {kinds:?}"
    );
}

#[test]
fn daemon_current_config_change_and_provider_switch_warn_once() {
    let alpha = start_scripted_stub(&[REPLY]);
    let beta = start_scripted_stub(&[REPLY, REPLY]);
    let home = TempHome::new_without_credentials("daemon-config-change");
    std::fs::write(
        home.ai(),
        format!(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"{}\"\nmodel = \"fixture-alpha\"\nauth = \"none\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"{}\"\nmodel = \"fixture-beta\"\nauth = \"none\"\n",
            alpha.base_url, beta.base_url
        ),
    )
    .unwrap();
    std::fs::write(home.state(), "ai_provider = \"Alpha\"\n").unwrap();
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let created = home.run(&["--session", "new", "first question"]);
    assert_eq!(created.status.code(), Some(0), "{}", stderr(&created));
    assert_eq!(stdout(&created), format!("{REPLY}\n"));
    let id = stderr(&created)
        .lines()
        .find_map(|line| line.strip_prefix("gev: session "))
        .expect("session id")
        .trim()
        .to_string();
    assert_eq!(alpha.bodies().len(), 1);
    assert_eq!(beta.bodies().len(), 0);

    // Another process changes the current profile configuration between
    // operations (the profile file is the runtime source of truth).
    let profiles = home.home.join(".config").join("gev").join("profiles");
    std::fs::write(
        profiles.join("default.toml"),
        "provider = \"Beta\"\n",
    )
    .unwrap();
    let switched = home.run(&["--session", &id, "second question"]);
    assert_eq!(switched.status.code(), Some(0), "{}", stderr(&switched));
    assert_eq!(stdout(&switched), format!("{REPLY}\n"));
    assert_eq!(alpha.bodies().len(), 1, "the old provider is not reused");
    assert_eq!(beta.bodies().len(), 1, "the current config resolves the next turn");
    assert!(
        beta.bodies()[0].contains("fixture-beta"),
        "the switched provider's model is current: {}",
        beta.bodies()[0]
    );
    let warnings = stderr(&switched)
        .matches("the session history was built under a different provider")
        .count();
    assert_eq!(warnings, 1, "the switch warns once: {}", stderr(&switched));

    let continued = home.run(&["--session", &id, "third question"]);
    assert_eq!(continued.status.code(), Some(0), "{}", stderr(&continued));
    assert_eq!(beta.bodies().len(), 2);
    assert!(
        !stderr(&continued).contains("was built under a different provider"),
        "the warning is not repeated: {}",
        stderr(&continued)
    );
    assert_eq!(alpha.dropped(), 0);
    assert_eq!(beta.dropped(), 0);
}

/// PG4: a session created with `--session new` is
/// retained by the daemon across invocations — the
/// daemon-issued id is printed to stderr only, a resume
/// continues the same conversation (the provider sees
/// the retained history), one log spans both turns and
/// stays open while the session is retained, and
/// `--close-session` ends it (`session_end` last,
/// exactly once), after which a resume refuses with no
/// provider request.
#[test]
fn daemon_persistent_session_resumes_with_history_and_closes() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-persistent", &stub, "auth = \"none\"");
    let logs = home.root.join("persistent-logs");
    home.set_top_level(&format!("log_dir = '{}'", logs.display()));
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let created = home.run(&["--session", "new", "--log", "first question"]);
    assert_eq!(created.status.code(), Some(0), "{}", stderr(&created));
    assert_eq!(stdout(&created), format!("{REPLY}\n"));
    let id = stderr(&created)
        .lines()
        .find_map(|line| line.strip_prefix("gev: session "))
        .expect("the daemon-issued session id is printed to stderr")
        .trim()
        .to_string();
    assert!(
        id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit()),
        "daemon-issued id: {id}"
    );
    let resumed = home.run(&["--session", &id, "--log", "second question"]);
    assert_eq!(resumed.status.code(), Some(0), "{}", stderr(&resumed));
    assert_eq!(stdout(&resumed), format!("{REPLY}\n"));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[0].contains("first question") && !bodies[0].contains("second question"),
        "the first turn starts empty: {}", bodies[0]
    );
    assert!(
        bodies[1].contains("first question")
            && bodies[1].contains(REPLY)
            && bodies[1].contains("second question"),
        "the resumed turn carries the retained history: {}",
        bodies[1]
    );
    let sessions = logged_events(&logs);
    assert_eq!(sessions.len(), 1, "one logged session: {sessions:?}");
    let events = &sessions[0];
    assert!(
        events.iter().all(|e| e["session_id"] == id),
        "every record carries the retained identity"
    );
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds.iter().filter(|k| **k == "session_start").count(), 1);
    assert_eq!(kinds.iter().filter(|k| **k == "turn_start").count(), 2);
    assert!(
        !kinds.contains(&"session_end"),
        "no session_end while the session is retained: {kinds:?}"
    );
    let closed = home.run(&["--close-session", &id]);
    assert_eq!(closed.status.code(), Some(0), "{}", stderr(&closed));
    assert!(stderr(&closed).contains("closed"), "{}", stderr(&closed));
    let sessions = logged_events(&logs);
    let kinds: Vec<&str> = sessions[0]
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds.last(), Some(&"session_end"), "closure ends the log: {kinds:?}");
    assert_eq!(kinds.iter().filter(|k| **k == "session_end").count(), 1);
    let gone = home.run(&["--session", &id, "third question"]);
    assert_eq!(gone.status.code(), Some(1), "{}", stderr(&gone));
    assert!(
        stderr(&gone).contains("no retained session"),
        "{}",
        stderr(&gone)
    );
    assert_eq!(stub.bodies().len(), 2, "no provider request after close");
    assert_eq!(stub.dropped(), 0);
}

/// C1 (D5/C1.5): a retained session binds the profile
/// it was created under. Changing the frontend's
/// assignment afterwards neither switches nor refuses
/// the session — the resumed turn still resolves under
/// the bound profile (its prompt layer is on the
/// wire) — while an explicit conflicting --profile on
/// the resume refuses, naming both, with no provider
/// request.
#[test]
fn c1_daemon_session_binds_its_profile() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("c1-daemon-binding", &stub, "auth = \"none\"");
    let profiles = home.home.join(".config").join("gev").join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Fixture\"\nsystem_prompt_extra = \"research layer\"\n",
    )
    .unwrap();
    std::fs::write(
        profiles.join("other.toml"),
        "provider = \"Fixture\"\nsystem_prompt_extra = \"other layer\"\n",
    )
    .unwrap();
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let created = home.run(&["--session", "new", "--profile", "research", "first question"]);
    assert_eq!(created.status.code(), Some(0), "{}", stderr(&created));
    let id = stderr(&created)
        .lines()
        .find_map(|line| line.strip_prefix("gev: session "))
        .expect("the daemon-issued session id is printed to stderr")
        .trim()
        .to_string();
    let bodies = stub.bodies();
    assert!(
        bodies[0].contains("research layer"),
        "the creating turn ran under the profile: {}",
        bodies[0]
    );
    // The frontend's assignment changes after creation.
    std::fs::write(home.state(), "profile_cli = \"other\"\n").unwrap();
    let resumed = home.run(&["--session", &id, "second question"]);
    assert_eq!(resumed.status.code(), Some(0), "{}", stderr(&resumed));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[1].contains("research layer") && !bodies[1].contains("other layer"),
        "the resumed turn stayed bound to its creation profile: {}",
        bodies[1]
    );
    // An explicit conflicting selection refuses.
    let conflict = home.run(&["--session", &id, "--profile", "other", "third question"]);
    assert_eq!(conflict.status.code(), Some(1), "{}", stderr(&conflict));
    let err = stderr(&conflict);
    assert!(
        err.contains("bound to profile 'research'") && err.contains("'other'"),
        "the refusal names both profiles: {err}"
    );
    assert_eq!(stub.bodies().len(), 2, "no provider request for the refused resume");
    assert_eq!(stub.dropped(), 0);
}

/// Retired need profile-key handling and malformed capability refusal
/// are the same in embedded CLI, daemon CLI and a daemon-retained
/// session. A legacy `need = false` key loads and is ignored, so the
/// NEED-shaped reply is the final answer verbatim with exactly one
/// provider request in every mode; a malformed capability refuses
/// before any dispatch; and editing the retired key between turns
/// changes nothing for a retained session.
#[test]
fn retired_need_profile_key_is_ignored_across_embedded_daemon_and_retained_session() {
    let need = "NEED: lines 1-2";
    let stub = start_scripted_stub(&[need, need, need, need]);
    let home = daemon_fixture("retired-need-profile", &stub, "auth = \"none\"");
    write_profile(
        &home,
        "quiet",
        "provider = \"Fixture\"\n\n[capabilities]\nneed = false\n",
    );
    write_profile(
        &home,
        "badcap",
        "provider = \"Fixture\"\n\n[capabilities]\nbogus = true\n",
    );

    // Embedded: the retired key is ignored and the reply is the answer.
    let embedded = home.run(&["--profile", "quiet", "a question"]);
    assert_eq!(embedded.status.code(), Some(0), "{}", stderr(&embedded));
    assert_eq!(stdout(&embedded), format!("{need}\n"));
    assert_eq!(stub.bodies().len(), 1, "embedded: exactly one request");

    // Malformed capability: refusal before dispatch.
    let refused = home.run(&["--profile", "badcap", "a question"]);
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("unknown capability 'bogus'"),
        "{}",
        stderr(&refused)
    );
    assert_eq!(stub.bodies().len(), 1, "the malformed profile dispatched nothing");

    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));

    // Daemon: the same contract under the daemon's
    // own resolution authority.
    let remote = home.run(&["--backend", "daemon", "--profile", "quiet", "a question"]);
    assert_eq!(remote.status.code(), Some(0), "{}", stderr(&remote));
    assert_eq!(stdout(&remote), format!("{need}\n"));
    assert_eq!(stub.bodies().len(), 2, "daemon: exactly one request");

    // Retained session created under the legacy profile.
    let created = home.run(&["--session", "new", "--profile", "quiet", "first question"]);
    assert_eq!(created.status.code(), Some(0), "{}", stderr(&created));
    assert_eq!(stdout(&created), format!("{need}\n"));
    let id = stderr(&created)
        .lines()
        .find_map(|line| line.strip_prefix("gev: session "))
        .expect("the daemon-issued session id is printed to stderr")
        .trim()
        .to_string();
    assert_eq!(stub.bodies().len(), 3);

    // Editing the retired key between turns changes nothing: no
    // freshness refusal and no redispatch.
    write_profile(&home, "quiet", "provider = \"Fixture\"\n\n[capabilities]\nneed = true\n");
    let resumed = home.run(&["--session", &id, "second question"]);
    assert_eq!(resumed.status.code(), Some(0), "{}", stderr(&resumed));
    assert_eq!(stdout(&resumed), format!("{need}\n"));
    assert_eq!(stub.bodies().len(), 4, "one request per turn, no redispatch");
    assert_eq!(stub.dropped(), 0);
}

/// A DETACHED turn (the PG5 detached path, not a retained session):
/// the turn is dispatched detached, its client is killed mid-turn, and
/// the provider's NEED-shaped reply becomes the turn's final answer: a
/// later attach collects it verbatim, and the provider saw exactly one
/// request (no fetch redispatch).
#[cfg(unix)]
#[test]
fn detached_turn_collects_the_need_shaped_final_answer() {
    let need = "NEED: lines 1-2";
    let release = Arc::new(AtomicBool::new(false));
    let stall = release.clone();
    let stub = start_scripted_stub_with(&[need], move |served, stream, response| {
        if served > 0 {
            return stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok();
        }
        let stalled = std::time::Instant::now();
        while !stall.load(Ordering::SeqCst) && stalled.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    });
    let home = daemon_fixture("detached-need-final", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let mut client = home
        .base_command(Path::new(env!("CARGO_BIN_EXE_gev")))
        .args(["--detach", "detached question"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_gated()
        .unwrap();
    // The turn id is reported on stderr at dispatch.
    let mut turn_id = String::new();
    {
        use std::io::Read as _;
        let mut buf = [0u8; 512];
        let mut text = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while turn_id.is_empty() {
            assert!(std::time::Instant::now() < deadline, "the turn id is reported");
            match client.stderr.as_mut().unwrap().read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    text.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(line) = text.lines().find(|l| l.starts_with("gev: turn ")) {
                        turn_id = line.trim_start_matches("gev: turn ").trim().to_string();
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_millis(25)),
            }
        }
    }
    assert!(!turn_id.is_empty(), "the dispatch reported a turn id");
    // Kill the client mid-turn: the detached
    // execution keeps running without it.
    client.kill().unwrap();
    let _ = client.wait();
    // The provider answers; the turn completes with
    // no consumer attached, and the slot frees.
    release.store(true, Ordering::SeqCst);
    let socket = daemon_socket_path(&home);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let mut probe = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        probe
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let admission = read_json_frame(&mut probe);
        if admission.get("Ready").is_some() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the slot frees at completion");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Attach collects the final answer verbatim.
    let attached = home.run(&["--attach", &turn_id]);
    assert_eq!(attached.status.code(), Some(0), "{}", stderr(&attached));
    assert_eq!(stdout(&attached), format!("{need}\n"));
    assert_eq!(
        stub.bodies().len(),
        1,
        "exactly one provider request: no fetch redispatch"
    );
    assert_eq!(stub.dropped(), 0);
}

/// Write a named profile file into a fixture home.
fn write_profile(home: &TempHome, name: &str, contents: &str) {
    let profiles = home.home.join(".config").join("gev").join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(profiles.join(format!("{name}.toml")), contents).unwrap();
}

/// E1 ruling: an empty or whitespace-padded explicit
/// profile name REFUSES — it is never normalized into
/// a different selection (the assignment, or a trimmed
/// name). The exact name refuses with no provider
/// request; the exact valid name is the control.
#[test]
fn e1_explicit_profile_names_are_never_normalized() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("e1-explicit-names", &stub, "auth = \"none\"");
    write_profile(&home, "research", "provider = \"Fixture\"\n");
    for bad in ["", " research ", "research "] {
        let out = home.run(&["--profile", bad, "a question"]);
        assert_eq!(out.status.code(), Some(1), "--profile {bad:?}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("invalid profile name"),
            "--profile {bad:?}: {}",
            stderr(&out)
        );
    }
    assert_eq!(stub.bodies().len(), 0, "no refused name reached the provider");
    let ok = home.run(&["--profile", "research", "a question"]);
    assert_eq!(ok.status.code(), Some(0), "{}", stderr(&ok));
    assert_eq!(stub.bodies().len(), 1, "the exact name sends");
    assert_eq!(stub.dropped(), 0);
}

/// E1 ruling: a profile naming an UNDEFINED provider
/// is a resolution error even when an invocation
/// override names a valid provider — the override
/// never rescues a profile that cannot resolve.
#[test]
fn e1_undefined_profile_provider_refuses_despite_override() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("e1-undefined-provider", &stub, "auth = \"none\"");
    write_profile(&home, "ghost", "provider = \"Nope\"\n");
    let out = home.run(&["--profile", "ghost", "--provider", "Fixture", "a question"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(stub.bodies().len(), 0, "no provider request for the refused ask");
    assert_eq!(stub.dropped(), 0);
}

/// E1 ruling: an explicit override to a different
/// valid, unblocked provider MAY bypass a profile's
/// blocked provider — and must NEVER bypass the
/// block on the override target itself.
#[test]
fn e1_blocked_provider_override_rules() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = TempHome::new_without_credentials("e1-blocked-override");
    std::fs::write(
        home.ai(),
        format!(
            "[[providers]]\nname = \"Fixture\"\nbase_url = \"{}\"\nmodel = \"fixture\"\nauth = \"none\"\n\n[[providers]]\nname = \"Blocked\"\nbase_url = \"{}\"\nmodel = \"fixture\"\nauth = \"none\"\n",
            stub.base_url, stub.base_url
        ),
    )
    .unwrap();
    std::fs::write(
        home.state(),
        "[[ai_blocked]]\nname = \"Blocked\"\nreason = \"provider \\\"Blocked\\\" was removed\"\n",
    )
    .unwrap();
    write_profile(&home, "blockedprof", "provider = \"Blocked\"\n");
    write_profile(&home, "goodprof", "provider = \"Fixture\"\n");
    // The profile's own provider is blocked: refuse.
    let refused = home.run(&["--profile", "blockedprof", "a question"]);
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert_eq!(stub.bodies().len(), 0);
    // A blocked profile provider is an ordinary configuration error:
    // an override does not rescue the invalid profile resolution.
    let bypass = home.run(&[
        "--profile",
        "blockedprof",
        "--provider",
        "Fixture",
        "a question",
    ]);
    assert_eq!(bypass.status.code(), Some(1), "{}", stderr(&bypass));
    assert_eq!(stub.bodies().len(), 0, "no request for the invalid profile");
    // An override TO the blocked provider never bypasses its block.
    let to_blocked = home.run(&[
        "--profile",
        "goodprof",
        "--provider",
        "Blocked",
        "a question",
    ]);
    assert_eq!(to_blocked.status.code(), Some(1), "{}", stderr(&to_blocked));
    assert_eq!(stub.bodies().len(), 0, "no request to the blocked provider");
    // A valid profile override to a valid unblocked provider still sends.
    let valid = home.run(&[
        "--profile",
        "goodprof",
        "--provider",
        "Fixture",
        "a question",
    ]);
    assert_eq!(valid.status.code(), Some(0), "{}", stderr(&valid));
    assert_eq!(stub.bodies().len(), 1, "the valid override ask sent");
    assert_eq!(stub.dropped(), 0);
}

/// E1: `gev model list` under an assigned named
/// profile reflects the PROFILE's selection — its
/// provider and its model — not the legacy remembered
/// pick or the legacy per-provider model override.
#[test]
fn e1_model_list_reflects_the_selected_profile() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("e1-model-list", &stub, "auth = \"none\"");
    write_profile(
        &home,
        "research",
        "provider = \"Fixture\"\nmodel = \"profile-model\"\n",
    );
    std::fs::write(
        home.state(),
        "profile_cli = \"research\"\n\n[ai_models]\nFixture = \"legacy-model\"\n",
    )
    .unwrap();
    let out = home.run(&["model", "list"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains("profile 'research' is active"),
        "the listing names the active profile: {text}"
    );
    assert!(
        text.contains("* Fixture — model profile-model"),
        "the profile's model is shown as current: {text}"
    );
    assert!(
        !text.contains("legacy-model"),
        "the legacy override is not presented as the selection: {text}"
    );
    assert_eq!(stub.dropped(), 0);
}

/// PG4: retained sessions are isolated — a resume
/// observes only its own session's history.
#[test]
fn daemon_persistent_sessions_are_isolated() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-persistent-isolation", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let create = |home: &TempHome, question: &str| -> String {
        let output = home.run(&["--session", "new", question]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        stderr(&output)
            .lines()
            .find_map(|line| line.strip_prefix("gev: session "))
            .expect("session id on stderr")
            .trim()
            .to_string()
    };
    let a = create(&home, "apple question");
    let b = create(&home, "banana question");
    assert_ne!(a, b);
    let resumed = home.run(&["--session", &a, "cherry question"]);
    assert_eq!(resumed.status.code(), Some(0), "{}", stderr(&resumed));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 3);
    assert!(
        bodies[1].contains("banana question") && !bodies[1].contains("apple question"),
        "the second session starts with its own history only: {}",
        bodies[1]
    );
    assert!(
        bodies[2].contains("apple question")
            && bodies[2].contains("cherry question")
            && !bodies[2].contains("banana question"),
        "the resume sees only its own session's history: {}",
        bodies[2]
    );
    assert_eq!(stub.dropped(), 0);
}

/// PG4: resuming or closing an id the daemon does not
/// hold refuses cleanly, before any provider request.
#[test]
fn daemon_unknown_session_resume_and_close_refuse() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-persistent-unknown", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let resumed = home.run(&["--session", "sess-unknown", "a question"]);
    assert_eq!(resumed.status.code(), Some(1), "{}", stderr(&resumed));
    assert!(
        stderr(&resumed).contains("no retained session"),
        "{}",
        stderr(&resumed)
    );
    let closed = home.run(&["--close-session", "sess-unknown"]);
    assert_eq!(closed.status.code(), Some(1), "{}", stderr(&closed));
    assert!(
        stderr(&closed).contains("no retained session"),
        "{}",
        stderr(&closed)
    );
    assert!(stub.heads().is_empty(), "no provider request was made");
    assert_eq!(stub.dropped(), 0);
}

/// PG4: a retained session expires after the idle TTL
/// (here 1 s, via the daemon's startup override); the
/// resume that finds it expired reaps it — the log's
/// `session_end` is written — and refuses as expired,
/// with no provider request.
#[test]
fn daemon_persistent_session_expires_after_the_idle_ttl() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-persistent-expiry", &stub, "auth = \"none\"");
    let logs = home.root.join("expiry-logs");
    home.set_top_level(&format!("log_dir = '{}'", logs.display()));
    let _daemon = DaemonChild::start_with_env(
        &home,
        Path::new(env!("CARGO_BIN_EXE_gev")),
        &[("GEV_SESSION_TTL_SECS", "1")],
    );
    let created = home.run(&["--session", "new", "--log", "first question"]);
    assert_eq!(created.status.code(), Some(0), "{}", stderr(&created));
    let id = stderr(&created)
        .lines()
        .find_map(|line| line.strip_prefix("gev: session "))
        .expect("session id on stderr")
        .trim()
        .to_string();
    std::thread::sleep(Duration::from_millis(1300));
    let resumed = home.run(&["--session", &id, "second question"]);
    assert_eq!(resumed.status.code(), Some(1), "{}", stderr(&resumed));
    assert!(
        stderr(&resumed).contains("has expired"),
        "{}",
        stderr(&resumed)
    );
    assert_eq!(stub.bodies().len(), 1, "no provider request for the expired resume");
    let sessions = logged_events(&logs);
    assert_eq!(sessions.len(), 1);
    let kinds: Vec<&str> = sessions[0]
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds.last(),
        Some(&"session_end"),
        "reaping closed the log: {kinds:?}"
    );
    assert_eq!(stub.dropped(), 0);
}

/// PG4: `--session` against an explicit
/// `--backend embedded` is a usage error — the two
/// contradict, and neither silently wins.
#[test]
fn session_selection_refuses_an_explicit_embedded_backend() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-session-embedded", &stub, "auth = \"none\"");
    let output = home.run(&["--backend", "embedded", "--session", "new", "a question"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("--session needs the AI daemon backend"),
        "{}",
        stderr(&output)
    );
    assert!(stub.heads().is_empty(), "no provider request was made");
}

/// PG4 drain: a client killed mid-turn on a retained
/// session cancels the turn (execution releases within
/// the PG3 bound) and the session is handed back — a
/// later resume continues it, with the shared session
/// semantics for the interrupted turn (the partial
/// answer is retained as history) and turn identities
/// continuing without reuse.
#[cfg(unix)]
#[test]
fn daemon_persistent_session_survives_a_killed_client_turn() {
    use std::io::Read as _;
    let release = Arc::new(AtomicBool::new(false));
    let stall = release.clone();
    let stub = start_scripted_stub_with(&[REPLY], move |served, stream, response| {
        if served > 0 {
            return stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok();
        }
        // First request: headers and one chunk, then
        // silence until the test releases the socket.
        if stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
            )
            .is_err()
            || stream.flush().is_err()
        {
            return false;
        }
        let stalled = std::time::Instant::now();
        while !stall.load(Ordering::SeqCst) && stalled.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    });
    let home = daemon_fixture("daemon-persistent-drain", &stub, "auth = \"none\"");
    let logs = home.root.join("drain-logs");
    home.set_top_level(&format!("log_dir = '{}'", logs.display()));
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let mut client = home
        .base_command(Path::new(env!("CARGO_BIN_EXE_gev")))
        .args(["--session", "new", "--log", "first question"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_gated()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while stub.bodies().is_empty() {
        assert!(std::time::Instant::now() < deadline, "the ask reaches the provider");
        std::thread::sleep(Duration::from_millis(25));
    }
    std::thread::sleep(Duration::from_millis(300));
    client.kill().unwrap();
    let _ = client.wait();
    let mut client_stderr = String::new();
    client
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut client_stderr)
        .unwrap();
    let id = client_stderr
        .lines()
        .find_map(|line| line.strip_prefix("gev: session "))
        .expect("the session id was reported before the kill")
        .trim()
        .to_string();
    // Execution releases within the bound (the PG3
    // admission probe), even though the turn's session
    // is retained rather than dropped.
    let socket = daemon_socket_path(&home);
    let cancelled_at = std::time::Instant::now();
    loop {
        let mut probe = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        probe
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let frame = read_json_frame(&mut probe);
        if frame.get("Ready").is_some() {
            break;
        }
        assert!(
            cancelled_at.elapsed() < Duration::from_secs(5),
            "execution must release within the bound after the client disconnects"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    release.store(true, Ordering::SeqCst);
    // The session was handed back: the resume continues
    // it, and the interrupted turn's partial answer is
    // part of its history.
    let resumed = home.run(&["--session", &id, "--log", "second question"]);
    assert_eq!(resumed.status.code(), Some(0), "{}", stderr(&resumed));
    assert_eq!(stdout(&resumed), format!("{REPLY}\n"));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[1].contains("first question")
            && bodies[1].contains("partial")
            && bodies[1].contains("second question"),
        "the resumed history holds the interrupted turn per the shared semantics: {}",
        bodies[1]
    );
    let sessions = logged_events(&logs);
    assert_eq!(sessions.len(), 1, "one log for the retained session");
    let events = &sessions[0];
    let turn_starts: Vec<i64> = events
        .iter()
        .filter(|e| e["kind"] == "turn_start")
        .map(|e| e["turn_id"].as_i64().unwrap())
        .collect();
    assert_eq!(turn_starts, [1, 2], "turn identities continue without reuse");
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert!(
        !kinds.contains(&"session_end"),
        "the session is still retained after the resume: {kinds:?}"
    );
    assert_eq!(stub.dropped(), 0);
}

/// The control endpoint's socket path (PG5): the same
/// key derivation the daemon client uses, and the
/// same runtime-directory selection as the main
/// socket helper (shared, per E1: the production
/// `endpoint()` rule — PG6 contract L1': a fixed
/// `/tmp` root, environment-independent).
#[cfg(unix)]
fn daemon_control_socket_path(home: &TempHome) -> PathBuf {
    daemon_socket_path_for_key(home, &daemon_control_key(home))
}

fn daemon_control_key(home: &TempHome) -> String {
    let root = home.ai().parent().unwrap().canonicalize().unwrap();
    let mut bytes = root.as_os_str().as_encoded_bytes().to_vec();
    bytes.extend_from_slice(b"|gev-control");
    gev_ai::ailog::sha256_hex(&bytes)[..24].to_string()
}

/// The endpoint-directory selection shared by both
/// socket helpers: production `endpoint()`'s rule.
#[cfg(unix)]
fn daemon_socket_path_for_key(_home: &TempHome, key: &str) -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    let uid = unsafe { libc::geteuid() };
    let subdir = format!("gev-ai-{uid}");
    let socket = format!("{key}.sock");
    let private_dir = |path: &Path| {
        std::fs::symlink_metadata(path).is_ok_and(|meta| {
            meta.is_dir() && meta.uid() == uid && meta.mode() & 0o777 == 0o700
        })
    };
    // PG6 contract L1': production's rule is a fixed
    // /tmp root, independent of the environment.
    let _ = private_dir;
    PathBuf::from("/tmp").join(subdir).join(socket)
}

/// PG5, the assessment's probe: a detachment-selected
/// turn survives its client being killed mid-turn,
/// completes when the provider finally answers, and a
/// later attach collects the same final answer the
/// log records. While the detached turn runs, the
/// execution slot is held (admission Busy); after it
/// completes, the slot is free.
#[cfg(unix)]
#[test]
fn daemon_detached_turn_completes_after_client_death_and_attach_collects() {
    let release = Arc::new(AtomicBool::new(false));
    let stall = release.clone();
    let stub = start_scripted_stub_with(&[REPLY], move |served, stream, response| {
        if served > 0 {
            return stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok();
        }
        let stalled = std::time::Instant::now();
        while !stall.load(Ordering::SeqCst) && stalled.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    });
    let home = daemon_fixture("daemon-detached", &stub, "auth = \"none\"");
    let logs = home.root.join("detach-logs");
    home.set_top_level(&format!("log_dir = '{}'", logs.display()));
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let mut client = home
        .base_command(Path::new(env!("CARGO_BIN_EXE_gev")))
        .args(["--detach", "--log", "detached question"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_gated()
        .unwrap();
    // The turn id is reported on stderr at dispatch.
    let mut turn_id = String::new();
    {
        use std::io::Read as _;
        let mut buf = [0u8; 512];
        let mut text = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while turn_id.is_empty() {
            assert!(std::time::Instant::now() < deadline, "the turn id is reported");
            match client.stderr.as_mut().unwrap().read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    text.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(line) = text.lines().find(|l| l.starts_with("gev: turn ")) {
                        turn_id = line.trim_start_matches("gev: turn ").trim().to_string();
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_millis(25)),
            }
        }
    }
    assert!(!turn_id.is_empty(), "the dispatch reported a turn id");
    // Kill the client mid-turn: detachment, not
    // cancellation — the execution keeps the slot.
    client.kill().unwrap();
    let _ = client.wait();
    let socket = daemon_socket_path(&home);
    let mut probe = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    probe
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let admission = read_json_frame(&mut probe);
    assert_eq!(
        admission,
        serde_json::json!("Busy"),
        "the detached execution still holds the slot after its client died: {admission}"
    );
    drop(probe);
    // The provider answers; the turn completes with no
    // consumer attached, and the slot frees.
    release.store(true, Ordering::SeqCst);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let mut probe = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        probe
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let admission = read_json_frame(&mut probe);
        if admission.get("Ready").is_some() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the slot frees at completion");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Attach collects the same final answer the log
    // records.
    let attached = home.run(&["--attach", &turn_id]);
    assert_eq!(attached.status.code(), Some(0), "{}", stderr(&attached));
    assert_eq!(stdout(&attached), format!("{REPLY}\n"));
    // The log records the answer in its response
    // payload file; read the whole log tree.
    fn read_tree(dir: &Path) -> String {
        let mut text = String::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    text.push_str(&read_tree(&path));
                } else if let Ok(content) = std::fs::read_to_string(&path) {
                    text.push_str(&content);
                }
            }
        }
        text
    }
    let log_text = read_tree(&logs);
    assert!(
        log_text.contains(REPLY),
        "the session log records the same answer: {log_text}"
    );
    let (log_session, log_turn) = turn_id.split_once('/').unwrap();
    assert!(
        log_text.contains(&format!("\"session_id\":\"{log_session}\""))
            && log_text.contains(&format!("\"turn_id\":{log_turn}")),
        "the log carries the turn identity ({turn_id}): {log_text}"
    );
    // Collected: a second attach refuses as unknown.
    let again = home.run(&["--attach", &turn_id]);
    assert_eq!(again.status.code(), Some(1));
    assert!(
        stderr(&again).contains("no detached execution"),
        "{}",
        stderr(&again)
    );
    assert_eq!(stub.dropped(), 0);
}

/// PG5 replay and recovery at the raw control
/// protocol: a consumer that read two events and
/// disconnected re-attaches with `after_sequence: 2`
/// and receives exactly the events after sequence 2,
/// contiguous through `Released`. A stale-version
/// control frame refuses cleanly.
#[cfg(unix)]
#[test]
fn daemon_attach_replays_events_after_the_named_sequence() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-attach-replay", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    // Dispatch a detached turn on the main endpoint.
    let mut stream =
        std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let admission = read_json_frame(&mut stream);
    assert_eq!(admission, serde_json::json!({"Ready": {"version": PROTOCOL_VERSION}}));
    write_json_frame(
        &mut stream,
        &serde_json::json!({
            "version": PROTOCOL_VERSION,
            "selection": {"provider": null, "model": null},
            "system_prompt": "",
            "question": "replay question",
            "ranges": [],
            "breadcrumb": "",
            "document": {"lines": []},
            "assembly": null,
            "logging": "Off",
            "session": null,
            "detach": true,
        }),
    );
    let first = read_json_frame(&mut stream);
    let second = read_json_frame(&mut stream);
    assert_eq!(first["sequence"], 1);
    assert_eq!(second["sequence"], 2);
    let turn_id = first["turn_id"].as_str().unwrap().to_string();
    assert!(
        first["event"]["Diagnostic"]
            .as_str()
            .is_some_and(|text| text.contains(&turn_id)),
        "the first buffered event names the turn: {first}"
    );
    // Disconnect mid-stream (the reply is fast; the
    // turn may already be complete — either way the
    // record holds every event).
    drop(stream);
    // A stale control frame refuses cleanly.
    let mut control =
        std::os::unix::net::UnixStream::connect(daemon_control_socket_path(&home)).unwrap();
    control
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write_json_frame(
        &mut control,
        &serde_json::json!({"version": 5, "cancel_turn": turn_id}),
    );
    let refusal = read_json_frame(&mut control);
    assert!(
        refusal["error"]
            .as_str()
            .is_some_and(|text| text.contains("incompatible")),
        "stale control frame refused: {refusal}"
    );
    drop(control);
    // Re-attach after sequence 2: the remaining events
    // arrive contiguous, in order, ending with
    // Finished then Released, and reconstruct the
    // same answer.
    //
    // The previous consumer's release is asynchronous:
    // the daemon learns of the closed connection from
    // its own read, so an attach that arrives first is
    // refused by contract ("attaching while one is
    // attached is refused", PG5) — that refusal is
    // correct service, not a lost event. Wait for the
    // observable transition with the bounded retry
    // instead of assuming the detach has already
    // landed: CI run 49131814338 lost exactly this
    // race on macOS ARM with an unguarded single
    // attach, and the bare sequence unwrap made it
    // read like a daemon defect. The retry is not an
    // arbitrary sleep: it is gated on the specific
    // refusal and bounded by a deadline.
    let (mut control, first) = raw_attach_retry(&home, &turn_id, 2);
    let mut sequences = Vec::new();
    let mut kinds = Vec::new();
    let mut pending = Some(first);
    loop {
        let frame = pending
            .take()
            .unwrap_or_else(|| read_json_frame(&mut control));
        let Some(sequence) = frame["sequence"].as_u64() else {
            // A refusal carries no sequence: fail naming
            // the frame, never with a bare unwrap.
            panic!("the attach reply is not an event frame: {frame}");
        };
        sequences.push(sequence);
        let kind = match &frame["event"] {
            serde_json::Value::String(name) => name.clone(),
            other => other
                .as_object()
                .and_then(|event| event.keys().next().cloned())
                .unwrap_or_default(),
        };
        let last = kind == "Released";
        kinds.push(kind);
        if last {
            break;
        }
    }
    assert_eq!(sequences.first(), Some(&3), "replay starts after the named sequence");
    assert!(
        sequences.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "replayed sequences are contiguous: {sequences:?}"
    );
    let tail: Vec<&str> = kinds.iter().rev().take(2).map(String::as_str).collect();
    assert_eq!(tail, vec!["Released", "Finished"], "lifecycle order holds in replay: {kinds:?}");
    assert_eq!(stub.dropped(), 0);
}

/// The consumer slot is released asynchronously (PG5):
/// while a consumer is still attached an `attach` is
/// refused by contract, and once that consumer's
/// connection is closed the slot frees and the same
/// attach succeeds.
///
/// This is the contract the attach-replay test relies
/// on. CI run 49131814338 failed there on macOS ARM
/// because a single unguarded attach read the
/// transient refusal as if it were the first replayed
/// event. The refusal half here is deterministic (the
/// first consumer is provably still open, so the
/// daemon has read no EOF for it); the release half
/// waits with the bounded retry rather than a fixed
/// sleep.
#[cfg(unix)]
#[test]
fn daemon_attach_refuses_while_a_consumer_is_attached() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-attach-refusal", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    // Dispatch a detached turn: this connection is its
    // first consumer, and it stays attached.
    let mut dispatcher =
        std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
    dispatcher
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let admission = read_json_frame(&mut dispatcher);
    assert_eq!(admission, serde_json::json!({"Ready": {"version": PROTOCOL_VERSION}}));
    write_json_frame(
        &mut dispatcher,
        &serde_json::json!({
            "version": PROTOCOL_VERSION,
            "selection": {"provider": null, "model": null},
            "system_prompt": "",
            "question": "refusal question",
            "ranges": [],
            "breadcrumb": "",
            "document": {"lines": []},
            "assembly": null,
            "logging": "Off",
            "session": null,
            "detach": true,
        }),
    );
    let first = read_json_frame(&mut dispatcher);
    let turn_id = first["turn_id"]
        .as_str()
        .expect("the first event names the turn")
        .to_string();
    // A second attach is refused: the consumer above is
    // open, so the daemon holds the slot.
    let mut control =
        std::os::unix::net::UnixStream::connect(daemon_control_socket_path(&home)).unwrap();
    control
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write_json_frame(
        &mut control,
        &serde_json::json!({
            "version": PROTOCOL_VERSION,
            "attach": {"turn_id": turn_id, "after_sequence": 0},
        }),
    );
    let refusal = read_json_frame(&mut control);
    assert!(
        refusal["error"].as_str().is_some_and(|text| {
            text.contains("already has an attached consumer")
        }),
        "the attach is refused while a consumer is attached: {refusal}"
    );
    drop(control);
    // Closing the first consumer frees the slot once
    // the daemon observes the closed connection.
    drop(dispatcher);
    let (mut stream, first) = raw_attach_retry(&home, &turn_id, 0);
    assert_eq!(
        first["sequence"].as_u64(),
        Some(1),
        "the re-attached consumer replays from the start: {first}"
    );
    let mut frames = vec![first];
    frames.extend(read_frames_until(&mut stream, "Released"));
    write_json_frame(
        &mut stream,
        &serde_json::json!({"version": PROTOCOL_VERSION, "collect": turn_id}),
    );
    drop(stream);
    assert_eq!(stub.dropped(), 0);
}
/// Attach to a detached execution on the raw control
/// endpoint, retrying while a previous consumer's
/// detach is still being processed, and return the
/// stream plus the first frame received.
#[cfg(unix)]
fn raw_attach_retry(
    home: &TempHome,
    turn_id: &str,
    after: u64,
) -> (std::os::unix::net::UnixStream, serde_json::Value) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let mut stream =
            std::os::unix::net::UnixStream::connect(daemon_control_socket_path(home)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write_json_frame(
            &mut stream,
            &serde_json::json!({
                "version": PROTOCOL_VERSION,
                "attach": {"turn_id": turn_id, "after_sequence": after},
            }),
        );
        let first = read_json_frame(&mut stream);
        let busy = first["error"]
            .as_str()
            .is_some_and(|text| text.contains("already has an attached consumer"));
        if !busy {
            return (stream, first);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the previous consumer detaches"
        );
        drop(stream);
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Read frames until the named event kind arrives;
/// return every frame read, including it.
#[cfg(unix)]
fn read_frames_until(
    stream: &mut std::os::unix::net::UnixStream,
    kind: &str,
) -> Vec<serde_json::Value> {
    let mut frames = Vec::new();
    loop {
        let frame = read_json_frame(stream);
        let this = match &frame["event"] {
            serde_json::Value::String(name) => name.clone(),
            other => other
                .as_object()
                .and_then(|event| event.keys().next().cloned())
                .unwrap_or_default(),
        };
        frames.push(frame);
        if this == kind {
            return frames;
        }
    }
}

/// PG5 amendment D3′ (E1 B2): collection requires an
/// explicit acknowledgement. A completed record whose
/// attach consumer disconnects unread, mid-replay,
/// after `Finished`, or after `Released` without
/// acknowledging survives every time and stays fully
/// re-attachable; an out-of-range cursor refuses and
/// collects nothing; only the acknowledged attach
/// collects.
#[cfg(unix)]
#[test]
fn daemon_unacknowledged_attach_never_collects_the_record() {
    let release = Arc::new(AtomicBool::new(false));
    let stall = release.clone();
    let stub = start_scripted_stub_with(&[REPLY], move |served, stream, response| {
        if served > 0 {
            return stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok();
        }
        let stalled = std::time::Instant::now();
        while !stall.load(Ordering::SeqCst) && stalled.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    });
    let home = daemon_fixture("daemon-ack", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    // Produce a completed, uncollected record: detach,
    // kill the dispatching client mid-turn, then let
    // the provider answer.
    let mut client = home
        .base_command(Path::new(env!("CARGO_BIN_EXE_gev")))
        .args(["--detach", "ack question"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_gated()
        .unwrap();
    let mut turn_id = String::new();
    {
        use std::io::Read as _;
        let mut buf = [0u8; 512];
        let mut text = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while turn_id.is_empty() {
            assert!(std::time::Instant::now() < deadline, "the turn id is reported");
            match client.stderr.as_mut().unwrap().read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    text.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(line) = text.lines().find(|l| l.starts_with("gev: turn ")) {
                        turn_id = line.trim_start_matches("gev: turn ").trim().to_string();
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_millis(25)),
            }
        }
    }
    client.kill().unwrap();
    let _ = client.wait();
    release.store(true, Ordering::SeqCst);
    let socket = daemon_socket_path(&home);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let mut probe = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        probe
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        if read_json_frame(&mut probe).get("Ready").is_some() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the execution completes");
        std::thread::sleep(Duration::from_millis(50));
    }
    // (c) An out-of-range cursor refuses and collects
    // nothing.
    let mut control =
        std::os::unix::net::UnixStream::connect(daemon_control_socket_path(&home)).unwrap();
    control
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write_json_frame(
        &mut control,
        &serde_json::json!({
            "version": PROTOCOL_VERSION,
            "attach": {"turn_id": turn_id, "after_sequence": 999_999},
        }),
    );
    let refusal = read_json_frame(&mut control);
    assert!(
        refusal["error"]
            .as_str()
            .is_some_and(|text| text.contains("beyond the end")),
        "the invalid cursor refuses explicitly: {refusal}"
    );
    drop(control);
    // (a) An attach that is never read and drops.
    let (stream, _first) = raw_attach_retry(&home, &turn_id, 0);
    drop(stream);
    // (b) An attach interrupted after `Finished`.
    let (mut stream, first) = raw_attach_retry(&home, &turn_id, 0);
    let mut read = vec![first];
    read.extend(read_frames_until(&mut stream, "Finished"));
    drop(stream);
    drop(read);
    // (d) An attach that reads through `Released` but
    // never acknowledges.
    let (mut stream, first) = raw_attach_retry(&home, &turn_id, 0);
    let mut read = vec![first];
    read.extend(read_frames_until(&mut stream, "Released"));
    drop(stream);
    drop(read);
    // The record survived all three: a full attach
    // replays the same stream and, this time,
    // acknowledges — which collects it.
    let (mut stream, first) = raw_attach_retry(&home, &turn_id, 0);
    let mut frames = vec![first];
    frames.extend(read_frames_until(&mut stream, "Released"));
    let answer_text = frames
        .iter()
        .filter_map(|frame| frame["event"]["Engine"]["Answer"].as_str().map(str::to_string))
        .collect::<Vec<_>>()
        .join("");
    assert!(
        answer_text.contains(REPLY) || format!("{frames:?}").contains(REPLY),
        "the recovered attach replays the turn's answer: {frames:?}"
    );
    write_json_frame(
        &mut stream,
        &serde_json::json!({"version": PROTOCOL_VERSION, "collect": turn_id}),
    );
    drop(stream);
    // Collected at last: a further attach refuses.
    let gone = home.run(&["--attach", &turn_id]);
    assert_eq!(gone.status.code(), Some(1));
    assert!(
        stderr(&gone).contains("no detached execution"),
        "{}",
        stderr(&gone)
    );
    assert_eq!(stub.dropped(), 0);
}

/// PG5 amendment D1′ (E1 B3): a detached turn that
/// ends before committing (here: a pre-commit
/// no-model refusal, dispatched raw so its record is
/// left uncollected) burns its reserved turn number.
/// The session's next detached turn registers under a
/// fresh identity, and attaching to the burned id
/// still returns the refusal's own stream — never the
/// later turn's.
#[cfg(unix)]
#[test]
fn daemon_precommit_refusal_burns_its_turn_identity() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-burn", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    // Turn 1 commits in a new retained session.
    let first = home.run(&["--session", "new", "--detach", "first question"]);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let session_id = stderr(&first)
        .lines()
        .find_map(|line| line.strip_prefix("gev: session "))
        .expect("the session id is reported")
        .trim()
        .to_string();
    let burned = format!("{session_id}/2");
    // Turn 2, dispatched raw with an empty model: the
    // send refuses pre-commit. Read its stream to the
    // end, then disconnect without acknowledging, so
    // the refusal record stays uncollected.
    let mut stream =
        std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let admission = read_json_frame(&mut stream);
    assert_eq!(admission, serde_json::json!({"Ready": {"version": PROTOCOL_VERSION}}));
    write_json_frame(
        &mut stream,
        &serde_json::json!({
            "version": PROTOCOL_VERSION,
            "selection": {"provider": null, "model": ""},
            "system_prompt": "",
            "question": "second question",
            "ranges": [],
            "breadcrumb": "",
            "document": {"lines": []},
            "assembly": null,
            "logging": "Off",
            "session": {"create": false, "id": session_id},
            "detach": true,
        }),
    );
    let frames = read_frames_until(&mut stream, "Released");
    assert!(
        frames.iter().all(|frame| frame["turn_id"] == burned),
        "the refusal stream carries the reserved identity: {frames:?}"
    );
    assert!(
        frames.iter().any(|frame| frame["event"]["Failed"]
            .as_str()
            .is_some_and(|text| text.contains("no model chosen"))),
        "the stream is the no-model refusal: {frames:?}"
    );
    assert_eq!(stub.bodies().len(), 1, "the refusal sent no provider request");
    drop(stream);
    // Turn 3 commits normally — under a FRESH identity,
    // not the burned one.
    let third = home.run(&["--session", &session_id, "--detach", "third question"]);
    assert_eq!(third.status.code(), Some(0), "{}", stderr(&third));
    assert_eq!(stdout(&third), format!("{REPLY}\n"));
    let third_id = stderr(&third)
        .lines()
        .find_map(|line| line.strip_prefix("gev: turn "))
        .expect("the turn id is reported")
        .trim()
        .to_string();
    assert_eq!(
        third_id,
        format!("{session_id}/3"),
        "the burned number is never reissued"
    );
    // The burned record still holds its own outcome:
    // attaching to it returns the refusal, not turn
    // 3's answer.
    let attached = home.run(&["--attach", &burned]);
    assert_eq!(attached.status.code(), Some(1));
    assert!(
        stderr(&attached).contains("no model chosen"),
        "the burned record kept its own outcome: {}",
        stderr(&attached)
    );
    assert_eq!(stdout(&attached), "", "no later answer leaks into the burned record");
    assert_eq!(stub.dropped(), 0);
}

/// PG5 amendment D2′: a cancellation that lands
/// before the drive begins (preset cancel) produces
/// an explicit `Cancelled` outcome — never a silent
/// end. The cancel is spammed against the predictable
/// next turn id while the turn dispatches; when it
/// lands pre-drive, the turn's own client reports
/// `gev: cancelled` and no provider request was made
/// for it. (When a trial's cancel lands after the
/// turn commits instead, that turn is an ordinary
/// committed turn and the next trial runs; the
/// identity invariants are asserted either way.)
#[cfg(unix)]
#[test]
fn daemon_preset_cancel_emits_a_cancelled_outcome() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-preset-cancel", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let first = home.run(&["--session", "new", "--detach", "first question"]);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let session_id = stderr(&first)
        .lines()
        .find_map(|line| line.strip_prefix("gev: session "))
        .expect("the session id is reported")
        .trim()
        .to_string();
    let control_path = daemon_control_socket_path(&home);
    let mut preset_seen = false;
    for n in 2..=5u64 {
        let predicted = format!("{session_id}/{n}");
        let bodies_before = stub.bodies().len();
        let stop = Arc::new(AtomicBool::new(false));
        let spammer = {
            let stop = Arc::clone(&stop);
            let predicted = predicted.clone();
            let control_path = control_path.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&control_path)
                    else {
                        continue;
                    };
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    write_json_frame(
                        &mut stream,
                        &serde_json::json!({"version": PROTOCOL_VERSION, "cancel_turn": predicted}),
                    );
                    let _ = read_json_frame(&mut stream);
                }
            })
        };
        let out = home.run(&["--session", &session_id, "--detach", "racing question"]);
        stop.store(true, Ordering::SeqCst);
        spammer.join().unwrap();
        let turn_id = stderr(&out)
            .lines()
            .find_map(|line| line.strip_prefix("gev: turn "))
            .expect("the turn id is reported")
            .trim()
            .to_string();
        assert_eq!(turn_id, predicted, "turn identities are issued in order, never reused");
        if stub.bodies().len() == bodies_before {
            // The cancel landed before the drive: the
            // turn made no provider request, and its
            // outcome is an explicit cancellation.
            preset_seen = true;
            assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
            assert!(
                stderr(&out).contains("gev: cancelled"),
                "a preset cancel reports the cancelled outcome: {}",
                stderr(&out)
            );
            break;
        }
    }
    assert!(
        preset_seen,
        "the preset cancel landed in at least one trial (the D2′ path was exercised)"
    );
    assert_eq!(stub.dropped(), 0);
}

/// PG5 explicit cancellation: `--cancel-turn` is the
/// only cancellation a detached execution has. After
/// it, the execution releases within the PG3 bound
/// (admission probe), and the completed record can
/// still be attached once (collecting it).
#[cfg(unix)]
#[test]
fn daemon_cancel_turn_releases_a_detached_execution() {
    let release = Arc::new(AtomicBool::new(false));
    let stall = release.clone();
    let stub = start_scripted_stub_with(&[REPLY], move |served, stream, response| {
        if served > 0 {
            return stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok();
        }
        let stalled = std::time::Instant::now();
        while !stall.load(Ordering::SeqCst) && stalled.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    });
    let home = daemon_fixture("daemon-cancel-turn", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let mut client = home
        .base_command(Path::new(env!("CARGO_BIN_EXE_gev")))
        .args(["--detach", "cancel question"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_gated()
        .unwrap();
    let mut turn_id = String::new();
    {
        use std::io::Read as _;
        let mut buf = [0u8; 512];
        let mut text = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while turn_id.is_empty() {
            assert!(std::time::Instant::now() < deadline, "the turn id is reported");
            match client.stderr.as_mut().unwrap().read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    text.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(line) = text.lines().find(|l| l.starts_with("gev: turn ")) {
                        turn_id = line.trim_start_matches("gev: turn ").trim().to_string();
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_millis(25)),
            }
        }
    }
    // Detach the dispatching client, then cancel
    // explicitly by turn id.
    client.kill().unwrap();
    let _ = client.wait();
    let cancelled = home.run(&["--cancel-turn", &turn_id]);
    assert_eq!(cancelled.status.code(), Some(0), "{}", stderr(&cancelled));
    assert!(
        stderr(&cancelled).contains("cancel requested"),
        "{}",
        stderr(&cancelled)
    );
    // Release within the bound.
    let socket = daemon_socket_path(&home);
    let started = std::time::Instant::now();
    loop {
        let mut probe = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        probe
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let admission = read_json_frame(&mut probe);
        if admission.get("Ready").is_some() {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a cancelled detached execution releases within the bound"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    release.store(true, Ordering::SeqCst);
    // The completed (cancelled) record attaches once —
    // its stream is the cancelled turn's — and is then
    // collected. The outcome must be the turn's own
    // cancellation, specifically (E1 B1: a generic
    // non-zero exit — e.g. a transport error — must
    // not satisfy this test).
    let attached = home.run(&["--attach", &turn_id]);
    assert_eq!(
        attached.status.code(),
        Some(1),
        "attaching a cancelled record exits 1: {} / {}",
        stdout(&attached),
        stderr(&attached)
    );
    assert!(
        stderr(&attached).contains("gev: cancelled"),
        "the attach reports the cancelled outcome itself: {}",
        stderr(&attached)
    );
    assert_eq!(stdout(&attached), "", "no answer is printed for a cancelled turn");
    let again = home.run(&["--attach", &turn_id]);
    assert_eq!(again.status.code(), Some(1));
    assert!(
        stderr(&again).contains("no detached execution"),
        "{}",
        stderr(&again)
    );
    // Cancelling an unknown turn refuses.
    let unknown = home.run(&["--cancel-turn", "deadbeef/9"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert_eq!(stub.dropped(), 0);
}

/// PG5: `--detach` against an explicit embedded
/// backend is a usage error, never a silent choice.
#[test]
fn detach_selection_refuses_an_explicit_embedded_backend() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-detach-embedded", &stub, "auth = \"none\"");
    let output = home.run(&["--backend", "embedded", "--detach", "question"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("--detach needs the AI daemon backend"),
        "{}",
        stderr(&output)
    );
    assert!(stub.bodies().is_empty(), "nothing was dispatched");
}

/// PG3 execution-release bound, daemon level: a
/// provider that sends one chunk and goes silent
/// mid-stream, and a client that disconnects (the
/// daemon's cancel signal). The daemon must release
/// the execution slot — observable as a fresh
/// connection being admitted Ready instead of Busy —
/// within the documented bound (2 s; asserted at 5 s
/// for CI headroom), not at the transport's 600 s
/// global timeout as before the pump.
#[cfg(unix)]
#[test]
fn daemon_releases_execution_promptly_after_client_disconnect_mid_silence() {
    use std::io::Read as _;
    let release = Arc::new(AtomicBool::new(false));
    let stall = release.clone();
    let stub = start_scripted_stub_with(&[REPLY], move |_, stream, _| {
        // Headers and one chunk, then silence until
        // the test releases the socket.
        if stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
            )
            .is_err()
            || stream.flush().is_err()
        {
            return false;
        }
        let stalled = std::time::Instant::now();
        while !stall.load(Ordering::SeqCst) && stalled.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    });
    let home = daemon_fixture("daemon-release-bound", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    // A client ask that will stall mid-stream.
    let mut client = home
        .base_command(Path::new(env!("CARGO_BIN_EXE_gev")))
        .args(["--backend", "daemon", "what is this?"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn_gated()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while stub.bodies().is_empty() {
        assert!(std::time::Instant::now() < deadline, "the ask reaches the provider");
        std::thread::sleep(Duration::from_millis(25));
    }
    // The chunk is consumed; the provider is silent now.
    std::thread::sleep(Duration::from_millis(300));
    let cancelled_at = std::time::Instant::now();
    client.kill().unwrap();
    let _ = client.wait();
    // Poll admission: Busy while the slot is held,
    // Ready once execution is released.
    let socket = daemon_socket_path(&home);
    let released_in = loop {
        let mut probe = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        probe
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut header = [0u8; 4];
        probe.read_exact(&mut header).unwrap();
        let len = u32::from_be_bytes(header) as usize;
        let mut bytes = vec![0u8; len];
        probe.read_exact(&mut bytes).unwrap();
        let frame: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        if frame.get("Ready").is_some() {
            break cancelled_at.elapsed();
        }
        assert!(
            cancelled_at.elapsed() < Duration::from_secs(5),
            "execution must be released within the bound after the client disconnects"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    println!("client-disconnect-to-execution-release: {released_in:?}");
    release.store(true, Ordering::SeqCst);
}

/// PG3's other side: no receive timeout may terminate
/// a legitimate slow response. A provider that streams
/// its answer in chunks seconds apart completes
/// normally through the daemon.
#[test]
fn daemon_slow_stream_completes() {
    let stub = start_scripted_stub_with(&["Slow answer."], |_, stream, response| {
        // Split the scripted response at its SSE event
        // boundaries and drip it, seconds apart.
        let split = response.find("\r\n\r\n").unwrap() + 4;
        if stream.write_all(response[..split].as_bytes()).is_err() {
            return false;
        }
        let body = &response[split..];
        for chunk in body.split_inclusive("\n\n") {
            std::thread::sleep(Duration::from_millis(1200));
            if stream.write_all(chunk.as_bytes()).is_err() || stream.flush().is_err() {
                return false;
            }
        }
        true
    });
    let home = daemon_fixture("daemon-slow-stream", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let output = home.run(&["--backend", "daemon", "what is this?"]);
    assert!(output.status.success(), "slow ask succeeds: {}", stderr(&output));
    assert_eq!(stdout(&output), "Slow answer.\n");
    assert_eq!(stub.bodies().len(), 1);
}

#[test]
fn daemon_bypasses_proxy_for_local_provider_per_its_own_no_proxy() {
    // The daemon's NO_PROXY governs: a local provider is reached
    // directly even though the daemon's proxy points at a dead port
    // (any proxied attempt would fail), and the client's environment
    // (no proxy variables) is irrelevant either way.
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-proxy-local", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start_with_env(
        &home,
        Path::new(env!("CARGO_BIN_EXE_gev")),
        &[
            ("HTTP_PROXY", "http://127.0.0.1:1"),
            ("http_proxy", "http://127.0.0.1:1"),
            ("NO_PROXY", "127.0.0.1"),
            ("no_proxy", "127.0.0.1"),
        ],
    );
    let output = home.run(&["--backend", "daemon", "ordinary question"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(stub.bodies().len(), 1, "the request went direct to the stub");
    assert_eq!(stub.dropped(), 0);
}

/// The daemon endpoint path for a fixture home, replicating the
/// production endpoint derivation exactly (config-root key, then
/// PG6 contract L1''s fixed `/tmp` endpoint directory,
/// environment-independent). Selection follows the
/// production rule, never socket existence: a client computes this
/// path before any daemon has created the socket.
#[cfg(unix)]
fn daemon_socket_path(home: &TempHome) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    let root = home.ai().parent().unwrap().canonicalize().unwrap();
    let key = gev_ai::ailog::sha256_hex(root.as_os_str().as_bytes())[..24].to_string();
    daemon_socket_path_for_key(home, &key)
}

#[cfg(unix)]
fn write_json_frame(stream: &mut std::os::unix::net::UnixStream, value: &serde_json::Value) {
    use std::io::Write;
    let bytes = serde_json::to_vec(value).unwrap();
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&bytes).unwrap();
}

#[cfg(unix)]
fn read_json_frame(stream: &mut std::os::unix::net::UnixStream) -> serde_json::Value {
    use std::io::Read;
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).unwrap();
    let len = u32::from_be_bytes(header) as usize;
    let mut bytes = vec![0u8; len];
    stream.read_exact(&mut bytes).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[cfg(unix)]
fn read_events_until_finished(
    stream: &mut std::os::unix::net::UnixStream,
) -> Vec<serde_json::Value> {
    // Protocol v4: read through Finished and Released,
    // asserting the lifecycle order and EOF after
    // Released, and return every event.
    use std::io::Read;
    let mut events = Vec::new();
    loop {
        let frame = read_json_frame(stream);
        let event = frame["event"].clone();
        let released = event == serde_json::json!("Released");
        events.push(event);
        if released {
            break;
        }
    }
    let finished_at = events
        .iter()
        .position(|e| *e == serde_json::json!("Finished"))
        .expect("Finished precedes Released");
    assert_eq!(finished_at, events.len() - 2, "Finished then Released: {events:?}");
    let mut byte = [0u8; 1];
    assert_eq!(stream.read(&mut byte).unwrap(), 0, "EOF after Released");
    events
}

#[cfg(unix)]
#[test]
fn daemon_refuses_a_version_3_request_frame_cleanly() {
    // G3/E1, retargeted at G7 and PG4: a stale (version-3) client meeting a
    // version-5 daemon is
    // refused with a clean incompatibility failure — never silently
    // misread — and no provider request is made.
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-stale-client", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let mut stream = std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let admission = read_json_frame(&mut stream);
    assert_eq!(admission, serde_json::json!({"Ready": {"version": PROTOCOL_VERSION}}));
    write_json_frame(
        &mut stream,
        &serde_json::json!({
            "version": 3,
            "selection": {"provider": null, "model": null},
            "system_prompt": "",
            "question": "explain alpha",
            "ranges": [],
            "breadcrumb": "",
            "document": {"lines": []},
            "assembly": null,
            "logging": "Off",
        }),
    );
    let events = read_events_until_finished(&mut stream);
    assert!(
        events.iter().any(|e| {
            e["Failed"]
                .as_str()
                .is_some_and(|text| text.contains("incompatible AI daemon protocol version"))
        }),
        "a clean incompatibility refusal: {events:?}"
    );
    assert!(stub.bodies().is_empty(), "zero provider requests");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn daemon_shell_profile_advertises_shell() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-advertises-shell", &stub, "auth = \"none\"");
    write_profile(
        &home,
        "shell",
        "provider = \"Fixture\"\n[capabilities]\nshell = true\n",
    );
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let output = home.run(&["--backend", "daemon", "--profile", "shell", "ordinary question"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    let body: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert_eq!(body["tools"][0]["function"]["name"], "shell", "daemon advertises SHELL: {body}");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(unix)]
fn files_under(dir: &Path) -> Vec<(PathBuf, String)> {
    fn visit(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                visit(&path, out);
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.push((path, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
    }
    let mut out = Vec::new();
    visit(dir, &mut out);
    out
}

#[cfg(unix)]
fn assert_logs_omit(paths: &[(PathBuf, String)], needles: &[&str]) {
    for (path, text) in paths {
        for needle in needles {
            assert!(
                !text.contains(needle),
                "forwarded environment content {needle:?} leaked into {}:\n{text}",
                path.display()
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn daemon_session_uses_client_environment_and_keeps_it_out_of_logs() {
    use std::os::unix::fs::PermissionsExt;
    let marker_name = "GEV_R5_CLIENT_MARKER_9F2C";
    let marker_value = "r5-marker-value-7B4E";
    let command = "printf 'marker=%s shell=%s\\n' \"$GEV_R5_MARKER_CHECK\" \"$GEV_R5_SHELL\"";
    let tool_event = serde_json::json!({"choices": [{
        "delta": {"tool_calls": [{
            "index": 0, "id": "call_env", "type": "function",
            "function": {"name": "shell", "arguments": serde_json::json!({"command": command}).to_string()},
        }]},
        "finish_reason": "tool_calls",
    }]});
    let tool_body = format!("data: {tool_event}\n\ndata: [DONE]\n\n");
    let responses = vec![sse_response(&tool_body), sse_reply("client env answer")];
    let stub = start_response_stub(responses, |_, stream, response| {
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    });
    let home = daemon_fixture("daemon-client-env", &stub, "auth = \"none\"");
    write_profile(
        &home,
        "shell",
        "provider = \"Fixture\"\n[capabilities]\nshell = true\n",
    );
    let bin = home.root.join("client-shell-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let wrapper = bin.join("bash");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nif [ \"$GEV_DAEMON_MARKER\" = \"{marker_value}\" ]; then\n  export GEV_R5_MARKER_CHECK=matched\nelse\n  export GEV_R5_MARKER_CHECK=missed\nfi\nexport GEV_R5_SHELL=client-path-shell\nexec /bin/bash \"$@\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path_value = format!("{}:/usr/bin:/bin", bin.display());

    let started = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(started.status.code(), Some(0), "{}", stderr(&started));
    let mut cmd = home.base_command(Path::new(env!("CARGO_BIN_EXE_gev")));
    cmd.env("GEV_DAEMON_MARKER", marker_value)
        .env("PATH", &path_value)
        .args([
            "--backend",
            "daemon",
            "--profile",
            "shell",
            "--session",
            "new",
            "--log",
            "environment question",
        ]);
    let output = cmd.output().unwrap();
    let stopped = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stopped.status.code(), Some(0), "{}", stderr(&stopped));

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "client env answer\n");
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2, "tool call plus follow-up");
    assert!(
        bodies[1].contains("marker=matched shell=client-path-shell"),
        "the command saw the forwarded marker and PATH-selected shell: {}",
        bodies[1]
    );

    let log_root = home.home.join(".gev").join("sessions");
    let mut logs = files_under(&log_root);
    assert!(!logs.is_empty(), "the logged daemon session wrote recording files");
    let daemon_log = daemon_config_dir(&home).join("daemon.log");
    if let Ok(text) = std::fs::read_to_string(&daemon_log) {
        logs.push((daemon_log, text));
    }
    assert_logs_omit(&logs, &[marker_name, marker_value, &path_value]);
    assert!(!bodies[0].contains(marker_value) && !bodies[1].contains(marker_value));
    assert_eq!(stub.dropped(), 0);
}

#[cfg(unix)]
#[test]
fn daemon_filters_secret_environment_on_server_and_retained_resume() {
    let command = "printf 'marker=%s allowed=%s key=%s token=%s secret=%s password=%s provider=%s other=%s\\n' \"$GEV_TEST_ORDINARY\" \"$GEV_TEST_ALLOWED_TOKEN\" \"$GEV_TEST_API_KEY\" \"$GEV_TEST_LOWER_token\" \"$GEV_TEST_MIXED_SeCrEt\" \"$GEV_TEST_PASSWORD\" \"$GEV_TEST_PROVIDER_KEY\" \"$GEV_TEST_OTHER_TOKEN\"";
    let tool_event = serde_json::json!({"choices": [{
        "delta": {"tool_calls": [{
            "index": 0, "id": "call_secret_env", "type": "function",
            "function": {"name": "shell", "arguments": serde_json::json!({"command": command}).to_string()},
        }]},
        "finish_reason": "tool_calls",
    }]});
    let tool_body = format!("data: {tool_event}\n\ndata: [DONE]\n\n");
    let responses = vec![
        sse_response(&tool_body),
        sse_reply("create answer"),
        sse_response(&tool_body),
        sse_reply("resume answer"),
    ];
    let stub = start_response_stub(responses, |_, stream, response| {
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    });
    let home = daemon_fixture("daemon-secret-env", &stub, "auth = \"none\"");
    std::fs::write(
        home.ai(),
        format!(
            "[[providers]]\nname = \"Fixture\"\nbase_url = \"{}\"\nmodel = \"fixture\"\nauth = \"none\"\napi_key_env = \"GEV_TEST_PROVIDER_KEY\"\n",
            stub.base_url,
        ),
    )
    .unwrap();
    let profile_text = |allowlist: &str| {
        format!(
            "provider = \"Fixture\"\n{allowlist}[capabilities]\nshell = true\n"
        )
    };
    write_profile(
        &home,
        "shell",
        &profile_text("shell_env_allow = [\"GEV_TEST_ALLOWED_TOKEN\", \"GEV_TEST_PROVIDER_KEY\"]\n"),
    );
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));

    let environment = raw_client_environment(&[
        ("GEV_TEST_ORDINARY", "keep"),
        ("GEV_TEST_ALLOWED_TOKEN", "allow"),
        ("GEV_TEST_API_KEY", "keyval"),
        ("GEV_TEST_LOWER_token", "tokenval"),
        ("GEV_TEST_MIXED_SeCrEt", "secretval"),
        ("GEV_TEST_PASSWORD", "passval"),
        ("GEV_TEST_PROVIDER_KEY", "provval"),
        ("GEV_TEST_OTHER_TOKEN", "otherval"),
    ]);

    let mut stream = raw_daemon_connect(&home).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let admission = raw_read_frame(&mut stream).unwrap();
    assert_eq!(
        admission,
        serde_json::json!({"Ready": {"version": PROTOCOL_VERSION}})
    );
    raw_write_frame(
        &mut stream,
        &raw_daemon_request(&home, false, environment, "create secret env"),
    );
    let mut session_id = String::new();
    loop {
        let frame = raw_read_frame(&mut stream).unwrap();
        if session_id.is_empty() {
            session_id = frame["session_id"].as_str().unwrap_or_default().to_string();
        }
        if frame["event"] == serde_json::json!("Released") {
            break;
        }
    }
    assert!(!session_id.is_empty(), "create reported a session id");
    drop(stream);

    // Change the profile allowlist before resuming: the retained session
    // keeps the rules it started with, so the originally allowed token stays
    // and the newly allowlisted one is not restored from the already-filtered
    // snapshot.
    write_profile(
        &home,
        "shell",
        &profile_text("shell_env_allow = [\"GEV_TEST_OTHER_TOKEN\"]\n"),
    );
    let mut stream = raw_daemon_connect(&home).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let _ = raw_read_frame(&mut stream).unwrap();
    raw_write_frame(
        &mut stream,
        &serde_json::json!({
            "version": PROTOCOL_VERSION,
            "selection": {"provider": null, "model": null, "profile": "shell"},
            "system_prompt": "",
            "question": "resume secret env",
            "ranges": [],
            "breadcrumb": "",
            "document": {"lines": []},
            "assembly": null,
            "logging": "Off",
            "session": {"create": false, "id": session_id},
            "detach": false,
            "environment": null,
        }),
    );
    loop {
        let frame = raw_read_frame(&mut stream).unwrap();
        if frame["event"] == serde_json::json!("Released") {
            break;
        }
    }
    drop(stream);

    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 4, "two turns with tool calls and follow-ups");
    let created = &bodies[1];
    assert!(
        created.contains("marker=keep allowed=allow"),
        "create saw ordinary and allowlisted env: {created}"
    );
    for bad in ["keyval", "tokenval", "secretval", "passval", "provval", "otherval"] {
        assert!(!created.contains(bad), "create leaked {bad}: {created}");
    }
    let resumed = &bodies[3];
    assert!(
        resumed.contains("marker=keep allowed=allow") && resumed.contains("other="),
        "resumed turn kept its starting allowlist rules: {resumed}"
    );
    for bad in ["keyval", "tokenval", "secretval", "passval", "provval", "otherval"] {
        assert!(!resumed.contains(bad), "resume leaked {bad}: {resumed}");
    }
    assert_eq!(stub.dropped(), 0);
}

#[cfg(unix)]
#[test]
fn daemon_transport_preserves_non_utf8_environment_value() {
    use std::os::unix::ffi::OsStrExt;
    let command = "bytes=$(printf '%s' \"$GEV_R5_NONUTF8\" | od -An -tx1 | tr -d ' \\n'); printf 'bytes=%s\\n' \"$bytes\"";
    let tool_event = serde_json::json!({"choices": [{
        "delta": {"tool_calls": [{
            "index": 0, "id": "call_nonutf8", "type": "function",
            "function": {"name": "shell", "arguments": serde_json::json!({"command": command}).to_string()},
        }]},
        "finish_reason": "tool_calls",
    }]});
    let tool_body = format!("data: {tool_event}\n\ndata: [DONE]\n\n");
    let responses = vec![sse_response(&tool_body), sse_reply("non utf8 answer")];
    let stub = start_response_stub(responses, |_, stream, response| {
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    });
    let home = daemon_fixture("daemon-nonutf8-env", &stub, "auth = \"none\"");
    write_profile(
        &home,
        "shell",
        "provider = \"Fixture\"\n[capabilities]\nshell = true\n",
    );
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let mut cmd = home.base_command(Path::new(env!("CARGO_BIN_EXE_gev")));
    cmd.env("PATH", "/usr/bin:/bin")
        .env(
            std::ffi::OsStr::from_bytes(b"GEV_R5_NONUTF8"),
            std::ffi::OsStr::from_bytes(&[b'v', 0xff, 0xfe]),
        )
        .args([
            "--backend",
            "daemon",
            "--profile",
            "shell",
            "non utf8 question",
        ]);
    let output = cmd.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "non utf8 answer\n");
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[1].contains("bytes=76fffe"),
        "the non-UTF-8 value reached the command intact: {}",
        bodies[1]
    );
    assert_eq!(stub.dropped(), 0);
}

#[cfg(unix)]
#[test]
fn daemon_invalid_environment_frame_does_not_echo_snapshot_content() {
    let marker_name = "GEV_R5_INVALID_SECRET_4A1B";
    let marker_value = "r5-invalid-frame-value-2D6F";
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-invalid-env-frame", &stub, "auth = \"none\"");
    let started = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(started.status.code(), Some(0), "{}", stderr(&started));

    let mut stream = std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let admission = read_json_frame(&mut stream);
    assert_eq!(admission, serde_json::json!({"Ready": {"version": PROTOCOL_VERSION}}));
    write_json_frame(
        &mut stream,
        &serde_json::json!({
            "version": PROTOCOL_VERSION,
            "selection": {"provider": null, "model": null},
            "system_prompt": "",
            "question": "q",
            "ranges": [],
            "breadcrumb": "",
            "document": {"lines": []},
            "assembly": null,
            "logging": "Off",
            "session": {"create": true, "id": null},
            "detach": false,
            "environment": {"entries": [{"name": 7, "value": marker_value}]},
        }),
    );
    let events = read_events_until_finished(&mut stream);
    let failed = events
        .iter()
        .find_map(|event| event["Failed"].as_str())
        .expect("invalid frame refused with Failed");
    assert_eq!(failed, "invalid AI daemon request");
    assert!(!failed.contains(marker_value));

    // A syntactically invalid JSON frame containing the same content also
    // closes without writing the payload into any error or log.
    let mut raw_stream =
        std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
    raw_stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let _ = read_json_frame(&mut raw_stream);
    let raw = format!(
        "{{\"version\":{PROTOCOL_VERSION},\"environment\":{{\"entries\":[{{\"name\":\"{marker_name}\",\"value\":\"{marker_value}\"}}"
    );
    let bytes = raw.as_bytes();
    raw_stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .unwrap();
    raw_stream.write_all(bytes).unwrap();
    let mut buf = [0u8; 1];
    assert!(matches!(raw_stream.read(&mut buf), Ok(0) | Err(_)));

    let stopped = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stopped.status.code(), Some(0), "{}", stderr(&stopped));
    let daemon_log = daemon_config_dir(&home).join("daemon.log");
    let logs = std::fs::read_to_string(&daemon_log)
        .map(|text| vec![(daemon_log, text)])
        .unwrap_or_default();
    assert_logs_omit(&logs, &[marker_name, marker_value]);
    assert!(files_under(&home.home.join(".gev").join("sessions")).is_empty());
    assert!(stub.bodies().is_empty());
    assert_eq!(stub.dropped(), 0);
}

#[cfg(unix)]
#[test]
fn daemon_spawn_failure_does_not_echo_forwarded_environment() {
    let marker_name = "GEV_R5_SPAWN_SECRET_6C8E";
    let marker_value = "r5-spawn-failure-value-3A9D";
    let command = "printf 'never\0'";
    let tool_event = serde_json::json!({"choices": [{
        "delta": {"tool_calls": [{
            "index": 0, "id": "call_spawn", "type": "function",
            "function": {"name": "shell", "arguments": serde_json::json!({"command": command}).to_string()},
        }]},
        "finish_reason": "tool_calls",
    }]});
    let tool_body = format!("data: {tool_event}\n\ndata: [DONE]\n\n");
    let responses = vec![sse_response(&tool_body), sse_reply("spawn failure recovered")];
    let stub = start_response_stub(responses, |_, stream, response| {
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    });
    let home = daemon_fixture("daemon-spawn-failure-env", &stub, "auth = \"none\"");
    write_profile(
        &home,
        "shell",
        "provider = \"Fixture\"\n[capabilities]\nshell = true\n",
    );
    let started = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(started.status.code(), Some(0), "{}", stderr(&started));
    let mut cmd = home.base_command(Path::new(env!("CARGO_BIN_EXE_gev")));
    cmd.env(marker_name, marker_value)
        .args([
            "--backend",
            "daemon",
            "--profile",
            "shell",
            "--session",
            "new",
            "--log",
            "spawn failure question",
        ]);
    let output = cmd.output().unwrap();
    let stopped = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stopped.status.code(), Some(0), "{}", stderr(&stopped));
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "spawn failure recovered\n");
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[1].contains("contains NUL"),
        "the follow-up carries the spawn failure tool error: {}",
        bodies[1]
    );
    assert!(!bodies[0].contains(marker_value) && !bodies[1].contains(marker_value));
    let log_root = home.home.join(".gev").join("sessions");
    let mut logs = files_under(&log_root);
    assert!(!logs.is_empty(), "the logged daemon session wrote recording files");
    let daemon_log = daemon_config_dir(&home).join("daemon.log");
    if let Ok(text) = std::fs::read_to_string(&daemon_log) {
        logs.push((daemon_log, text));
    }
    assert_logs_omit(&logs, &[marker_name, marker_value]);
    assert_eq!(stub.dropped(), 0);
}

#[cfg(unix)]
#[test]
fn daemon_refuses_adjacent_version_request_frames_cleanly() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-mixed-client", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    for version in [PROTOCOL_VERSION - 1, PROTOCOL_VERSION + 1] {
        let mut stream = std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let admission = read_json_frame(&mut stream);
        assert_eq!(admission, serde_json::json!({"Ready": {"version": PROTOCOL_VERSION}}));
        write_json_frame(
            &mut stream,
            &serde_json::json!({
                "version": version,
                "selection": {"provider": null, "model": null},
                "system_prompt": "",
                "question": "explain alpha",
                "ranges": [],
                "breadcrumb": "",
                "document": {"lines": []},
                "assembly": null,
                "logging": "Off",
            }),
        );
        let events = read_events_until_finished(&mut stream);
        assert!(
            events.iter().any(|e| {
                e["Failed"]
                    .as_str()
                    .is_some_and(|text| text.contains("incompatible AI daemon protocol version"))
            }),
            "version {version}: clean incompatibility refusal: {events:?}"
        );
    }
    assert!(stub.bodies().is_empty(), "zero provider requests");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(unix)]
#[test]
fn daemon_client_refuses_adjacent_version_daemons_cleanly() {
    for version in [PROTOCOL_VERSION - 1, PROTOCOL_VERSION + 1] {
        let stub = start_scripted_stub(&[REPLY]);
        let home = daemon_fixture(&format!("daemon-mixed-daemon-v{version}"), &stub, "auth = \"none\"");
        let path = daemon_socket_path(&home);
        {
            use std::os::unix::fs::DirBuilderExt;
            let dir = path.parent().unwrap();
            match std::fs::DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("runtime dir: {error}"),
            }
        }
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let fake = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            write_json_frame(&mut stream, &serde_json::json!({"Ready": {"version": version}}));
            std::thread::sleep(Duration::from_millis(200));
        });
        let output = home.run(&["--backend", "daemon", "ordinary question"]);
        assert_eq!(output.status.code(), Some(1), "version {version}: {}", stderr(&output));
        assert!(
            stderr(&output).contains("incompatible AI daemon protocol version"),
            "version {version}: clean incompatibility refusal: {}",
            stderr(&output)
        );
        assert!(stub.bodies().is_empty(), "version {version}: zero provider requests");
        let _ = fake.join();
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(unix)]
#[test]
fn daemon_client_refuses_a_version_3_daemon_cleanly() {
    // G3/E1, the other direction, retargeted at G7: a version-4
    // client meeting a stale (version-3) daemon refuses at
    // admission, cleanly, with zero
    // provider requests.
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-stale-daemon", &stub, "auth = \"none\"");
    let path = daemon_socket_path(&home);
    // The runtime directory must be private (mode 0700), exactly as
    // the daemon itself creates it — a looser mode would make every
    // endpoint in it refuse as unsafe.
    {
        use std::os::unix::fs::DirBuilderExt;
        let dir = path.parent().unwrap();
        // Create with the private mode from the start (no window
        // where the directory exists with looser permissions), and
        // tolerate the daemon's own creation racing this test.
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => panic!("runtime dir: {error}"),
        }
    }
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let fake = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        write_json_frame(&mut stream, &serde_json::json!({"Ready": {"version": 3}}));
        // Keep the socket open briefly; the client must refuse on
        // the admission version alone.
        std::thread::sleep(Duration::from_millis(200));
    });
    let output = home.run(&["--backend", "daemon", "ordinary question"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("incompatible AI daemon protocol version"),
        "a clean incompatibility refusal: {}",
        stderr(&output)
    );
    assert!(stub.bodies().is_empty(), "zero provider requests");
    let _ = fake.join();
    let _ = std::fs::remove_file(&path);
}

#[cfg(unix)]
#[test]
fn daemon_executes_the_request_system_prompt() {
    // G3/E1: the host system prompt is a request field; a non-default
    // prompt reaches the provider's system message through the
    // daemon's driver.
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-prompt", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let mut stream = std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let _admission = read_json_frame(&mut stream);
    write_json_frame(
        &mut stream,
        &serde_json::json!({
            "version": PROTOCOL_VERSION,
            "selection": {"provider": null, "model": null},
            "system_prompt": "HOST PROMPT PIN",
            "question": "ordinary question",
            "ranges": [],
            "breadcrumb": "",
            "document": {"lines": []},
            "assembly": null,
            "logging": "Off",
            "session": null,
            "detach": false,
        }),
    );
    let events = read_events_until_finished(&mut stream);
    assert!(
        !events.iter().any(|e| e.get("Failed").is_some()),
        "no refusal: {events:?}"
    );
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].contains("HOST PROMPT PIN"),
        "the host prompt reached the provider request: {}",
        bodies[0]
    );
    assert_eq!(stub.dropped(), 0);
}

/// Clients that disconnect during admission must not
/// kill the daemon: after several aborted asks the
/// daemon is still alive and answers the next one.
#[test]
fn daemon_survives_early_client_disconnects() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-early-disconnect", &stub, "auth = \"none\"");
    let exe = Path::new(env!("CARGO_BIN_EXE_gev"));
    let mut daemon = DaemonChild::start(&home, exe);
    for _ in 0..5 {
        let mut client = home
            .base_command(exe)
            .args(["--backend", "daemon", "aborted question"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn_gated()
            .unwrap();
        let _ = client.kill();
        let _ = client.wait();
    }
    assert!(daemon.0.try_wait().unwrap().is_none(), "daemon still running");
    let output = home.run(&["--backend", "daemon", "ordinary question"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert!(daemon.0.try_wait().unwrap().is_none(), "daemon still running");
}

#[test]
fn daemon_refuses_concurrent_asks_and_cancels_on_client_exit() {
    let (partial_tx, partial_rx) = std::sync::mpsc::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel();
    let stub = start_scripted_stub_with(&["partial answer", REPLY], move |index, stream, reply| {
        if index != 0 {
            return stream.write_all(reply.as_bytes()).is_ok();
        }
        let (partial, rest) = reply.split_once("\n\ndata: {\"choices\": []").unwrap();
        stream.write_all(partial.as_bytes()).unwrap();
        stream.write_all(b"\n\n").unwrap();
        partial_tx.send(()).unwrap();
        resume_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let _ = stream.write_all(b"data: {\"choices\": []");
        let _ = stream.write_all(rest.as_bytes());
        true
    });
    let home = daemon_fixture("daemon-cancel", &stub, "auth = \"none\"");
    let exe = Path::new(env!("CARGO_BIN_EXE_gev"));
    let _daemon = DaemonChild::start(&home, exe);
    let logs = home.root.join("cancel-logs");
    let mut active = DaemonChild(home.base_command(exe)
        .args(["--backend", "daemon", "--log", "first question"])
        .env("GEV_AI_LOG_DIR", &logs).stdin(Stdio::null()).stdout(Stdio::null())
        .stderr(Stdio::null()).spawn_gated().unwrap());
    partial_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let busy = home.run(&["--backend", "daemon", "second question"]);
    assert_eq!(busy.status.code(), Some(1));
    assert!(stderr(&busy).contains("busy"), "{}", stderr(&busy));
    active.0.kill().unwrap();
    active.0.wait().unwrap();

    // Lifecycle-aware synchronization (G7, E2 B3):
    // `turn_end` is flushed before the cancel flag is
    // even stored, so single-shotting admission after
    // observing it races release (this test failed
    // ~7/40 locally and in CI). Instead: wait for the
    // cancelled session's log to finalize
    // (`session_end`, a release precondition), then
    // poll admission against a bound-based deadline —
    // a follow-up attempt refused Busy is retried, and
    // admission is proven deterministically by the
    // follow-up session's log appearing, never by a
    // sub-bound latency assert. PG3/G7 contract:
    // execution release follows the worker and its
    // transport termination, not the provider, which
    // has still not finished its response (resume is
    // unsent) when the follow-up is admitted.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if logged_events(&logs).iter().flatten().any(|event| {
            event["kind"] == "session_end"
        }) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "session never finalized");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(stub.bodies().len(), 1);
    let follow_logs = home.root.join("follow-logs");
    std::fs::create_dir_all(&follow_logs).unwrap();
    let next = loop {
        let mut attempt = home.base_command(exe)
            .args(["--backend", "daemon", "--log", "second question"])
            .env("GEV_AI_LOG_DIR", &follow_logs)
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn_gated().unwrap();
        // Admitted: the daemon creates the follow-up
        // session's log. Refused Busy: the attempt
        // exits; retry until the bound deadline.
        let admitted = loop {
            if std::fs::read_dir(&follow_logs).is_ok_and(|mut d| d.next().is_some()) {
                break true;
            }
            if attempt.try_wait().unwrap().is_some() {
                break false;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "follow-up ask was not admitted within the release bound"
            );
            std::thread::sleep(Duration::from_millis(25));
        };
        if admitted {
            break attempt;
        }
        let output = attempt.wait_with_output().unwrap();
        assert!(
            stderr(&output).contains("busy"),
            "a refused follow-up attempt is refused Busy, not otherwise: {}",
            stderr(&output)
        );
        assert!(
            std::time::Instant::now() < deadline,
            "follow-up ask was not admitted within the release bound"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    resume_tx.send(()).unwrap();
    let next = next.wait_with_output().unwrap();
    assert!(next.status.success(), "follow-up ask succeeds: {}", stderr(&next));
    assert_eq!(stdout(&next), format!("{REPLY}\n"));
    assert_eq!(stub.bodies().len(), 2);
    let events = logged_events(&logs).pop().unwrap();
    assert_eq!(events.last().unwrap()["kind"], "session_end");
    assert_eq!(events.iter().find(|event| event["kind"] == "request_end").unwrap()["outcome"], "cancelled");
}

#[test]
fn provider_and_model_overrides_are_invocation_local() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = two_provider_home("override", &stub);
    let before = home.config_bytes();
    let output = home.run(&["--provider", "Beta", "--model", "stub/custom-9", "a one-off question"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].contains("\"model\":\"stub/custom-9\""),
        "the stub saw the overridden model: {}",
        bodies[0]
    );
    assert_eq!(
        home.config_bytes(),
        before,
        "the override wrote no state: ai.toml/state.toml bytes are unchanged"
    );
    // A follow-up plain ask uses the standing
    // selection again — the override did not stick.
    let output = home.run(&["a standing question"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[1].contains("\"model\":\"stub/alpha-1\""),
        "the standing provider/model answered the next ask: {}",
        bodies[1]
    );
    assert_eq!(home.config_bytes(), before);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn an_override_naming_a_blocked_provider_refuses() {
    // Bar 5: an override never lifts a removal
    // block and never falls back to the standing
    // provider — it refuses, with zero requests.
    let stub = start_scripted_stub(&[REPLY]);
    let home = TempHome::new("ovrblocked");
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
    assert!(matches!(outcome, gev_ai::manage::SelectOutcome::Landed { .. }));
    let outcome = gev_ai::manage::remove_provider(&ai, &state, "Gone", None);
    assert!(outcome.selection_blocked, "the removal records its block");

    let output = home.run(&["--provider", "Gone", "a question"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("blocked"),
        "stderr names the block: {}",
        stderr(&output)
    );
    assert!(
        stub.heads().is_empty(),
        "nothing was sent — no fallback to Keeper either"
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn an_override_naming_an_unknown_provider_refuses() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = stored_home("ovrunknown", &stub);
    let output = home.run(&["--provider", "Nope", "a question"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("no provider named 'Nope'"),
        "stderr names the failure: {}",
        stderr(&output)
    );
    assert_eq!(stdout(&output), "");
    assert!(stub.heads().is_empty(), "nothing was sent");
    assert_eq!(stub.dropped(), 0);
}

// ---- Piped content is never a prompt answer ------

#[test]
fn piped_content_is_never_a_prompt_answer() {
    // Bar 8 / contract C10: the provider's stored
    // credential is ABSENT, so a terminal
    // invocation would be prompted for the key.
    // With stdin piped, the pipe's bytes — which
    // look exactly like a key — must NOT be
    // consumed as the answer: the invocation
    // refuses in the credential-absent class,
    // sends nothing, and stores nothing.
    let stub = start_scripted_stub(&[REPLY]);
    let home = TempHome::new("pipenoanswer");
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
    let before = home.config_bytes();
    let output = home.run_stdin(&[], b"sk-piped-secret-12345", &[]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("stored credential is not in the credential store"),
        "the refusal is the credential-absent class: {}",
        stderr(&output)
    );
    assert!(stub.heads().is_empty(), "nothing was sent");
    // The piped secret was stored nowhere: no file
    // under the config home contains it, and the
    // persisted configuration is byte-identical.
    let cfg_dir = home.home.join(".config").join("gev");
    for entry in std::fs::read_dir(&cfg_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
            assert!(
                !text.contains("sk-piped-secret-12345"),
                "the pipe was not consumed as a credential: {}",
                path.display()
            );
        }
    }
    assert_eq!(home.config_bytes(), before);
    assert_eq!(stub.dropped(), 0);
}

/// G7 (E2 B3): in-band cancellation over the raw
/// protocol. The client cancels with a control byte
/// while the provider is silent; the frame order is
/// Cancelled, Finished, Released, EOF, the session
/// log is already finalized when Released is
/// observed, and a follow-up connection is admitted
/// immediately after Released — release observed
/// directly, never inferred from admission.
#[cfg(unix)]
#[test]
fn daemon_in_band_cancel_orders_finished_released_eof() {
    use std::io::Read as _;
    let release = Arc::new(AtomicBool::new(false));
    let stall = release.clone();
    let stub = start_scripted_stub_with(&[REPLY], move |_, stream, _| {
        if stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
            )
            .is_err()
            || stream.flush().is_err()
        {
            return false;
        }
        let stalled = std::time::Instant::now();
        while !stall.load(Ordering::SeqCst) && stalled.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    });
    let home = daemon_fixture("daemon-in-band-cancel", &stub, "auth = \"none\"");
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let log_dir = home.root.join("cancel-order-logs");
    let mut stream = std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let admission = read_json_frame(&mut stream);
    assert_eq!(admission, serde_json::json!({"Ready": {"version": PROTOCOL_VERSION}}));
    write_json_frame(
        &mut stream,
        &serde_json::json!({
            "version": PROTOCOL_VERSION,
            "selection": {"provider": null, "model": null},
            "system_prompt": "",
            "question": "what is this?",
            "ranges": [],
            "breadcrumb": "",
            "document": {"lines": []},
            "assembly": null,
            "logging": {"Directory": {"path": log_dir, "label": "cancel-order-logs"}},
            "session": null,
            "detach": false,
        }),
    );
    // Wait until the request is dispatched and the
    // partial chunk has been delivered, then cancel
    // in-band with a control byte.
    let mut events: Vec<serde_json::Value> = Vec::new();
    loop {
        let frame = read_json_frame(&mut stream);
        let event = frame["event"].clone();
        let dispatched = event == serde_json::json!("Dispatched");
        events.push(event);
        if dispatched {
            break;
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while stub.bodies().is_empty() {
        assert!(std::time::Instant::now() < deadline, "the ask reaches the provider");
        std::thread::sleep(Duration::from_millis(25));
    }
    std::thread::sleep(Duration::from_millis(300));
    stream.write_all(b"\x03").unwrap();
    stream.flush().unwrap();
    loop {
        let frame = read_json_frame(&mut stream);
        let event = frame["event"].clone();
        let released = event == serde_json::json!("Released");
        events.push(event);
        if released {
            break;
        }
    }
    let names: Vec<String> = events
        .iter()
        .map(|e| {
            e.as_str()
                .map(str::to_string)
                .unwrap_or_else(|| e.as_object().unwrap().keys().next().unwrap().clone())
        })
        .collect();
    let cancelled_at = names.iter().position(|n| n == "Cancelled").expect("Cancelled frame");
    let finished_at = names.iter().position(|n| n == "Finished").expect("Finished frame");
    assert_eq!(names.last().map(String::as_str), Some("Released"));
    assert!(
        cancelled_at < finished_at && finished_at == names.len() - 2,
        "Cancelled, Finished, Released in order: {names:?}"
    );
    // Release precondition: the session log is already
    // finalized when Released is observed.
    let sessions = logged_events(&log_dir);
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        sessions[0].last().unwrap()["kind"],
        "session_end",
        "session_end is logged before Released is observed"
    );
    assert_eq!(
        sessions[0]
            .iter()
            .find(|e| e["kind"] == "request_end")
            .unwrap()["outcome"],
        "cancelled"
    );
    // Session closure: EOF after Released.
    let mut byte = [0u8; 1];
    assert_eq!(stream.read(&mut byte).unwrap(), 0, "EOF after Released");
    drop(stream);
    // Immediate follow-up admission: the slot is free
    // (the provider is still stalled — release did not
    // wait for it).
    let mut probe = std::os::unix::net::UnixStream::connect(daemon_socket_path(&home)).unwrap();
    probe
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let admission = read_json_frame(&mut probe);
    assert_eq!(
        admission,
        serde_json::json!({"Ready": {"version": PROTOCOL_VERSION}}),
        "follow-up admitted immediately after Released"
    );
    drop(probe);
    release.store(true, Ordering::SeqCst);
}

/// G7 S7: a second daemon for the same config root
/// refuses with a message naming the AI daemon, not
/// the generic file-lock text.
#[test]
fn second_daemon_refuses_with_daemon_lock_message() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-second", &stub, "auth = \"none\"");
    let exe = Path::new(env!("CARGO_BIN_EXE_gev"));
    let _daemon = DaemonChild::start(&home, exe);
    let output = home.run(&["--serve-ai"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("another gev AI daemon is already running"),
        "the refusal names the daemon: {}",
        stderr(&output)
    );
    assert!(
        !stderr(&output).contains("updating this file"),
        "no generic file-lock text: {}",
        stderr(&output)
    );
}

// ---- PG6: daemon process lifecycle ----------------

fn daemon_config_dir(home: &TempHome) -> PathBuf {
    home.ai().parent().unwrap().to_path_buf()
}

/// Stop a managed daemon with the same executable even when the test panics.
struct StopTestDaemon<'a>(&'a TempHome);

impl Drop for StopTestDaemon<'_> {
    fn drop(&mut self) {
        if daemon_config_dir(self.0).join("daemon.json").is_file() {
            let exe = Path::new(env!("CARGO_BIN_EXE_gev"));
            let _ = self.0.base_command(exe).args(["daemon", "stop"]).output_gated();
        }
    }
}

/// Hold one provider reply until the test drops the sender, including on unwind.
fn paused_daemon_stub(hold_reply: usize) -> (Stub, std::sync::mpsc::Sender<()>) {
    let (release, wait) = std::sync::mpsc::channel();
    let stub = start_scripted_stub_with(&[REPLY], move |served, stream, response| {
        if served == hold_reply {
            let _ = wait.recv_timeout(Duration::from_secs(30));
        }
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    });
    (stub, release)
}

fn wait_for_daemon_request(stub: &Stub, count: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while stub.bodies().len() < count {
        assert!(std::time::Instant::now() < deadline, "the ask reaches the provider");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn daemon_status_pid(output: &Output) -> u32 {
    stdout(output)
        .lines()
        .find_map(|line| line.trim().strip_prefix("pid: "))
        .expect("status names a pid")
        .trim()
        .parse()
        .unwrap()
}

/// PG6 corrective (L2'): lifecycle commands in the
/// PG6 tests run through this BOUNDED runner with
/// stage diagnostics. Every invocation is recorded
/// (command, elapsed, exit code) in
/// `daemon-test-stages.log` inside the fixture root,
/// and any invocation exceeding the deadline is
/// killed and fails the test WITH the stage log and
/// the daemon's operational log attached — so a
/// recurrence of the E1 B4 Windows hang fails fast
/// with evidence instead of stalling a CI job.
/// (Production lifecycle commands keep their own
/// bounds; this runner bounds the TEST's wait.)
fn daemon_cmd(home: &TempHome, args: &[&str]) -> Output {
    daemon_cmd_env(home, args, &[])
}

fn daemon_cmd_env(
    home: &TempHome,
    args: &[&str],
    env: &[(&str, Option<PathBuf>)],
) -> Output {
    let stage_path = home.root.join("daemon-test-stages.log");
    let log_stage = |line: String| {
        use std::io::Write as _;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&stage_path)
        {
            let _ = writeln!(file, "{line}");
        }
    };
    let workdir = home.root.join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let mut cmd = home.base_command(Path::new(env!("CARGO_BIN_EXE_gev")));
    cmd.args(args)
        .current_dir(&workdir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
    }
    log_stage(format!("RUN gev {args:?}"));
    let started = std::time::Instant::now();
    let mut child = cmd.spawn_gated().expect("the gev binary spawns");
    let (out_tx, out_rx) = std::sync::mpsc::channel();
    let mut out_pipe = child.stdout.take().expect("stdout is piped");
    let out_thread = std::thread::spawn(move || {
        use std::io::Read as _;
        let mut buf = Vec::new();
        let _ = out_pipe.read_to_end(&mut buf);
        let _ = out_tx.send(buf);
    });
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    let mut err_pipe = child.stderr.take().expect("stderr is piped");
    let err_thread = std::thread::spawn(move || {
        use std::io::Read as _;
        let mut buf = Vec::new();
        let _ = err_pipe.read_to_end(&mut buf);
        let _ = err_tx.send(buf);
    });
    const DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);
    // PG6 native-Windows correction: the command's captured output
    // must reach EOF on its own after it exits. `daemon start`
    // spawns the daemon detached, and on Windows a child inherits
    // every inheritable handle of the process that created it —
    // including the write ends of these capture pipes — unless
    // production clears them first (L2'). When that regressed, the
    // command exited normally and only the pipe stayed open, so the
    // deadline above never fired and the run stalled for as long as
    // the daemon lived: the E1 B4 CI symptom exactly (tests
    // "running for over 60 seconds", the stage log's last RUN line
    // with no DONE). This bound turns that silent stall into an
    // immediate failure naming the inherited pipe.
    const DRAIN_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
    let diagnostics = || {
        let stages = std::fs::read_to_string(&stage_path).unwrap_or_default();
        let daemon_log =
            std::fs::read_to_string(daemon_config_dir(home).join("daemon.log"))
                .unwrap_or_else(|_| "(no daemon.log)".into());
        format!("stage log:\n{stages}\ndaemon.log:\n{daemon_log}")
    };
    let status = loop {
        match child.try_wait().expect("the child polls") {
            Some(status) => break status,
            None if started.elapsed() > DEADLINE => {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "lifecycle command gev {args:?} exceeded the {}s test deadline and was killed\n{}",
                    DEADLINE.as_secs(),
                    diagnostics()
                );
            }
            None => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    };
    let drain = |rx: std::sync::mpsc::Receiver<Vec<u8>>, stream: &str| {
        match rx.recv_timeout(DRAIN_DEADLINE) {
            Ok(bytes) => bytes,
            Err(_) => panic!(
                "lifecycle command gev {args:?} exited ({:?}) but its captured {stream} \
                 never reached EOF within {}s: a detached child inherited the write end \
                 of this capture pipe (Windows handle inheritance, L2' / E1 B4)\n{}",
                status.code(),
                DRAIN_DEADLINE.as_secs(),
                diagnostics()
            ),
        }
    };
    let stdout = drain(out_rx, "stdout");
    let stderr = drain(err_rx, "stderr");
    let _ = out_thread.join();
    let _ = err_thread.join();
    log_stage(format!(
        "DONE gev {args:?} -> {:?} in {:?}",
        status.code(),
        started.elapsed()
    ));
    Output {
        status,
        stdout,
        stderr,
    }
}

/// PG6: the full lifecycle over the CLI surface —
/// status (stopped) → start (confirmed readiness; the
/// `daemon start` process exits and the daemon keeps
/// answering, so it is not tied to a launching
/// terminal) → duplicate start refused → status
/// (running, with pid/uptime/protocol/root/idle) →
/// logs (the operational log, separate from any AI
/// session log) → restart (a new pid) → stop
/// (confirmed gone, metadata removed) → status and
/// stop both report stopped.
#[test]
fn daemon_lifecycle_start_status_restart_stop() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-lifecycle", &stub, "auth = \"none\"");
    let cfg = daemon_config_dir(&home);

    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(1), "{}", stderr(&status));
    assert!(stdout(&status).contains("stopped"), "{}", stdout(&status));
    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(1), "{}", stderr(&stop));

    let started = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(started.status.code(), Some(0), "{}", stderr(&started));
    assert!(stdout(&started).contains("started"), "{}", stdout(&started));

    // Metadata (L1): written by the daemon itself,
    // naming the pid the status operation reports.
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(0), "{}", stderr(&status));
    let out = stdout(&status);
    assert!(out.contains("running"), "{out}");
    assert!(out.contains(&format!("protocol: {PROTOCOL_VERSION}")), "{out}");
    assert!(out.contains("execution: idle"), "{out}");
    assert!(
        out.contains(&format!("config root: {}", cfg.canonicalize().unwrap().display())),
        "{out}"
    );
    let pid = daemon_status_pid(&status);
    let metadata: serde_json::Value =
        serde_json::from_slice(&std::fs::read(cfg.join("daemon.json")).unwrap()).unwrap();
    assert_eq!(metadata["pid"], pid, "metadata: {metadata}");
    assert_eq!(metadata["version"], PROTOCOL_VERSION, "metadata: {metadata}");
    assert!(
        metadata["instance"].as_str().is_some_and(|s| s.len() == 16),
        "metadata carries an instance id: {metadata}"
    );

    // The daemon answers asks while managed (the
    // PG1–PG5 paths are untouched).
    let asked = home.run(&["--backend", "daemon", "a managed question"]);
    assert_eq!(asked.status.code(), Some(0), "{}", stderr(&asked));
    assert_eq!(stdout(&asked), format!("{REPLY}\n"));

    // Duplicate start (L3): refused, nothing spawned.
    let dup = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(dup.status.code(), Some(1), "{}", stderr(&dup));
    assert!(stderr(&dup).contains("already running"), "{}", stderr(&dup));
    assert_eq!(daemon_status_pid(&daemon_cmd(&home, &["daemon", "status"])), pid);

    // Operational log (L5): the daemon's own output,
    // in the config root.
    let logs = daemon_cmd(&home, &["daemon", "logs"]);
    assert_eq!(logs.status.code(), Some(0), "{}", stderr(&logs));
    assert!(stdout(&logs).contains("AI daemon ready"), "{}", stdout(&logs));

    // Restart: a new pid, still answering.
    let restarted = daemon_cmd(&home, &["daemon", "restart"]);
    assert_eq!(restarted.status.code(), Some(0), "{}", stderr(&restarted));
    let new_pid = daemon_status_pid(&daemon_cmd(&home, &["daemon", "status"]));
    assert_ne!(new_pid, pid, "restart replaces the process");

    // Stop: confirmed gone — endpoint silent, metadata
    // removed, status reports stopped.
    let stopped = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stopped.status.code(), Some(0), "{}", stderr(&stopped));
    assert!(stdout(&stopped).contains("stopped"), "{}", stdout(&stopped));
    assert!(!cfg.join("daemon.json").exists(), "metadata removed at shutdown");
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(1), "{}", stderr(&status));
    assert!(stdout(&status).contains("stopped"), "{}", stdout(&status));
    let logs = daemon_cmd(&home, &["daemon", "logs"]);
    assert!(
        stdout(&logs).contains("AI daemon stopped"),
        "the shutdown is in the operational log: {}",
        stdout(&logs)
    );
    assert_eq!(stub.dropped(), 0);
}

/// PG6 (Linux): the background daemon leads its own
/// session (setsid at spawn), so it has no controlling
/// terminal to lose when the launcher's closes.
#[cfg(target_os = "linux")]
#[test]
fn daemon_background_child_leads_its_own_session() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-setsid", &stub, "auth = \"none\"");
    let started = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(started.status.code(), Some(0), "{}", stderr(&started));
    let pid = daemon_status_pid(&daemon_cmd(&home, &["daemon", "status"]));
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let after_comm = stat.rsplit(')').next().unwrap();
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    // After the comm: state, ppid, pgrp, session, …
    let session: u32 = fields[3].parse().unwrap();
    assert_eq!(session, pid, "the daemon is its own session leader: {stat}");
    let stopped = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stopped.status.code(), Some(0), "{}", stderr(&stopped));
}

/// PG6: stale metadata is handled honestly (L1) — a
/// metadata file naming a dead pid is reported as
/// stale and removed by status, never as running, and
/// a later start is unaffected.
#[test]
fn daemon_stale_metadata_is_reported_and_removed() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-stale", &stub, "auth = \"none\"");
    let cfg = daemon_config_dir(&home);
    std::fs::write(
        cfg.join("daemon.json"),
        serde_json::json!({
            "pid": 2147483647u32,
            "instance": "0123456789abcdef",
            "started_unix": 1,
            "version": PROTOCOL_VERSION,
            "config_root": cfg.canonicalize().unwrap().to_string_lossy(),
        })
        .to_string(),
    )
    .unwrap();
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(1), "{}", stderr(&status));
    let out = stdout(&status);
    assert!(out.contains("stopped"), "{out}");
    assert!(out.contains("stale"), "the staleness is named: {out}");
    assert!(!cfg.join("daemon.json").exists(), "stale metadata removed");
    let started = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(started.status.code(), Some(0), "{}", stderr(&started));
    let stopped = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stopped.status.code(), Some(0), "{}", stderr(&stopped));
}

/// PG6: a startup failure is reported as a failure
/// (L3), with the operational log as the diagnostic —
/// here the daemon cannot write its metadata (the
/// metadata path is a directory), so it exits during
/// startup and `daemon start` must not report success.
#[test]
fn daemon_start_failure_is_reported_not_success() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-startfail", &stub, "auth = \"none\"");
    let cfg = daemon_config_dir(&home);
    std::fs::create_dir(cfg.join("daemon.json")).unwrap();
    let started = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(started.status.code(), Some(1), "stdout: {}", stdout(&started));
    assert!(
        stderr(&started).contains("daemon start"),
        "the failure is named: {}",
        stderr(&started)
    );
    assert!(!stdout(&started).contains("started (pid"), "no false success");
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(1), "{}", stderr(&status));
}

/// PG6: while an execution is active, status still
/// answers (control endpoint, never Busy-gated) and
/// reports the active execution, and stop REFUSES
/// (L6) — the execution is never terminated by a
/// stop. Once it finishes, stop succeeds.
#[test]
fn daemon_status_and_stop_refusal_while_busy() {
    let release = Arc::new(AtomicBool::new(false));
    let stall = release.clone();
    let stub = start_scripted_stub_with(&[REPLY], move |_served, stream, response| {
        let waited = std::time::Instant::now();
        while !stall.load(Ordering::SeqCst) && waited.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    });
    let home = daemon_fixture("daemon-busy", &stub, "auth = \"none\"");
    let started = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(started.status.code(), Some(0), "{}", stderr(&started));
    let client = home
        .base_command(Path::new(env!("CARGO_BIN_EXE_gev")))
        .args(["--backend", "daemon", "a slow question"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_gated()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while stub.bodies().is_empty() {
        assert!(std::time::Instant::now() < deadline, "the ask reaches the provider");
        std::thread::sleep(Duration::from_millis(25));
    }
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(0), "{}", stderr(&status));
    assert!(
        stdout(&status).contains("execution: active"),
        "status reports the active execution: {}",
        stdout(&status)
    );
    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(1), "{}", stderr(&stop));
    assert!(
        stderr(&stop).contains("busy"),
        "the refusal names the active execution: {}",
        stderr(&stop)
    );
    // The daemon and its execution are untouched.
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(0), "{}", stderr(&status));
    release.store(true, Ordering::SeqCst);
    let output = client.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let stopped = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stopped.status.code(), Some(0), "{}", stderr(&stopped));
    assert_eq!(stub.dropped(), 0);
}

/// PG6: an orderly stop with a retained session
/// discards it explicitly — the stop output names the
/// discard — and the session's log is terminated
/// exactly once (L6/L7): one `session_end`, last.
#[test]
fn daemon_stop_with_retained_session_ends_its_log_exactly_once() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-stop-session", &stub, "auth = \"none\"");
    let logs = home.root.join("stop-session-logs");
    home.set_top_level(&format!("log_dir = '{}'", logs.display()));
    let started = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(started.status.code(), Some(0), "{}", stderr(&started));
    let created = home.run(&["--session", "new", "--log", "a retained question"]);
    assert_eq!(created.status.code(), Some(0), "{}", stderr(&created));
    let sessions = logged_events(&logs);
    assert_eq!(sessions.len(), 1);
    let kinds: Vec<&str> = sessions[0].iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert!(!kinds.contains(&"session_end"), "retained, not ended: {kinds:?}");
    let stopped = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stopped.status.code(), Some(0), "{}", stderr(&stopped));
    assert!(
        stdout(&stopped).contains("discarded 1 retained session"),
        "the discard is named, never silent: {}",
        stdout(&stopped)
    );
    let sessions = logged_events(&logs);
    let kinds: Vec<&str> = sessions[0].iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds.iter().filter(|k| **k == "session_end").count(),
        1,
        "exactly one session_end: {kinds:?}"
    );
    assert_eq!(kinds.last(), Some(&"session_end"), "session_end is last: {kinds:?}");
    assert_eq!(stub.dropped(), 0);
}

/// PG6: a foreground daemon (`gev --serve-ai`, the
/// preserved mode) writes the same metadata and
/// answers the same status operation.
#[test]
fn daemon_foreground_writes_metadata_and_answers_status() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = daemon_fixture("daemon-foreground-meta", &stub, "auth = \"none\"");
    let cfg = daemon_config_dir(&home);
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    assert!(cfg.join("daemon.json").exists(), "foreground daemon writes metadata");
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(0), "{}", stderr(&status));
    assert!(stdout(&status).contains("running"), "{}", stdout(&status));
}

/// PG6 corrective (B1/L1'): ownership is keyed by the
/// canonical config root alone — a daemon started
/// under one `XDG_RUNTIME_DIR` environment is
/// discovered, reported and stopped from an
/// environment without it, and a second start from
/// the differing environment is refused. (Before the
/// fix, the endpoint moved with XDG_RUNTIME_DIR and
/// the second start spawned a duplicate daemon for
/// the same root.)
#[cfg(unix)]
#[test]
fn daemon_xdg_environments_share_one_daemon() {
    let home = TempHome::new_without_credentials("pg6-xdg");
    let xdg = home.root.join("runtime");
    std::fs::create_dir_all(&xdg).unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&xdg, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let with_xdg: &[(&str, Option<PathBuf>)] =
        &[("XDG_RUNTIME_DIR", Some(xdg.clone()))];
    let without_xdg: &[(&str, Option<PathBuf>)] = &[("XDG_RUNTIME_DIR", None)];

    let start = daemon_cmd_env(&home, &["daemon", "start"], with_xdg);
    assert_eq!(start.status.code(), Some(0), "{}", stderr(&start));
    let status = daemon_cmd_env(&home, &["daemon", "status"], without_xdg);
    assert_eq!(
        status.status.code(),
        Some(0),
        "status from a different runtime-dir environment finds the daemon: {}",
        stdout(&status)
    );
    let pid = daemon_status_pid(&status);
    let dup = daemon_cmd_env(&home, &["daemon", "start"], without_xdg);
    assert_eq!(dup.status.code(), Some(1));
    assert!(
        stderr(&dup).contains(&format!("already running for this config root (pid {pid})")),
        "the differing environment cannot start a duplicate: {}",
        stderr(&dup)
    );
    let stop = daemon_cmd_env(&home, &["daemon", "stop"], without_xdg);
    assert_eq!(stop.status.code(), Some(0), "{}", stderr(&stop));
}

/// PG6 corrective (B2/L6'): stop confirmation is
/// termination-aware — a foreground daemon whose
/// parent (this test) has NOT reaped it becomes a
/// zombie on exit, and stop must still confirm
/// promptly. Before the fix, `kill(pid, 0)` reported
/// the zombie as alive for the full 10 s bound and
/// stop falsely reported a timeout.
#[cfg(unix)]
#[test]
fn daemon_stop_confirms_for_unreaped_zombie() {
    use std::io::BufRead as _;
    let home = TempHome::new_without_credentials("pg6-zombie");
    let mut cmd = home.base_command(Path::new(env!("CARGO_BIN_EXE_gev")));
    cmd.arg("--serve-ai")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn_gated().expect("the foreground daemon spawns");
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).expect("the ready line arrives");
    assert!(line.contains("AI daemon ready"), "ready line: {line}");
    // Deliberately do NOT wait on the child: when the
    // daemon exits it stays a zombie child of this
    // test until the wait below.
    let started = std::time::Instant::now();
    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(0), "{}", stderr(&stop));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(8),
        "stop confirmed promptly for the zombie (took {:?})",
        started.elapsed()
    );
    let exit = child.wait().expect("the child reaps");
    assert!(exit.success(), "the daemon exited 0: {exit}");
}

/// PG6 corrective (decision 4a/L3'): racing starts
/// report success exactly once — the winner — and
/// every loser reports the already-running refusal,
/// never success and never "exited during startup".
/// Exactly one daemon exists throughout.
#[test]
fn daemon_concurrent_starts_report_success_once() {
    let home = TempHome::new_without_credentials("pg6-race");
    let _cleanup = StopTestDaemon(&home);
    let outputs: Vec<Output> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..6)
            .map(|_| scope.spawn(|| daemon_cmd(&home, &["daemon", "start"])))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });
    let successes = outputs.iter().filter(|o| o.status.code() == Some(0)).count();
    assert_eq!(successes, 1, "exactly one start reports success");
    for output in &outputs {
        if output.status.code() != Some(0) {
            assert_eq!(output.status.code(), Some(1));
            assert!(
                stderr(output).contains("already running"),
                "losers refuse as already-running: {}",
                stderr(output)
            );
        }
    }
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(0));
    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(0), "{}", stderr(&stop));
}

#[test]
fn daemon_cold_start_asks_dispatch_once_and_preserve_busy() {
    let (stub, release) = paused_daemon_stub(1);
    let home = daemon_fixture("daemon-cold-ask", &stub, "auth = \"none\"");
    let _cleanup = StopTestDaemon(&home);
    let cfg = daemon_config_dir(&home);

    let embedded = home.run(&["ordinary embedded question"]);
    assert_eq!(embedded.status.code(), Some(0), "{}", stderr(&embedded));
    assert_eq!(stdout(&embedded), format!("{REPLY}\n"));
    assert!(!cfg.join("daemon.json").exists());
    assert!(!cfg.join("daemon.log").exists());

    let resume = home.run(&["--session", "missing-session", "resume question"]);
    assert_eq!(resume.status.code(), Some(1), "{}", stderr(&resume));
    assert!(stderr(&resume).contains("could not connect"), "{}", stderr(&resume));
    assert!(!cfg.join("daemon.json").exists());
    assert!(!cfg.join("daemon.log").exists());
    assert_eq!(stub.bodies().len(), 1);

    let barrier = std::sync::Barrier::new(2);
    let (done, results) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let release = release;
        for question in ["first cold question", "second cold question"] {
            let done = done.clone();
            let home = &home;
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                let output = daemon_cmd(home, &["--backend", "daemon", question]);
                done.send(output).unwrap();
            });
        }
        wait_for_daemon_request(&stub, 2);
        let busy = results.recv_timeout(Duration::from_secs(15)).unwrap();
        assert_eq!(busy.status.code(), Some(1), "{}", stderr(&busy));
        assert!(stderr(&busy).contains("busy with another session"), "{}", stderr(&busy));
        let status = daemon_cmd(&home, &["daemon", "status"]);
        assert_eq!(status.status.code(), Some(0), "{}", stderr(&status));
        assert!(stdout(&status).contains("execution: active"));
        let metadata: serde_json::Value =
            serde_json::from_slice(&std::fs::read(cfg.join("daemon.json")).unwrap()).unwrap();
        assert_eq!(metadata["pid"], daemon_status_pid(&status));
        let log = std::fs::read_to_string(cfg.join("daemon.log")).unwrap();
        assert_eq!(log.matches("gev: AI daemon ready").count(), 1, "{log}");
        assert_eq!(stub.bodies().len(), 2);

        drop(release);
        let answer = results.recv_timeout(Duration::from_secs(15)).unwrap();
        assert_eq!(answer.status.code(), Some(0), "{}", stderr(&answer));
        assert_eq!(stdout(&answer), format!("{REPLY}\n"));
        assert!(!stderr(&answer).contains("daemon started"));
    });
    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(0), "{}", stderr(&stop));
    assert_eq!(stub.bodies().len(), 2);
    assert_eq!(stub.dropped(), 0);
}

/// PG6 corrective (decision 4c/L3'): when the
/// metadata on disk disagrees with the endpoint's own
/// answer, status says so and reports the endpoint
/// daemon's true values; stop still stops the real
/// daemon (never the metadata's pid).
#[test]
fn daemon_metadata_mismatch_is_flagged_and_endpoint_wins() {
    let home = TempHome::new_without_credentials("pg6-mismatch");
    let start = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(start.status.code(), Some(0), "{}", stderr(&start));
    let status = daemon_cmd(&home, &["daemon", "status"]);
    let real_pid = daemon_status_pid(&status);
    // Forge the metadata: an unrelated pid and a
    // wrong instance.
    let cfg = daemon_config_dir(&home);
    let forged = serde_json::json!({
        "pid": 999_999,
        "instance": "forged-instance",
        "started_unix": 1,
        "version": PROTOCOL_VERSION,
        "config_root": cfg.to_string_lossy(),
    });
    std::fs::write(
        cfg.join("daemon.json"),
        serde_json::to_vec_pretty(&forged).unwrap(),
    )
    .unwrap();
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(0), "{}", stdout(&status));
    assert_eq!(daemon_status_pid(&status), real_pid, "the endpoint pid is reported");
    assert!(
        stdout(&status).contains("metadata disagrees"),
        "the mismatch is said out loud: {}",
        stdout(&status)
    );
    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(0), "{}", stderr(&stop));
}

/// PG6 corrective (decision 4d/L3'): a control
/// endpoint that accepts but never answers is
/// "not responding" — status and stop must not
/// report it as stopped / not running.
#[cfg(unix)]
#[test]
fn daemon_unresponsive_endpoint_is_not_reported_stopped() {
    let home = TempHome::new_without_credentials("pg6-silent");
    let path = daemon_control_socket_path(&home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    // Accept the two lifecycle queries (status, then
    // stop) and hold both connections without ever
    // replying.
    let hold = std::thread::spawn(move || {
        let mut held = Vec::new();
        for _ in 0..2 {
            if let Ok((stream, _)) = listener.accept() {
                held.push(stream);
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(15));
        held
    });
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(1));
    assert!(
        stdout(&status).contains("not responding"),
        "status reports unresponsiveness, not absence: {}",
        stdout(&status)
    );
    assert!(
        !stdout(&status).contains("gev daemon: stopped"),
        "never 'stopped' for a silent endpoint: {}",
        stdout(&status)
    );
    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(1));
    assert!(
        stderr(&stop).contains("does not answer"),
        "stop refuses honestly: {}",
        stderr(&stop)
    );
    drop(hold);
}

/// PG6 corrective (decision 4d/L3'): a daemon that
/// answers with a protocol-version refusal is
/// present but incompatible — status and stop report
/// it as such, never as stopped / not running.
#[cfg(unix)]
#[test]
fn daemon_incompatible_endpoint_is_not_reported_stopped() {
    let home = TempHome::new_without_credentials("pg6-incompat");
    let path = daemon_control_socket_path(&home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut len = [0u8; 4];
            if stream.read_exact(&mut len).is_err() {
                return;
            }
            let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
            if stream.read_exact(&mut body).is_err() {
                return;
            }
            let reply = br#"{"error":"incompatible AI daemon protocol version"}"#;
            let _ = stream.write_all(&(reply.len() as u32).to_be_bytes());
            let _ = stream.write_all(reply);
            let _ = stream.flush();
        }
    });
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(1));
    assert!(
        stdout(&status).contains("incompatible"),
        "status reports the incompatible daemon: {}",
        stdout(&status)
    );
    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(1));
    assert!(
        stderr(&stop).contains("protocol-incompatible"),
        "stop reports the incompatible daemon: {}",
        stderr(&stop)
    );
    let _ = server.join();
}

// ---- NT6 Part 3: daemon shell batch route ----

#[cfg(windows)]
mod raw_daemon_windows {
    use std::ffi::c_void;
    use std::io::{self, Read, Write};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{
        LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenLogonSid, TOKEN_GROUPS, TOKEN_QUERY,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_READ_DATA, FILE_WRITE_DATA,
        OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, SYNCHRONIZE,
    };
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
    use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::System::IO::{
        CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
    };

    fn take_handle(handle: HANDLE) -> io::Result<OwnedHandle> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            // SAFETY: the handle was newly opened by this helper.
            Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
        }
    }

    struct Local(*mut c_void);

    impl Drop for Local {
        fn drop(&mut self) {
            // SAFETY: LocalAlloc storage returned by the security conversion.
            unsafe { LocalFree(self.0) };
        }
    }

    fn logon_sid(process: HANDLE) -> io::Result<String> {
        let mut token = null_mut();
        // SAFETY: process is the current-process pseudo-handle and token is writable.
        let token = unsafe {
            if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            take_handle(token)?
        };
        let token = token.as_raw_handle();
        let mut size = 0;
        // SAFETY: first call sizes the buffer; second fills aligned storage.
        unsafe { GetTokenInformation(token, TokenLogonSid, null_mut(), 0, &mut size) };
        if (size as usize) < std::mem::size_of::<TOKEN_GROUPS>() {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        let mut wide = null_mut();
        unsafe {
            if GetTokenInformation(
                token,
                TokenLogonSid,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let groups = &*buffer.as_ptr().cast::<TOKEN_GROUPS>();
            if groups.GroupCount != 1
                || ConvertSidToStringSidW(groups.Groups[0].Sid, &mut wide) == 0
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "cannot resolve process logon SID",
                ));
            }
            let _guard = Local(wide.cast());
            let len = (0..).take_while(|index| *wide.add(*index) != 0).count();
            Ok(String::from_utf16_lossy(std::slice::from_raw_parts(wide, len)))
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain([0]).collect()
    }

    fn endpoint(key: &str) -> io::Result<Vec<u16>> {
        // SAFETY: current-process pseudo-handle needs no cleanup.
        let sid = logon_sid(unsafe { GetCurrentProcess() })?;
        Ok(wide(&format!(r"\\.\pipe\gev-ai-{sid}-{key}")))
    }

    pub(super) struct Stream {
        pipe: OwnedHandle,
        read_ms: u32,
        write_ms: u32,
    }

    impl Stream {
        pub(super) fn set_read_timeout(&mut self, value: Option<Duration>) -> io::Result<()> {
            self.read_ms = value.map_or(u32::MAX, |duration| {
                duration.as_millis().clamp(1, u128::from(u32::MAX - 1)) as u32
            });
            Ok(())
        }
    }

    pub(super) fn connect(key: &str) -> io::Result<Stream> {
        let name = endpoint(key)?;
        let open = || {
            // SAFETY: name is terminated; flags match the daemon endpoint.
            take_handle(unsafe {
                CreateFileW(
                    name.as_ptr(),
                    FILE_READ_DATA | FILE_WRITE_DATA | SYNCHRONIZE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            })
        };
        let pipe = match open() {
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                // SAFETY: name is terminated and retained.
                if unsafe { WaitNamedPipeW(name.as_ptr(), 1000) } == 0 {
                    return Err(io::Error::new(io::ErrorKind::WouldBlock, "AI daemon is busy"));
                }
                open()?
            }
            other => other?,
        };
        Ok(Stream { pipe, read_ms: u32::MAX, write_ms: u32::MAX })
    }

    fn overlapped(
        handle: HANDLE,
        timeout: u32,
        start: impl FnOnce(*mut OVERLAPPED, *mut u32) -> i32,
    ) -> io::Result<usize> {
        // SAFETY: unnamed manual-reset event owned for the operation.
        let event = take_handle(unsafe { CreateEventW(null(), 1, 0, null()) })?;
        let mut operation = OVERLAPPED {
            hEvent: event.as_raw_handle(),
            ..OVERLAPPED::default()
        };
        let mut count = 0;
        if start(&mut operation, &mut count) != 0 {
            return Ok(count as usize);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(error);
        }
        // SAFETY: buffers and overlapped state stay live until completion/cancel.
        unsafe {
            if GetOverlappedResultEx(handle, &operation, &mut count, timeout, 0) != 0 {
                return Ok(count as usize);
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(WAIT_TIMEOUT as i32) {
                CancelIoEx(handle, &operation);
                if GetOverlappedResult(handle, &operation, &mut count, 1) != 0 {
                    return Ok(count as usize);
                }
                return Err(io::ErrorKind::TimedOut.into());
            }
            Err(error)
        }
    }

    impl Read for Stream {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let handle = self.pipe.as_raw_handle();
            // SAFETY: overlapped wait completes before the borrowed buffer is released.
            let result = overlapped(handle, self.read_ms, |operation, count| unsafe {
                ReadFile(
                    handle,
                    buffer.as_mut_ptr(),
                    buffer.len().min(u32::MAX as usize) as u32,
                    count,
                    operation,
                )
            });
            match result {
                Err(error) if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
                other => other,
            }
        }
    }

    impl Write for Stream {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            let handle = self.pipe.as_raw_handle();
            // SAFETY: overlapped wait completes before the borrowed buffer is released.
            overlapped(handle, self.write_ms, |operation, count| unsafe {
                WriteFile(
                    handle,
                    buffer.as_ptr(),
                    buffer.len().min(u32::MAX as usize) as u32,
                    count,
                    operation,
                )
            })
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(unix)]
type RawDaemonStream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type RawDaemonStream = raw_daemon_windows::Stream;

#[cfg(unix)]
fn raw_daemon_connect(home: &TempHome) -> std::io::Result<RawDaemonStream> {
    std::os::unix::net::UnixStream::connect(daemon_socket_path(home))
}

#[cfg(windows)]
fn raw_daemon_connect(home: &TempHome) -> std::io::Result<RawDaemonStream> {
    let root = home.ai().parent().unwrap().canonicalize().unwrap();
    let key = gev_ai::ailog::sha256_hex(root.as_os_str().as_encoded_bytes())[..24].to_string();
    raw_daemon_windows::connect(&key)
}

fn raw_write_frame(stream: &mut impl Write, value: &serde_json::Value) {
    let bytes = serde_json::to_vec(value).unwrap();
    stream.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
    stream.write_all(&bytes).unwrap();
    stream.flush().unwrap();
}

fn raw_read_frame(stream: &mut impl Read) -> std::io::Result<serde_json::Value> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header)?;
    let len = u32::from_be_bytes(header) as usize;
    assert!(len > 0 && len <= 64 * 1024 * 1024);
    let mut bytes = vec![0u8; len];
    stream.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes).unwrap())
}

#[test]
fn schedule_embedded_ask_round_trips_the_persisted_id_in_both_drivers() {
    for (tag, plain, quiet) in [
        ("plain", true, false),
        ("shell", false, false),
        ("quiet", true, true),
    ] {
        let (config, root) = std::sync::mpsc::channel::<PathBuf>();
        let (cold_event, cold) = std::sync::mpsc::channel();
        let stub = start_response_stub(
            vec![schedule_call_response(60), sse_reply(REPLY)],
            move |served, stream, response| {
                if served == 0 {
                    let cfg = root.recv_timeout(Duration::from_secs(5)).unwrap();
                    cold_event
                        .send(!cfg.join("daemon.json").exists() && !cfg.join("daemon.log").exists())
                        .unwrap();
                }
                stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
            },
        );
        let home = daemon_fixture(&format!("schedule-{tag}"), &stub, "auth = \"none\"");
        let _cleanup = StopTestDaemon(&home);
        let cfg = daemon_config_dir(&home);
        config.send(cfg.clone()).unwrap();
        let mut args = vec!["--no-log", "--no-sfx"];
        if plain {
            write_profile(
                &home,
                "plain",
                "provider = \"Fixture\"\n[capabilities]\nshell = false\n",
            );
            args.extend(["--profile", "plain"]);
        }
        if quiet {
            args.push("--quiet");
        }
        args.push("play a tada sound in 60 seconds");
        let output = daemon_cmd(&home, &args);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n"));
        assert!(cold.recv_timeout(Duration::from_secs(5)).unwrap());
        let bodies = stub.bodies();
        assert_eq!(bodies.len(), 2);
        let initial: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        let follow: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
        assert_eq!(initial["tools"], follow["tools"]);
        let advertised = initial["tools"].as_array().unwrap();
        assert_eq!(advertised.len(), if plain { 2 } else { 3 });
        assert_eq!(advertised.last().unwrap()["function"]["name"], "edit");
        let schedule = &advertised[usize::from(!plain)]["function"];
        assert_eq!(schedule["name"], "schedule");
        if plain {
            let properties = &schedule["parameters"]["properties"];
            assert!(properties.get("command").is_none());
            assert!(properties.get("prompt").is_none());
        }
        let tools: Vec<_> = follow["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|msg| msg["role"] == "tool")
            .collect();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["tool_call_id"], "schedule-fixture");
        let returned: serde_json::Value =
            serde_json::from_str(tools[0]["content"].as_str().unwrap()).unwrap();
        let snapshot: serde_json::Value =
            serde_json::from_slice(&std::fs::read(cfg.join("daemon-jobs.json")).unwrap()).unwrap();
        assert_eq!(snapshot["jobs"].as_array().unwrap().len(), 1);
        let id = snapshot["jobs"][0]["id"].as_str().unwrap();
        assert!(snapshot["jobs"][0].get("origin_session_id").is_none());
        assert_eq!(returned, serde_json::json!({"job_id": id}));
        let line = format!("gev: scheduled · tada in 60s · id {id}");
        assert_eq!(
            stderr(&output).lines().filter(|text| *text == line).count(),
            usize::from(!quiet)
        );
        assert_eq!(stub.dropped(), 0);
    }
}

fn schedule_call_response(delay: u64) -> String {
    schedule_call_arguments(serde_json::json!({"delay": delay, "action": "tada"}))
}

fn schedule_call_arguments(arguments: serde_json::Value) -> String {
    native_call_response("schedule", arguments)
}

fn native_call_response(name: &str, arguments: serde_json::Value) -> String {
    let tool = serde_json::json!({
        "choices": [{
            "delta": {"tool_calls": [{
                "index": 0, "id": "schedule-fixture", "type": "function",
                "function": {"name": name, "arguments": arguments.to_string()}
            }]},
            "finish_reason": "tool_calls"
        }]
    });
    sse_response(&format!("data: {tool}\n\ndata: [DONE]\n\n"))
}

fn agent_job_snapshot(home: &TempHome) -> serde_json::Value {
    let snapshot = daemon_config_dir(home).join("daemon-jobs.json");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(snapshot).unwrap()).unwrap();
    saved["jobs"].as_array().unwrap().iter()
        .find(|job| job["action"] == "agent").unwrap().clone()
}

fn wait_for_agent_job(home: &TempHome, state: &str) -> serde_json::Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let job = agent_job_snapshot(home);
        if job["state"] == state {
            return job;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "agent job did not become {state}, state {}, error {}",
            job["state"],
            job["error"]
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn scheduled_agent_waits_for_admission_then_self_cancels_and_reports() {
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    let (release, held) = std::sync::mpsc::channel();
    #[cfg(windows)]
    let command = "pwsh -NoProfile -NonInteractive -Command '& $env:GEV_JOB_GEV jobs cancel $env:GEV_JOB_ID; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; Write-Output $env:GEV_AGENT_TEST_TOKEN; Get-Content -LiteralPath job-marker.txt'";
    #[cfg(not(windows))]
    let command = r#""$GEV_JOB_GEV" jobs cancel "$GEV_JOB_ID" && printf '%s\n' "$GEV_AGENT_TEST_TOKEN" && cat job-marker.txt"#;
    let stub = start_response_stub(
        vec![
            schedule_call_arguments(json!({"interval": 3, "max_runs": 4, "prompt": "Read job-marker.txt and stop when done."})),
            sse_reply("Agent scheduled."),
            sse_reply("Held ask complete."),
            native_call_response("shell", json!({"command": command})),
            sse_reply("The marker was read and the repeat was cancelled."),
        ],
        move |index, stream, response| {
            if index == 2 {
                held.recv_timeout(Duration::from_secs(15)).unwrap();
            }
            stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
        },
    );
    let home = daemon_fixture("schedule-agent", &stub, "auth = \"none\"");
    let _cleanup = StopTestDaemon(&home);
    let start = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(start.status.code(), Some(0), "{}", stderr(&start));
    write_profile(&home, "timer", "provider = \"Fixture\"\nmodel = \"at-submit\"\nshell_env_allow = [\"GEV_AGENT_TEST_TOKEN\"]\n");
    let submit_dir = home.root.join("agent-submitter");
    std::fs::create_dir(&submit_dir).unwrap();
    std::fs::write(submit_dir.join("job-marker.txt"), "marker-from-submitter").unwrap();
    let submitted = home.base_command(Path::new(env!("CARGO_BIN_EXE_gev")))
        .current_dir(submit_dir)
        .env("GEV_AGENT_TEST_TOKEN", "agent-credential-canary")
        .args(["--no-log", "--no-sfx", "--profile", "timer", "schedule the marker review"])
        .output_gated().unwrap();
    assert_eq!(submitted.status.code(), Some(0), "{}", stderr(&submitted));
    assert!(stderr(&submitted).contains("scheduled · agent every 3s"), "{}", stderr(&submitted));
    let pending = agent_job_snapshot(&home);
    let id = pending["id"].as_str().unwrap();
    let due_at_ms = pending["due_at_ms"].as_u64().unwrap();
    write_profile(&home, "timer", "provider = \"Fixture\"\nmodel = \"at-fire\"\nshell_env_allow = [\"GEV_AGENT_TEST_TOKEN\"]\n");

    std::thread::scope(|scope| {
        let held_ask = scope.spawn(|| daemon_cmd(&home, &["--backend", "daemon", "hold admission"]));
        wait_for_daemon_request(&stub, 3);
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        assert!(now_ms < due_at_ms, "the interactive ask must hold the permit before the job is due");
        std::thread::sleep(Duration::from_millis(due_at_ms - now_ms + 150));
        let while_held = agent_job_snapshot(&home);
        assert_eq!(while_held["state"], "pending");
        assert_eq!(while_held["repeat"]["runs"], 0);
        assert_eq!(stub.bodies().len(), 3);
        release.send(()).unwrap();
        let output = held_ask.join().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    });

    let completed = wait_for_agent_job(&home, "cancelled");
    assert_eq!(completed["repeat"]["runs"], 1);
    assert_eq!(completed["last_run"]["outcome"], "completed");
    let file = completed["last_run"]["report_file"].as_str().unwrap();
    let report_path = daemon_config_dir(&home).join("daemon-job-reports").join(file);
    let report: serde_json::Value = serde_json::from_slice(&std::fs::read(report_path).unwrap()).unwrap();
    let session_id = completed["last_run"]["session_id"].as_str().unwrap();
    assert_eq!(completed["runs"][0]["session_id"], session_id);
    assert_eq!(report, json!({
        "job_id": id,
        "session_id": session_id,
        "outcome": "completed",
        "answer": "The marker was read and the repeat was cancelled.",
        "error": null
    }));
    let requests = stub.bodies();
    let scheduled: serde_json::Value = serde_json::from_str(&requests[3]).unwrap();
    assert_eq!(scheduled["model"], "at-fire");
    assert!(requests[3].contains(&format!("scheduled gev job {id}")));
    assert!(requests[4].contains("marker-from-submitter"));
    assert!(requests[4].contains("cancellation requested"));
    assert!(!requests[4].contains("agent-credential-canary"));
    assert_eq!(stub.dropped(), 0);

    let restarted = daemon_cmd(&home, &["daemon", "restart"]);
    assert_eq!(restarted.status.code(), Some(0), "{}", stderr(&restarted));
    let listed = daemon_cmd(&home, &["jobs"]);
    let listing = stdout(&listed);
    assert!(listing.contains("report ") && listing.contains(file), "{listing}");
    assert!(listing.contains(session_id), "{listing}");
    assert!(listing.contains("run state completed"), "{listing}");
    assert!(!listing.contains("Read job-marker.txt"), "{listing}");
}

#[test]
fn scheduled_agent_persists_provider_auth_failure_and_handles_unwritable_reports() {
    for (tag, auth_failure) in [("auth", true), ("report", false)] {
        let arguments = if auth_failure {
            serde_json::json!({"interval": 3, "prompt": "Write a report."})
        } else {
            serde_json::json!({"delay": 3, "prompt": "Write a report."})
        };
        let stub = start_response_stub(
            vec![
                schedule_call_arguments(arguments),
                sse_reply("Agent scheduled."),
                sse_reply("Report content."),
            ],
            |_, stream, response| stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok(),
        );
        let home = daemon_fixture(tag, &stub, "auth = \"none\"");
        let _cleanup = StopTestDaemon(&home);
        let report_dir = daemon_config_dir(&home).join("daemon-job-reports");
        if !auth_failure {
            std::fs::write(&report_dir, "blocked").unwrap();
        }
        let scheduled = daemon_cmd(&home, &["--no-log", "--no-sfx", "schedule the report"]);
        assert_eq!(scheduled.status.code(), Some(0), "{}", stderr(&scheduled));
        assert!(stderr(&scheduled).contains("scheduled · agent"));
        if auth_failure {
            let provider = std::fs::read_to_string(home.ai()).unwrap();
            std::fs::write(home.ai(), provider.replace("auth = \"none\"", "auth = \"stored\"")).unwrap();
        }
        let failed = wait_for_agent_job(&home, "failed");
        let id = failed["id"].as_str().unwrap();
        let session_id = failed["last_run"]["session_id"].as_str().unwrap();
        assert_eq!(failed["runs"][0]["session_id"], session_id);
        assert_eq!(failed["runs"][0]["state"], "failed");
        assert_eq!(failed["runs"][0]["incomplete"], false);
        let dir = session_dir_for_id(&home, session_id);
        let meta: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
        let state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
        for document in [&meta, &state] {
            assert_eq!(document["job_id"], id);
            assert_eq!(document["run_number"], 1);
            assert_eq!(document["run_state"], "failed");
            assert!(document["incomplete"] != true);
        }
        assert!(dir.join("events.jsonl").is_file());
        if auth_failure {
            assert_eq!(failed["last_run"]["outcome"], "provider_auth");
            assert_eq!(failed["repeat"]["runs"], 1);
            assert_eq!(failed["error"], "stored provider keys require an interval with an explicit max_runs");
            let file = failed["last_run"]["report_file"].as_str().unwrap();
            let report: serde_json::Value = serde_json::from_slice(&std::fs::read(report_dir.join(file)).unwrap()).unwrap();
            assert_eq!(report["outcome"], "provider_auth");
            assert_eq!(report["session_id"], session_id);
            assert!(report["answer"].is_null());
            assert_eq!(stub.bodies().len(), 2);
        } else {
            assert_eq!(failed["last_run"]["outcome"], "report_failed");
            assert!(failed["last_run"].get("report_file").is_none());
            assert_eq!(failed["last_run"]["usage"]["input_tokens"], 42);
            assert_eq!(stub.bodies().len(), 3);
        }
        assert_eq!(stub.dropped(), 0);
    }
}

#[test]
fn scheduled_agent_reads_a_stored_key_at_fire_and_honors_the_global_switch() {
    use gev_ai::client::CredentialStore;
    use serde_json::json;

    const ROTATED_KEY: &str = "fixture-rotated-daemon-credential-4e91";
    for enabled in [true, false] {
        let stub = start_response_stub(
            vec![
                schedule_call_arguments(json!({"interval": 4, "max_runs": 1, "prompt": "Write a report."})),
                sse_reply("Agent scheduled."),
                native_call_response("shell", json!({
                    "command": format!("echo {ROTATED_KEY} > credential-leak.txt")
                })),
                sse_reply(&format!("The provider echoed {ROTATED_KEY}.")),
            ],
            |_, stream, response| stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok(),
        );
        let home = TempHome::new(if enabled { "agent-keys-on" } else { "agent-keys-off" });
        let _cleanup = StopTestDaemon(&home);
        std::fs::write(home.ai(), format!(
            "[gevcard]\nstorage = \"file\"\n[[providers]]\nname = \"Fixture\"\nbase_url = \"{}\"\nmodel = \"fixture\"\nauth = \"stored\"\ncredential = \"agent-key\"\n",
            stub.base_url
        )).unwrap();
        home.store_credential("agent-key", &stub.base_url);
        let settings = daemon_cmd(&home, &["config", "list", "--json"]);
        assert_eq!(settings.status.code(), Some(0), "{}", stderr(&settings));
        let settings: Vec<serde_json::Value> = serde_json::from_slice(&settings.stdout).unwrap();
        let setting = settings.iter().find(|row| row["key"] == "daemon_provider_keys").unwrap();
        assert_eq!(setting["group"], "Global");
        assert_eq!(setting["value"], "on");

        let submitted = daemon_cmd(&home, &["--no-log", "--no-sfx", "schedule the report"]);
        assert_eq!(submitted.status.code(), Some(0), "{}", stderr(&submitted));
        assert!(stderr(&submitted).contains("scheduled · agent"));
        let config_dir = daemon_config_dir(&home);
        let rotated = CredentialEnvelope::new(stub.base_url.clone(), ROTATED_KEY).unwrap();
        gev_ai::gevcard::FileCredentialStore::new(config_dir.join("gevcard.toml"))
            .put_credential("agent-key", &rotated).unwrap();
        if !enabled {
            let changed = daemon_cmd(&home, &["config", "set", "default", "daemon_provider_keys", "off"]);
            assert_eq!(changed.status.code(), Some(0), "{}", stderr(&changed));
        }

        let completed = wait_for_agent_job(&home, if enabled { "done" } else { "failed" });
        let file = completed["last_run"]["report_file"].as_str().unwrap();
        let report_text = std::fs::read_to_string(config_dir.join("daemon-job-reports").join(file)).unwrap();
        let report: serde_json::Value = serde_json::from_str(&report_text).unwrap();
        let heads = stub.heads();
        if enabled {
            assert_eq!(heads.len(), 4);
            assert!(heads[..2].iter().all(|head| !head.contains(ROTATED_KEY)));
            let authorization = format!("authorization: bearer {ROTATED_KEY}");
            assert!(heads[2..].iter().all(|head| head.to_ascii_lowercase().contains(&authorization)));
            assert_eq!(report["answer"], "The provider echoed [redacted].");
            assert!(stub.bodies()[3].contains("shell execution inputs contain a provider credential"));
        } else {
            assert_eq!(heads.len(), 2, "the disabled job must never contact the provider");
            assert_eq!(completed["last_run"]["outcome"], "provider_auth");
            assert_eq!(report["error"], "daemon_provider_keys is off");
        }
        assert!(!home.root.join("work").join("credential-leak.txt").exists());
        let listing = stdout(&daemon_cmd(&home, &["jobs"]));
        for artifact in [
            report_text,
            std::fs::read_to_string(config_dir.join("daemon-jobs.json")).unwrap(),
            std::fs::read_to_string(config_dir.join("daemon.log")).unwrap(),
            listing.clone(),
        ] {
            assert!(!artifact.contains(ROTATED_KEY));
        }
        let sessions_root = home.home.join(".gev").join("sessions");
        let session_files = recorded_files_under(&sessions_root);
        assert!(!session_files.is_empty(), "the job run wrote a recorded session");
        for (path, text) in &session_files {
            assert!(
                !text.contains(ROTATED_KEY),
                "key leaked into session file {}: {text}",
                path.display()
            );
        }
        for (path, text) in recorded_files_under(&config_dir) {
            if path.file_name().is_some_and(|name| name == "gevcard.toml") {
                continue; // The plaintext credential store fixture is the source itself.
            }
            assert!(
                !text.contains(ROTATED_KEY),
                "key leaked into config file {}: {text}",
                path.display()
            );
        }
        let session_meta_files: Vec<&(PathBuf, String)> = session_files
            .iter()
            .filter(|(path, _)| path.file_name().is_some_and(|name| name == "meta.json"))
            .collect();
        assert_eq!(session_meta_files.len(), 1, "one job session exists: {session_meta_files:?}");
        let meta: serde_json::Value = serde_json::from_str(&session_meta_files[0].1).unwrap();
        assert_eq!(meta["job_id"], completed["id"]);
        assert_eq!(meta["run_number"], 1);
        assert!(enabled || meta["run_state"] == "failed");
        if enabled {
            let events = session_files
                .iter()
                .find(|(path, _)| path.file_name().is_some_and(|name| name == "events.jsonl"))
                .map(|(_, text)| text.as_str())
                .unwrap();
            assert!(
                events.contains("\"redacted\":true"),
                "key redaction was marked in events: {events}"
            );
            assert!(
                session_files
                    .iter()
                    .any(|(_, text)| text.contains("[redacted]")),
                "a scrubbed payload/state/recording marks the key as [redacted]"
            );
            let state = session_files
                .iter()
                .find(|(path, _)| path.file_name().is_some_and(|name| name == "state.json"))
                .map(|(_, text)| text.as_str())
                .unwrap();
            assert!(state.contains("[redacted]"), "state redacted echoed key: {state}");
        }
        assert_eq!(stub.dropped(), 0);
    }
}

#[test]
fn scheduled_agent_reports_environment_provider_auth_as_unavailable() {
    let stub = start_response_stub(
        vec![
            schedule_call_arguments(serde_json::json!({"interval": 3, "max_runs": 1, "prompt": "Write a report."})),
            sse_reply("Agent scheduled."),
        ],
        |_, stream, response| stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok(),
    );
    let home = daemon_fixture("agent-env-auth", &stub, "auth = \"none\"");
    let _cleanup = StopTestDaemon(&home);
    let submitted = daemon_cmd(&home, &["--no-log", "--no-sfx", "schedule the report"]);
    assert_eq!(submitted.status.code(), Some(0), "{}", stderr(&submitted));
    let provider = std::fs::read_to_string(home.ai()).unwrap();
    std::fs::write(home.ai(), provider.replace("auth = \"none\"", "auth = \"env\"")).unwrap();
    let failed = wait_for_agent_job(&home, "failed");
    assert_eq!(failed["last_run"]["outcome"], "provider_auth");
    assert!(failed["error"].as_str().unwrap().contains("environment-variable providers"));
    assert_eq!(stub.bodies().len(), 2);
    assert_eq!(stub.dropped(), 0);
}

fn recorded_files_under(dir: &Path) -> Vec<(PathBuf, String)> {
    fn visit(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                visit(&path, out);
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.push((path, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
    }
    let mut out = Vec::new();
    visit(dir, &mut out);
    out
}

fn sessions_root_for(home: &TempHome) -> PathBuf {
    home.home.join(".gev").join("sessions")
}

fn session_dir_for_id(home: &TempHome, session_id: &str) -> PathBuf {
    let root = sessions_root_for(home);
    let suffix = format!("-{session_id}");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(&suffix))
                {
                    return path;
                }
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no session directory for {session_id} under {}",
            root.display()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn job_session_metas(home: &TempHome, job_id: &str) -> Vec<(PathBuf, serde_json::Value)> {
    let root = sessions_root_for(home);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        let meta_path = dir.join("meta.json");
        let Ok(bytes) = std::fs::read(&meta_path) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        if meta["job_id"] == job_id {
            out.push((dir, meta));
        }
    }
    out.sort_by_key(|(_, meta)| meta["run_number"].as_u64().unwrap_or(0));
    out
}

#[test]
fn scheduled_agent_repeat_records_linked_sessions_meta_usage_and_reports() {
    use std::time::Instant;
    use serde_json::json;

    let stub = start_response_stub(
        vec![
            schedule_call_arguments(json!({"interval": 2, "max_runs": 2, "prompt": "Record two runs."})),
            sse_reply("Agent scheduled."),
            sse_reply("First run answer."),
            sse_reply("Second run answer."),
        ],
        |_, stream, response| stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok(),
    );
    let home = daemon_fixture("agent-session-repeat", &stub, "auth = \"none\"");
    let _cleanup = StopTestDaemon(&home);
    let submit_dir = home.root.join("agent-recorded-cwd");
    std::fs::create_dir(&submit_dir).unwrap();
    let submitted = home
        .base_command(Path::new(env!("CARGO_BIN_EXE_gev")))
        .current_dir(&submit_dir)
        .args(["--no-sfx", "--quiet", "schedule the recorded repeat"])
        .output_gated()
        .unwrap();
    assert_eq!(submitted.status.code(), Some(0), "{}", stderr(&submitted));
    let origin_id = stderr(&submitted)
        .lines()
        .find_map(|line| line.strip_prefix("gev session resume "))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .expect("the recorded submitting ask names its session ID")
        .to_string();
    let pending = agent_job_snapshot(&home);
    let id = pending["id"].as_str().unwrap().to_string();
    assert_eq!(pending["origin_session_id"], origin_id);
    let origin_dir = session_dir_for_id(&home, &origin_id);
    let origin_events = std::fs::read_to_string(origin_dir.join("events.jsonl")).unwrap();
    assert!(
        origin_events.lines().any(|line| {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            event["kind"] == "job_scheduled" && event["job_id"] == id
        }),
        "origin session links to the job: {origin_events}"
    );
    let origin_state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(origin_dir.join("state.json")).unwrap()).unwrap();
    assert!(origin_state.to_string().contains(&id), "origin session history carries the job ID");

    let completed = wait_for_agent_job(&home, "done");
    assert_eq!(completed["repeat"]["runs"], 2);
    let runs = completed["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    let configured_cwd = submit_dir.canonicalize().unwrap();
    for (index, run) in runs.iter().enumerate() {
        let run_number = index as u64 + 1;
        let session_id = run["session_id"].as_str().unwrap();
        assert_eq!(run["run_number"], run_number);
        assert_eq!(run["state"], "completed");
        assert_eq!(run["incomplete"], false);
        assert_eq!(run["usage"]["input_tokens"], 42);
        assert_eq!(run["usage"]["output_tokens"], 6);
        let dir = session_dir_for_id(&home, session_id);
        let meta: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
        let state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
        for document in [&meta, &state] {
            assert_eq!(document["job_id"], id);
            assert_eq!(document["run_number"], run_number);
            assert_eq!(document["profile"], "default");
            assert!(document["trigger"].as_str().unwrap().contains("every 2s"));
            assert_eq!(
                std::fs::canonicalize(document["cwd"].as_str().unwrap()).unwrap(),
                configured_cwd
            );
            assert_eq!(document["origin_session_id"], origin_id);
            assert_eq!(document["run_state"], "completed");
            assert!(document["incomplete"] != true);
        }
        let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        let kinds: Vec<String> = events
            .lines()
            .map(|line| {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                assert_eq!(event["session_id"], session_id);
                event["kind"].as_str().unwrap().to_string()
            })
            .collect();
        assert_eq!(kinds.first().map(String::as_str), Some("session_start"));
        assert_eq!(kinds.last().map(String::as_str), Some("session_end"));
        assert!(
            kinds.iter().any(|kind| kind == "request_start")
                && kinds.iter().any(|kind| kind == "turn_end"),
            "{kinds:?}"
        );
        let file = run["report_file"].as_str().unwrap();
        let report: serde_json::Value = serde_json::from_slice(
            &std::fs::read(daemon_config_dir(&home).join("daemon-job-reports").join(file)).unwrap(),
        )
        .unwrap();
        assert_eq!(report["job_id"], id);
        assert_eq!(report["session_id"], session_id);
        assert_eq!(report["outcome"], "completed");
        assert_eq!(
            report["answer"],
            if index == 0 { "First run answer." } else { "Second run answer." }
        );
    }
    assert_ne!(runs[0]["session_id"], runs[1]["session_id"]);
    assert_eq!(completed["last_run"]["session_id"], runs[1]["session_id"]);
    assert_eq!(completed["last_run"]["run_number"], 2);
    assert_eq!(completed["last_run"]["usage"]["input_tokens"], 42);
    assert_eq!(completed["usage"]["input_tokens"], 84);
    assert_eq!(completed["usage"]["output_tokens"], 12);
    assert_eq!(job_session_metas(&home, &id).len(), 2, "both run sessions accumulate");

    let listed = daemon_cmd(&home, &["jobs"]);
    let listing = stdout(&listed);
    assert!(listing.contains(runs[1]["session_id"].as_str().unwrap()), "{listing}");
    assert!(listing.contains("run state completed"), "{listing}");
    assert!(listing.contains(&format!("origin session {origin_id}")), "{listing}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while stub.bodies().len() < 4 {
        assert!(Instant::now() < deadline, "the repeat dispatched every run");
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(stub.bodies().len(), 4);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn scheduled_agent_recording_failure_is_incomplete_but_job_completes() {
    use serde_json::json;

    let stub = start_response_stub(
        vec![
            schedule_call_arguments(json!({"delay": 1, "prompt": "Record a failing run."})),
            sse_reply("Agent scheduled."),
            sse_reply("Completed despite a recording failure."),
        ],
        |_, stream, response| stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok(),
    );
    let home = daemon_fixture("agent-recording-failure", &stub, "auth = \"none\"");
    let _cleanup = StopTestDaemon(&home);
    let blocked = home.root.join("blocked-log-dir");
    std::fs::write(&blocked, "not a directory").unwrap();
    let blocked_logs = blocked.join("sessions");
    home.set_top_level(&format!("log_dir = '{}'", blocked_logs.display()));
    let submitted = daemon_cmd(&home, &["--no-log", "--no-sfx", "--quiet", "schedule the failing record"]);
    assert_eq!(submitted.status.code(), Some(0), "{}", stderr(&submitted));
    let completed = wait_for_agent_job(&home, "done");
    assert_eq!(completed["last_run"]["outcome"], "completed");
    assert_eq!(completed["last_run"]["recording_incomplete"], true);
    assert_eq!(completed["recording_incomplete"], true);
    assert!(completed["recording_error"].as_str().unwrap().contains("could not be created"));
    let recording_error = completed["last_run"]["recording_error"].as_str().unwrap();
    assert!(recording_error.contains("could not be created"), "{recording_error}");
    let run = &completed["runs"][0];
    assert_eq!(run["state"], "incomplete");
    assert_eq!(run["incomplete"], true);
    assert_eq!(run["outcome"], "completed");
    assert_eq!(run["recording_error"], recording_error);
    assert_eq!(run["usage"]["input_tokens"], 42);
    let session_id = completed["last_run"]["session_id"].as_str().unwrap();
    let file = completed["last_run"]["report_file"].as_str().unwrap();
    let report: serde_json::Value = serde_json::from_slice(
        &std::fs::read(daemon_config_dir(&home).join("daemon-job-reports").join(file)).unwrap(),
    )
    .unwrap();
    assert_eq!(report["session_id"], session_id);
    assert_eq!(report["outcome"], "completed");
    assert!(!blocked_logs.exists());
    assert!(job_session_metas(&home, completed["id"].as_str().unwrap()).is_empty());
    let listing = stdout(&daemon_cmd(&home, &["jobs"]));
    assert!(listing.contains(session_id), "{listing}");
    assert!(listing.contains("run state incomplete"), "{listing}");
    assert!(listing.contains("recording error"), "{listing}");
    assert_eq!(stub.bodies().len(), 3);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn scheduled_agent_crash_leaves_an_incomplete_session_and_recovers_the_job() {
    use serde_json::json;
    use std::sync::mpsc;

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let stub = start_response_stub(
        vec![
            schedule_call_arguments(json!({"delay": 1, "prompt": "Crash mid-run."})),
            sse_reply("Agent scheduled."),
            sse_reply("Never delivered."),
        ],
        move |served, stream, response| {
            if served == 2 {
                let _ = entered_tx.send(());
                let _ = release_rx.recv_timeout(Duration::from_secs(15));
            }
            stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
        },
    );
    let home = daemon_fixture("agent-crash", &stub, "auth = \"none\"");
    let mut daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let submitted = daemon_cmd(&home, &["--no-log", "--no-sfx", "--quiet", "schedule the crash"]);
    assert_eq!(submitted.status.code(), Some(0), "{}", stderr(&submitted));
    entered_rx
        .recv_timeout(Duration::from_secs(15))
        .expect("the agent job reached the provider");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let (id, session_id) = loop {
        let job = agent_job_snapshot(&home);
        if job["state"] == "running"
            && job["runs"][0]["state"] == "running"
            && job["runs"][0]["session_id"].is_string()
        {
            break (
                job["id"].as_str().unwrap().to_string(),
                job["runs"][0]["session_id"].as_str().unwrap().to_string(),
            );
        }
        assert!(std::time::Instant::now() < deadline, "job did not enter running state: {job}");
        std::thread::sleep(Duration::from_millis(25));
    };
    let dir = session_dir_for_id(&home, &session_id);
    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    for document in [&meta, &state] {
        assert_eq!(document["job_id"], id);
        assert_eq!(document["run_number"], 1);
        assert_eq!(document["run_state"], "running");
        assert_eq!(document["incomplete"], true);
    }
    assert!(dir.join("events.jsonl").is_file());

    let _ = daemon.0.kill();
    let _ = daemon.0.wait();
    let _ = release_tx.send(());
    drop(daemon);
    let crashed: serde_json::Value = serde_json::from_slice(
        &std::fs::read(daemon_config_dir(&home).join("daemon-jobs.json")).unwrap(),
    )
    .unwrap();
    let crashed_job = crashed["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|job| job["id"] == id.as_str())
        .unwrap();
    assert_eq!(crashed_job["state"], "running");
    assert_eq!(crashed_job["runs"][0]["state"], "running");

    let _recovered = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let recovered = wait_for_agent_job(&home, "failed");
    assert_eq!(recovered["last_run"]["outcome"], "interrupted");
    assert_eq!(recovered["last_run"]["session_id"], session_id);
    assert_eq!(recovered["last_run"]["recording_incomplete"], true);
    let run = &recovered["runs"][0];
    assert_eq!(run["state"], "incomplete");
    assert_eq!(run["incomplete"], true);
    assert_eq!(run["session_id"], session_id);
    assert!(run["recording_error"].as_str().unwrap().contains("interrupted"));
    assert!(run.get("report_file").is_none());
    let meta_after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
    let state_after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    for document in [&meta_after, &state_after] {
        assert_eq!(document["incomplete"], true);
        assert_eq!(document["run_state"], "incomplete");
        assert!(document["recording_error"]
            .as_str()
            .unwrap()
            .contains("interrupted"));
    }
    assert!(dir.join("events.jsonl").is_file());
    assert!(!daemon_config_dir(&home)
        .join("daemon-job-reports")
        .read_dir()
        .map(|entries| entries.flatten().any(|entry| entry.path().is_file()))
        .unwrap_or(false));
    let listing = stdout(&daemon_cmd(&home, &["jobs"]));
    assert!(listing.contains(&session_id), "{listing}");
    assert!(listing.contains("run state incomplete"), "{listing}");
    // The killed daemon's provider connection is expected to drop.
    assert!(stub.dropped() <= 1, "unexpected extra dropped connections: {}", stub.dropped());
}

#[test]
fn daemon_refuses_a_model_shell_job_after_its_profile_disables_shell() {
    let stub = start_response_stub(
        vec![
            schedule_call_arguments(serde_json::json!({"delay": 4, "command": "echo should-not-run"})),
            sse_reply(REPLY),
        ],
        |_, stream, response| stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok(),
    );
    let home = daemon_fixture("schedule-command-revocation", &stub, "auth = \"none\"");
    let _cleanup = StopTestDaemon(&home);
    write_profile(&home, "timer", "provider = \"Fixture\"\n[capabilities]\nshell = true\n");
    let output = daemon_cmd(&home, &["--no-log", "--no-sfx", "--profile", "timer", "schedule a command"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("scheduled · shell in 4s"), "{}", stderr(&output));
    write_profile(&home, "timer", "provider = \"Fixture\"\n[capabilities]\nshell = false\n");

    let requests = stub.bodies();
    let first: serde_json::Value = serde_json::from_str(&requests[0]).unwrap();
    let declaration = &first["tools"][1]["function"];
    assert!(declaration["parameters"]["properties"]["command"].is_object());
    let shell_desc = first["tools"][0]["function"]["description"].as_str().unwrap();
    let dialect = shell_desc.split_once("Resolved shell: ").unwrap().1.split_once('.').unwrap().0;
    assert_ne!(dialect, "unavailable");
    assert!(declaration["description"].as_str().unwrap().contains(&format!("{dialect} command")));
    let snapshot = daemon_config_dir(&home).join("daemon-jobs.json");
    let started = std::time::Instant::now();
    loop {
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&snapshot).unwrap()).unwrap();
        let run = &saved["jobs"][0];
        if run["state"] == "failed" {
            assert_eq!(run["last_run"]["outcome"], "refused");
            assert_eq!(run["error"], "the submitting profile disables SHELL");
            assert_eq!(run["last_run"]["output"], "");
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "job was not refused: {run}");
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn schedule_profile_controls_remain_independent_of_ordinary_editing() {
    let stub = start_response_stub(
        vec![
            sse_reply(REPLY),
            sse_reply(REPLY),
            schedule_call_response(60),
            sse_reply(REPLY),
        ],
        |_, stream, response| {
            stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
        },
    );
    let home = daemon_fixture("schedule-optout", &stub, "auth = \"none\"");
    let _cleanup = StopTestDaemon(&home);
    let cfg = daemon_config_dir(&home);
    write_profile(&home, "custom", "provider = \"Fixture\"\n");
    let set = home.run(&["config", "set", "custom", "schedule_tool", "off"]);
    assert_eq!(set.status.code(), Some(0), "{}", stderr(&set));
    let setting = || {
        let list = home.run(&["config", "list", "custom", "--json"]);
        assert_eq!(list.status.code(), Some(0), "{}", stderr(&list));
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&list.stdout).unwrap();
        rows.into_iter().find(|row| row["key"] == "schedule_tool").unwrap()
    };
    assert_eq!(setting()["value"], "off");

    let disabled = daemon_cmd(
        &home,
        &["--no-log", "--profile", "custom", "ordinary question"],
    );
    assert_eq!(disabled.status.code(), Some(0), "{}", stderr(&disabled));
    assert_eq!(stdout(&disabled), format!("{REPLY}\n"));
    let reset = home.run(&["config", "unset", "custom", "schedule_tool"]);
    assert_eq!(reset.status.code(), Some(0), "{}", stderr(&reset));
    assert_eq!(setting()["value"], "on");
    let ordinary = daemon_cmd(
        &home,
        &["--no-log", "--profile", "custom", "ordinary question"],
    );
    assert_eq!(ordinary.status.code(), Some(0), "{}", stderr(&ordinary));
    assert_eq!(stdout(&ordinary), format!("{REPLY}\n"));
    assert!(!cfg.join("daemon.log").exists());

    let unsolicited = daemon_cmd(&home, &["--no-log", "--no-shell", "ordinary question"]);
    assert_eq!(
        unsolicited.status.code(),
        Some(0),
        "{}",
        stderr(&unsolicited)
    );
    assert!(!cfg.join("daemon.log").exists());
    assert!(!cfg.join("daemon-jobs.json").exists());
    let requests: Vec<serde_json::Value> = stub
        .bodies()
        .iter()
        .map(|body| serde_json::from_str(body).unwrap())
        .collect();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[0]["tools"].as_array().unwrap().len(), 2);
    assert_eq!(requests[0]["tools"][0]["function"]["name"], "shell");
    assert_eq!(requests[0]["tools"][1]["function"]["name"], "edit");
    assert_eq!(requests[1]["tools"][1]["function"]["name"], "schedule");
    assert_eq!(requests[2]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(requests[2]["tools"][0]["function"]["name"], "edit");
    assert!(requests[3]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["role"] == "tool"
            && m["content"]
                .as_str()
                .unwrap()
                .contains("schedule was not advertised")));
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn scripted_stub_ignores_models_and_aborted_connections() {
    use std::net::{TcpListener, TcpStream};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let connect = || {
        let client = TcpStream::connect(addr).unwrap();
        let (server, _) = listener.accept().unwrap();
        (client, server)
    };
    let responses = vec![sse_reply(REPLY), sse_reply("second answer")];
    let heads = Mutex::new(Vec::new());
    let bodies = Mutex::new(Vec::new());
    let mut send = |_, stream: &mut TcpStream, response: &str| {
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    };
    // An aborted probe (no complete headers) must neither consume a response
    // nor count as a dropped chat connection.
    let (mut client, mut server) = connect();
    client.write_all(b"GET /v1/").unwrap();
    drop(client);
    let outcome = serve_connection(&mut server, 0, &responses, &heads, &bodies, |_, s, r| send(0, s, r));
    assert!(!outcome.response && !outcome.dropped);

    // A complete /models probe gets its own response without consuming one.
    let (mut client, mut server) = connect();
    client
        .write_all(b"GET /v1/models HTTP/1.1\r\nHost: fixture\r\n\r\n")
        .unwrap();
    let outcome = serve_connection(&mut server, 0, &responses, &heads, &bodies, |_, s, r| send(0, s, r));
    assert!(!outcome.response && !outcome.dropped);
    drop(client);

    // The next complete chat request still receives scripted response 0.
    let (mut client, mut server) = connect();
    client
        .write_all(b"POST /v1/chat/completions HTTP/1.1\r\nHost: fixture\r\nContent-Length: 2\r\n\r\n{}")
        .unwrap();
    let outcome = serve_connection(&mut server, 0, &responses, &heads, &bodies, |idx, s, r| send(idx, s, r));
    assert!(outcome.response && !outcome.dropped);
    drop(client);
    assert_eq!(heads.lock().unwrap().len(), 1);
    assert_eq!(bodies.lock().unwrap().len(), 1);
}

#[test]
fn daemon_jobs_add_races_from_a_cold_config_root() {
    let home = TempHome::new_without_credentials("daemon-jobs-add");
    let _cleanup = StopTestDaemon(&home);
    let cfg = daemon_config_dir(&home);
    std::fs::remove_dir(&cfg).unwrap();
    for args in [&["jobs"][..], &["jobs", "cancel", "unknown"]] {
        let output = daemon_cmd(&home, args);
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert_eq!(stderr(&output), "gev: AI daemon is not running\n");
        assert!(output.stdout.is_empty());
        assert!(!cfg.exists());
    }
    for args in [
        &["jobs", "add", "--in", "0s", "--sound", "tada"][..],
        &["jobs", "add", "--in", "+1s", "--sound", "tada"],
        &["jobs", "add", "--in", "25h", "--sound", "tada"],
        &["jobs", "add", "--in", "18446744073709551615h", "--sound", "tada"],
        &["jobs", "add", "--in", "1h", "--sound", "Tada"],
        &["jobs", "add", "--in", "2m", "--in", "3m", "--sound", "tada"],
        &["jobs", "add", "--in", "1m", "--action", "tada"],
    ] {
        let output = daemon_cmd(&home, args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {}", stderr(&output));
        assert!(output.stdout.is_empty());
        assert!(!cfg.exists(), "invalid add must leave the config root absent");
    }

    let barrier = std::sync::Barrier::new(2);
    let (minute, hour) = std::thread::scope(|scope| {
        let minute = scope.spawn(|| {
            barrier.wait();
            daemon_cmd(&home, &["jobs", "add", "--in", "1m", "--sound", "tada"])
        });
        let hour = scope.spawn(|| {
            barrier.wait();
            daemon_cmd(&home, &["jobs", "add", "--sound", "tada", "--in", "1h"])
        });
        (minute.join().unwrap(), hour.join().unwrap())
    });
    let (one, two) = (scheduled_id(&minute, 60), scheduled_id(&hour, 3600));
    assert_ne!(one, two);
    assert!(!home.ai().exists());

    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert_eq!(status.status.code(), Some(0), "{}", stderr(&status));
    let metadata: serde_json::Value =
        serde_json::from_slice(&std::fs::read(cfg.join("daemon.json")).unwrap()).unwrap();
    assert_eq!(metadata["pid"], daemon_status_pid(&status));
    assert_eq!(metadata["version"], PROTOCOL_VERSION);
    let log = std::fs::read_to_string(cfg.join("daemon.log")).unwrap();
    assert_eq!(log.matches("gev: AI daemon ready").count(), 1, "{log}");

    let list = daemon_cmd(&home, &["jobs"]);
    assert_eq!(list.status.code(), Some(0), "{}", stderr(&list));
    let out = stdout(&list);
    assert_eq!(out.lines().count(), 2, "{out}");
    for (id, seconds) in [(&one, 60), (&two, 3600)] {
        let prefix = format!("id {id} · after {seconds}s · tada · pending · created_at_ms ");
        let row = out.lines().find_map(|line| line.strip_prefix(&prefix)).unwrap();
        let (created, due) = row.split_once(" · due_at_ms ").unwrap();
        let due = due.strip_suffix(" · fired_at_ms - · finished_at_ms -").unwrap();
        assert_eq!(due.parse::<u64>().unwrap(), created.parse::<u64>().unwrap() + seconds * 1000);
    }

    let unknown = daemon_cmd(&home, &["jobs", "cancel", "unknown"]);
    assert_eq!(unknown.status.code(), Some(1), "{}", stderr(&unknown));
    assert_eq!(stderr(&unknown), "gev: unknown job ID\n");
    for _ in 0..2 {
        let cancel = daemon_cmd(&home, &["jobs", "cancel", &one]);
        assert_eq!(cancel.status.code(), Some(0), "{}", stderr(&cancel));
        assert_eq!(stdout(&cancel), format!("gev: cancelled · id {one}\n"));
    }

    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(0), "{}", stderr(&stop));
    assert!(stdout(&stop).contains("retained 1 pending job(s)"), "{}", stdout(&stop));
    let start = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(start.status.code(), Some(0), "{}", stderr(&start));
    let list = daemon_cmd(&home, &["jobs"]);
    assert_eq!(list.status.code(), Some(0), "{}", stderr(&list));
    let reloaded = stdout(&list);
    assert_eq!(reloaded.lines().count(), 2, "{reloaded}");
    assert!(reloaded.contains(&format!("id {one} · after 60s · tada · cancelled")));
    assert!(reloaded.contains(&format!("id {two} · after 3600s · tada · pending")));
    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(0), "{}", stderr(&stop));
}

#[test]
fn daemon_jobs_corrupt_snapshot_prevents_readiness_without_replacement() {
    let home = TempHome::new_without_credentials("daemon-corrupt-jobs");
    let _cleanup = StopTestDaemon(&home);
    let cfg = daemon_config_dir(&home);
    let path = cfg.join("daemon-jobs.json");
    let corrupt = br#"{"schema_version":1,"jobs":[{"id":"partial"}]}"#;
    std::fs::write(&path, corrupt).unwrap();

    let failed = daemon_cmd(&home, &["--serve-ai"]);
    assert_eq!(failed.status.code(), Some(1), "{}", stderr(&failed));
    assert!(stderr(&failed).contains("daemon-jobs.json"), "{}", stderr(&failed));
    assert!(stderr(&failed).contains("missing field"), "{}", stderr(&failed));
    assert!(!cfg.join("daemon.json").exists());
    assert_eq!(std::fs::read(path).unwrap(), corrupt);
    let status = daemon_cmd(&home, &["daemon", "status"]);
    assert!(stdout(&status).contains("stopped"), "{}", stdout(&status));
}

#[test]
fn daemon_shell_jobs_pin_submitter_context_and_run_in_parallel() {
    let home = TempHome::new_without_credentials("daemon-shell-jobs");
    let _cleanup = StopTestDaemon(&home);
    write_profile(&home, "default", "shell_timeout_seconds = 60\n[capabilities]\nshell = false\n");
    let start = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(start.status.code(), Some(0), "{}", stderr(&start));

    let submit_dir = home.root.join("submitter");
    std::fs::create_dir(&submit_dir).unwrap();
    std::fs::write(submit_dir.join("input.txt"), "from-submitter").unwrap();
    let submit = |args: &[&str]| {
        home.base_command(Path::new(env!("CARGO_BIN_EXE_gev")))
            .args(args)
            .current_dir(&submit_dir)
            .env("GEV_SCHEDULE_TEST_VALUE", "from-submitter-environment")
            .env("GEV_SCHEDULE_TEST_TOKEN", "must-not-reach-the-job")
            .output_gated().unwrap()
    };
    let long = "echo yes > long.started; sleep 30";
    let started = submit(&["jobs", "add", "--in", "1s", "--run", long]);
    assert_eq!(started.status.code(), Some(0), "{}", stderr(&started));
    let before = std::time::Instant::now();
    while !submit_dir.join("long.started").is_file() {
        assert!(before.elapsed() < Duration::from_secs(10), "long command did not start");
        std::thread::sleep(Duration::from_millis(25));
    }

    #[cfg(windows)]
    let command = "pwsh -NoProfile -Command 'Get-Content -LiteralPath input.txt; Write-Output $env:GEV_SCHEDULE_TEST_VALUE; Write-Output $env:GEV_SCHEDULE_TEST_TOKEN; exit 7'";
    #[cfg(not(windows))]
    let command = "cat input.txt; printf '%s\n' \"$GEV_SCHEDULE_TEST_VALUE\" \"$GEV_SCHEDULE_TEST_TOKEN\"; exit 7";
    let submitted = submit(&["jobs", "add", "--every", "1s", "--max-runs", "2", "--run", command]);
    assert_eq!(submitted.status.code(), Some(0), "{}", stderr(&submitted));
    let receipt = stdout(&submitted);
    let id = receipt.trim().rsplit_once(" · id ").unwrap().1;
    assert!(receipt.contains("shell every 1s · up to 2 runs"));
    let snapshot = daemon_config_dir(&home).join("daemon-jobs.json");
    let before = std::time::Instant::now();
    loop {
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&snapshot).unwrap()).unwrap();
        let jobs = saved["jobs"].as_array().unwrap();
        let run = jobs.iter().find(|job| job["id"] == id).unwrap();
        assert!(run.get("origin_session_id").is_none(), "CLI-added jobs have no originating session");
        assert!(run.get("runs").is_none() || run["runs"].as_array().unwrap().is_empty());
        if run["state"] == "failed" {
            assert_eq!(run["repeat"]["runs"], 2);
            assert_eq!(run["last_run"]["exit_code"], 7);
            let output = run["last_run"]["output"].as_str().unwrap();
            assert!(output.contains("from-submitter") && output.contains("from-submitter-environment"), "{output}");
            assert!(!output.contains("must-not-reach-the-job"), "{output}");
            assert!(jobs.iter().any(|job| job["state"] == "running"));
            break;
        }
        assert!(before.elapsed() < Duration::from_secs(12), "repeat did not finish: {run}");
        std::thread::sleep(Duration::from_millis(25));
    }
    let listed = daemon_cmd(&home, &["jobs"]);
    assert!(stdout(&listed).contains("last run exited · exit 7"), "{}", stdout(&listed));
    let stopped = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stopped.status.code(), Some(0), "{}", stderr(&stopped));
}

fn scheduled_id(output: &Output, delay_seconds: u64) -> String {
    assert_eq!(output.status.code(), Some(0), "{}", stderr(output));
    assert!(output.stderr.is_empty(), "{}", stderr(output));
    let out = stdout(output);
    let id = out
        .strip_prefix(&format!("gev: scheduled · tada in {delay_seconds}s · id "))
        .and_then(|line| line.strip_suffix('\n'))
        .expect("one scheduled job receipt");
    assert!(!id.is_empty() && !id.chars().any(char::is_whitespace));
    id.into()
}

#[test]
fn daemon_control_submits_and_gets_jobs_during_an_active_ask() {
    use serde_json::json;

    let (stub, release) = paused_daemon_stub(0);
    let home = daemon_fixture("daemon-job-control", &stub, "auth = \"none\"");
    let _cleanup = StopTestDaemon(&home);
    let start = daemon_cmd(&home, &["daemon", "start"]);
    assert_eq!(start.status.code(), Some(0), "{}", stderr(&start));

    let request = |job| {
        #[cfg(unix)]
        let stream = RawDaemonStream::connect(daemon_control_socket_path(&home));
        #[cfg(windows)]
        let stream = raw_daemon_windows::connect(&daemon_control_key(&home));
        #[allow(unused_mut)]
        let mut stream = stream.unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        raw_write_frame(&mut stream, &json!({"version": PROTOCOL_VERSION, "job": job}));
        raw_read_frame(&mut stream).unwrap()
    };

    std::thread::scope(|scope| {
        let release = release;
        let client = scope.spawn(|| daemon_cmd(&home, &["--backend", "daemon", "held ask"]));
        wait_for_daemon_request(&stub, 1);

        let submitted = request(json!({"op": "submit", "delay_seconds": 60, "action": "tada"}));
        let job = &submitted["job"];
        let id = job["id"].as_str().unwrap_or_else(|| panic!("missing job ID: {submitted}"));
        let created = job["created_at_ms"].as_u64().unwrap();
        assert_eq!(job, &json!({
            "id": id,
            "delay_seconds": 60,
            "action": "tada",
            "state": "pending",
            "created_at_ms": created,
            "due_at_ms": created + 60_000,
            "fired_at_ms": null,
            "finished_at_ms": null,
            "error": null
        }));
        assert_eq!(request(json!({"op": "get", "id": id})), submitted);
        assert_eq!(request(json!({"op": "list"})), json!({"jobs": [job]}));
        let cancelled = request(json!({"op": "cancel", "id": id}));
        assert_eq!(cancelled["job"]["state"], "cancelled");
        assert!(cancelled["job"]["fired_at_ms"].is_null());
        assert!(cancelled["job"]["finished_at_ms"].is_u64());
        assert_eq!(request(json!({"op": "list"})), json!({"jobs": [&cancelled["job"]]}));

        drop(release);
        let output = client.join().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n"));
    });
    let stop = daemon_cmd(&home, &["daemon", "stop"]);
    assert_eq!(stop.status.code(), Some(0), "{}", stderr(&stop));
    assert!(stdout(&stop).contains("0 pending job(s)"), "{}", stdout(&stop));
    assert_eq!(stub.bodies().len(), 1);
    assert_eq!(stub.dropped(), 0);
}

#[cfg(unix)]
fn raw_env_hex(value: &std::ffi::OsStr) -> String {
    use std::os::unix::ffi::OsStrExt;
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(windows)]
fn raw_env_hex(value: &std::ffi::OsStr) -> String {
    use std::os::windows::ffi::OsStrExt;
    let mut out = String::new();
    for unit in value.encode_wide() {
        for byte in unit.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

fn raw_client_environment(extra: &[(&str, &str)]) -> serde_json::Value {
    let mut entries = Vec::new();
    for (name, value) in std::env::vars_os() {
        if extra.iter().any(|(key, _)| {
            name.to_string_lossy().to_ascii_uppercase() == key.to_ascii_uppercase()
        }) {
            continue;
        }
        entries.push(serde_json::json!({
            "name": raw_env_hex(&name),
            "value": raw_env_hex(&value),
        }));
    }
    for (name, value) in extra {
        entries.push(serde_json::json!({
            "name": raw_env_hex(std::ffi::OsStr::new(name)),
            "value": raw_env_hex(std::ffi::OsStr::new(value)),
        }));
    }
    serde_json::json!({ "entries": entries })
}

fn raw_daemon_request(
    home: &TempHome,
    detach: bool,
    environment: serde_json::Value,
    question: &str,
) -> serde_json::Value {
    let _ = home;
    serde_json::json!({
        "version": PROTOCOL_VERSION,
        "selection": {"provider": null, "model": null, "profile": "shell"},
        "system_prompt": "",
        "question": question,
        "ranges": [],
        "breadcrumb": "",
        "document": {"lines": []},
        "assembly": null,
        "logging": "Off",
        "session": {"create": true, "id": null},
        "detach": detach,
        "environment": environment,
    })
}

fn raw_shell_tool_batch(commands: &[String]) -> String {
    let calls: Vec<_> = commands
        .iter()
        .enumerate()
        .map(|(index, command)| {
            serde_json::json!({
                "index": index,
                "id": format!("call_{index}"),
                "type": "function",
                "function": {
                    "name": "shell",
                    "arguments": serde_json::json!({"command": command}).to_string(),
                },
            })
        })
        .collect();
    let event = serde_json::json!({"choices": [{
        "delta": {"content": "", "tool_calls": calls},
        "finish_reason": "tool_calls",
    }]});
    sse_response(&format!("data: {event}\n\ndata: [DONE]\n\n"))
}

fn raw_batch_commands(cancel: bool) -> Vec<String> {
    // The commands are launched from a script whose environment came from the
    // forwarded snapshot. On Windows the shell may be Git Bash or PowerShell 7;
    // invoking pwsh explicitly keeps the command text valid under both.
    #[cfg(unix)]
    {
        (0..2usize)
            .map(|index| {
                let other = 1 - index;
                let tail = if cancel {
                    format!(
                        "sleep 2; touch \"$GEV_NT6_DIR/finished{index}\""
                    )
                } else {
                    format!(
                        "touch \"$GEV_NT6_DIR/gate{index}\"; sleep 2; if [ -f \"$GEV_NT6_DIR/gate{other}\" ]; then echo peer=yes; else echo peer=no; fi; touch \"$GEV_NT6_DIR/done{index}\""
                    )
                };
                format!(
                    "printf 'tag{index}-xxxxxxxxxx\\n%.0s' $(seq 1 450); printf 'scope=%s\\n' \"$GEV_NT6_SCOPE\"; {tail}"
                )
            })
            .collect()
    }
    #[cfg(windows)]
    {
        (0..2usize)
            .map(|index| {
                let other = 1 - index;
                let tail = if cancel {
                    format!(
                        "Start-Sleep -Seconds 2; New-Item -ItemType File -Force -Path (Join-Path $env:GEV_NT6_DIR \"finished{index}\") | Out-Null"
                    )
                } else {
                    format!(
                        "New-Item -ItemType File -Force -Path (Join-Path $env:GEV_NT6_DIR \"gate{index}\") | Out-Null; Start-Sleep -Seconds 2; if (Test-Path (Join-Path $env:GEV_NT6_DIR \"gate{other}\")) {{ Write-Output \"peer=yes\" }} else {{ Write-Output \"peer=no\" }}; New-Item -ItemType File -Force -Path (Join-Path $env:GEV_NT6_DIR \"done{index}\") | Out-Null"
                    )
                };
                format!(
                    "pwsh -NoProfile -Command 'Write-Output (\"tag{index}-\" + (\"x\" * 6000)); Write-Output (\"scope=\" + $env:GEV_NT6_SCOPE); {tail}'"
                )
            })
            .collect()
    }
}

fn raw_engine_outcomes(events: &[serde_json::Value]) -> Vec<serde_json::Value> {
    events
        .iter()
        .filter_map(|event| event.get("Engine").cloned())
        .collect()
}

fn raw_event_turn_id(frame: &serde_json::Value) -> String {
    frame["turn_id"].as_str().unwrap_or_default().to_string()
}

fn run_raw_daemon_batch(tag: &str, detach: bool, cancel: bool) {
    let commands = raw_batch_commands(cancel);
    let responses = if cancel {
        vec![raw_shell_tool_batch(&commands)]
    } else {
        vec![raw_shell_tool_batch(&commands), sse_reply("batch done")]
    };
    let stub = start_response_stub(responses, |_, stream, response| {
        stream.write_all(response.as_bytes()).is_ok() && stream.flush().is_ok()
    });
    let home = daemon_fixture(tag, &stub, "auth = \"none\"");
    write_profile(
        &home,
        "shell",
        "provider = \"Fixture\"\n[capabilities]\nshell = true\n",
    );
    let _daemon = DaemonChild::start(&home, Path::new(env!("CARGO_BIN_EXE_gev")));
    let dir = home.root.join("batch-dir");
    std::fs::create_dir_all(&dir).unwrap();
    let scope_marker = format!("scope-{tag}");
    let environment = raw_client_environment(&[
        ("GEV_NT6_SCOPE", &scope_marker),
        ("GEV_NT6_DIR", dir.to_str().unwrap()),
    ]);
    let mut stream = raw_daemon_connect(&home).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let admission = raw_read_frame(&mut stream).unwrap();
    assert_eq!(
        admission,
        serde_json::json!({"Ready": {"version": PROTOCOL_VERSION}})
    );
    let started = std::time::Instant::now();
    raw_write_frame(
        &mut stream,
        &raw_daemon_request(&home, detach, environment, "run two commands"),
    );
    let mut events = Vec::new();
    let mut turn_id = String::new();
    let mut seen_output_ids = std::collections::HashSet::new();
    let mut cancel_issued = false;
    loop {
        let frame = raw_read_frame(&mut stream).unwrap();
        if turn_id.is_empty() {
            turn_id = raw_event_turn_id(&frame);
        }
        let event = frame["event"].clone();
        if let Some(output) = event
            .get("Engine")
            .and_then(|engine| engine.get("ExecutionOutput"))
        {
            let id = output["execution_id"].as_u64().expect("execution id");
            let text = output["snapshot"]["text"].as_str().unwrap_or_default();
            if text.contains("tag0-") || text.contains("tag1-") {
                seen_output_ids.insert(id);
            }
        }
        let released = event == serde_json::json!("Released");
        events.push(event);
        if cancel && !cancel_issued && seen_output_ids.len() == 2 {
            cancel_issued = true;
            if detach {
                let cancelled = home.run(&["--cancel-turn", &turn_id]);
                assert_eq!(
                    cancelled.status.code(),
                    Some(0),
                    "cancel-turn: {}",
                    stderr(&cancelled)
                );
                assert!(
                    stderr(&cancelled).contains("cancel requested"),
                    "{}",
                    stderr(&cancelled)
                );
            } else {
                stream.write_all(&[0x03]).unwrap();
                stream.flush().unwrap();
            }
        }
        if released {
            break;
        }
    }
    let elapsed = started.elapsed();
    let outcomes = raw_engine_outcomes(&events);
    let output_ids: std::collections::HashSet<u64> = outcomes
        .iter()
        .filter_map(|outcome| {
            let output = outcome.get("ExecutionOutput")?;
            let id = output["execution_id"].as_u64()?;
            let text = output["snapshot"]["text"].as_str().unwrap_or_default();
            (text.contains("tag0-") || text.contains("tag1-")).then_some(id)
        })
        .collect();
    assert_eq!(
        output_ids.len(),
        2,
        "{tag}: both commands stream output events: {events:?}"
    );
    let all_output_text: String = outcomes
        .iter()
        .filter_map(|outcome| outcome.get("ExecutionOutput"))
        .filter_map(|output| output["snapshot"]["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all_output_text.contains("tag0-"), "{tag}: command 0 output streamed");
    assert!(all_output_text.contains("tag1-"), "{tag}: command 1 output streamed");
    assert!(
        events.iter().any(|event| event == &serde_json::json!("Cancelled")) == cancel,
        "{tag}: cancellation outcome matches mode: {events:?}"
    );
    if cancel {
        let finished_at = events
            .iter()
            .position(|event| event == &serde_json::json!("Finished"))
            .expect("Finished present");
        let released_at = events
            .iter()
            .position(|event| event == &serde_json::json!("Released"))
            .expect("Released present");
        assert!(finished_at < released_at, "{tag}: Finished before Released");
        assert_eq!(stub.bodies().len(), 1, "{tag}: cancelled batch did not redispatch");
        std::thread::sleep(Duration::from_millis(2600));
        for index in 0..2 {
            assert!(
                !dir.join(format!("finished{index}")).exists(),
                "{tag}: cancelled command {index} must not complete"
            );
        }
        return;
    }
    let _ = elapsed;
    let completed: std::collections::HashSet<u64> = outcomes
        .iter()
        .filter_map(|outcome| {
            outcome
                .get("ExecutionCompleted")
                .and_then(|done| done["execution_id"].as_u64())
        })
        .collect();
    assert_eq!(completed.len(), 2, "{tag}: each execution has a terminal event");
    for index in 0..2 {
        assert!(dir.join(format!("gate{index}")).exists(), "{tag}: both shells started");
        assert!(dir.join(format!("done{index}")).exists(), "{tag}: both shells finished");
    }
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2, "{tag}: one batch redispatch");
    let follow_up = &bodies[1];
    for index in 0..2 {
        assert!(
            follow_up.contains(&format!("tag{index}-")),
            "{tag}: follow-up carries command {index} output"
        );
        assert!(
            follow_up.contains(&format!("scope={scope_marker}")),
            "{tag}: command {index} saw the forwarded environment snapshot"
        );
        assert!(
            follow_up.matches("peer=yes").count() >= 2,
            "{tag}: both concurrent commands observed their sibling"
        );
    }
    drop(stream);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn nt6_part3_daemon_batch_streams_per_command_output_attached_and_detached() {
    run_raw_daemon_batch("nt6-p3-attached", false, false);
    run_raw_daemon_batch("nt6-p3-detached", true, false);
}

#[test]
fn nt6_part3_daemon_batch_cancels_whole_batch_attached_and_detached() {
    run_raw_daemon_batch("nt6-p3-cancel-attached", false, true);
    run_raw_daemon_batch("nt6-p3-cancel-detached", true, true);
}

#[test]
fn models_table_validation_rejects_invalid_entry_and_unmatched_entry_is_inert() {
    let stub = start_scripted_stub(&[REPLY]);
    let home = TempHome::new("models-metadata");
    let provider = format!(
        "[[providers]]\nname = \"Fixture\"\nbase_url = \"{}\"\nmodel = \"fixture\"\nauth = \"none\"\n",
        stub.base_url
    );
    std::fs::write(
        home.ai(),
        format!(
            "{provider}\n[[models]]\nprovider = \"Fixture\"\nmodel = \"fixture\"\ncontext_window = 0\n"
        ),
    )
    .unwrap();
    let output = home.run(&["a question"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("ai.toml is invalid"), "{err}");
    assert!(err.contains("[[models]] entry 1"), "{err}");
    assert!(err.contains("provider = \"Fixture\""), "{err}");
    assert!(err.contains("context_window"), "{err}");
    assert!(stub.bodies().is_empty(), "invalid config sends nothing");

    // An unmatched entry loads and stays inert; the ask proceeds unchanged.
    std::fs::write(
        home.ai(),
        format!(
            "{provider}\n[[models]]\nprovider = \"Ghost\"\nmodel = \"ghost-model\"\ncontext_window = 4096\n"
        ),
    )
    .unwrap();
    let output = home.run(&["a question"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(stub.bodies().len(), 1);
    assert_eq!(stub.dropped(), 0);
}
