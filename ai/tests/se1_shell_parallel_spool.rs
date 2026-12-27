//! Spool behavior under parallel load.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// ---- NT6 Part 2: spool under parallel load ----

#[test]
fn nt6_part2_concurrent_artifacts_count_actual_bytes_without_starvation() {
    use std::sync::Condvar;
    let tmp = TempDir::new("nt6-p2-actual-bytes");
    let commands: Vec<String> = (0..10).map(|i| format!("echo c{i}")).collect();
    let stub = start_stub(vec![batch_reply(&commands), reply_one("final")]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 6;
    cfg.max_parallel_shell_calls = 10;
    let barrier = Arc::new((Mutex::new(0usize), Condvar::new()));
    let closure_barrier = barrier.clone();
    let executor = ProbeExecutor::new(move |req, _control| {
        let (lock, cv) = &*closure_barrier;
        let mut arrived = lock_unpoisoned(lock);
        *arrived += 1;
        cv.notify_all();
        while *arrived < 10 {
            let (next, timeout) = cv
                .wait_timeout(arrived, Duration::from_secs(5))
                .unwrap();
            arrived = next;
            assert!(!timeout.timed_out(), "all ten siblings overlap");
        }
        drop(arrived);
        let text = format!("{}\n", req.command).repeat(100);
        let output = gev_ai::exec::collect_for_request(req, &[text.as_bytes()]);
        let mut result = ExecResult::new(req.execution_id, ExecOutcome::Exited(0));
        result.output = output;
        result
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(executor.clone()),
    );
    // Delay every writer before its actual-byte reservation. An upfront
    // 8 MiB-per-artifact reservation would exhaust 64 MiB here and starve
    // late siblings even though their total output is tiny.
    session.test_set_spool_fault(gev_ai::exec::SpoolFault {
        write_delay: Some(Duration::from_millis(100)),
        ..Default::default()
    });
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(executor.calls(), 10, "{outcomes:?}");
    assert_eq!(executor.max_active(), 10, "all ten executions overlapped");
    let obs = observations(&session);
    assert_eq!(obs.len(), 10, "{obs:?}");
    assert_eq!(
        obs.iter().filter(|o| artifact_path_from(o).is_some()).count(),
        10,
        "no sibling starved on quota reservation: {obs:?}"
    );
    let (retained_files, retained_bytes, active) = session.test_spool_counts();
    assert_eq!(retained_files, 10);
    assert_eq!(active, 0);
    assert!(retained_bytes > 0 && retained_bytes < 1024 * 1024, "{retained_bytes}");
    let saved: Vec<_> = session
        .history()
        .iter()
        .filter_map(|m| match m {
            gev_ai::client::Message::ToolResults(results) => Some(results),
            _ => None,
        })
        .flatten()
        .map(|r| r.artifact.as_ref().expect("artifact metadata"))
        .collect();
    assert_eq!(saved.len(), 10);
    assert!(saved.iter().all(|a| a.status == gev_ai::exec::ArtifactStatus::Available));
    assert_eq!(
        saved.iter().map(|a| a.persisted_bytes).sum::<usize>(),
        retained_bytes
    );
    session.reset();
    assert_eq!(session.test_spool_counts(), (0, 0, 0));
}

#[test]
fn nt6_part2_actual_file_limit_caps_concurrent_artifacts_and_states_omission() {
    let tmp = TempDir::new("nt6-p2-file-limit");
    let commands: Vec<String> = (0..32).map(|i| format!("echo f{i}")).collect();
    let stub = start_stub(vec![
        batch_reply(&commands),
        reply_one("final"),
        reply_shell(&shell_json("echo extra", None, None)),
        reply_one("done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 6;
    cfg.max_parallel_shell_calls = 32;
    let executor = ProbeExecutor::new(|req, _control| {
        let text = format!("{}\n", req.command).repeat(80);
        let output = gev_ai::exec::collect_for_request(req, &[text.as_bytes()]);
        let mut result = ExecResult::new(req.execution_id, ExecOutcome::Exited(0));
        result.output = output;
        result
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(executor.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(executor.calls(), 32, "all first-turn commands still run");
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, Outcome::ExecutionCompleted { .. }))
            .count(),
        32
    );
    assert_eq!(session.test_spool_counts(), (32, session.test_spool_counts().1, 0));
    assert_eq!(
        observations(&session)
            .iter()
            .filter(|o| artifact_path_from(o).is_some())
            .count(),
        32
    );
    // A further command in the same Session runs, but the session is at
    // its 32-file limit, so its overflow artifact must be omitted visibly.
    assert_eq!(send(&mut session, &cfg, "more"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(executor.calls(), 33, "commands still run at the file limit");
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, Outcome::ExecutionCompleted { .. }))
            .count(),
        1
    );
    let obs = observations(&session);
    assert_eq!(obs.len(), 33, "{obs:?}");
    assert_eq!(
        obs.iter().filter(|o| artifact_path_from(o).is_some()).count(),
        32,
        "session file limit 32 holds under concurrent writes"
    );
    let omitted: Vec<_> = obs
        .iter()
        .filter(|o| artifact_path_from(o).is_none())
        .collect();
    assert_eq!(omitted.len(), 1);
    assert!(omitted[0].contains("omitted_file_limit"), "{}", omitted[0]);
    let (files, _, active) = session.test_spool_counts();
    assert_eq!((files, active), (32, 0));
    session.reset();
    assert_eq!(session.test_spool_counts(), (0, 0, 0));
}

#[test]
fn nt6_part2_concurrent_writers_cannot_exceed_session_quota() {
    let tmp = TempDir::new("nt6-p2-quota");
    let commands: Vec<String> = (0..8).map(|i| format!("echo q{i}")).collect();
    let stub = start_stub(vec![batch_reply(&commands), reply_one("final")]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 6;
    cfg.max_parallel_shell_calls = 8;
    let executor = ProbeExecutor::new(|req, _control| {
        let text = format!("{}\n", req.command).repeat(150);
        let output = gev_ai::exec::collect_for_request(req, &[text.as_bytes()]);
        let mut result = ExecResult::new(req.execution_id, ExecOutcome::Exited(0));
        result.output = output;
        result
    });
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(executor.clone()),
    );
    session.test_set_spool_limits(4096, 3000, 32, Duration::from_secs(1));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(executor.calls(), 8, "all commands still run");
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, Outcome::ExecutionCompleted { .. }))
            .count(),
        8
    );
    let (files, retained_bytes, active) = session.test_spool_counts();
    assert!(retained_bytes <= 3000, "session quota exceeded: {retained_bytes}");
    assert_eq!(retained_bytes, 3000);
    assert_eq!(active, 0);
    assert_eq!(files, 3, "two complete artifacts and one quota-partial artifact");
    let obs = observations(&session);
    assert_eq!(obs.len(), 8, "{obs:?}");
    let results: Vec<_> = session
        .history()
        .iter()
        .filter_map(|m| match m {
            gev_ai::client::Message::ToolResults(results) => Some(results),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(results.len(), 8);
    let available = results
        .iter()
        .filter(|r| {
            r.artifact
                .as_ref()
                .is_some_and(|a| a.status == gev_ai::exec::ArtifactStatus::Available)
        })
        .count();
    let partial = results
        .iter()
        .filter(|r| {
            r.artifact
                .as_ref()
                .is_some_and(|a| a.status == gev_ai::exec::ArtifactStatus::PartialQuota)
        })
        .count();
    assert_eq!((available, partial), (2, 1));
    assert_eq!(
        results
            .iter()
            .filter_map(|r| r.artifact.as_ref())
            .map(|a| a.persisted_bytes)
            .sum::<usize>(),
        3000
    );
    assert_eq!(
        obs.iter().filter(|o| o.contains("partial_quota")).count(),
        1,
        "{obs:?}"
    );
    assert_eq!(
        obs.iter()
            .filter(|o| o.contains("omitted_quota_exhausted"))
            .count(),
        5,
        "{obs:?}"
    );
    session.reset();
    assert_eq!(session.test_spool_counts(), (0, 0, 0));
}

#[test]
fn nt6_part2_poll_path_does_not_block_on_writer_settlement() {
    let tmp = TempDir::new("nt6-p2-poll-nonblocking");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo big", None, None)),
        reply_one("done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 6;
    let text = file_lines(40);
    let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(exec.clone()),
    );
    session.test_set_spool_limits(
        gev_ai::exec::spool::MAX_ARTIFACT_BYTES,
        gev_ai::exec::spool::MAX_SESSION_ARTIFACT_BYTES,
        gev_ai::exec::spool::MAX_SESSION_ARTIFACTS,
        Duration::from_millis(500),
    );
    session.test_set_spool_fault(gev_ai::exec::SpoolFault {
        write_delay: Some(Duration::from_secs(2)),
        ..Default::default()
    });
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !exec.finished.load(Ordering::SeqCst) {
        let _ = session.poll();
        assert!(Instant::now() < deadline, "executor did not finish");
        std::thread::sleep(Duration::from_millis(3));
    }
    let started = Instant::now();
    let polled = session.poll();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(250),
        "Session::poll blocked on writer settle for {elapsed:?}"
    );
    assert!(!polled.iter().any(|o| matches!(o, Outcome::TurnEnded)));
    let started_turn = Instant::now();
    let _ = wait_turn_end(&mut session);
    let turn_elapsed = started_turn.elapsed();
    assert!(
        turn_elapsed < Duration::from_secs(2),
        "deadline did not bound writer wait: {turn_elapsed:?}"
    );
    let obs = observations(&session);
    assert_eq!(obs.len(), 1, "{obs:?}");
    assert!(artifact_path_from(obs[0]).is_none());
    assert!(obs[0].contains("omitted_write_deadline"), "{}", obs[0]);
    wait_until("deadline-cancelled writer cleans up", Duration::from_secs(3), || {
        session.test_spool_counts() == (0, 0, 0)
    });
}
