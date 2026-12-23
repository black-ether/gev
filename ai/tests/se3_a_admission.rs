//! SE3-A native reservation-path verification.
//!
//! Native counters and the Windows process anchor are process-global, so
//! every counter/refusal/anchor test runs in a watchdog-bounded helper
//! subprocess (this same test binary re-invoked) to avoid perturbing ordinary
//! parallel tests.

#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use gev_ai::ailog::TargetInfo;
use gev_ai::client::{AiConfig, AiProviders, Capabilities, ChatMessage};
use gev_ai::context::system_content;
use gev_ai::exec::{
    DispatchId, ExecControl, ExecOutcome, ExecScope, ExecutionId, NullSink, PreparedExecRequest,
    ShellExecutor, ShutdownOutcome,
};
use gev_ai::retrieval::{HostDocument, SectionEntry};
use gev_ai::session::{Outcome, SendOutcome, Session};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(any(target_os = "linux", target_os = "macos"))]
use gev_ai::exec::unix_shell::UnixShellExecutor as PlatformExecutor;
#[cfg(windows)]
use gev_ai::exec::WindowsShellExecutor as PlatformExecutor;

const HELPER_ENV: &str = "GEV_SE3A_HELPER";

mod native {
    use super::*;

    #[cfg(unix)]
    mod imp {
        use super::*;
        use gev_ai::exec::unix::test_support;
        use gev_ai::exec::unix_shell::{resolve_unix_shell, ShellSelection};
        use gev_ai::exec::{OutputLimits, RedactionConfig, ResolvedShell};

        pub(crate) fn cwd(dir: &gev_ai::temp::TestDir) -> PathBuf {
            std::fs::canonicalize(dir.path()).expect("canonical cwd")
        }

        fn s(text: &str) -> OsString {
            OsString::from(text)
        }

        pub(crate) fn env() -> Vec<(OsString, OsString)> {
            vec![(s("PATH"), s("/usr/bin:/bin"))]
        }

        pub(crate) fn shell() -> ResolvedShell {
            let environment = env();
            resolve_unix_shell(ShellSelection::Explicit("bash"), &environment)
                .or_else(|_| resolve_unix_shell(ShellSelection::Auto, &environment))
                .expect("a bash or sh must be resolvable on the test host")
        }

        pub(crate) fn scope(cwd: &Path) -> ExecScope {
            ExecScope::new(cwd.to_path_buf(), shell(), env())
        }

        pub(crate) fn request(execution_id: u64, command: &str, cwd: &Path) -> PreparedExecRequest {
            PreparedExecRequest {
                execution_id: ExecutionId(execution_id),
                dispatch_id: DispatchId::mint(),
                command: command.to_string(),
                shell: shell(),
                cwd: cwd.to_path_buf(),
                env: env(),
                timeout: Duration::from_secs(30),
                timeout_clamped: false,
                output_limits: OutputLimits::default(),
                redaction: RedactionConfig::default(),
            }
        }

        pub(crate) fn blocking_command(ready: &Path, release: &Path) -> String {
            format!(
                "printf ready > '{}'; while [ ! -f '{}' ]; do sleep 0.02; done; printf done",
                ready.display(),
                release.display()
            )
        }

        pub(crate) fn marker_command(marker: &Path) -> String {
            format!("touch '{}'", marker.display())
        }

        pub(crate) fn quick_command() -> &'static str {
            "exit 0"
        }

        pub(crate) fn reset_attempts() {
            test_support::reset_fork_attempts();
        }

        pub(crate) fn attempts() -> usize {
            test_support::fork_attempts()
        }
    }

    #[cfg(windows)]
    mod imp {
        use super::*;
        use gev_ai::exec::windows_shell::{
            prepare_shell_and_env, test_support, ShellSelection,
        };
        use gev_ai::exec::{OutputLimits, RedactionConfig, ResolvedShell};

        pub(crate) fn cwd(dir: &gev_ai::temp::TestDir) -> PathBuf {
            dir.path().to_path_buf()
        }

        fn source_env() -> Vec<(OsString, OsString)> {
            let mut env = Vec::new();
            if let Some(path) = std::env::var_os("PATH") {
                env.push((OsString::from("Path"), path));
            }
            if let Some(root) = std::env::var_os("SystemRoot") {
                env.push((OsString::from("SystemRoot"), root));
            }
            env
        }

        fn prepared() -> (ResolvedShell, Vec<(OsString, OsString)>) {
            let prepared = prepare_shell_and_env(
                ShellSelection::Explicit("pwsh"),
                &source_env(),
                &[],
                &[],
            )
            .expect("pwsh must be resolvable on the Windows test host");
            (prepared.shell, prepared.env)
        }

        pub(crate) fn scope(cwd: &Path) -> ExecScope {
            let (shell, env) = prepared();
            ExecScope::new(cwd.to_path_buf(), shell, env)
        }

        pub(crate) fn request(execution_id: u64, command: &str, cwd: &Path) -> PreparedExecRequest {
            let (shell, env) = prepared();
            PreparedExecRequest {
                execution_id: ExecutionId(execution_id),
                dispatch_id: DispatchId::mint(),
                command: command.to_string(),
                shell,
                cwd: cwd.to_path_buf(),
                env,
                timeout: Duration::from_secs(30),
                timeout_clamped: false,
                output_limits: OutputLimits::default(),
                redaction: RedactionConfig::default(),
            }
        }

        pub(crate) fn blocking_command(ready: &Path, release: &Path) -> String {
            format!(
                "$ready = '{}'; $release = '{}'; Set-Content -LiteralPath $ready -Value 'ready'; while (-not (Test-Path -LiteralPath $release)) {{ Start-Sleep -Milliseconds 20 }}; Write-Output 'done'",
                ready.display(),
                release.display()
            )
        }

        pub(crate) fn marker_command(marker: &Path) -> String {
            format!(
                "Set-Content -LiteralPath '{}' -Value 'ran'",
                marker.display()
            )
        }

        pub(crate) fn quick_command() -> &'static str {
            "Write-Output 'ok'"
        }

        pub(crate) fn reset_attempts() {
            test_support::reset_process_creation_attempts();
        }

        pub(crate) fn attempts() -> usize {
            test_support::process_creation_attempts()
        }
    }

    pub(crate) use imp::*;
}

// ---- Blocking HTTP stub (same blocking-socket discipline as se1_shell) ----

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

struct Stub {
    base_url: String,
    dropped: Arc<AtomicUsize>,
}

impl Stub {
    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

fn start_stub(script: Vec<String>) -> Stub {
    scrub_proxy_env();
    let listener = TcpListener::bind("127.0.0.1:0").expect("stub bind");
    let addr = listener.local_addr().expect("stub addr");
    let dropped = Arc::new(AtomicUsize::new(0));
    let drop_counter = dropped.clone();
    std::thread::spawn(move || {
        for response in script {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(_) => {
                    drop_counter.fetch_add(1, Ordering::SeqCst);
                    return;
                }
            };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut body_at = None;
            while body_at.is_none() {
                let n = match stream.read(&mut chunk) {
                    Ok(n) => n,
                    Err(_) => {
                        drop_counter.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                };
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    body_at = Some(pos + 4);
                }
            }
            let Some(body_at) = body_at else {
                drop_counter.fetch_add(1, Ordering::SeqCst);
                continue;
            };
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
                let n = match stream.read(&mut chunk) {
                    Ok(n) => n,
                    Err(_) => {
                        drop_counter.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                };
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            if stream.write_all(response.as_bytes()).is_err() || stream.flush().is_err() {
                drop_counter.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    Stub {
        base_url: format!("http://{addr}/v1"),
        dropped,
    }
}

fn sse_response(events: &[serde_json::Value]) -> String {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn reply_one(text: &str) -> String {
    let events = vec![
        serde_json::json!({"choices": [{"delta": {"content": text}}]}),
        serde_json::json!({"choices": [], "usage": {"prompt_tokens": 10, "completion_tokens": 2}}),
    ];
    sse_response(&events)
}

fn shell_text(body: &str) -> String {
    format!("<:SHELL_Start:>\n{body}\n<:SHELL_End:>")
}

fn shell_json(command: &str) -> String {
    let obj = serde_json::json!({ "command": command });
    shell_text(&serde_json::to_string(&obj).unwrap())
}

fn load_config(dir: &Path, name: &str, base_url: &str) -> AiConfig {
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!(
            "base_url = \"{base_url}\"\nmodel = \"stub/model\"\napi_key_env = \"\"\n"
        ),
    )
    .expect("write stub config");
    let mut cfg = AiProviders::load_from(&path).resolve(None, None);
    cfg.capabilities = Capabilities {
        need: false,
        shell: true,
    };
    cfg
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

fn document_target() -> TargetInfo {
    TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
    }
}

fn send(session: &mut Session, cfg: &AiConfig, question: &str) -> SendOutcome {
    let mut messages = vec![ChatMessage::system(system_content(cfg))];
    messages.extend(session.history().iter().cloned());
    messages.push(ChatMessage::user(question.to_string()));
    session.send(question, messages, &document_target())
}

fn shell_session(cfg: &AiConfig, scope: ExecScope, executor: Arc<dyn ShellExecutor>) -> Session {
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_exec_scope(scope).expect("idle scope attach");
    session.attach_executor(executor).expect("idle executor attach");
    session
}

fn drive_until(
    session: &mut Session,
    doc: &dyn HostDocument,
    mut stop: impl FnMut(&[Outcome]) -> bool,
) -> Vec<Outcome> {
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut out = Vec::new();
    loop {
        out.extend(session.poll(doc));
        if stop(&out) {
            return out;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting; outcomes so far: {out:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_dispatch(
    session: &mut Session,
    doc: &dyn HostDocument,
) -> gev_ai::session::DispatchDescription {
    let batch = drive_until(session, doc, |outcomes| {
        outcomes
            .iter()
            .any(|o| matches!(o, Outcome::AnswerCompleted { .. }))
    });
    assert!(!batch
        .iter()
        .any(|o| matches!(o, Outcome::ExecutionRefused { .. })));
    session.live_dispatch().expect("worker installed")
}

fn wait_turn_end(session: &mut Session, doc: &dyn HostDocument) -> Vec<Outcome> {
    drive_until(session, doc, |outcomes| {
        outcomes.iter().any(|o| matches!(o, Outcome::TurnEnded))
    })
}

fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_ready(path: &Path, timeout: Duration) {
    wait_until(&format!("ready marker {}", path.display()), timeout, || {
        path.exists()
    });
}

// ---- Helper subprocess bodies ----

fn helper_native_admission() {
    let dir = gev_ai::temp::TestDir::new("se3a-native-admission");
    let cwd = native::cwd(&dir);
    let executor = Arc::new(PlatformExecutor::for_embedded_host().expect("embedded bind"));
    native::reset_attempts();

    let ready = cwd.join("ready");
    let release = cwd.join("release");
    let first = native::request(
        1,
        &native::blocking_command(&ready, &release),
        &cwd,
    );
    let first_dispatch = first.dispatch_id;
    let first_executor = executor.clone();
    let first_worker = std::thread::spawn(move || {
        first_executor.execute(first, ExecControl::new(), Arc::new(NullSink))
    });
    wait_ready(&ready, Duration::from_secs(15));
    assert_eq!(
        native::attempts(),
        1,
        "the first native reservation created exactly one process attempt"
    );

    let marker = cwd.join("second-marker");
    let second = native::request(1, &native::marker_command(&marker), &cwd);
    let second_dispatch = second.dispatch_id;
    let before_refusal = native::attempts();
    let refused = executor.execute(second, ExecControl::new(), Arc::new(NullSink));
    assert!(
        matches!(
            &refused.outcome,
            ExecOutcome::SpawnFailed(reason)
                if reason.contains("embedded") && reason.contains("settled")
        ),
        "expected embedded refusal, got {:?}",
        refused.outcome
    );
    assert!(refused.custody_id.is_none());
    assert_eq!(
        native::attempts(),
        before_refusal,
        "refusal must not fork/CreateProcess"
    );
    assert!(!marker.exists(), "refused dispatch must not run");
    assert!(executor
        .custody_status_for_dispatch(second_dispatch)
        .is_none());
    let rows = executor.resources();
    let charged: Vec<_> = rows.iter().filter(|r| r.charged).collect();
    assert_eq!(charged.len(), 1, "{rows:?}");
    assert_eq!(charged[0].report.dispatch_id, first_dispatch);
    assert!(
        matches!(executor.pending_deposit_authorities(), Ok(n) if n > 0),
        "live execution carries a deposit authority"
    );

    std::fs::write(&release, b"go").expect("release first execution");
    let first_result = first_worker.join().expect("first worker");
    assert!(
        matches!(first_result.outcome, ExecOutcome::Exited(0)),
        "{:?}",
        first_result.outcome
    );
    wait_until(
        "first entry disposal",
        Duration::from_secs(10),
        || {
            executor
                .custody_status_for_dispatch(first_dispatch)
                .is_some_and(|r| r.phase == gev_ai::exec::CustodyPhase::Reclaimed)
        },
    );
    let report = executor
        .custody_status_for_dispatch(first_dispatch)
        .expect("first report");
    executor.acknowledge_custody(report.custody_id);
    wait_until(
        "no charged rows after settlement",
        Duration::from_secs(5),
        || executor.resources().iter().all(|r| !r.charged),
    );
    assert_eq!(executor.pending_deposit_authorities(), Ok(0));

    let before_later = native::attempts();
    let later = executor.execute(
        native::request(2, native::quick_command(), &cwd),
        ExecControl::new(),
        Arc::new(NullSink),
    );
    assert!(
        matches!(later.outcome, ExecOutcome::Exited(0)),
        "{:?}",
        later.outcome
    );
    assert_eq!(
        native::attempts(),
        before_later + 1,
        "a later execution after settlement makes exactly one attempt"
    );
    for row in executor.resources() {
        if !row.charged {
            executor.acknowledge_custody(row.report.custody_id);
        }
    }
    assert!(matches!(
        executor.shutdown(Duration::from_secs(2)),
        ShutdownOutcome::Drained
    ));
}

fn helper_two_sessions() {
    scrub_proxy_env();
    let dir = gev_ai::temp::TestDir::new("se3a-two-sessions");
    let cwd = native::cwd(&dir);
    let executor = Arc::new(PlatformExecutor::for_embedded_host().expect("embedded bind"));
    native::reset_attempts();

    let ready = cwd.join("ready");
    let release = cwd.join("release");
    let second_marker = cwd.join("second-marker");
    let first_command = native::blocking_command(&ready, &release);
    let second_command = native::marker_command(&second_marker);

    let stub1 = start_stub(vec![
        reply_one(&shell_json(&first_command)),
        reply_one("done1"),
    ]);
    let stub2 = start_stub(vec![
        reply_one(&shell_json(&second_command)),
        reply_one("done2"),
    ]);
    let cfg1 = load_config(cwd.as_path(), "ai1.toml", &stub1.base_url);
    let cfg2 = load_config(cwd.as_path(), "ai2.toml", &stub2.base_url);
    let attached: Arc<dyn ShellExecutor> = executor.clone();
    let mut session1 = shell_session(&cfg1, native::scope(&cwd), attached.clone());
    let mut session2 = shell_session(&cfg2, native::scope(&cwd), attached);
    let doc = EmptyDoc;

    assert!(matches!(
        send(&mut session1, &cfg1, "first"),
        SendOutcome::Dispatched
    ));
    let first = wait_dispatch(&mut session1, &doc);
    let first_id = first.execution_id;
    assert_eq!(first_id, ExecutionId(1), "first Session mints ExecutionId(1)");
    wait_ready(&ready, Duration::from_secs(15));
    assert_eq!(native::attempts(), 1);

    assert!(matches!(
        send(&mut session2, &cfg2, "second"),
        SendOutcome::Dispatched
    ));
    let second = wait_dispatch(&mut session2, &doc);
    assert_ne!(first.dispatch_id, second.dispatch_id);
    let second_id = second.execution_id;
    assert_eq!(
        second_id,
        ExecutionId(1),
        "second Session locally mints the same ExecutionId(1)"
    );
    let second_outcomes = wait_turn_end(&mut session2, &doc);
    assert!(
        second_outcomes.iter().any(|o| matches!(
            o,
            Outcome::ExecutionCompleted { execution_id, result }
                if *execution_id == ExecutionId(1)
                    && result.outcome == "spawn_failed"
                    && result
                        .reason
                        .as_deref()
                        .is_some_and(|reason| reason.contains("embedded"))
        )),
        "{second_outcomes:?}"
    );
    assert_eq!(
        native::attempts(),
        1,
        "second Session refused before a second native creation"
    );
    assert!(!second_marker.exists(), "second Session command never ran");
    let charged: Vec<_> = executor
        .resources()
        .into_iter()
        .filter(|r| r.charged)
        .collect();
    assert_eq!(charged.len(), 1, "{charged:?}");

    std::fs::write(&release, b"go").expect("release first session execution");
    let first_outcomes = wait_turn_end(&mut session1, &doc);
    assert!(
        first_outcomes.iter().any(|o| matches!(
            o,
            Outcome::ExecutionCompleted { execution_id, result }
                if *execution_id == ExecutionId(1)
                    && result.outcome == "exited"
                    && result.exit_code == Some(0)
        )),
        "{first_outcomes:?}"
    );
    wait_until(
        "first Session settlement",
        Duration::from_secs(10),
        || executor.resources().iter().all(|r| !r.charged),
    );
    assert_eq!(executor.pending_deposit_authorities(), Ok(0));
    for row in executor.resources() {
        if !row.charged {
            executor.acknowledge_custody(row.report.custody_id);
        }
    }

    let before_third = native::attempts();
    let third_req = native::request(3, native::quick_command(), &cwd);
    let third_dispatch = third_req.dispatch_id;
    let third = executor.execute(third_req, ExecControl::new(), Arc::new(NullSink));
    assert!(
        matches!(third.outcome, ExecOutcome::Exited(0)),
        "admission reopens after settlement: {:?}",
        third.outcome
    );
    assert_eq!(native::attempts(), before_third + 1);
    wait_until(
        "third report",
        Duration::from_secs(10),
        || {
            executor
                .custody_status_for_dispatch(third_dispatch)
                .is_some_and(|r| r.phase == gev_ai::exec::CustodyPhase::Reclaimed)
        },
    );
    let third_report = executor
        .custody_status_for_dispatch(third_dispatch)
        .expect("third report");
    executor.acknowledge_custody(third_report.custody_id);
    assert_eq!(stub1.dropped(), 0, "stub1 dropped connections");
    assert_eq!(stub2.dropped(), 0, "stub2 dropped connections");
    assert!(matches!(
        executor.shutdown(Duration::from_secs(2)),
        ShutdownOutcome::Drained
    ));
}

#[cfg(windows)]
fn helper_windows_anchor() {
    use gev_ai::exec::WindowsShellExecutor;

    let dir = gev_ai::temp::TestDir::new("se3a-windows-anchor");
    let cwd = native::cwd(&dir);
    native::reset_attempts();
    let bound = WindowsShellExecutor::for_embedded_host().expect("first bind");
    assert!(
        WindowsShellExecutor::for_embedded_host().is_err(),
        "second bind must be refused"
    );
    let old = WindowsShellExecutor::new();
    let recreated = WindowsShellExecutor::new();
    let marker = cwd.join("unbound-marker");
    for executor in [&old, &recreated] {
        let request = native::request(1, &native::marker_command(&marker), &cwd);
        let result = executor.execute(request, ExecControl::new(), Arc::new(NullSink));
        assert!(
            matches!(
                &result.outcome,
                ExecOutcome::SpawnFailed(reason)
                    if reason.contains("unbound") && reason.contains("embedded")
            ),
            "{:?}",
            result.outcome
        );
        assert!(result.custody_id.is_none());
    }
    assert_eq!(native::attempts(), 0, "unbound facades must not create a process");
    assert!(!marker.exists());
    assert!(bound.resources().is_empty());
    assert!(old.resources().is_empty());
    assert!(recreated.resources().is_empty());

    assert!(matches!(
        old.shutdown(Duration::from_secs(2)),
        ShutdownOutcome::Drained
    ));
    native::reset_attempts();
    for executor in [&bound, &old, &recreated] {
        let request = native::request(2, native::quick_command(), &cwd);
        let result = executor.execute(request, ExecControl::new(), Arc::new(NullSink));
        assert!(
            matches!(
                &result.outcome,
                ExecOutcome::SpawnFailed(reason) if reason.contains("shut down")
            ),
            "{:?}",
            result.outcome
        );
    }
    assert_eq!(native::attempts(), 0, "closed core must not create a process");
    assert!(WindowsShellExecutor::for_embedded_host().is_err());
}

#[test]
fn se3a_helper() {
    let Ok(mode) = std::env::var(HELPER_ENV) else {
        return;
    };
    match mode.as_str() {
        "native_admission" => helper_native_admission(),
        "two_sessions" => helper_two_sessions(),
        #[cfg(windows)]
        "windows_anchor" => helper_windows_anchor(),
        other => panic!("unknown SE3-A helper mode: {other}"),
    }
    println!("se3a-helper-{mode}-ok");
}

// ---- Watchdog-bounded parent tests ----

fn run_helper_with_watchdog(mode: &str, timeout: Duration) {
    let exe = std::env::current_exe().expect("test binary path");
    let mut child = Command::new(&exe)
        .args([
            "--exact",
            "se3a_helper",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HELPER_ENV, mode)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("SE3-A helper spawns");
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    loop {
        match child.try_wait().expect("helper status") {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                timed_out = true;
                let _ = child.kill();
                break;
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    let output = child.wait_with_output().expect("helper output");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if timed_out {
        panic!(
            "watchdog: helper `{mode}` exceeded {timeout:?}\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }
    assert!(
        output.status.success(),
        "helper `{mode}` failed with {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
}

#[test]
fn se3_a_native_admission_refuses_before_process_creation_and_reuses_after_settlement() {
    run_helper_with_watchdog("native_admission", Duration::from_secs(35));
}

#[test]
fn se3_a_two_sessions_with_equal_execution_ids_refuse_second_native_creation() {
    run_helper_with_watchdog("two_sessions", Duration::from_secs(50));
}

#[cfg(windows)]
#[test]
fn se3_a_windows_anchor_rejects_old_recreated_rebound_and_closed_handles() {
    run_helper_with_watchdog("windows_anchor", Duration::from_secs(35));
}
