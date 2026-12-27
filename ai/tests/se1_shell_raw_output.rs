//! Raw credential-shaped output, truncated excerpts, and progress snapshots.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

#[test]
fn se1_b2_credential_shaped_output_is_raw_across_session_surfaces() {
    for with_logger in [true, false] {
        let tmp = TempDir::new(if with_logger { "b2-log" } else { "b2-nolog" });
        let stub = start_stub(vec![
            reply_shell(&shell_json("echo hi", None, None)),
            reply_shell(&shell_json("echo again", None, None)),
            reply_one("done"),
        ]);
        let cfg = config(&tmp, &stub.base_url, true);
        let canary = "SE1_PRIV_CANARY_SECRET";
        let logger = if with_logger {
            let logger = make_logger(&tmp);
            logger.add_secret(Some(canary));
            Some(logger)
        } else {
            None
        };
        let mock = Arc::new(MockExecutor::new());
        let first_text = format!("output {canary} tail");
        let first_len = first_text.len();
        mock.script_result_with(
            ExecOutcome::Exited(0),
            OutputExcerpt {
                text: first_text.clone(),
                raw_bytes_observed: first_len,
                sanitised_bytes_produced: first_len,
                retained_bytes: first_len,
                omitted_bytes: 0,
                sanitised_lines_produced: 1,
                retained_lines: 1,
                omitted_lines: 0,
                capture: CaptureStatus::Complete,
            },
            CleanupStatus::Failed(gev_ai::exec::CleanupFailure::new(format!(
                "cleanup failed {canary}"
            ))),
            0,
        );
        mock.script_result_with(
            ExecOutcome::SpawnFailed(format!("spawn failed {canary}")),
            OutputExcerpt::empty(),
            CleanupStatus::Complete,
            0,
        );
        let split = 10;
        mock.script_progress(OutputSnapshot {
            text: format!("start {}", &canary[..split]),
            observed_bytes: 6 + split,
            observed_lines: 1,
            truncated: false,
        });
        mock.script_progress(OutputSnapshot {
            text: format!("start {canary} end"),
            observed_bytes: 6 + canary.len() + 4,
            observed_lines: 1,
            truncated: false,
        });
        let received_snapshots = Arc::new(Mutex::new(Vec::new()));
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            logger.clone(),
            Some(mock.clone()),
        );
        if !with_logger {
            session.add_secret(Some(canary));
        }
        session
            .attach_execution_sink(Arc::new(RecordingSink {
                snapshots: received_snapshots.clone(),
            }))
            .unwrap();
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let (mut outcomes, _, _) = wait_dispatch(&mut session);
        outcomes.extend(drive_until(&mut session, |batch| {
            batch
                .iter()
                .any(|o| matches!(o, Outcome::ExecutionCompleted { .. }))
        }));
        if let Some(report) = session.abandon_custody() {
            assert!(report.phase.releases_barrier(), "{report:?}");
        }
        let (outs2, _, _) = wait_dispatch(&mut session);
        outcomes.extend(outs2);
        outcomes.extend(wait_turn_end(&mut session));
        assert_eq!(mock.calls(), 2);
        let obs = observations(&session);
        assert_eq!(obs.len(), 2, "{obs:?}");
        assert!(
            obs[0].contains(&first_text) && obs[0].contains(&format!("cleanup failed {canary}")),
            "raw first observation: {}",
            obs[0]
        );
        assert!(
            obs[1].contains(&format!("spawn failed {canary}")),
            "raw second observation: {}",
            obs[1]
        );
        assert!(obs.iter().all(|o| !o.contains("[redacted]")), "{obs:?}");
        assert!(
            session.history().iter().any(|message| match message {
                gev_ai::client::Message::ToolResults(results) =>
                    results.iter().any(|result| result.bounded_text.contains(canary)),
                _ => false,
            }),
            "raw credential-shaped output must reach history"
        );
        let completed: Vec<&ExecResultSummary> = outcomes
            .iter()
            .filter_map(|o| match o {
                Outcome::ExecutionCompleted { result, .. } => Some(result),
                _ => None,
            })
            .collect();
        assert_eq!(completed.len(), 2, "{outcomes:?}");
        assert_eq!(
            completed[0].cleanup_reason.as_deref(),
            Some(format!("cleanup failed {canary}").as_str())
        );
        assert_eq!(
            completed[1].reason.as_deref(),
            Some(format!("spawn failed {canary}").as_str())
        );
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(bodies.len(), 3);
        assert!(
            bodies
                .iter()
                .any(|body| String::from_utf8_lossy(body).contains(canary)),
            "the model follow-up delivers the raw output"
        );
        assert!(
            !bodies
                .iter()
                .skip(1)
                .any(|body| String::from_utf8_lossy(body).contains("[redacted]")),
            "provider bodies carry raw output"
        );
        drop(bodies);
        let snaps = lock_unpoisoned(&received_snapshots).clone();
        // The progress sink is a latest-wins mailbox: how many
        // snapshots survive to the sink depends on poll timing, so
        // the count is not asserted — at least one must survive,
        // and what survives must be raw (asserted below).
        assert!(!snaps.is_empty(), "raw progress snapshots: {snaps:?}");
        assert!(
            snaps.iter().any(|s| s.contains(canary)) && snaps.iter().all(|s| !s.contains("[redacted]")),
            "raw progress snapshots: {snaps:?}"
        );
        if let Some(logger) = &logger {
            let all = all_logger_text(logger);
            assert!(
                !all.contains(canary),
                "the transport/request recording boundary still scrubs the key"
            );
        }
    }
}

#[test]
fn se1_b2_truncated_excerpt_is_delivered_raw_without_withholding() {
    let tmp = TempDir::new("b2-failclosed");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo hi", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let canary = "TRUNCATED_SECRET_CANARY_42";
    let partial = &canary[..14];
    let text = format!("visible prefix {partial} suffix {canary}");
    let text_len = text.len();
    let mock = Arc::new(MockExecutor::new());
    mock.script_result_with(
        ExecOutcome::Exited(0),
        OutputExcerpt {
            text: text.clone(),
            raw_bytes_observed: 4096,
            sanitised_bytes_produced: text_len,
            retained_bytes: text_len,
            omitted_bytes: 0,
            sanitised_lines_produced: 1,
            retained_lines: 1,
            omitted_lines: 0,
            capture: CaptureStatus::Truncated,
        },
        CleanupStatus::Complete,
        0,
    );
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock),
    );
    session.add_secret(Some(canary));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    wait_dispatch(&mut session);
    let outcomes = wait_turn_end(&mut session);
    let obs = observations(&session);
    assert_eq!(obs.len(), 1);
    assert!(obs[0].contains("visible prefix"), "{}", obs[0]);
    assert!(obs[0].contains(canary), "raw output delivered: {}", obs[0]);
    assert!(!obs[0].contains("[redacted]"), "{}", obs[0]);
    assert!(!obs[0].contains("[output omitted"), "{}", obs[0]);
    let summary = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ExecutionCompleted { result, .. } => Some(result),
            _ => None,
        })
        .expect("completion outcome");
    assert_eq!(summary.retained_bytes, text_len);
    assert_eq!(summary.omitted_bytes, 0);
    assert_eq!(summary.sanitised_bytes_produced, text_len);
    assert_eq!(summary.raw_bytes_observed, 4096);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert!(String::from_utf8_lossy(&bodies[1]).contains(canary));
}

#[test]
fn se1_b2_collector_truncated_excerpt_is_delivered_raw() {
    let tmp = TempDir::new("b2-safe");
    let secret = "SEAM_SECRET_TOKEN_99";
    let input = format!(
        "{}{}{}",
        "H".repeat(12780),
        secret,
        "T".repeat(50000)
    );
    let excerpt = gev_ai::exec::collector::collect(input.as_bytes(), OutputLimits::default());
    assert!(excerpt.truncated());
    assert!(!excerpt.text.contains("[redacted]"));
    assert!(excerpt.text.contains(&secret[..12]), "{}", excerpt.text);
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo hi", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.script_result_with(ExecOutcome::Exited(0), excerpt, CleanupStatus::Complete, 0);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock),
    );
    session.add_secret(Some(secret));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    wait_dispatch(&mut session);
    let _ = wait_turn_end(&mut session);
    let obs = observations(&session);
    assert_eq!(obs.len(), 1);
    assert!(!obs[0].contains("[redacted]"), "{}", obs[0]);
    assert!(
        !obs[0].contains("[output omitted"),
        "truncated raw output is not failed closed: {}",
        obs[0]
    );
}

#[test]
fn se1_b2p_progress_snapshots_are_raw_independently_sanitised_snapshots() {
    let tmp = TempDir::new("b2p-progress");
    let canary = "ROLLING_SECRET_CANARY_31";
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo hi", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.script_progress(attested_snap("start ROLLING_SEC", false, true));
    mock.script_progress(attested_snap(
        &format!("start {canary} end"),
        false,
        true,
    ));
    mock.script_progress(attested_snap(
        &format!("start {canary} end plus more"),
        false,
        true,
    ));
    mock.script_progress(attested_snap(
        &format!("headhead {} tailtailtailtail", &canary[..14]),
        true,
        false,
    ));
    mock.script_progress(attested_snap(
        &format!("unattested {canary} complete"),
        false,
        false,
    ));
    mock.script_progress(attested_snap(
        &format!("head {canary} tail"),
        true,
        true,
    ));
    mock.script_result_with(
        ExecOutcome::Exited(0),
        text_result(ExecutionId(0), ExecOutcome::Exited(0), &format!("output {canary} tail")).output,
        CleanupStatus::Complete,
        0,
    );
    let received = Arc::new(Mutex::new(Vec::new()));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock.clone()),
    );
    session.add_secret(Some(canary));
    session
        .attach_execution_sink(Arc::new(RecordingSink {
            snapshots: received.clone(),
        }))
        .unwrap();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    wait_dispatch(&mut session);
    let _ = wait_turn_end(&mut session);
    let snaps = lock_unpoisoned(&received).clone();
    assert_eq!(
        snaps,
        vec![format!("head {canary} tail")],
        "mailbox coalesces replaceable snapshots and forwards the raw surviving snapshot: {snaps:?}"
    );
    assert!(!snaps[0].contains("[redacted]"));
    let obs = observations(&session);
    assert_eq!(obs.len(), 1);
    assert!(obs[0].contains(&format!("output {canary} tail")), "{}", obs[0]);
    assert!(!obs[0].contains("[redacted]"), "{}", obs[0]);
}

struct GateProgressExecutor {
    entered: Arc<Mutex<bool>>,
    release: Arc<Mutex<bool>>,
    canary: String,
}

impl ShellExecutor for GateProgressExecutor {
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
        sink.progress(&attested_snap(
            &format!("progress {} tail", self.canary),
            false,
            true,
        ));
        text_result(
            req.execution_id,
            ExecOutcome::Exited(0),
            &format!("out {} tail", self.canary),
        )
    }
}

#[test]
fn se1_b2p_late_registered_secret_does_not_redact_progress_or_output() {
    let tmp = TempDir::new("b2p-late");
    let canary = "LATE_SECRET_CANARY_64";
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo hi", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let entered = Arc::new(Mutex::new(false));
    let release = Arc::new(Mutex::new(false));
    let exec = Arc::new(GateProgressExecutor {
        entered: entered.clone(),
        release: release.clone(),
        canary: canary.to_string(),
    });
    let received = Arc::new(Mutex::new(Vec::new()));
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
    session
        .attach_execution_sink(Arc::new(RecordingSink {
            snapshots: received.clone(),
        }))
        .unwrap();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    wait_dispatch(&mut session);
    wait_until("executor entered", Duration::from_secs(5), || {
        *lock_unpoisoned(&entered)
    });
    session.add_secret(Some(canary));
    *lock_unpoisoned(&release) = true;
    let _ = wait_turn_end(&mut session);
    let snaps = lock_unpoisoned(&received).clone();
    assert_eq!(snaps, vec![format!("progress {canary} tail")]);
    assert!(!snaps[0].contains("[redacted]"));
    let obs = observations(&session);
    assert!(obs[0].contains(&format!("out {canary} tail")));
    assert!(!obs[0].contains("[redacted]"));
}
