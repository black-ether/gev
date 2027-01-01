//! Recording order, scrubbing, and shell-off log shape.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// ---- 14. Recording: order, scrubbing, shell-off logs ----

struct OrderCheckingExecutor {
    events_path: PathBuf,
    snapshots: Arc<Mutex<Vec<String>>>,
}

impl ShellExecutor for OrderCheckingExecutor {
    fn custody_status(&self, _id: gev_ai::exec::CustodyId) -> Option<gev_ai::exec::CustodyReport> {
        None
    }

    fn outstanding_custody(&self) -> Vec<gev_ai::exec::CustodyReport> {
        Vec::new()
    }

    fn shutdown(&self, _deadline: Duration) -> gev_ai::exec::ShutdownOutcome {
        gev_ai::exec::ShutdownOutcome::Drained
    }

    fn abandon_custody(&self, _id: gev_ai::exec::CustodyId) -> Option<gev_ai::exec::CustodyReport> {
        None
    }

    fn execute(
        &self,
        req: PreparedExecRequest,
        _control: ExecControl,
        _sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        let text = std::fs::read_to_string(&self.events_path).unwrap_or_default();
        lock_unpoisoned(&self.snapshots).push(text);
        let mut result = ExecResult::new(req.execution_id, ExecOutcome::Exited(0));
        result.duration = Duration::from_millis(2);
        result.timeout_clamped = req.timeout_clamped;
        result.output = OutputExcerpt {
            text: "ordered".to_string(),
            raw_bytes_observed: 7,
            sanitised_bytes_produced: 7,
            retained_bytes: 7,
            omitted_bytes: 0,
            sanitised_lines_produced: 1,
            retained_lines: 1,
            omitted_lines: 0,
            capture: CaptureStatus::Complete,
        };
        result
    }
}

#[test]
fn se1_recording_start_before_execute_end_after_and_secret_scrubbed() {
    let tmp = TempDir::new("record");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo ordered", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let events_path = logger.session_dir().join("events.jsonl");
    let snapshots = Arc::new(Mutex::new(Vec::new()));
    let executor = Arc::new(OrderCheckingExecutor {
        events_path: events_path.clone(),
        snapshots: snapshots.clone(),
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(executor),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    wait_dispatch(&mut session);
    let _ = wait_turn_end(&mut session);
    // Start exists inside execute; end does not yet.
    let seen = lock_unpoisoned(&snapshots);
    assert_eq!(seen.len(), 1);
    assert!(seen[0].contains("\"kind\":\"execution_start\""), "start before execute: {}", seen[0]);
    assert!(!seen[0].contains("\"kind\":\"execution_end\""), "end after execute returns: {}", seen[0]);
    let evs = events(&logger);
    assert_eq!(events_of(&evs, "execution_start").len(), 1);
    assert_eq!(events_of(&evs, "execution_end").len(), 1);
    let start_pos = evs
        .iter()
        .position(|e| e["kind"] == "execution_start")
        .unwrap();
    let end_pos = evs
        .iter()
        .position(|e| e["kind"] == "execution_end")
        .unwrap();
    assert!(start_pos < end_pos, "start precedes end");
    assert_eq!(events_of(&evs, "execution_end").len(), 1, "exactly one end");

    // Secret in the command text is scrubbed in the records and every
    // persisted payload; the log never contains the raw secret.
    let tmp = TempDir::new("record-secret");
    let secret = "SE1_SUPER_SECRET_CANARY_1234567890";
    let stub = start_stub(vec![
        reply_shell(&shell_json(&format!("echo {secret}"), None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    logger.add_secret(Some(secret));
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let (_outs, _, view) = wait_dispatch(&mut session);
    // The live dispatch preview shows the command as given — raw,
    // agreeing with what was executed. Only the persisted records
    // below are scrubbed.
    assert_eq!(view.command.text, format!("echo {secret}"));
    let _ = wait_turn_end(&mut session);
    let evs = events(&logger);
    let start = &events_of(&evs, "execution_start")[0];
    assert_eq!(start["command"], "echo [redacted]");
    assert!(start["redactions"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(events_of(&evs, "execution_end").len(), 1);
    let mut files = Vec::new();
    collect_files(logger.session_dir(), &mut files);
    assert!(!files.is_empty());
    for file in files {
        let bytes = std::fs::read(&file).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains(secret),
            "raw secret persisted in {}",
            file.display()
        );
    }
}

#[test]
fn se1_shell_off_logs_omit_shell_fields() {
    let tmp = TempDir::new("offlog");
    let stub = start_stub(vec![reply_one("plain answer")]);
    let cfg = config(&tmp, &stub.base_url, false);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        None,
    );
    assert_eq!(send(&mut session, &cfg, "q"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let evs = events(&logger);
    let kinds: Vec<&str> = evs.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "session_start",
            "metadata_update",
            "turn_start",
            "request_start",
            "request_end",
            "turn_end"
        ],
        "no new event kinds in shell-off sessions: {kinds:?}"
    );
    for ev in &evs {
        assert!(!ev["kind"].as_str().unwrap().starts_with("execution"));
    }
    let turn_end = events_of(&evs, "turn_end")[0];
    assert_eq!(turn_end["answer_request_id"], 1);
    let mut keys: Vec<&str> = turn_end
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "answer_request_id",
            "duration_ms",
            "fetched_bytes",
            "fetched_lines",
            "kind",
            "need_rounds",
            "outcome",
            "requests",
            "session_id",
            "ts",
            "turn_id",
            "usage",
        ],
        "turn_end carries no shell fields when shell was off"
    );
}
