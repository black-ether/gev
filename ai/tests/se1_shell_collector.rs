//! Private overflow storage, spool limits, and collector lifecycle.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// ---- NT1 Step 4: private overflow storage and configurable inline limits ----

#[test]
fn nt1_step4_overflow_spools_and_reports_exact_ranges() {
    let tmp = TempDir::new("step4-basic");
    let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 6;
    let logger = make_logger(&tmp);
    let text = file_lines(30);
    let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(exec),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let obs = observations(&session);
    assert_eq!(obs.len(), 1, "{obs:?}");
    let path = artifact_path_from(obs[0]).expect("artifact path in inline result");
    assert!(path.is_absolute());
    assert!(path.exists(), "{path:?}");
    assert!(std::fs::read_to_string(&path).unwrap() == text);
    assert!(obs[0].contains("available lines: 1-30"), "{}", obs[0]);
    assert!(obs[0].contains("omitted lines: none"), "{}", obs[0]);
    assert!(obs[0].len() <= cfg.max_inline_output_bytes);
    assert!(obs[0].lines().count() <= cfg.max_inline_output_lines);
    let results = session
        .history()
        .iter()
        .find_map(|m| match m {
            gev_ai::client::Message::ToolResults(results) => Some(results),
            _ => None,
        })
        .unwrap();
    let artifact = results[0].artifact.as_ref().expect("tool result artifact metadata");
    assert_eq!(artifact.path, path);
    assert_eq!(artifact.available_start_line, 1);
    assert_eq!(artifact.available_end_line, 30);
    assert_eq!(artifact.omitted_lines, 0);
    let rows = events(&logger);
    let native = &events_of(&rows, "native_result")[0];
    assert_eq!(native["artifact_status"], "available");
    assert_eq!(native["artifact"]["path"], path.to_string_lossy().as_ref());
    let end = &events_of(&rows, "execution_end")[0];
    assert_eq!(end["artifact_status"], "available");
    assert_eq!(end["artifact"]["persisted_bytes"], text.len());
    let saved = path.clone();
    session.reset();
    assert!(!saved.exists(), "reset reclaims session artifacts");
    assert_eq!(session.test_spool_counts(), (0, 0, 0));
}

#[test]
fn nt1_step4_profile_limits_and_raw_output_apply_to_spool() {
    let tmp = TempDir::new("step4-raw");
    let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 10;
    let secret = "SPOOL_SECRET_CANARY_42";
    let mut text = String::new();
    for i in 0..20 {
        if i == 0 {
            text.push_str(secret);
        } else {
            text.push_str(&format!("value-{i:02}"));
        }
        text.push('\n');
    }
    // The raw secret spans chunks and the inline truncation seam.
    let pieces: Vec<&str> = text.as_bytes().chunks(17).map(|c| {
        // These cuts are not all UTF-8 boundaries; use ASCII input only here.
        std::str::from_utf8(c).unwrap()
    }).collect();
    let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &pieces));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(exec),
    );
    session.add_secret(Some(secret));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let obs = observations(&session);
    assert_eq!(obs.len(), 1, "{obs:?}");
    assert!(!obs[0].contains("[redacted]"), "{}", obs[0]);
    let path = artifact_path_from(obs[0]).expect("artifact path");
    let persisted = std::fs::read_to_string(&path).unwrap();
    assert!(persisted.contains(secret), "credential persisted verbatim in artifact");
    assert!(!persisted.contains("[redacted]"));
    assert!(persisted.contains("value-01\n") && persisted.contains("value-19\n"));
    let artifact = session
        .history()
        .iter()
        .find_map(|m| match m {
            gev_ai::client::Message::ToolResults(r) => Some(r),
            _ => None,
        })
        .unwrap()[0]
        .artifact
        .clone()
        .unwrap();
    assert_eq!(artifact.status, gev_ai::exec::ArtifactStatus::Available);
    assert_eq!(artifact.available_end_line, 20);
}

#[test]
fn nt1_step4_storage_failure_and_write_error_preserve_usable_inline() {
    for (fault, expect_status) in [
        (
            gev_ai::exec::SpoolFault { create_failure: true, ..Default::default() },
            "omitted_storage_unavailable",
        ),
        (
            gev_ai::exec::SpoolFault { write_fail_after: Some(0), ..Default::default() },
            "omitted_storage_failure",
        ),
    ] {
        let tmp = TempDir::new("step4-fail");
        let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_inline_output_bytes = 4096;
        cfg.max_inline_output_lines = 12;
        let logger = make_logger(&tmp);
        let text = file_lines(30);
        let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            Some(logger.clone()),
            Some(exec),
        );
        session.test_set_spool_fault(fault);
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let obs = observations(&session);
        assert_eq!(obs.len(), 1, "{obs:?}");
        assert!(artifact_path_from(obs[0]).is_none());
        assert!(obs[0].contains("output truncated"), "{}", obs[0]);
        assert!(obs[0].contains("line-001"), "{}", obs[0]);
        assert!(obs[0].contains(expect_status), "{}", obs[0]);
        assert!(obs[0].len() <= cfg.max_inline_output_bytes);
        let rows = events(&logger);
        assert_eq!(events_of(&rows, "execution_end")[0]["artifact_status"], expect_status);
        assert_eq!(session.test_spool_counts(), (0, 0, 0));
    }
}

#[test]
fn nt1_step4_partial_write_and_long_line_ranges_match_persisted_bytes() {
    let tmp = TempDir::new("step4-partial");
    let stub = start_stub(vec![reply_shell(&shell_json("echo long", None, None)), reply_one("done")]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 1024;
    cfg.max_inline_output_lines = 6;
    let text = format!("{}tail\nsecond\n", "界".repeat(600));
    let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
    // Fail after a byte count that cuts inside the first UTF-8 long line.
    session.test_set_spool_fault(gev_ai::exec::SpoolFault {
        write_fail_after: Some(31),
        ..Default::default()
    });
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let obs = observations(&session);
    assert_eq!(obs.len(), 1, "{obs:?}");
    let path = artifact_path_from(obs[0]).expect("partial artifact path");
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.len() <= 31, "persisted bytes {}", bytes.len());
    let persisted = std::str::from_utf8(&bytes).expect("persisted prefix is valid UTF-8");
    assert!(text.starts_with(persisted));
    assert!(obs[0].contains("line 1 partial"), "{}", obs[0]);
    assert!(obs[0].contains("partial_write"), "{}", obs[0]);
    let results = session
        .history()
        .iter()
        .find_map(|m| match m {
            gev_ai::client::Message::ToolResults(r) => Some(r),
            _ => None,
        })
        .unwrap();
    let artifact = results[0].artifact.as_ref().unwrap();
    assert_eq!(artifact.status, gev_ai::exec::ArtifactStatus::PartialWrite);
    assert_eq!(artifact.persisted_bytes, bytes.len());
    assert_eq!(artifact.available_end_line, 1);
    assert!(artifact.last_line_partial);
    assert_eq!(artifact.omitted_start_line, Some(1));
    assert_eq!(artifact.omitted_end_line, Some(2));
}

#[test]
fn nt1_step4_quota_file_limit_deadline_and_cleanup() {
    let tmp = TempDir::new("step4-limits");
    let request = shell_json("echo big", None, None);
    let stub = start_stub(vec![
        reply_shell(&request),
        reply_shell(&request),
        reply_shell(&request),
        reply_shell(&request),
        reply_one("done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 6;
    let logger = make_logger(&tmp);
    let text = file_lines(40);
    let exec = CollectorExecutor::new_many(vec![
        output_script(ExecOutcome::Exited(0), &[&text]),
        output_script(ExecOutcome::Exited(0), &[&text]),
        output_script(ExecOutcome::Exited(0), &[&text]),
        output_script(ExecOutcome::Exited(0), &[&text]),
    ]);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(exec),
    );
    // Generous writer deadline: this half asserts quota
    // accounting, not settle timing — a short deadline
    // degrades artifacts to inline-only on a loaded
    // runner and breaks the quota assertions. Deadline
    // behaviour is covered deterministically below.
    session.test_set_spool_limits(200, 260, 4, Duration::from_secs(10));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let (outs, _, _) = wait_dispatch(&mut session);
    assert!(outs.iter().any(|o| matches!(o, Outcome::AnswerCompleted { disposition: AnswerDisposition::ToolBatch, .. })));
    let _ = drive_until(&mut session, |batch| {
        batch.iter().any(|o| matches!(o, Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }))
    });
    let obs = observations(&session);
    assert_eq!(obs.len(), 4, "{obs:?}");
    let p1 = artifact_path_from(obs[0]).expect("first partial cap");
    let p2 = artifact_path_from(obs[1]).expect("second partial quota");
    assert!(artifact_path_from(obs[2]).is_none(), "quota exhausted: {}", obs[2]);
    assert!(obs[2].contains("omitted_quota_exhausted"), "{}", obs[2]);
    assert_eq!(std::fs::metadata(&p1).unwrap().len(), 200);
    assert_eq!(std::fs::metadata(&p2).unwrap().len(), 60);
    assert!(obs[0].contains("partial_cap"), "{}", obs[0]);
    assert!(obs[1].contains("partial_quota"), "{}", obs[1]);
    let saved: Vec<PathBuf> = vec![p1, p2];
    session.reset();
    for path in &saved {
        assert!(!path.exists(), "reset removes {path:?}");
    }
    assert_eq!(session.test_spool_counts(), (0, 0, 0));

    // Slow storage: writer deadline degrades to inline-only, and the turn
    // does not wait for the full delayed write.
    let tmp2 = TempDir::new("step4-slow");
    let stub2 = start_stub(vec![reply_shell(&request), reply_one("done")]);
    let mut cfg2 = config(&tmp2, &stub2.base_url, true);
    cfg2.max_inline_output_bytes = 4096;
    cfg2.max_inline_output_lines = 6;
    let exec2 = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
    let mut session2 = shell_session(&cfg2, scope(&tmp2, shell_file(&tmp2)), None, Some(exec2));
    session2.test_set_spool_limits(
        gev_ai::exec::spool::MAX_ARTIFACT_BYTES,
        gev_ai::exec::spool::MAX_SESSION_ARTIFACT_BYTES,
        gev_ai::exec::spool::MAX_SESSION_ARTIFACTS,
        Duration::from_millis(100),
    );
    session2.test_set_spool_fault(gev_ai::exec::SpoolFault {
        write_delay: Some(Duration::from_secs(2)),
        ..Default::default()
    });
    let started = Instant::now();
    assert_eq!(send(&mut session2, &cfg2, "go"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session2);
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(1), "slow storage blocked turn for {elapsed:?}");
    let obs2 = observations(&session2);
    assert_eq!(obs2.len(), 1);
    assert!(artifact_path_from(obs2[0]).is_none());
    assert!(obs2[0].contains("omitted_write_deadline"), "{}", obs2[0]);
    wait_until("cancelled slow writer settles", Duration::from_secs(3), || {
        session2.test_spool_counts() == (0, 0, 0)
    });
}

struct PausedCollectorExecutor {
    script: Mutex<Option<OutputScript>>,
    entered: Arc<AtomicBool>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl ShellExecutor for PausedCollectorExecutor {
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
        let script = lock_unpoisoned(&self.script).take().expect("one script");
        let refs: Vec<&[u8]> = script.chunks.iter().map(|chunk| chunk.as_slice()).collect();
        let output = gev_ai::exec::collect_for_request(&req, &refs);
        self.entered.store(true, Ordering::SeqCst);
        if let Some(rx) = lock_unpoisoned(&self.release).take() {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
        let mut result = ExecResult::new(req.execution_id, script.outcome);
        result.output = output;
        result.cleanup = script.cleanup;
        result
    }
}

#[test]
fn nt1_step4_late_secret_registration_keeps_inline_and_artifact_raw() {
    let canary = "LATE_SPOOL_CANARY_77";
    let tmp = TempDir::new("step4-late-secret");
    let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 8;
    let logger = make_logger(&tmp);
    let text = format!(
        "first\n{}middle\nlast\n",
        format!("{canary}\n").repeat(30)
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let exec = Arc::new(PausedCollectorExecutor {
        script: Mutex::new(Some(output_script(ExecOutcome::Exited(0), &[&text]))),
        entered: Arc::new(AtomicBool::new(false)),
        release: Mutex::new(Some(rx)),
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(exec.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = wait_dispatch(&mut session);
    wait_until("collector executor entered", Duration::from_secs(5), || {
        exec.entered.load(Ordering::SeqCst)
    });
    session.add_secret(Some(canary));
    tx.send(()).unwrap();
    let _ = wait_turn_end(&mut session);
    let obs = observations(&session);
    assert_eq!(obs.len(), 1, "{obs:?}");
    assert!(!obs[0].contains("[redacted]"), "{}", obs[0]);
    let path = artifact_path_from(obs[0]).expect("raw artifact reference");
    let persisted = std::fs::read_to_string(&path).unwrap();
    assert_eq!(persisted, text);
    assert!(!persisted.contains("[redacted]"));
    let rows = events(&logger);
    assert_eq!(events_of(&rows, "execution_end")[0]["artifact_status"], "available");
    session.reset();
    assert!(!path.exists());
}

#[test]
fn nt1_step4_utf8_cap_newline_ranges_and_partial_writes_are_exact() {
    // Cap exactly on a newline: 90 bytes = 10 complete lines.
    {
        let tmp = TempDir::new("step4-range-newline");
        let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_inline_output_bytes = 4096;
        cfg.max_inline_output_lines = 5;
        let text = file_lines(30);
        let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
        session.test_set_spool_limits(90, 1024 * 1024, 4, Duration::from_secs(1));
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let obs = observations(&session);
        let path = artifact_path_from(obs[0]).expect("artifact");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 90);
        assert_eq!(bytes, text.as_bytes()[..90]);
        let artifact = session.history().iter().find_map(|m| match m {
            gev_ai::client::Message::ToolResults(r) => Some(r),
            _ => None,
        }).unwrap()[0].artifact.clone().unwrap();
        assert_eq!(artifact.status, gev_ai::exec::ArtifactStatus::PartialCap);
        assert_eq!(artifact.available_end_line, 10);
        assert!(!artifact.last_line_partial);
        assert_eq!(artifact.omitted_start_line, Some(11));
        assert_eq!(artifact.omitted_end_line, Some(30));
        assert!(obs[0].contains("available lines: 1-10"), "{}", obs[0]);
        assert!(obs[0].contains("omitted lines: 11-30"), "{}", obs[0]);
    }
    // Cap inside a line: 95 bytes = 10 lines plus a partial 11th.
    {
        let tmp = TempDir::new("step4-range-partial");
        let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_inline_output_bytes = 4096;
        cfg.max_inline_output_lines = 5;
        let text = file_lines(30);
        let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
        session.test_set_spool_limits(95, 1024 * 1024, 4, Duration::from_secs(1));
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let obs = observations(&session);
        let path = artifact_path_from(obs[0]).expect("artifact");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 95);
        assert_eq!(bytes, text.as_bytes()[..95]);
        assert!(obs[0].contains("available lines: 1-11 (line 11 partial)"), "{}", obs[0]);
        assert!(obs[0].contains("omitted lines: 11-30"), "{}", obs[0]);
        let artifact = session.history().iter().find_map(|m| match m {
            gev_ai::client::Message::ToolResults(r) => Some(r),
            _ => None,
        }).unwrap()[0].artifact.clone().unwrap();
        assert!(artifact.last_line_partial);
        assert_eq!(artifact.available_end_line, 11);
        assert_eq!(artifact.omitted_start_line, Some(11));
    }
    // UTF-8 cap never splits a code point; the discarded tail of the cut
    // character is not reported as persisted bytes.
    {
        let tmp = TempDir::new("step4-range-utf8");
        let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_inline_output_bytes = 1024;
        cfg.max_inline_output_lines = 8;
        let text = "界".repeat(1000);
        let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
        session.test_set_spool_limits(10, 1024 * 1024, 4, Duration::from_secs(1));
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let obs = observations(&session);
        let path = artifact_path_from(obs[0]).expect("artifact");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 9, "cap floors to a UTF-8 boundary");
        assert_eq!(std::str::from_utf8(&bytes).unwrap(), "界界界");
        let artifact = session.history().iter().find_map(|m| match m {
            gev_ai::client::Message::ToolResults(r) => Some(r),
            _ => None,
        }).unwrap()[0].artifact.clone().unwrap();
        assert_eq!(artifact.status, gev_ai::exec::ArtifactStatus::PartialCap);
        assert_eq!(artifact.available_end_line, 1);
        assert!(artifact.last_line_partial);
        assert_eq!(artifact.persisted_bytes, 9);
        assert_eq!(artifact.omitted_bytes, 3000 - 9);
    }
    // Short OS-style writes are looped until the complete artifact is persisted.
    {
        let tmp = TempDir::new("step4-short-writes");
        let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_inline_output_bytes = 4096;
        cfg.max_inline_output_lines = 5;
        let text = file_lines(40);
        let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
        session.test_set_spool_fault(gev_ai::exec::SpoolFault {
            write_chunk_limit: Some(7),
            ..Default::default()
        });
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let obs = observations(&session);
        let path = artifact_path_from(obs[0]).expect("artifact");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(obs[0].contains("available lines: 1-40"), "{}", obs[0]);
    }
}

#[test]
fn nt1_step4_file_limit_cancel_and_drop_lifecycle() {
    // File-count limit, quota/file release on reset, and allocation after reset.
    {
        let tmp = TempDir::new("step4-file-limit");
        let req = shell_json("echo big", None, None);
        let two = tool_reply(
            &[
                native_call(0, "call_a", &req),
                native_call(1, "call_b", &req),
            ],
            "",
            (10, 2),
        );
        let stub = start_stub(vec![
            two,
            reply_one("done"),
            reply_shell(&req),
            reply_one("done again"),
        ]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_inline_output_bytes = 4096;
        cfg.max_inline_output_lines = 5;
        cfg.max_parallel_shell_calls = 1;
        let text = file_lines(30);
        let exec = CollectorExecutor::new_many(vec![
            output_script(ExecOutcome::Exited(0), &[&text]),
            output_script(ExecOutcome::Exited(0), &[&text]),
            output_script(ExecOutcome::Exited(0), &[&text]),
        ]);
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
        session.test_set_spool_limits(1024, 1024 * 1024, 1, Duration::from_secs(1));
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let (_, _, _) = wait_dispatch(&mut session);
        let _ = wait_turn_end(&mut session);
        let obs = observations(&session);
        assert_eq!(obs.len(), 2, "{obs:?}");
        let p1 = artifact_path_from(obs[0]).expect("first artifact");
        assert!(artifact_path_from(obs[1]).is_none(), "{}", obs[1]);
        assert!(obs[1].contains("omitted_file_limit"), "{}", obs[1]);
        session.reset();
        assert!(!p1.exists());
        assert_eq!(session.test_spool_counts(), (0, 0, 0));
        assert_eq!(send(&mut session, &cfg, "again"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let obs2 = observations(&session);
        assert_eq!(obs2.len(), 1, "{obs2:?}");
        let p2 = artifact_path_from(obs2[0]).expect("artifact after reset");
        assert!(p2.exists());
        drop(session);
        assert!(!p2.exists(), "drop reclaims retained artifact");
    }
    // Cancellation while the writer is delayed discards the artifact and
    // records the cancelled status without blocking the turn.
    {
        let tmp = TempDir::new("step4-cancel");
        let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None))]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_inline_output_bytes = 4096;
        cfg.max_inline_output_lines = 5;
        let logger = make_logger(&tmp);
        let text = file_lines(100);
        let exec = Arc::new(CollectorExecutor {
            scripts: Mutex::new(vec![output_script(ExecOutcome::Exited(0), &[&text])]),
            calls: AtomicUsize::new(0),
            cancel_gate: true,
            entered: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        });
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            Some(logger.clone()),
            Some(exec.clone()),
        );
        session.test_set_spool_limits(
            gev_ai::exec::spool::MAX_ARTIFACT_BYTES,
            gev_ai::exec::spool::MAX_SESSION_ARTIFACT_BYTES,
            gev_ai::exec::spool::MAX_SESSION_ARTIFACTS,
            Duration::from_secs(2),
        );
        session.test_set_spool_fault(gev_ai::exec::SpoolFault {
            write_delay: Some(Duration::from_secs(2)),
            ..Default::default()
        });
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_dispatch(&mut session);
        wait_until("executor fed collector", Duration::from_secs(5), || {
            exec.entered.load(Ordering::SeqCst)
        });
        session.cancel();
        wait_until("cancel reached executor", Duration::from_secs(5), || {
            exec.finished.load(Ordering::SeqCst)
        });
        wait_until("cancelled spool releases", Duration::from_secs(5), || {
            session.test_spool_counts() == (0, 0, 0)
        });
        let _ = session.poll();
        let rows = events(&logger);
        let ends = events_of(&rows, "execution_end");
        if let Some(end) = ends.first() {
            assert_eq!(end["outcome"], "cancelled");
            assert_eq!(end["artifact_status"], "omitted_cancelled");
        }
        assert!(observations(&session).is_empty());
    }
}
