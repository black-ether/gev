//! Logger attachment lifecycle regressions.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// ---- 19. SE1-C4 logger attachment lifecycle regressions ----

fn logger_has_secret(logger: &AiLogger, secret: &str) -> bool {
    logger.secret_set().snapshot().iter().any(|s| s == secret)
}

struct GatedHanaExecutor {
    entered: Arc<Mutex<bool>>,
    release: Arc<Mutex<bool>>,
    secret_a: String,
    secret_b: String,
}

impl ShellExecutor for GatedHanaExecutor {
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
        sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        *lock_unpoisoned(&self.entered) = true;
        while !*lock_unpoisoned(&self.release) {
            std::thread::sleep(Duration::from_millis(2));
        }
        let a = &self.secret_a;
        let b = &self.secret_b;
        let partial_b = &b[..14];
        sink.progress(&attested_snap(
            &format!("headhead {partial_b} tailtail"),
            true,
            true,
        ));
        sink.progress(&attested_snap(
            &format!("complete {a} {b} tail"),
            false,
            true,
        ));
        let mut result = ExecResult::new(req.execution_id, ExecOutcome::Exited(0));
        result.output = truncated_excerpt(&format!("head {partial_b} tail"), true);
        result
    }
}

#[test]
fn se1_c4_attach_logger_during_live_execution_refused_without_mutation() {
    // A logger carrying secret B is offered while an execution is live.
    // The invalid attachment route is closed; registering B mid-execution
    // leaves raw progress and output unchanged.
    for existing_logger in [false, true] {
        let tmp = TempDir::new("c4-live");
        let secret_a = "SE1_C4_SECRET_A_1234";
        let secret_b = "SE1_C4_LOGGER_SECRET_B_9876543210";
        let partial_b = &secret_b[..14];
        let stub = start_stub(vec![
            reply_shell(&shell_json("echo hi", None, None)),
            reply_one("done"),
        ]);
        let cfg = config(&tmp, &stub.base_url, true);
        let initial = if existing_logger {
            Some(make_logger(&tmp))
        } else {
            None
        };
        let entered = Arc::new(Mutex::new(false));
        let release = Arc::new(Mutex::new(false));
        let exec = Arc::new(GatedHanaExecutor {
            entered: entered.clone(),
            release: release.clone(),
            secret_a: secret_a.to_string(),
            secret_b: secret_b.to_string(),
        });
        let received = Arc::new(Mutex::new(Vec::new()));
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            initial.clone(),
            Some(exec),
        );
        session.add_secret(Some(secret_a));
        session
            .attach_execution_sink(Arc::new(RecordingSink {
                snapshots: received.clone(),
            }))
            .unwrap();
        let before_logger_set = session.logger().map(|l| l.secret_set().snapshot());
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let (_, id, _) = wait_dispatch(&mut session);
        wait_until("executor entered", Duration::from_secs(5), || {
            *lock_unpoisoned(&entered)
        });
        let offered_tmp = TempDir::new("c4-live-offered");
        let offered = make_logger(&offered_tmp);
        offered.add_secret(Some(secret_b));
        assert_eq!(
            session.attach_logger(offered.clone()),
            Err(LoggerAttachRefusal::ExecutionActive),
            "live-execution attachment must refuse explicitly (existing={existing_logger})"
        );
        // Nothing was mutated: current logger identity and secret set,
        // offered logger, and the live execution all continue unchanged.
        match (&initial, session.logger()) {
            (Some(expected), Some(current)) => assert!(Arc::ptr_eq(expected, current)),
            (None, None) => {}
            _ => panic!("refused attachment changed the attached logger"),
        }
        if let Some(expected) = &initial {
            assert_eq!(
                expected.secret_set().snapshot(),
                before_logger_set.unwrap(),
                "refused attachment mutated the current logger's secret set"
            );
            assert!(!logger_has_secret(expected, secret_b));
        }
        assert!(logger_has_secret(&offered, secret_b));
        assert!(
            !logger_has_secret(&offered, secret_a),
            "refused attachment merged Session secrets into the offered logger"
        );
        // Supported path: registering B mid-execution mutates the shared
        // logger scrubbing set in place.
        session.add_secret(Some(secret_b));
        if let Some(expected) = &initial {
            assert!(
                logger_has_secret(expected, secret_b),
                "session and logger must keep sharing one secret set"
            );
        }
        *lock_unpoisoned(&release) = true;
        let outcomes = wait_turn_end(&mut session);
        assert!(outcomes.iter().any(|o| matches!(
            o,
            Outcome::ExecutionCompleted { execution_id, .. } if *execution_id == id
        )));
        let snaps = lock_unpoisoned(&received).clone();
        // Progress forwarding is a latest-wins mailbox: the executor
        // emits a partial then a final snapshot, and whether the
        // partial survives to the sink depends on poll timing. The
        // final snapshot must arrive last and every delivered
        // snapshot must be raw; the count is not asserted.
        assert_eq!(
            snaps.last().map(String::as_str),
            Some(format!("complete {secret_a} {secret_b} tail").as_str()),
            "raw snapshot forwarded (existing={existing_logger}): {snaps:?}"
        );
        assert!(
            snaps.iter().all(|s| !s.contains("[redacted]")),
            "raw snapshots forwarded (existing={existing_logger}): {snaps:?}"
        );
        let obs = observations(&session);
        assert_eq!(obs.len(), 1);
        assert!(
            obs[0].contains(&format!("head {partial_b} tail")),
            "raw truncated final excerpt delivered: {}",
            obs[0]
        );
        assert!(!obs[0].contains("[redacted]"));
        assert!(!obs[0].contains("output omitted"));
        if let Some(logger) = &initial {
            let all = all_logger_text(logger);
            assert!(!all.contains(secret_b), "transport log still scrubs the full provider key");
        }
    }
}

#[test]
fn se1_c4_attach_logger_during_worker_start_refused() {
    let tmp = TempDir::new("c4-worker");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo hi", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let secret_a = "SE1_C4_WORKER_A_11";
    let secret_b = "SE1_C4_WORKER_B_22";
    let initial = make_logger(&tmp);
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(initial.clone()),
        Some(mock.clone()),
    );
    session.add_secret(Some(secret_a));
    let before = initial.secret_set().snapshot();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let release = gate_worker(&mut session);
    let (_, id, _) = wait_dispatch(&mut session);
    let offered_tmp = TempDir::new("c4-worker-offered");
    let offered = make_logger(&offered_tmp);
    offered.add_secret(Some(secret_b));
    assert_eq!(
        session.attach_logger(offered.clone()),
        Err(LoggerAttachRefusal::ExecutionActive)
    );
    assert!(Arc::ptr_eq(session.logger().unwrap(), &initial));
    assert_eq!(initial.secret_set().snapshot(), before);
    assert!(!logger_has_secret(&initial, secret_b));
    assert!(!logger_has_secret(&offered, secret_a));
    assert_eq!(mock.calls(), 0);
    release.send(()).unwrap();
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(mock.calls(), 1);
    assert!(outcomes.iter().any(|o| matches!(
        o,
        Outcome::ExecutionCompleted { execution_id, .. } if *execution_id == id
    )));
    assert_eq!(initial.secret_set().snapshot(), before);
}

#[test]
fn se1_c4_attach_logger_during_active_inference_refused() {
    let tmp = TempDir::new("c4-inference");
    let (gate_tx, gate_rx) = std::sync::mpsc::channel();
    let stub = start_stub_gated(vec![reply_one("late answer")], Some(gate_rx));
    let cfg = config(&tmp, &stub.base_url, false);
    let secret_a = "SE1_C4_INFERENCE_A_33";
    let secret_b = "SE1_C4_INFERENCE_B_44";
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.add_secret(Some(secret_a));
    let offered_tmp = TempDir::new("c4-inference-offered");
    let offered = make_logger(&offered_tmp);
    offered.add_secret(Some(secret_b));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    // The stub holds the response until the gate opens: provider inference
    // is in flight and the turn is active.
    assert_eq!(
        session.attach_logger(offered.clone()),
        Err(LoggerAttachRefusal::TurnActive)
    );
    assert!(session.logger().is_none());
    assert!(!logger_has_secret(&offered, secret_a));
    gate_tx.send(()).unwrap();
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|o| matches!(
        o,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )));
    assert!(session
        .history()
        .iter()
        .any(|m| matches!(m, gev_ai::client::Message::Assistant { .. }) && m.content() == "late answer"));
}

#[test]
fn se1_c4_attach_logger_during_transferred_custody_refused() {
    let tmp = TempDir::new("c4-custody");
    let stub = start_stub(vec![reply_shell(&shell_json("echo one", None, None))]);
    let cfg = config(&tmp, &stub.base_url, true);
    let secret_a = "SE1_C4_CUSTODY_A_55";
    let secret_b = "SE1_C4_CUSTODY_B_66";
    let initial = make_logger(&tmp);
    let exec = CustodyExecutor::new(CustodyMode::IgnoreCancelGate, "MARKER-C4");
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(initial.clone()),
        Some(exec.clone()),
    );
    session.add_secret(Some(secret_a));
    assert_eq!(send(&mut session, &cfg, "q1"), SendOutcome::Dispatched);
    wait_dispatch(&mut session);
    wait_until("executor entered", Duration::from_secs(5), || {
        exec.entered.load(Ordering::SeqCst)
    });
    session.reset();
    let offered_tmp = TempDir::new("c4-custody-offered");
    let offered = make_logger(&offered_tmp);
    offered.add_secret(Some(secret_b));
    assert_eq!(
        session.attach_logger(offered.clone()),
        Err(LoggerAttachRefusal::CustodyOutstanding)
    );
    assert!(Arc::ptr_eq(session.logger().unwrap(), &initial));
    assert!(!logger_has_secret(&initial, secret_b));
    assert!(!logger_has_secret(&offered, secret_a));
    // Once the transferred worker is released and the joiner confirms
    // cleanup, the Session is idle again and attachment succeeds.
    exec.release.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match session.attach_logger(offered.clone()) {
            Ok(()) => break,
            Err(refusal) => {
                assert_eq!(refusal, LoggerAttachRefusal::CustodyOutstanding);
                assert!(Instant::now() < deadline, "custody never cleared");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    assert!(Arc::ptr_eq(session.logger().unwrap(), &offered));
    assert!(logger_has_secret(&offered, secret_a));
    assert!(logger_has_secret(&offered, secret_b));
}

#[test]
fn se1_c4_attach_logger_while_idle_preserves_registered_secrets() {
    use gev_ai::ailog::ExecutionStartRecord;
    let secret_a = "SE1_C4_IDLE_A_77";
    let secret_b = "SE1_C4_IDLE_B_88";
    let secret_c = "SE1_C4_IDLE_C_99";
    let secret_d = "SE1_C4_IDLE_D_100";
    let secret_e = "SE1_C4_IDLE_E_101";
    let mut session = Session::new();
    session.add_secret(Some(secret_a));
    let logger1_tmp = TempDir::new("c4-idle-log1");
    let logger1 = make_logger(&logger1_tmp);
    logger1.add_secret(Some(secret_b));
    assert_eq!(session.attach_logger(logger1.clone()), Ok(()));
    assert!(Arc::ptr_eq(session.logger().unwrap(), &logger1));
    assert!(logger_has_secret(&logger1, secret_a));
    assert!(logger_has_secret(&logger1, secret_b));
    session.add_secret(Some(secret_c));
    assert!(logger_has_secret(&logger1, secret_c));
    logger1.execution_start(ExecutionStartRecord {
        turn_id: 1,
        execution_id: 1,
        origin_turn: 1,
        origin_request: 1,
        command: format!("echo {secret_a}"),
        dialect: "bash".to_string(),
        executable: "/bin/bash".to_string(),
        cwd: "/tmp".to_string(),
        timeout_s: 120,
        timeout_clamped: false,
        process_started: false,
    });
    let evs = events(&logger1);
    let start = &events_of(&evs, "execution_start")[0];
    assert_eq!(start["command"], "echo [redacted]");
    // Idle replacement also carries every previously registered secret.
    let logger2_tmp = TempDir::new("c4-idle-log2");
    let logger2 = make_logger(&logger2_tmp);
    logger2.add_secret(Some(secret_d));
    assert_eq!(session.attach_logger(logger2.clone()), Ok(()));
    assert!(Arc::ptr_eq(session.logger().unwrap(), &logger2));
    for secret in [secret_a, secret_b, secret_c, secret_d] {
        assert!(
            logger_has_secret(&logger2, secret),
            "idle replacement dropped registered secret {secret}"
        );
    }
    session.add_secret(Some(secret_e));
    assert!(logger_has_secret(&logger2, secret_e));
}
