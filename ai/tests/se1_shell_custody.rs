//! Live-turn refusal, attachment replacement, and B1-C custody barriers.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// ---- 16. Corrective regressions (B1-B5 and required corrections) ----

#[test]
fn se1_b1_send_while_execution_live_is_refused_without_mutating_active_turn() {
    let tmp = TempDir::new("b1-send");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo live", None, None)),
        reply_one("done after live"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let entered = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let control = Arc::new(Mutex::new(None));
    let executor = Arc::new(FlagExecutor {
        entered: entered.clone(),
        finished: finished.clone(),
        control: control.clone(),
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(executor),
    );
    assert_eq!(send(&mut session, &cfg, "q1"), SendOutcome::Dispatched);
    let (_outs, id1, _view) = wait_dispatch(&mut session);
    wait_until("executor entered", Duration::from_secs(5), || {
        entered.load(Ordering::SeqCst)
    });
    let history_before = session.history().to_vec();
    let turn_seq_before = session.turn_seq();
    let turn_id_before = session.turn_id();
    let bodies_before = lock_unpoisoned(&stub.bodies).len();
    assert_eq!(bodies_before, 1);
    let outcome = send(&mut session, &cfg, "q2");
    assert_eq!(
        outcome,
        SendOutcome::Refused(Refusal::ExecutionActive),
        "new turns are refused while an execution is active"
    );
    assert_eq!(
        session.history(),
        &history_before[..],
        "refused send must not mutate the active turn's history"
    );
    assert_eq!(session.turn_seq(), turn_seq_before, "turn identity unchanged");
    assert_eq!(session.turn_id(), turn_id_before, "active turn unchanged");
    assert_eq!(
        lock_unpoisoned(&stub.bodies).len(),
        bodies_before,
        "refused send must not dispatch a provider request"
    );
    // The live execution remains owned and completes once; no second
    // execution can arise.
    assert!(session.cancel_execution(id1));
    let outcomes = wait_turn_end(&mut session);
    let completed: Vec<&Outcome> = outcomes
        .iter()
        .filter(|o| matches!(o, Outcome::ExecutionCompleted { .. }))
        .collect();
    assert_eq!(completed.len(), 1, "{outcomes:?}");
    assert!(matches!(
        completed[0],
        Outcome::ExecutionCompleted { execution_id, result, .. }
            if *execution_id == id1 && result.outcome == "cancelled"
    ));
    let evs = events(&logger);
    let starts = events_of(&evs, "execution_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["execution_id"], id1.0);
    let ends = events_of(&evs, "execution_end");
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0]["execution_id"], id1.0);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
}

#[test]
fn se1_live_attachment_replacement_is_refused() {
    // The running execution keeps its pinned
    // executor.
    {
        let tmp = TempDir::new("pin-after");
        let stub = start_stub(vec![
            reply_shell(&shell_json("echo hi", None, None)),
            reply_one("done"),
        ]);
        let cfg = config(&tmp, &stub.base_url, true);
        let entered = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let control = Arc::new(Mutex::new(None));
        let executor = Arc::new(FlagExecutor {
            entered: entered.clone(),
            finished: finished.clone(),
            control: control.clone(),
        });
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            None,
            Some(executor),
        );
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let (_, id, _) = wait_dispatch(&mut session);
        wait_until("executor entered", Duration::from_secs(5), || {
            entered.load(Ordering::SeqCst)
        });
        let other = Arc::new(MockExecutor::new());
        assert_eq!(
            session.attach_executor(other.clone()),
            Err(LoggerAttachRefusal::ExecutionActive)
        );
        assert!(session.cancel_execution(id));
        let _ = wait_turn_end(&mut session);
        assert!(finished.load(Ordering::SeqCst));
        assert_eq!(other.calls(), 0);
    }
}

#[test]
fn se1_b1c_reset_custody_blocks_new_turn_until_joined() {
    let tmp = TempDir::new("b1c-reset");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo one", None, None)),
        reply_shell(&shell_json("echo two", None, None)),
        reply_one("done-two"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let exec = CustodyExecutor::new(CustodyMode::IgnoreCancelGate, "MARKER-A");
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(exec.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "q1"), SendOutcome::Dispatched);
    let (_, id1, before) = wait_dispatch(&mut session);
    wait_until("executor entered", Duration::from_secs(5), || {
        exec.entered.load(Ordering::SeqCst)
    });
    session.reset();
    assert_eq!(
        session.live_dispatch().unwrap().dispatch_id,
        before.dispatch_id
    );
    // The transferred worker is still an outstanding execution.
    assert_eq!(
        send(&mut session, &cfg, "q2"),
        SendOutcome::Refused(Refusal::ExecutionActive),
        "reset must not start a new execution while custody cleanup is outstanding"
    );
    // A different independent session is unaffected.
    {
        let other_tmp = TempDir::new("b1c-other");
        let other_stub = start_stub(vec![reply_shell(&shell_json("echo x", None, None)), reply_one("ok")]);
        let other_cfg = config(&other_tmp, &other_stub.base_url, true);
        let other_mock = Arc::new(MockExecutor::new());
        let mut other = shell_session(
            &other_cfg,
            scope(&other_tmp, shell_file(&other_tmp)),
            None,
            Some(other_mock.clone()),
        );
        assert_eq!(send(&mut other, &other_cfg, "other"), SendOutcome::Dispatched);
        wait_dispatch(&mut other);
        let _ = wait_turn_end(&mut other);
    }
    // Release the gated worker; the joiner finishes and clears the barrier.
    exec.release.store(true, Ordering::SeqCst);
    wait_until("custody execution_end", Duration::from_secs(5), || {
        !events_of(&events(&logger), "execution_end").is_empty()
    });
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(send(&mut session, &cfg, "q2"), SendOutcome::Dispatched);
    let (_, id2, _) = wait_dispatch(&mut session);
    assert_ne!(id1, id2, "distinct execution identities");
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|o| matches!(
        o,
        Outcome::ExecutionCompleted { execution_id, .. } if *execution_id == id2
    )));
    assert_eq!(exec.max_active.load(Ordering::SeqCst), 1, "no overlap");
    assert!(!session
        .history()
        .iter()
        .any(|m| m.content().contains("MARKER-A-OLD-1")), "no contamination");
    let evs = events(&logger);
    for id in [id1, id2] {
        assert_eq!(
            events_of(&evs, "execution_end")
                .iter()
                .filter(|e| e["execution_id"] == id.0)
                .count(),
            1,
            "exactly-once terminal record for {id:?}"
        );
    }
}

#[test]
fn se1_b1c_cancel_turn_slow_cleanup_blocks_until_joined() {
    let tmp = TempDir::new("b1c-cancel");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo one", None, None)),
        reply_shell(&shell_json("echo two", None, None)),
        reply_one("done-two"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let exec = CustodyExecutor::new(CustodyMode::SlowCleanup, "MARKER-B");
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(exec.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "q1"), SendOutcome::Dispatched);
    let (_, id1, _) = wait_dispatch(&mut session);
    wait_until("executor entered", Duration::from_secs(5), || {
        exec.entered.load(Ordering::SeqCst)
    });
    let _ = session.cancel();
    assert!(lock_unpoisoned(&exec.controls)[0].is_cancelled());
    assert_eq!(send(&mut session, &cfg, "q2"), SendOutcome::Refused(Refusal::ExecutionActive));
    wait_until("custody execution_end", Duration::from_secs(5), || {
        !events_of(&events(&logger), "execution_end").is_empty()
    });
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(send(&mut session, &cfg, "q2"), SendOutcome::Dispatched);
    let (_, id2, _) = wait_dispatch(&mut session);
    assert_ne!(id1, id2);
    let _ = wait_turn_end(&mut session);
    assert_eq!(exec.max_active.load(Ordering::SeqCst), 1, "no overlap");
    assert!(!session
        .history()
        .iter()
        .any(|m| m.content().contains("MARKER-B-OLD-1")));
    let evs = events(&logger);
    for id in [id1, id2] {
        assert_eq!(
            events_of(&evs, "execution_end")
                .iter()
                .filter(|e| e["execution_id"] == id.0)
                .count(),
            1,
            "end once for {id:?}"
        );
    }
}

#[test]
fn se1_b1c_cleanup_violation_keeps_barrier_and_reports_failure() {
    // Last-observer loss of this tokenless result intentionally leaves a
    // process-lifetime failure. Do not create that root in the parallel suite.
    const NAME: &str = "se1_b1c_cleanup_violation_keeps_barrier_and_reports_failure";
    if std::env::var("GEV_B2_UNCONFIRMED_DROP").as_deref() != Ok(NAME) {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME]).env("GEV_B2_UNCONFIRMED_DROP", NAME).spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = child.try_wait().unwrap() { assert!(status.success()); return; }
            if Instant::now() >= end { let _ = child.kill(); let _ = child.wait(); panic!("unconfirmed drop timed out"); }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let tmp = TempDir::new("b1c-badcleanup");
    let stub = start_stub(vec![reply_shell(&shell_json("echo one", None, None))]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let exec = CustodyExecutor::new(CustodyMode::BadCleanup, "MARKER-C");
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(exec.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "q1"), SendOutcome::Dispatched);
    let (_, id1, _) = wait_dispatch(&mut session);
    wait_until("executor entered", Duration::from_secs(5), || {
        exec.entered.load(Ordering::SeqCst)
    });
    session.reset();
    wait_until("custody execution_end", Duration::from_secs(5), || {
        !events_of(&events(&logger), "execution_end").is_empty()
    });
    wait_until("joined terminal evidence", Duration::from_secs(5), || session.retirement_summary().is_some());
    let dispatch = session.execution_hold().unwrap().dispatch_id;
    let evs = events(&logger);
    let ends = events_of(&evs, "execution_end");
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0]["execution_id"], id1.0);
    assert_eq!(ends[0]["cleanup"], "failed", "failure reported honestly");
    // The executor violated its reclamation contract: the barrier is
    // not released as if cleanup had succeeded.
    assert_eq!(
        send(&mut session, &cfg, "q2"),
        SendOutcome::Refused(Refusal::ExecutionActive)
    );
    assert_eq!(exec.calls.load(Ordering::SeqCst), 1, "no overlapping execution started");
    let offered_tmp = TempDir::new("b1c-badcleanup-offered");
    let offered = make_logger(&offered_tmp);
    assert_eq!(
        session.attach_logger(offered),
        Err(LoggerAttachRefusal::CustodyOutstanding),
        "unresolved cleanup keeps logger attachment refused"
    );
    assert!(Arc::ptr_eq(session.logger().unwrap(), &logger));
    let weak = Arc::downgrade(&exec);
    drop(session);
    drop(exec);
    let failures = gev_ai::exec::custody_failures();
    assert_eq!(failures.len(), 1);
    assert_eq!((failures[0].execution_id, failures[0].dispatch_id, failures[0].stage), (id1, dispatch, "unobserved terminal"));
    assert_eq!(Session::new().attach_executor(weak.upgrade().unwrap()), Err(LoggerAttachRefusal::CustodyOutstanding));
}
