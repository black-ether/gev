//! A8h — binary-level tests for `gev -c`: the
//! real binary, driven against a temp config
//! home and a local stub provider, in the same
//! fixture shape as cli_ask.rs.
//!
//! The stub follows the standing blocking-socket
//! discipline (docs/archive/checkpoints/A7B-WINDOWS-FAILURE-RECORD.md): a
//! BLOCKING listener and blocking reads, and a
//! connection that dies before a complete
//! request is read is COUNTED, never silently
//! swallowed. It records request bodies verbatim,
//! so the command prompt is read off the wire.

use gev_ai::client::{AuthMethod, CredentialEnvelope, Provider};
use gev_ai::gevcard::{PlaintextConsent, SetupOutcome};
use gev_ai::manage::{AddDefinition, SelectionHalf};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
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
    bodies: Arc<Mutex<Vec<String>>>,
    dropped: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn json_escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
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
    seen_bodies: &Mutex<Vec<String>>,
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
    lock_unpoisoned(seen_bodies)
        .push(String::from_utf8_lossy(&buf[body_at..body_at + len]).into_owned());
    stream.write_all(chat_response.as_bytes()).is_ok() && stream.flush().is_ok()
}

fn start_stub(reply_text: &str) -> Stub {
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
            if !serve_connection(&mut stream, &chat_response, &seen_heads, &seen_bodies) {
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

    /// The request bodies, verbatim, in arrival
    /// order — what actually reached the provider.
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
        let root = gev_ai::temp::TestDir::new(&format!("gev-a8h-{tag}"));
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

    fn write_file_policy(&self) {
        std::fs::write(self.ai(), "[gevcard]\nstorage = \"file\"\n").unwrap();
    }

    /// The persisted configuration bytes (ai.toml
    /// + state.toml): the statelessness pins
    /// compare them across a `-c` run.
    fn config_bytes(&self) -> Vec<u8> {
        let mut out = std::fs::read(self.ai()).unwrap_or_default();
        out.push(0);
        out.extend(std::fs::read(self.state()).unwrap_or_default());
        out
    }

    fn base_command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gev"));
        cmd.env("HOME", &self.home).env("USERPROFILE", &self.home);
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
        cmd
    }

    /// Run the real `gev` binary with this temp
    /// home, from a neutral working directory
    /// inside the fixture.
    fn run(&self, args: &[&str]) -> Output {
        self.run_with_env(args, &[])
    }

    /// `run`, with extra environment for the child
    /// (the log tests point `GEV_AI_LOG_DIR` into
    /// the fixture home this way).
    fn run_with_env(&self, args: &[&str], extra_env: &[(&str, &Path)]) -> Output {
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut cmd = self.base_command();
        cmd.args(args).current_dir(&workdir);
        for (name, value) in extra_env {
            cmd.env(name, value);
        }
        cmd.output().expect("the gev binary runs")
    }

    /// Run the real `gev` binary with piped stdin:
    /// the bytes are written, the pipe is closed,
    /// and the process runs to its end.
    fn run_stdin(&self, args: &[&str], stdin_bytes: &[u8]) -> Output {
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut cmd = self.base_command();
        cmd.args(args).current_dir(&workdir);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("the gev binary spawns");
        child
            .stdin
            .take()
            .expect("the child's stdin is piped")
            .write_all(stdin_bytes)
            .expect("the pipe accepts the fixture bytes");
        child.wait_with_output().expect("the gev binary finishes")
    }

    /// A command for an arbitrary program under
    /// the fixture's environment (the shell-chain
    /// harness launches its outermost shell this
    /// way; the environment flows down the chain
    /// by inheritance).
    #[cfg(target_os = "linux")]
    fn env_command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.env("HOME", &self.home).env("USERPROFILE", &self.home);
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
        cmd
    }

    /// Run the real `gev` binary as the innermost
    /// process of a chain of shells (outermost
    /// first), so gev's immediate parent is the
    /// innermost shell. Each level runs a script
    /// file whose payload is the next level's
    /// command line, followed by a no-op: the
    /// trailing command defeats the shells'
    /// exec-the-last-command optimisation (the
    /// A8h investigation's harness lesson), so
    /// the payload is forked, never exec'd into.
    /// Linux-only: the harness is POSIX shells —
    /// the Windows parent layer's matrix is
    /// Jojo's manual verification.
    #[cfg(target_os = "linux")]
    fn run_under_shells(
        &self,
        shells: &[&str],
        gev_args: &[&str],
        extra_env: &[(&str, &str)],
    ) -> Output {
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut line = format!("\"{}\"", env!("CARGO_BIN_EXE_gev"));
        for arg in gev_args {
            line.push_str(&format!(" \"{arg}\""));
        }
        let mut outer: Option<(&str, PathBuf)> = None;
        for (i, shell) in shells.iter().enumerate().rev() {
            let script = self.root.join(format!("chain-{i}.sh"));
            std::fs::write(&script, format!("{line}\n:\n")).unwrap();
            outer = Some((shell, script.clone()));
            line = format!("\"{shell}\" \"{}\"", script.display());
        }
        let (program, script) = outer.expect("the chain has at least one shell");
        let mut cmd = self.env_command(program);
        cmd.arg(&script).current_dir(&workdir);
        for (name, value) in extra_env {
            cmd.env(name, value);
        }
        cmd.output().expect("the shell chain runs")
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

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const SECRET: &str = "<redacted>";
const COMMAND: &str = "git log --oneline -5";

/// Add one Stored provider at the stub through
/// the management layer (which also selects it)
/// and store its credential.
fn add_provider(home: &TempHome, stub: &Stub, name: &str, model: &str) {
    let (ai, state) = (home.ai(), home.state());
    let id = gev_ai::manage::generate_credential_id(&ai, &state, name);
    let provider = Provider {
        name: name.to_string(),
        base_url: stub.base_url.clone(),
        model: model.to_string(),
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
}

/// A home whose one Stored provider ("Cli
/// Alpha", model stub/alpha-1) points at the
/// stub, credential stored.
fn stored_home(tag: &str, stub: &Stub) -> TempHome {
    let home = TempHome::new(tag);
    home.write_file_policy();
    add_provider(&home, stub, "Cli Alpha", "stub/alpha-1");
    home
}

// ---- The tests -----------------------------------

#[test]
fn command_generation_prints_the_bare_command() {
    let stub = start_stub(COMMAND);
    let home = stored_home("bare", &stub);
    let before = home.config_bytes();
    let output = home.run(&["-c", "show the last five commits", "--shell", "bash"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    // Stdout is the command and nothing else; the
    // progress line (naming the dialect) is on
    // stderr.
    assert_eq!(stdout(&output), format!("{COMMAND}\n"));
    let err = stderr(&output);
    assert!(err.contains("generating command (bash)"), "stderr: {err}");
    // The wire: the command prompt names the
    // dialect, the instruction is the user
    // message, and the editor's prompt is absent.
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].contains("The user's shell is bash."),
        "the command prompt names the dialect: {}",
        bodies[0]
    );
    assert!(bodies[0].contains("show the last five commits"), "body: {}", bodies[0]);
    assert!(!bodies[0].contains("code-outline viewer"), "body: {}", bodies[0]);
    // Stateless: the run wrote no configuration.
    assert_eq!(home.config_bytes(), before, "a -c run persists nothing");
    assert_eq!(stub.dropped(), 0);
}


#[test]
fn command_generation_excludes_profile_system_prompt_extra() {
    let stub = start_stub(COMMAND);
    let home = stored_home("cmd-profile-extra", &stub);
    let profiles = home.home.join(".config").join("gev").join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("default.toml"),
        "provider = \"Cli Alpha\"\nsystem_prompt_extra = \"PROFILE EXTRA MUST NOT APPEAR\"\n",
    )
    .unwrap();
    let output = home.run(&["-c", "show the last five commits", "--shell", "bash"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    let body: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    let system = body["messages"][0]["content"].as_str().unwrap_or_default();
    assert!(
        !system.contains("PROFILE EXTRA MUST NOT APPEAR"),
        "command generation excludes profile layer 1: {system}"
    );
    assert!(
        system.contains("The user's shell is bash."),
        "the command host prompt is still on the wire: {system}"
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn command_generation_distinguishes_the_powershell_dialects() {
    // Jojo's ruling at binary level: --shell pwsh
    // and --shell powershell produce prompts
    // naming DIFFERENT dialects.
    let stub = start_stub(COMMAND);
    let home = stored_home("dialects", &stub);
    let output = home.run(&["-c", "list files", "--shell", "pwsh"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stderr(&output).contains("generating command (PowerShell 7)"));
    let output = home.run(&["-c", "list files", "--shell", "powershell"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("generating command (Windows PowerShell 5.1)"),
        "stderr: {}",
        stderr(&output)
    );
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[0].contains("The user's shell is PowerShell 7."), "body: {}", bodies[0]);
    assert!(
        !bodies[0].contains("Windows PowerShell 5.1"),
        "the pwsh prompt does not name 5.1: {}",
        bodies[0]
    );
    assert!(
        bodies[1].contains("The user's shell is Windows PowerShell 5.1."),
        "body: {}",
        bodies[1]
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a_fenced_reply_prints_without_the_fence() {
    // The prompt forbids fences; when the model
    // disobeys anyway, the host strips the one
    // surrounding fence and stdout is still the
    // bare command.
    let stub = start_stub("```powershell\nGet-ChildItem -Recurse\n```");
    let home = stored_home("fenced", &stub);
    let output = home.run(&["-c", "list everything below here", "--shell", "pwsh"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "Get-ChildItem -Recurse\n");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a_thinking_reply_prints_only_the_command() {
    // Follow-up 4: reasoning the model leaked
    // into the reply as a think block is stripped
    // before the fence step; stdout is still the
    // bare command and nothing else.
    let stub = start_stub("<think>The user wants the recent commits.</think>\ngit log --oneline -5");
    let home = stored_home("thinkstrip", &stub);
    let output = home.run(&["-c", "show the last five commits", "--shell", "bash"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{COMMAND}\n"));
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn a_think_only_reply_is_a_named_failure() {
    // Follow-up 4: a reply that is only reasoning
    // contains no command. The run fails as a
    // named generation failure — exit 1, stdout
    // EMPTY (not even the bare newline the
    // pre-follow-up code printed), and no success
    // or clipboard claim anywhere.
    let stub = start_stub("<think>pondering the request at length</think>");
    let home = stored_home("thinkonly", &stub);
    let output = home.run(&["-c", "show the last five commits", "--shell", "bash"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "", "a failed generation prints nothing");
    let err = stderr(&output);
    assert!(
        err.contains("gev: the model returned no command"),
        "the failure is named: {err}"
    );
    assert!(!err.contains("copied to clipboard"), "no copy claim: {err}");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn the_generated_command_is_never_executed() {
    // The safety pin: the model's reply IS a
    // command with a filesystem side effect, aimed
    // at the child's working directory. gev prints
    // it — and the file it would create does not
    // exist afterwards, because nothing ran it.
    let stub = start_stub("touch gev-a8h-sentinel.txt");
    let home = stored_home("noexec", &stub);
    let output = home.run(&["-c", "create the sentinel file", "--shell", "bash"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "touch gev-a8h-sentinel.txt\n");
    let sentinel = home.root.join("work").join("gev-a8h-sentinel.txt");
    assert!(
        !sentinel.exists(),
        "the generated command was executed — the sentinel exists"
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn command_form_usage_errors_send_nothing() {
    let stub = start_stub(COMMAND);
    let home = stored_home("usage", &stub);
    // No instruction.
    let output = home.run(&["-c"]);
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    // An unknown shell: the error lists the
    // supported names.
    let output = home.run(&["-c", "anything", "--shell", "tcsh"]);
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("powershell, pwsh, cmd, bash, sh, zsh, fish"),
        "stderr: {}",
        stderr(&output)
    );
    // A second bare token is not a second
    // instruction.
    let output = home.run(&["-c", "one", "two"]);
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    assert!(stub.heads().is_empty(), "usage errors send nothing");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn command_form_refuses_a_piped_document() {
    // v1: piped stdin beside -c is a usage error,
    // not a document. A whitespace-only pipe is no
    // input at all and the generation proceeds.
    let stub = start_stub(COMMAND);
    let home = stored_home("piped", &stub);
    let output = home.run_stdin(&["-c", "summarize"], b"git log output\n");
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("piped stdin does not apply"),
        "stderr: {}",
        stderr(&output)
    );
    assert!(stub.heads().is_empty(), "the refused form sends nothing");
    let output = home.run_stdin(&["-c", "show the last five commits", "--shell", "bash"], b"  \n");
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{COMMAND}\n"));
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn command_overrides_apply_once_and_never_persist() {
    let stub = start_stub(COMMAND);
    let home = TempHome::new("overrides");
    home.write_file_policy();
    // Beta is added first, Alpha second — the
    // management layer selects the last added, so
    // Alpha is the standing pick and Beta is only
    // reachable by override.
    add_provider(&home, &stub, "Cli Beta", "stub/beta-2");
    add_provider(&home, &stub, "Cli Alpha", "stub/alpha-1");
    let before = home.config_bytes();
    let output = home.run(&[
        "-c",
        "list files",
        "--provider",
        "Cli Beta",
        "--model",
        "stub/beta-9",
        "--shell",
        "bash",
    ]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].contains("stub/beta-9"),
        "the override model is on the wire: {}",
        bodies[0]
    );
    assert_eq!(home.config_bytes(), before, "the override persisted nothing");
    // A following plain ask resolves the standing
    // selection again — the override was for one
    // invocation only.
    let output = home.run(&["What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[1].contains("stub/alpha-1"),
        "the standing model is back on the wire: {}",
        bodies[1]
    );
    assert_eq!(stub.dropped(), 0);
}

#[cfg(target_os = "linux")]
#[test]
fn parent_shell_names_the_invoking_shell() {
    // The parent layer, live: gev spawned under
    // real shells reads its immediate parent's
    // exe name. No --shell anywhere — the basis
    // on the progress line must be the parent's.
    let stub = start_stub(COMMAND);
    let home = stored_home("parent", &stub);
    // bash alone: gev's parent is bash.
    let output = home.run_under_shells(&["bash"], &["-c", "list files"], &[]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{COMMAND}\n"));
    assert!(
        stderr(&output).contains("generating command (bash, from parent shell)"),
        "stderr: {}",
        stderr(&output)
    );
    // bash → sh: /bin/sh is dash on this platform,
    // so the parent's exe name is dash and the
    // dialect is sh — the recognition set's dash
    // entry, exercised end to end.
    let output = home.run_under_shells(&["bash", "sh"], &["-c", "list files"], &[]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("generating command (sh, from parent shell)"),
        "stderr: {}",
        stderr(&output)
    );
    // bash → zsh, when the host offers zsh (this
    // sandbox does; a host without it runs the
    // two legs above — availability is probed,
    // never assumed, and the probe is a test
    // harness spawn, not detection).
    if std::process::Command::new("zsh")
        .arg("--version")
        .output()
        .is_ok()
    {
        let output = home.run_under_shells(&["bash", "zsh"], &["-c", "list files"], &[]);
        assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
        assert!(
            stderr(&output).contains("generating command (zsh, from parent shell)"),
            "stderr: {}",
            stderr(&output)
        );
    }
    assert_eq!(stub.dropped(), 0);
}

#[cfg(target_os = "linux")]
#[test]
fn parent_shell_beats_a_contradictory_environment() {
    // The nesting lie at binary level: gev's
    // immediate parent is bash, but its
    // environment claims zsh ($SHELL — the
    // evidence env detection would trust). The
    // parent wins, on the progress line and on
    // the wire.
    let stub = start_stub(COMMAND);
    let home = stored_home("parent-vs-env", &stub);
    let output = home.run_under_shells(
        &["bash"],
        &["-c", "list files"],
        &[("SHELL", "/usr/bin/zsh")],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("generating command (bash, from parent shell)"),
        "stderr: {}",
        stderr(&output)
    );
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].contains("The user's shell is bash."),
        "the wire prompt names the parent's dialect: {}",
        bodies[0]
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn no_clipboard_sequence_reaches_captured_output() {
    // The A8h follow-up-2 copy is terminal-only:
    // captured output (this harness — stdout and
    // stderr both piped) is NOT a terminal, so no
    // OSC 52 sequence and no copy note may appear
    // anywhere, and stdout stays exactly the
    // command. The terminal case is Jojo's manual
    // check (the harness has no PTY).
    let stub = start_stub(COMMAND);
    let home = stored_home("clipboard", &stub);
    let output = home.run(&["-c", "show the last five commits", "--shell", "bash"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{COMMAND}\n"));
    let err = stderr(&output);
    assert!(!err.contains("\x1b]52;"), "no OSC 52 off a terminal: {err:?}");
    assert!(
        !err.contains("copied to clipboard"),
        "no copy note off a terminal: {err}"
    );
    // The piped shape likewise: stdout piped into
    // the harness, the run identical, no sequence.
    let output = home.run_stdin(
        &["-c", "show the last five commits", "--shell", "bash"],
        b"  \n",
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{COMMAND}\n"));
    let err = stderr(&output);
    assert!(!err.contains("\x1b]52;"), "no OSC 52 when piped: {err:?}");
    assert!(!err.contains("copied to clipboard"), "no copy note when piped: {err}");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn command_recording_follows_profile_and_flags() {
    let stub = start_stub(COMMAND);
    let home = stored_home("logging", &stub);
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir(&profiles).unwrap();
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Cli Alpha\"\n[capabilities]\nshell = true\n",
    ).unwrap();
    std::fs::write(
        profiles.join("no-rec.toml"),
        "provider = \"Cli Alpha\"\nrecording = \"off\"\n",
    ).unwrap();
    let logs = home.root.join("logs");
    let count_sessions = || -> usize {
        let mut count = 0;
        let mut stack = if logs.exists() { vec![logs.clone()] } else { Vec::new() };
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("the log tree reads") {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.ends_with("events.jsonl") {
                    count += 1;
                }
            }
        }
        count
    };
    // Default recording is on, independent of shell capability or -c.
    let output = home.run_with_env(
        &["--profile", "research", "-c", "list files", "--shell", "bash"],
        &[("GEV_AI_LOG_DIR", logs.as_path())],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(count_sessions(), 1, "a default -c run records");
    // --no-log overrides the profile default for this invocation.
    let output = home.run_with_env(
        &["--no-log", "--profile", "research", "-c", "list files", "--shell", "bash"],
        &[("GEV_AI_LOG_DIR", logs.as_path())],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(count_sessions(), 1, "--no-log wrote nothing");
    // A profile recording=off suppresses recording; --log forces it on.
    let output = home.run_with_env(
        &["--profile", "no-rec", "-c", "list files", "--shell", "bash"],
        &[("GEV_AI_LOG_DIR", logs.as_path())],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(count_sessions(), 1, "profile recording=off wrote nothing");
    let output = home.run_with_env(
        &["--log", "--profile", "no-rec", "-c", "list files", "--shell", "bash"],
        &[("GEV_AI_LOG_DIR", logs.as_path())],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(count_sessions(), 2, "--log forced recording on");
    assert_eq!(stub.dropped(), 0);
}
