//! Shared by the CLI test build and the self-spawning integration harness.
use super::*;
use crate::recording::Setting;
use gev_ai::client::{AiConfig, AuthMethod};
use gev_ai::exec::shutdown_probe::{Probe, Stage};
use gev_ai::exec::{CustodyId, ExecScope, ShutdownOutcome};
use gev_ai::session::{AnswerDisposition, Session};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

fn config(case: &str) -> AiConfig {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut cfg = AiConfig::default();
    cfg.base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    cfg.capabilities.shell = true;
    cfg.auth = AuthMethod::None;
    cfg.context_window = Some(1_000_000);
    cfg.api_key_env.clear();
    if case == "send" {
        cfg.model.clear();
    }
    if case == "retry" {
        cfg.auth = AuthMethod::Env;
        cfg.api_key_env = "GEV_FIXTURE_TOKEN".into();
    }
    let native = matches!(
        case,
        "native" | "d2_transfer" | "queued" | "before" | "interrupt" | "emitter" | "panic"
    );
    let error = case == "provider";
    let stalled = matches!(case, "timeout" | "disconnect" | "stop");
    let rounds = if case == "d2_transfer" { 1 } else { 2 };
    let fixture = std::env::var_os("GEV_D3_FIXTURE").map(PathBuf::from);
    std::thread::spawn(move || {
        for n in 0..rounds {
            let (mut stream, _) = listener.accept().unwrap();
            let mut input = BufReader::new(&stream);
            let mut length = 0;
            loop {
                let mut line = String::new();
                if input.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut request = vec![0; length];
            if input.read_exact(&mut request).is_err() {
                return;
            }
            if let Some(dir) = &fixture {
                std::fs::write(dir.join(format!("request-{n}.json")), request).unwrap();
            }
            if stalled {
                let _ = input.read(&mut [0]);
                return;
            }
            let event = if native && n == 0 {
                let command = if fixture.is_some() {
                    #[cfg(unix)]
                    { "printf 'ran\\n' >> execution-marker; exit 7" }
                    #[cfg(windows)]
                    { "Add-Content -LiteralPath execution-marker -Value ran; exit 7" }
                } else {
                    "exit 7"
                };
                serde_json::json!({"choices": [{
                    "delta": {"tool_calls": [{
                        "index": 0, "id": "call_fixture", "type": "function",
                        "function": {"name": "shell", "arguments": serde_json::json!({"command": command}).to_string()},
                    }]},
                    "finish_reason": "tool_calls",
                }]})
            } else {
                serde_json::json!({"choices":[{"delta":{"content":"answer"}, "finish_reason": "stop"}]})
            };
            let body = format!("data: {event}\n\ndata: [DONE]\n\n");
            let status = if error { "400 Bad Request" } else { "200 OK" };
            let _ = write!(stream,"HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    cfg
}

fn scope() -> ExecScope {
    #[cfg(unix)]
    {
        use gev_ai::exec::{ExecDialect, ResolvedShell};
        ExecScope::new(
            std::env::current_dir().unwrap(),
            ResolvedShell {
                dialect: ExecDialect::Sh,
                executable: "/bin/sh".into(),
            },
            vec![("PATH".into(), "/usr/bin:/bin".into())],
        )
    }
    #[cfg(windows)]
    {
        use gev_ai::exec::windows_shell::{prepare_shell_and_env, ShellSelection};
        let env = ["Path", "SystemRoot"].map(|key| (key.into(), std::env::var_os(key).unwrap()));
        let p = prepare_shell_and_env(ShellSelection::Explicit("pwsh"), &env, &[], &[]).unwrap();
        ExecScope::new(std::env::current_dir().unwrap(), p.shell, p.env)
    }
}

fn probe(owner: &EmbeddedOwner) -> impl Probe + Send + 'static {
    #[cfg(unix)]
    {
        owner.executor.as_ref().unwrap().registry().shutdown_probe()
    }
    #[cfg(windows)]
    {
        owner.executor.as_ref().unwrap().shutdown_probe()
    }
}

fn watchdog(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::yield_now();
    }
}

fn watchdog_until(mut ready: impl FnMut() -> bool, deadline: Duration, waiting: &str) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < deadline,
            "timed out after {deadline:?} waiting for {waiting}"
        );
        std::thread::yield_now();
    }
}

fn recording_rows(root: &Path) -> Vec<serde_json::Value> {
    std::fs::read_dir(root).into_iter().flatten().flatten()
        .filter_map(|entry| std::fs::read(entry.path().join("events.jsonl")).ok())
        .flat_map(|bytes| {
            bytes.split_inclusive(|byte| *byte == b'\n')
                .take_while(|line| line.ends_with(b"\n"))
                .map(|line| serde_json::from_slice(line).unwrap())
                .collect::<Vec<_>>()
        }).collect()
}

fn assert_closed(executor: &PlatformExecutor) {
    use gev_ai::exec::{
        DispatchId, ExecControl, ExecOutcome, ExecutionId, NullSink, PreparedExecRequest,
    };
    let s = scope();
    let r = executor.execute(
        PreparedExecRequest {
            command: "exit 0".into(),
            shell: s.shell,
            env: s.env,
            cwd: s.base_cwd,
            execution_id: ExecutionId(101),
            dispatch_id: DispatchId::mint(),
            timeout: Duration::from_secs(2),
            timeout_clamped: false,
            output_limits: Default::default(),
            spill: None,
        },
        ExecControl::new(),
        Arc::new(NullSink),
    );
    assert!(
        matches!(&r.outcome, ExecOutcome::SpawnFailed(reason) if reason.contains("shut down")),
        "{:?}",
        r.outcome
    );
}

pub(crate) fn child(case: &str, outstanding: bool) -> i32 {
    use gev_ai::ailog::{RecordingFault, RecordingStatus::*};
    let stop = AtomicBool::new(false);
    let sink = diagnostics::Diagnostics::stderr().unwrap();
    let cfg = config(case);
    let fixture = std::env::var_os("GEV_D3_FIXTURE").map(PathBuf::from);
    let mode = std::env::var("GEV_D3_LOG_MODE").unwrap_or_default();
    let root = fixture.as_ref().map(|p| p.join("logs"));
    if mode == "uncreatable" {
        std::fs::write(root.as_ref().unwrap(), b"blocked").unwrap();
    }
    let log_env = |name: &str| {
        (name == "GEV_AI_LOG_DIR")
            .then(|| root.as_ref().unwrap().as_os_str().to_owned())
    };
    let logging = match (case, mode.as_str()) {
        ("logger", _) => Setting::resolve(&cfg, gev_ai::context::HostPromptKind::Cli, true, false, Some(""), &|_| None),
        (_, "" | "off") => Setting::Off,
        _ => Setting::resolve(&cfg, gev_ai::context::HostPromptKind::Cli, false, false, None, &log_env),
    };
    let mut owner = EmbeddedOwner::bind(cfg, None, "", logging).unwrap();
    let mut writer_gate = None;
    if let Some(point) = mode.strip_prefix("stall-") {
        let (fault, entered, release) = RecordingFault::paused(point);
        owner.driver.set_recording_fault(fault);
        writer_gate = Some((entered, release));
    } else {
        let fault = match mode.as_str() {
            "sidecar" => Some(RecordingFault::failed("sidecar")),
            "torn" => Some(RecordingFault::torn("request_start")),
            "flush" => Some(RecordingFault::failed("flush")),
            _ => None,
        };
        if let Some(fault) = fault {
            owner.driver.set_recording_fault(fault);
        }
    }
    let executor = owner.executor.clone().unwrap();
    let core = probe(&owner);
    if case == "partial" {
        // Losing the only watch leaves a B2 root on this exact Arc. The
        // real attachment refuses it, so shutdown must be direct.
        let mut lost = Session::new();
        lost.attach_executor(executor.clone()).unwrap();
        lost.transfer_unconfirmed_fixture(Some(CustodyId(91)));
        drop(lost);
        watchdog(|| owner.failures().iter().any(|r| !r.in_flight));
    }
    let mut entered = false;
    let mut observed = false;
    let mut release = None;
    let mut held = None;
    let mut native_start = None;
    let completion = owner.run_bound(&stop, Some(sink), |owner| {
        entered = true;
        if case == "partial" {
            unreachable!();
        }
        if case == "setup" {
            observed = true;
            if outstanding {
                core.stage(Stage::Failed)();
            }
            return Err("post-bind setup");
        }
        if matches!(case, "missing" | "no-row") {
            owner
                .driver
                .test_session()
                .transfer_unconfirmed_fixture((case == "missing").then_some(CustodyId(92)));
            observed = true;
            return Err("handoff");
        }
        let stage = match case {
            "running" => Some(Stage::Running),
            "fault" => Some(Stage::Fault),
            "evicted" => Some(Stage::Evicted),
            "disposing" => Some(Stage::Disposing),
            "delegation" => Some(Stage::Panic),
            _ => None,
        };
        if let Some(stage) = stage {
            held = Some(core.stage(stage));
            observed = true;
            return Err("fixture");
        }
        owner.driver.attach_exec_scope(scope()).unwrap();
        let mut sent = None;
        if matches!(case, "before" | "queued") {
            let (tx, gate) = mpsc::channel();
            if case == "before" {
                owner.driver.gate_next_worker(gate);
                release = Some(tx);
            } else {
                let (ready, rx) = mpsc::channel();
                sent = Some(rx);
                owner.driver.test_session().gate_worker_return(ready, gate);
                let closed = probe(owner);
                std::thread::spawn(move || {
                    watchdog(|| closed.closed());
                    tx.send(()).unwrap();
                });
            }
        }
        if case == "native" && mode == "healthy" {
            let (tx, gate) = mpsc::channel();
            owner.driver.gate_next_worker(gate);
            native_start = Some(tx);
        }
        if case == "timeout" {
            owner.driver.timeout = Some(Duration::ZERO);
        }
        if case == "disconnect" {
            owner.driver.disconnect = true;
        }
        let message = if case == "retry" {
            "x".repeat(100_000)
        } else {
            "question".into()
        };
        let target = gev_ai::ailog::TargetInfo {
            kind: "document",
            ranges: vec![],
            breadcrumb: String::new(),
        };
        let mut armed = false;
        owner.drive(
            0,
            "question",
            message,
            &target,
            &stop,
            |_, event| {
                match event {
                    Event::Dispatched if case == "stop" => {
                        stop.store(true, Ordering::SeqCst);
                        stop.store(true, Ordering::SeqCst);
                    }
                    Event::Diagnostic(_) if case == "retry" => {
                        std::env::remove_var("GEV_FIXTURE_TOKEN");
                        armed = true;
                    }
                    Event::Failed(_) if case == "send" || (case == "retry" && armed) => {
                        observed = true
                    }
                    Event::TimedOut if case == "timeout" => observed = true,
                    Event::Cancelled if matches!(case, "interrupt" | "stop") => observed = true,
                    Event::Engine(Outcome::Notice(_)) if case == "provider" => observed = true,
                    Event::Engine(Outcome::Disconnected) if case == "disconnect" => observed = true,
                    Event::Engine(Outcome::ExecutionCompleted { .. }) if case == "interrupt" => {
                        stop.store(true, Ordering::SeqCst);
                    }
                    Event::Engine(Outcome::AnswerCompleted {
                        disposition: AnswerDisposition::ToolBatch,
                        ..
                    }) if matches!(case, "before" | "queued") => {
                        if let Some(rx) = sent.take() {
                            rx.recv_timeout(Duration::from_secs(10)).unwrap();
                        }
                        observed = true;
                        return false;
                    }
                    Event::Engine(Outcome::AnswerCompleted {
                        disposition: AnswerDisposition::ToolBatch,
                        ..
                    }) if native_start.is_some() => {
                        let root = root.as_ref().unwrap();
                        watchdog(|| recording_rows(root).iter().any(|row| row["kind"] == "execution_start"));
                        assert!(!std::path::Path::new("execution-marker").exists());
                        native_start.take().unwrap().send(()).unwrap();
                    }
                    Event::Engine(Outcome::AnswerCompleted {
                        disposition: AnswerDisposition::Final,
                        ..
                    }) => {
                        if outstanding {
                            core.stage(Stage::Failed)();
                        }
                        if case == "late-stop" {
                            stop.store(true, Ordering::SeqCst);
                        }
                        observed = true;
                        if case == "emitter" {
                            return false;
                        }
                        if case == "panic" {
                            panic!("private unwind canary");
                        }
                    }
                    _ => {}
                }
                true
            },
            |_| {},
        )?;
        if outstanding
            && !matches!(
                case,
                "native" | "emitter" | "late-stop" | "logger" | "full" | "closed" | "answer"
            )
        {
            core.stage(Stage::Failed)();
        }
        Ok(())
    });
    assert_eq!(entered, case != "partial");
    assert!(observed || !entered, "case {case} did not reach boundary");
    let (budgets, abandons) = core.calls();
    assert_eq!((budgets.len(), abandons), (1, 0));
    assert!(budgets[0] <= Duration::from_secs(3));
    assert!(completion.registry + completion.retirement <= Duration::from_secs(5));
    assert!(completion.flush <= Duration::from_secs(1));
    if case == "full" && mode == "stall-session_end" {
        assert!(!completion.acknowledged);
        assert_eq!(completion.recording_wait, Duration::ZERO);
    }
    if let Some((entered, release)) = writer_gate {
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        if mode == "stall-readiness" {
            assert_eq!(completion.recording, None);
        } else {
            assert_eq!(completion.recording, Some(Timeout));
            assert!(completion.flush >= Duration::from_millis(90));
            assert!(completion.flush < Duration::from_millis(500));
        }
        release.send(()).unwrap();
        if mode != "stall-readiness" {
            watchdog(|| recording_rows(root.as_ref().unwrap()).last().is_some_and(|row| row["kind"] == "session_end"));
        }
    } else if !mode.is_empty() {
        assert_eq!(completion.recording, match mode.as_str() {
            "off" | "uncreatable" => None,
            "sidecar" => Some(Degraded),
            "flush" | "torn" => Some(Failed),
            "healthy" if case == "before" => Some(Degraded),
            "healthy" => Some(Complete),
            _ => unreachable!(),
        });
    }
    if case == "running" {
        assert!(completion.registry >= Duration::from_millis(2900));
    }
    if case == "before" {
        assert!(completion.retirement >= Duration::from_millis(2900));
        assert!(matches!(
            completion.health.shutdown,
            Some(ShutdownOutcome::Drained)
        ));
        assert!(executor.resources().is_empty());
        release.take().unwrap().send(()).unwrap();
    }
    if case == "partial" {
        let root = completion
            .health
            .rows
            .values()
            .next()
            .unwrap()
            .failure
            .as_ref()
            .unwrap();
        assert_eq!(root.terminal.as_ref().unwrap().exit_code, Some(7));
    }
    if let Some(done) = held {
        done();
    }
    if case != "delegation" {
        assert!(core.closed());
        assert_closed(&executor);
        #[cfg(windows)]
        assert_closed(&PlatformExecutor::new());
        assert!(EmbeddedOwner::bind(AiConfig::default(), None, "", Setting::Off).is_err());
    }
    if matches!(
        case,
        "native" | "queued" | "emitter" | "panic" | "interrupt"
    ) {
        assert_eq!(completion.commands.len(), 1);
        let result = &completion.commands[0];
        assert_eq!(result.exit_code, Some(7));
        assert!(result.duration > Duration::ZERO);
    }
    if matches!(case, "full" | "closed") {
        assert!(!completion.acknowledged);
        if case == "full" {
            assert!(completion.flush >= Duration::from_millis(95));
        }
    }
    if outstanding {
        assert!(completion.registry + completion.retirement < Duration::from_secs(2));
    }
    let original = match case {
        "answer" | "native" | "late-stop" | "logger" | "closed" | "full" => 0,
        "interrupt" | "stop" => 130,
        _ => 1,
    };
    assert_eq!(completion.original, original);
    completion.deliver(std::io::stdout().lock(), &stop, true)
}

pub(crate) fn shell_ask(case: &str) -> i32 {
    let cfg = config("native");
    let root = PathBuf::from(std::env::var_os("GEV_D3_FIXTURE").unwrap());
    let log = root.join("logs");
    let mut out = Vec::new();
    let status = run_one_shot(
        ShellAsk {
            config: cfg,
            store: None,
            logging: Setting::Directory { path: log.clone(), explicit: false },
            prompt: "",
            question: "question",
            message: "question".into(),
            target: &TargetInfo { kind: "document", ranges: vec![], breadcrumb: String::new() },
            raw: true,
            quiet: false,
            schedule: None,
        },
        Some(scope()),
        diagnostics::Diagnostics::stderr(),
        &mut out,
    );
    let rows = recording_rows(&log);
    assert_eq!(rows.last().unwrap()["kind"], "session_end");
    assert!(!rows.iter().any(|row| row["kind"] == "execution_shutdown"));
    if case == "composed" {
        assert_eq!(out, b"answer\n");
        assert_eq!(std::fs::read_to_string("execution-marker").unwrap().trim(), "ran");
        assert!(root.join("request-1.json").is_file());
    } else {
        assert!(out.is_empty());
        assert!(!Path::new("execution-marker").exists());
        assert!(!root.join("request-0.json").exists());
    }
    status
}

pub(crate) fn interrupt_restoration() {
    static PRIOR: AtomicBool = AtomicBool::new(false);

    #[cfg(unix)]
    let send = {
        extern "C" fn previous(_: libc::c_int) {
            PRIOR.store(true, Ordering::SeqCst);
        }
        let mut action = unsafe { std::mem::zeroed::<libc::sigaction>() };
        action.sa_sigaction = previous as *const () as usize;
        assert_eq!(unsafe { libc::sigemptyset(&mut action.sa_mask) }, 0);
        assert_eq!(unsafe { libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) }, 0);
        || assert_eq!(unsafe { libc::raise(libc::SIGINT) }, 0)
    };

    #[cfg(windows)]
    let send = {
        use windows_sys::Win32::System::Console::{
            GenerateConsoleCtrlEvent, SetConsoleCtrlHandler, CTRL_C_EVENT,
        };
        unsafe extern "system" fn previous(event: u32) -> i32 {
            if event == CTRL_C_EVENT {
                PRIOR.store(true, Ordering::SeqCst);
                return 1;
            }
            0
        }
        assert_ne!(unsafe { SetConsoleCtrlHandler(Some(previous), 1) }, 0);
        || assert_ne!(unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) }, 0)
    };

    let guard = interrupt::Interrupt::install().unwrap();
    send();
    watchdog(|| guard.latch().load(Ordering::SeqCst));
    assert!(!PRIOR.load(Ordering::SeqCst));
    drop(guard);
    send();
    watchdog(|| PRIOR.load(Ordering::SeqCst));
}

pub(crate) fn arithmetic(case: &str) {
    struct Fake {
        elapsed: Cell<Duration>,
        release: RefCell<Option<Box<dyn FnOnce() + Send>>>,
    }
    impl finish::Clock for Fake {
        fn elapsed(&self) -> Duration {
            self.elapsed.get()
        }
        fn pause(&self, d: Duration) {
            assert_eq!(d, Duration::from_millis(2));
            self.elapsed.set(self.elapsed.get() + d);
            if let Some(release) = self.release.take() {
                release();
            }
        }
    }
    let mut owner = EmbeddedOwner::bind(AiConfig::default(), None, "", Setting::Off).unwrap();
    let core = probe(&owner);
    let mut pending = None;
    let mut release = None;
    match case {
        "late" => release = Some(core.stage(Stage::Late)),
        "pending" => pending = Some(core.stage(Stage::Pending)),
        "released" => release = Some(core.stage(Stage::Pending)),
        "none" => owner.attached = true,
        "zero" => {}
        _ => unreachable!(),
    }
    let ms = if case == "zero" { 4000 } else { 2998 };
    let done = owner.finish(
        &AtomicBool::new(false),
        Fake {
            elapsed: Cell::new(Duration::from_millis(ms)),
            release: RefCell::new(release),
        },
    );
    assert_eq!(
        core.calls(),
        (vec![Duration::from_millis(3000u64.saturating_sub(ms))], 0)
    );
    assert!(core.closed());
    assert_eq!(done.health.clean(), matches!(case, "zero" | "released"));
    if case == "late" {
        assert_eq!(done.health.pending, Some(Ok(0)));
        assert!(
            done.health
                .rows
                .values()
                .next()
                .unwrap()
                .resource
                .as_ref()
                .unwrap()
                .charged
        );
    }
    if let Some(release) = pending {
        assert_eq!(done.health.pending, Some(Ok(1)));
        release();
    }
}

// Feed the unchanged B3 reducer actual Session evidence while the
// consumer is stopped. No production owner or logging default is involved.
#[allow(dead_code)]
pub(crate) fn d2_health_survives_recording_faults() {
    use gev_ai::ailog::{BlockedRecording, TargetInfo};
    use gev_ai::client::ChatMessage;
    use gev_ai::exec::{mock::MockExecutor, CustodyPhase, ExecOutcome};
    use gev_ai::session::SendOutcome;
    for unresolved in [false, true] {
        for transfer in [false, true] {
            for (stage, unwind) in [
                ("off", false),
                ("ok", false),
                ("projection", false),
                ("projection", true),
                ("snapshot", false),
                ("snapshot", true),
                ("encoding", false),
                ("encoding", true),
                ("submission", false),
                ("submission", true),
                ("full", false),
                ("disconnect", false),
            ] {
                let mut recording = (stage != "off").then(BlockedRecording::new);
                let mut s = Session::new();
                if let Some(r) = &recording {
                    s.attach_logger(r.log.clone()).unwrap();
                }
                let mock = Arc::new(MockExecutor::new());
                if unresolved {
                    mock.mint_custody_in_phase(CustodyPhase::Unresolved);
                }
                mock.script_outcome(ExecOutcome::Exited(7));
                let executor: Arc<dyn ShellExecutor> = mock.clone();
                s.attach_executor(executor.clone()).unwrap();
                s.attach_exec_scope(ExecScope::new(
                    std::env::current_dir().unwrap(),
                    gev_ai::exec::ResolvedShell {
                        dialect: gev_ai::exec::ExecDialect::Bash,
                        executable: std::env::current_exe().unwrap(),
                    },
                    vec![],
                ))
                .unwrap();
                s.set_config(config(if transfer { "d2_transfer" } else { "native" }));
                let (ready, wait) = mpsc::channel();
                let (resume, gate) = mpsc::channel();
                s.gate_worker_return(ready, gate);
                let target = TargetInfo {
                    kind: "document",
                    ranges: vec![],
                    breadcrumb: String::new(),
                };
                assert_eq!(
                    s.send("q", vec![ChatMessage::user("q".into())], &target),
                    SendOutcome::Dispatched
                );
                watchdog_until(
                    || {
                        s.poll();
                        s.live_dispatch().is_some()
                    },
                    Duration::from_secs(60),
                    &format!(
                        "stage {stage} (unwind={unwind}, unresolved={unresolved}, transfer={transfer}) initial dispatch"
                    ),
                );
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                if let Some(r) = &mut recording {
                    r.fault(stage, unwind);
                }
                if transfer {
                    s.reset();
                }
                resume.send(()).unwrap();
                watchdog_until(
                    || {
                        if transfer {
                            s.retirement_summary().is_some()
                        } else {
                            s.poll()
                                .iter()
                                .any(|o| matches!(o, Outcome::TurnEnded))
                        }
                    },
                    Duration::from_secs(60),
                    &format!(
                        "stage {stage} (unwind={unwind}, unresolved={unresolved}, transfer={transfer}) {}",
                        if transfer { "retirement" } else { "turn end" }
                    ),
                );
                let mut health = health::Health::default();
                health.record(executor.shutdown(Duration::ZERO));
                health.reconcile(health::Snapshot {
                    hold: s.execution_hold(),
                    reports: s.outstanding_custody(),
                    failures: gev_ai::exec::executor_failures(&executor),
                    pending: Ok(0),
                    resources: vec![],
                });
                assert_eq!(health.clean(), !unresolved);
                assert_eq!(health.rows.len(), usize::from(unresolved));
                assert_eq!(s.retirement_summary().unwrap().exit_code, Some(7));
                assert_eq!(mock.calls(), 1);
                if let Some(id) = mock.last_custody_id() {
                    assert!(!mock.custody_acknowledged(id));
                    mock.set_custody_phase(id, CustodyPhase::Reclaimed);
                    assert!(s.execution_hold().is_none());
                }
                if let Some(r) = recording {
                    assert_eq!(r.log.log_errors() > 0, stage != "ok");
                    r.release();
                }
            }
        }
    }
}
