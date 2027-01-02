//! The session's cumulative active time: one monotonic window per committed
//! turn, accumulated across turns, interruptions and resumes.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

use gev_ai::session::state::read_state;

#[test]
fn active_time_spans_turns_and_excludes_the_idle_gap_between_them() {
    let tmp = TempDir::new("active-turns");
    let stub = start_stub(vec![reply_one("first done"), reply_one("second done")]);
    let cfg = config(&tmp, &stub.base_url, false);
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, None);
    assert_eq!(session.active_time(), Duration::ZERO);

    assert_eq!(send(&mut session, &cfg, "first"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let first = turn_summaries(&outcomes);
    assert_eq!(first.len(), 1, "{outcomes:?}");
    // The window opens at the turn commit, so it covers at least the span the
    // turn's own duration measures.
    assert!(
        first[0].session_active_ms >= first[0].duration_ms,
        "{:?}",
        first[0]
    );
    assert!(first[0].session_active_ms > 0, "{:?}", first[0]);
    let after_first = session.active_time();
    assert!(after_first > Duration::ZERO);

    // Waiting for the user is not active time.
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(session.active_time(), after_first);

    assert_eq!(send(&mut session, &cfg, "second"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let second = turn_summaries(&outcomes);
    assert_eq!(second.len(), 1, "{outcomes:?}");
    // One cumulative counter: the second turn reports the session total, not
    // its own window, and it starts where the first turn left off.
    assert!(
        second[0].session_active_ms >= first[0].session_active_ms,
        "{:?} vs {:?}",
        second[0],
        first[0]
    );
    assert!(session.active_time() > after_first);
}

#[test]
fn active_time_measures_elapsed_not_the_sum_of_parallel_activities() {
    let tmp = TempDir::new("active-parallel");
    let stub = start_stub(vec![
        tool_reply(
            &[
                native_call(0, "a", &shell_json("echo a", None, None)),
                native_call(1, "b", &shell_json("echo b", None, None)),
            ],
            "",
            (10, 2),
        ),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock),
    );
    let started = Instant::now();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let wall = started.elapsed();
    let summaries = turn_summaries(&outcomes);
    assert_eq!(summaries.len(), 1, "{outcomes:?}");
    assert_eq!(summaries[0].tool_calls, 2);
    // Two executions in one batch are covered by one window: the active time
    // is the elapsed span, never the sum of the activities inside it.
    let active = session.active_time();
    assert!(active > Duration::ZERO);
    assert!(active <= wall, "{active:?} > {wall:?}");
    assert!(
        summaries[0].session_active_ms <= wall.as_millis() as u64,
        "{:?} > {wall:?}",
        summaries[0]
    );
}

#[test]
fn an_interrupted_turn_banks_its_time_and_closes_the_window() {
    let tmp = TempDir::new("active-cancel");
    // No reply: the worker is gated, so the turn is open while we cancel it.
    let stub = start_stub(vec![reply_one("never lands")]);
    let cfg = config(&tmp, &stub.base_url, false);
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, None);
    let release = gate_worker(&mut session);
    assert_eq!(send(&mut session, &cfg, "first"), SendOutcome::Dispatched);
    std::thread::sleep(Duration::from_millis(40));
    let _ = session.cancel();
    let banked = session.active_time();
    assert!(banked >= Duration::from_millis(30), "{banked:?}");

    // Interrupted: the closed window does not keep growing.
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(session.active_time(), banked);

    // The interruption neither cleared nor reset the counter: the next turn
    // continues from the banked duration.
    release.send(()).unwrap();
    assert_eq!(send(&mut session, &cfg, "second"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    assert!(session.active_time() > banked, "{:?} <= {banked:?}", session.active_time());
}

#[test]
fn active_time_persists_as_a_duration_and_resumes_idle() {
    let tmp = TempDir::new("active-resume");
    let stub = start_stub(vec![reply_one("first done"), reply_one("second done")]);
    let cfg = config(&tmp, &stub.base_url, false);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        None,
    );
    session.enable_state_persistence();
    assert_eq!(send(&mut session, &cfg, "first"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let banked = session.active_time();
    assert!(banked > Duration::ZERO);
    session.save_state().unwrap();
    let saved_ms = read_state(&logger.session_dir().join("state.json"))
        .unwrap()
        .active_ms;
    assert!(saved_ms > 0);
    assert_eq!(saved_ms, session.active_ms());
    drop(session);

    let mut resumed = Session::resume(logger.session_dir()).unwrap();
    // The accumulated duration survives; the closed-to-resumed gap does not.
    assert_eq!(resumed.active_ms(), saved_ms);
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(resumed.active_ms(), saved_ms);

    // A new turn on the resumed session adds to the restored total.
    resumed.set_config(cfg.clone());
    resumed
        .attach_exec_scope(scope(&tmp, shell_file(&tmp)))
        .unwrap();
    assert_eq!(send(&mut resumed, &cfg, "second"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut resumed);
    let summaries = turn_summaries(&outcomes);
    assert_eq!(summaries.len(), 1, "{outcomes:?}");
    assert!(
        summaries[0].session_active_ms > saved_ms,
        "{:?} vs {saved_ms}",
        summaries[0]
    );
    assert!(resumed.active_time() > Duration::from_millis(saved_ms));
}
