//! Both exclusive join owners, against the same blocked recording.
use super::*;
use crate::exec::{mock::MockExecutor, ResolvedShell};

const LIMIT: Duration = Duration::from_secs(5);

fn recording() -> ailog::BlockedRecording {
    let fixture = ailog::BlockedRecording::new();
    let turn = 7;
    let log = &fixture.log;
    log.turn_start(
        turn,
        "q",
        &TargetInfo {
            kind: "document",
            ranges: vec![],
            breadcrumb: String::new(),
        },
        serde_json::json!({"capabilities":{"shell":true}}),
    );
    fixture
}

fn request(dispatch_id: DispatchId, secrets: &SecretSet) -> PreparedExecRequest {
    PreparedExecRequest {
        execution_id: ExecutionId(4),
        dispatch_id,
        command: "echo key-canary-123".into(),
        shell: ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: std::env::current_exe().unwrap(),
        },
        cwd: std::env::current_dir().unwrap(),
        env: vec![],
        timeout: Duration::from_secs(1),
        timeout_clamped: true,
        output_limits: OutputLimits::default(),
        redaction: RedactionConfig::with_revision(secrets.snapshot(), secrets.revision()),
    }
}

#[test]
fn d2_recording_cannot_change_join_publication() {
    for unresolved in [false, true] {
        let mut expected = None;
        let mut expected_end = None;
        for transfer in [false, true] {
            for stage in [
                "off",
                "healthy",
                "projection",
                "snapshot",
                "encoding",
                "submission",
                "full",
                "disconnect",
            ] {
                for unwind in [false, true] {
                    if unwind && matches!(stage, "off" | "healthy" | "full" | "disconnect") {
                        continue;
                    }
                    let mut recording = (stage != "off").then(|| recording());
                    let mut s = Session::new();
                    if let Some(r) = &recording {
                        s.attach_logger(r.log.clone()).unwrap();
                    }
                    s.add_secret(Some("key-canary-123"));
                    s.turn_seq = 7;
                    s.active_turn = Some(7);
                    s.log_turn = Some(7);
                    s.turn_request_seq = 2;
                    let mock = Arc::new(MockExecutor::new());
                    s.attach_executor(mock.clone()).unwrap();
                    let mut result = ExecResult::new(ExecutionId(99), ExecOutcome::Exited(9));
                    result.duration = Duration::from_millis(42);
                    result.output.text = "private key-canary-123".into();
                    if unresolved {
                        result.cleanup = CleanupStatus::Failed(CleanupFailure::new("failed"));
                        mock.mint_custody_in_phase(CustodyPhase::Unresolved);
                    }
                    let dispatch = DispatchId::mint();
                    let summary = exec::RetirementSummary::new(ExecutionId(4), dispatch, &result);
                    mock.script_result(result);
                    let (ack, exit) = mpsc::channel();
                    s.waiter_exit = Some(ack);
                    let (sent, wait) = mpsc::channel();
                    let (resume, gate) = mpsc::channel();
                    s.gate_worker_return(sent, gate);
                    s.start_execution(request(dispatch, &s.secrets), mock.clone())
                        .unwrap();
                    wait.recv_timeout(LIMIT).unwrap();
                    let ticket = &s.exec_handle.as_ref().unwrap().ticket;
                    let counts = ticket.proof_probe();
                    let pause = transfer
                        .then(|| ticket.pause(if unwind { "publication" } else { "joined" }));
                    if let Some(r) = &mut recording {
                        r.fault(stage, unwind);
                    }
                    let mut out = vec![];
                    s.poll_execution_result(&mut out);
                    assert!(out.is_empty());
                    if let Some((entered, release)) = pause {
                        if unwind {
                            s.reset();
                        } else {
                            s.cancel();
                        }
                        resume.send(()).unwrap();
                        entered.recv_timeout(LIMIT).unwrap();
                        assert_eq!(counts(), (1, 0));
                        assert!(s.retirement_summary().is_none());
                        release.send(true).unwrap();
                    } else {
                        resume.send(()).unwrap();
                        let deadline = Instant::now() + LIMIT;
                        while s.exec_handle.is_some() {
                            s.poll_execution_result(&mut out);
                            assert!(Instant::now() < deadline);
                            std::thread::yield_now();
                        }
                        s.poll_execution_result(&mut out);
                        assert_eq!(out.len(), 1);
                        let Outcome::ExecutionCompleted { result, .. } = &out[0] else {
                            panic!()
                        };
                        assert_eq!(result.exit_code, Some(9));
                        assert!(result.timeout_clamped);
                        let text = &s.history[0].content;
                        assert!(text.contains("[redacted]") && !text.contains("key-canary-123"));
                        s.finish_turn_log();
                    }
                    exit.recv_timeout(LIMIT).unwrap();
                    assert_eq!(counts(), if transfer { (1, 1) } else { (0, 0) });
                    assert_eq!(s.history.len(), usize::from(!transfer));
                    assert_eq!(s.retirement_summary(), Some(summary));
                    let hold = s.execution_hold().map(|h| (h.stage, h.token));
                    assert_eq!(hold.is_some(), unresolved);
                    assert_eq!(expected.get_or_insert(hold), &hold);
                    assert!(exec::custody_failure(dispatch).is_none());
                    assert!(!s.executor_retirement_pending());
                    if let Some(id) = mock.last_custody_id() {
                        assert!(!mock.custody_acknowledged(id));
                        mock.set_custody_phase(id, CustodyPhase::Reclaimed);
                        assert!(s.execution_hold().is_none());
                        assert!(mock.custody_acknowledged(id));
                    }
                    if let Some(r) = recording {
                        assert_eq!(r.log.log_errors() != 0, stage != "healthy");
                        let rows = r.release();
                        let ends: Vec<_> = rows
                            .iter()
                            .filter(|row| row["kind"] == "execution_end")
                            .collect();
                        assert_eq!(ends.len(), usize::from(stage == "healthy"));
                        if let Some(end) = ends.first() {
                            let mut fields = (**end).clone();
                            let map = fields.as_object_mut().unwrap();
                            for name in ["ts", "session_id", "record_seq", "dispatch_id"] {
                                map.remove(name);
                            }
                            assert_eq!(expected_end.get_or_insert(fields.clone()), &fields);
                            assert_eq!(end["dispatch_id"], dispatch.0);
                            if transfer {
                                assert_eq!(
                                    rows.iter().filter(|r| r["kind"] == "turn_amend").count(),
                                    1
                                );
                                assert!(rows.iter().all(|r| r["kind"] != "request_start"));
                            } else {
                                assert_eq!(end["observation"], s.history[0].content);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn d2_retirement_before_worker_entry() {
    for seal in [false, true] {
        let r = recording();
        let mut s = Session::new();
        s.attach_logger(r.log.clone()).unwrap();
        s.turn_seq = 7;
        s.turn_request_seq = 2;
        s.active_turn = Some(7);
        s.log_turn = Some(7);
        let (resume, gate) = mpsc::channel();
        s.entry_gate = Some(gate);
        let (ack, exit) = mpsc::channel();
        s.waiter_exit = Some(ack);
        let mock = Arc::new(MockExecutor::new());
        let dispatch = DispatchId::mint();
        s.start_execution(request(dispatch, &s.secrets), mock.clone())
            .unwrap();
        s.cancel();
        assert!(s.attach_executor(Arc::new(MockExecutor::new())).is_err());
        if seal {
            r.log.session_end();
        }
        drop(s);
        resume.send(()).unwrap();
        exit.recv_timeout(LIMIT).unwrap();
        assert_eq!(mock.calls(), 0);
        assert!(exec::custody_failure(dispatch).is_none());
        let rows = r.release();
        let kinds: Vec<_> = rows.iter().map(|r| r["kind"].as_str().unwrap()).collect();
        if seal {
            assert_eq!(
                kinds,
                [
                    "session_start",
                    "turn_start",
                    "turn_end",
                    "recording_health",
                    "session_end"
                ]
            );
        } else {
            assert_eq!(
                kinds,
                [
                    "session_start",
                    "turn_start",
                    "turn_end",
                    "execution_start",
                    "turn_amend",
                    "execution_end",
                    "turn_amend",
                    "session_end"
                ]
            );
            assert_eq!(rows[3]["origin_request"], 2);
            assert_eq!(rows[5]["origin_request"], 2);
            assert_eq!(rows[5]["outcome"], "cancelled");
            assert_eq!(rows[4]["shell_executions"], 1);
            assert_eq!(rows[6]["shell_attempts"], 1);
        }
    }
}
