//! Native batch draining, cancellation, logical rounds, and replay routing.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

#[test]
fn native_batch_drains_in_order_before_one_follow_up() {
    use gev_ai::session::AnswerSink;

    let tmp = TempDir::new("native-drain");
    let secret = "canary-native-encoded";
    let first_args = r#"{"command":"echo \u0063anary-native-encoded"}"#;
    let bad_args = r#"{"command":"\u0063anary-native-encoded""#;
    let stub = start_stub(vec![
        tool_reply(&[
            native_call(9, "third", r#"{"command":"echo third","timeout_s":18446744073709551615}"#),
            native_call(2, "first", first_args),
            native_call(6, "refused", bad_args),
        ], "hidden commentary", (10, 2)),
        reply_one("final stdout"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_parallel_shell_calls = 1;
    let logger = make_logger(&tmp);
    let mock = Arc::new(MockExecutor::new());
    let inert = "<:SHELL_Start:>\nNEED: lines 1-1\n<:SHELL_End:>";
    mock.script_result(text_result(ExecutionId(0), ExecOutcome::Exited(0), inert));
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), Some(logger.clone()), Some(mock.clone()));
    session.add_secret(Some(secret));
    let (first_finished, first_result) = std::sync::mpsc::channel();
    let (join_first, hold_first) = std::sync::mpsc::channel();
    session.gate_worker_return(first_finished, hold_first);
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let initial = drive_until(&mut session, |batch| {
        batch.iter().any(|event| matches!(
            event,
            Outcome::AnswerCompleted {
                disposition: AnswerDisposition::ToolBatch,
                ..
            }
        ))
    });
    let first_id = session.live_dispatch().expect("first worker installed").execution_id;
    let mut answer = AnswerSink::new();
    for outcome in &initial {
        answer.apply(outcome);
    }
    assert!(initial.iter().any(|event| matches!(event, Outcome::ExecutionRefused { .. })));
    first_result.recv_timeout(Duration::from_secs(5)).unwrap();
    let release_third = gate_worker(&mut session);
    assert_eq!(answer.committed(), None);
    assert_eq!(session.history().len(), 1);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1);
    assert_eq!(mock.calls(), 1);
    assert!(session.poll().is_empty(), "worker return is an admission barrier");
    join_first.send(()).unwrap();
    let advanced = drive_until(&mut session, |batch| {
        batch.iter().any(|event| matches!(event, Outcome::ExecutionCompleted { .. }))
    });
    assert_ne!(first_id, session.live_dispatch().unwrap().execution_id);
    assert!(!session.cancel_execution(first_id));
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1);
    assert_eq!(session.history().len(), 1);
    assert_eq!(mock.calls(), 1);
    release_third.send(()).unwrap();
    for outcome in advanced.into_iter().chain(wait_turn_end(&mut session)) {
        answer.apply(&outcome);
    }
    assert_eq!(answer.committed(), Some("final stdout"));
    let requests = mock.requests();
    assert_eq!(requests[0].command, format!("echo {secret}"));
    assert_eq!(requests[1].command, "echo third");
    assert_eq!(requests[1].timeout, Duration::from_secs(u64::MAX));
    assert!(!requests[1].timeout_clamped);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 2);
    let follow: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
    assert_eq!(follow["messages"][2]["tool_calls"][0]["function"]["arguments"], first_args);
    assert_eq!(follow["messages"][2]["tool_calls"][1]["function"]["arguments"], bad_args);
    assert!(follow["messages"][3]["content"].as_str().unwrap().contains(inert));
    let events = events(&logger);
    let response = &events_of(&events, "request_end")[0];
    assert_eq!(response["tool_calls"][0]["provider_index"], 2);
    let invocations = events_of(&events, "native_invocation");
    let results = events_of(&events, "native_result");
    let requests = events_of(&events, "request_start");
    assert_eq!(requests[1]["consumes"].as_array().unwrap().len(), 3);
    for index in 0..3 {
        let invocation_id = &invocations[index]["invocation_id"];
        let link = &requests[1]["consumes"][index];
        assert_eq!(link["origin_request"], 1);
        assert_eq!(link["message_index"], index + 3);
        assert_eq!(&link["invocation_id"], invocation_id);
        let result = results
            .iter()
            .find(|result| &result["invocation_id"] == invocation_id)
            .expect("correlated result by invocation id");
        assert_eq!(&result["invocation_id"], invocation_id);
    }
    let log_text = all_logger_text(&logger);
    assert!(!log_text.contains(secret) && !log_text.contains("anary-native-encoded"));
}

#[test]
fn native_cancellation_discards_the_batch_and_records_unstarted_siblings() {
    let tmp = TempDir::new("native-cancel");
    let stub = start_stub(vec![tool_reply(&[
        native_call(0, "running", r#"{"command":"echo pending"}"#),
        native_call(1, "queued", r#"{"command":"echo must not run"}"#),
    ], "provisional commentary", (10, 2))]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_parallel_shell_calls = 1;
    let mock = Arc::new(MockExecutor::new());
    let logger = make_logger(&tmp);
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), Some(logger.clone()), Some(mock.clone()));
    let release = gate_worker(&mut session);
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let (_, id, _) = wait_dispatch(&mut session);
    assert!(!session.cancel().answer_had_text);
    assert!(session.history().is_empty());
    assert!(session.turn_id().is_none());
    assert!(session.execution_hold().is_some());
    release.send(()).unwrap();
    wait_until("custody settlement", Duration::from_secs(5), || session.execution_hold().is_none());
    assert!(!session.cancel_execution(id));
    assert!(session.poll().is_empty());
    assert_eq!(mock.calls(), 0);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1);
    let events = events(&logger);
    let invocations = events_of(&events, "native_invocation");
    let results = events_of(&events, "native_result");
    assert_eq!(invocations.len(), 2);
    assert_eq!(results[0]["status"], "cancelled");
    assert_eq!(results[1]["status"], "cancelled");
    assert_eq!(events_of(&events, "native_batch")[0]["status"], "cancelled");
    let starts = events_of(&events, "execution_start");
    let ends = events_of(&events, "execution_end");
    assert_eq!(starts.len(), 1);
    assert_eq!(ends.len(), 1);
    assert_eq!(starts[0]["invocation_id"], invocations[0]["invocation_id"]);
    assert_eq!(ends[0]["invocation_id"], invocations[0]["invocation_id"]);
    let pos = |kind: &str| events.iter().position(|event| event["kind"] == kind).unwrap();
    let turn_end = pos("turn_end");
    let execution_start = pos("execution_start");
    let execution_end = pos("execution_end");
    assert!(execution_start < execution_end);
    assert_eq!(ends[0]["outcome"], "cancelled");
    // Worker scheduling may put execution_start inside the turn or after
    // turn_end. Both are valid; a late row must have its matching amendment,
    // and an in-turn row must not add a spurious late-start amendment.
    let late_start = execution_start > turn_end;
    let late_end = execution_end > turn_end;
    assert!(late_end, "custody settlement follows the cancelled turn");
    let amends: Vec<_> = events_of(&events, "turn_amend");
    let reasons: Vec<_> = amends
        .iter()
        .map(|amend| amend["reason"].as_str().unwrap())
        .collect();
    let expected: Vec<_> = [
        late_start.then_some("late_execution_start"),
        late_end.then_some("late_execution_end"),
    ]
    .into_iter()
    .flatten()
    .collect();
    assert_eq!(reasons, expected);
}

#[test]
fn logical_rounds_freeze_usage_and_transport_timing_before_redispatch() {
    use gev_ai::session::{AnswerSink, RequestEndKind};
    for mode in ["off", "sync", "embedded", "degraded"] {
        let tmp = TempDir::new("logical-rounds");
        let stub = start_stub(vec![
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: /retry\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            tool_reply(&[native_call(0, "call_fixture", &shell_json("cargo test --lib", None, None))], "", (22, 2)),
            sse_response(&[content_delta("final answer")]),
        ]);
        let cfg = config(&tmp, &stub.base_url, true);
        let mock = Arc::new(MockExecutor::new());
        let mut result = ExecResult::new(ExecutionId(999), ExecOutcome::Exited(7));
        result.duration = Duration::from_millis(37);
        mock.script_result(result);
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            (mode == "sync").then(|| make_logger(&tmp)),
            Some(mock.clone()),
        );
        let mut recording =
            matches!(mode, "embedded" | "degraded").then(gev_ai::ailog::BlockedRecording::new);
        if let Some(r) = &mut recording {
            session.attach_logger(r.log.clone()).unwrap();
            if mode == "degraded" {
                r.fault("ordinary", false);
            }
        }
        session.reserve_turn_id();
        session.abandon_turn_reservation();
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let mut sink = AnswerSink::new();
        let first = session.current_request().unwrap();
        assert_eq!(first.origin.turn, 2);
        assert_eq!(first.origin.request, 1);
        session.wait_for_request_worker();
        if let Some(r) = &mut recording {
            r.fault("ok", false);
        }
        let timing = session
            .current_request()
            .unwrap()
            .provider_duration_ms
            .unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let batch = session.poll();
        for event in &batch {
            sink.apply(event);
        }
        assert!(
            batch.iter().any(|event| matches!(
                event,
                Outcome::AnswerCompleted {
                    disposition: AnswerDisposition::ToolBatch,
                    ..
                }
            )),
            "{batch:?}"
        );
        assert!(
            batch.iter().any(|event| matches!(
                event,
                Outcome::ExecutionStarted { command, .. } if command == "cargo test --lib"
            )),
            "{batch:?}"
        );
        let first_done = session.last_request().unwrap();
        assert_eq!(first_done.origin, first.origin);
        assert_eq!(first_done.end, Some(RequestEndKind::Done));
        assert_eq!(first_done.provider_duration_ms, Some(timing));
        assert!(first_done.host_elapsed.as_millis() >= u128::from(timing) + 20);
        assert!(first_done.ttft_ms.is_some());
        assert_eq!(first_done.usage.as_ref().unwrap().prompt_tokens, Some(22));
        let view = session.live_dispatch().expect("shell worker installed");
        let id = view.execution_id;
        assert_eq!(view.command.text, "cargo test --lib");
        assert_eq!(view.origin.request, 1);

        let batch = drive_until(&mut session, |b| {
            b.iter().any(|o| matches!(o, Outcome::ExecutionCompleted { .. }))
        });
        for event in &batch {
            sink.apply(event);
        }
        assert!(
            batch.iter().any(|o| matches!(
                o,
                Outcome::ExecutionCompleted { execution_id, result }
                    if *execution_id == id && result.exit_code == Some(7) && result.duration_ms == 37
            )),
            "{batch:?}"
        );
        assert_eq!(mock.requests()[0].timeout, Duration::from_secs(300));
        assert!(session.live_dispatch().is_none());
        assert_eq!(session.current_request().unwrap().origin.request, 2);
        for event in wait_turn_end(&mut session) {
            sink.apply(&event);
        }
        assert_eq!(sink.committed(), Some("final answer"));
        assert_eq!(session.request_ordinal(), 2);
        assert!(session.last_request().unwrap().usage.is_none());
        assert_eq!(lock_unpoisoned(&stub.bodies).len(), 3);
        if let Some(r) = recording {
            let rows = r.release();
            let starts = events_of(&rows, "request_start");
            assert_eq!(starts.len(), if mode == "degraded" { 1 } else { 2 });
            let last = starts.last().unwrap();
            assert_eq!(last["turn_id"], 2);
            assert_eq!(last["request_id"], 2);
            assert_eq!(last["consumes"][0]["origin_request"], 1);
            assert_eq!(last["consumes"][0]["invocation_id"], id.0);
            let exec = events_of(&rows, "execution_start")[0];
            assert_eq!(exec["origin_turn"], view.origin.turn);
            assert_eq!(exec["origin_request"], view.origin.request);
            assert!(events_of(&rows, "retrieval").is_empty());
            if mode == "degraded" {
                assert_eq!(last["recording_incomplete"], true);
                assert_eq!(last["suppressed_ends"], 1);
            }
        }
    }
}

#[test]
fn unresolved_cleanup_refuses_same_turn_without_replacing_custody() {
    use gev_ai::exec::CustodyPhase;
    let tmp = TempDir::new("local-busy");
    let command = reply_shell(&shell_json("echo test", None, None));
    let stub = start_stub(vec![command.clone(), command, reply_one("done")]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.mint_custody_in_phase(CustodyPhase::Unresolved);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let (_, _, view) = wait_dispatch(&mut session);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes
        .iter()
        .any(|o| matches!(o, Outcome::ExecutionRefused { reason, .. }
        if reason.contains("still active"))));
    assert_eq!(
        session.custody_status().unwrap().dispatch_id,
        view.dispatch_id
    );
    assert_eq!(mock.calls(), 1);
    assert_eq!(
        send(&mut session, &cfg, "again"),
        SendOutcome::Refused(Refusal::ExecutionActive)
    );
    let rows = events(&logger);
    for kind in ["execution_start", "execution_end", "execution_attempt"] {
        assert_eq!(events_of(&rows, kind).len(), 1);
    }
    mock.set_custody_phase(mock.last_custody_id().unwrap(), CustodyPhase::Reclaimed);
    session.poll();
}

#[test]
fn missing_scope_defaults_cwd_and_resolves_shell_at_first_use() {
    let tmp = TempDir::new("scope");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo test", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let start = std::env::current_dir().unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_executor(mock.clone()).unwrap();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(outcome,
        Outcome::ExecutionCompleted { .. }
    )), "{outcomes:?}");
    let requests = lock_unpoisoned(&stub.bodies);
    assert_eq!(requests.len(), 2);
    let body: serde_json::Value = serde_json::from_slice(&requests[0]).unwrap();
    assert_eq!(body["tools"][0]["function"]["name"], "shell");
    let calls = mock.requests();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].cwd, start);
    assert!(calls[0].shell.executable.is_absolute());
}

#[test]
fn native_cleanup_failed_sibling_does_not_stop_its_batch_peer() {
    use gev_ai::exec::CustodyPhase;
    let tmp = TempDir::new("native-cleanup-sibling");
    let stub = start_stub(vec![
        tool_reply(
            &[
                native_call(0, "first", r#"{"command":"echo first"}"#),
                native_call(1, "second", r#"{"command":"echo second"}"#),
            ],
            "",
            (10, 2),
        ),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.mint_custody_in_phase(CustodyPhase::Unresolved);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(mock.calls(), 2, "the cleanup-failed sibling does not cancel its peer");
    assert_eq!(
        outcomes.iter().filter(|o| matches!(o, Outcome::ExecutionCompleted { .. })).count(),
        2
    );
    assert!(!outcomes.iter().any(|o| matches!(o, Outcome::ExecutionRefused { .. })));
    assert_eq!(
        send(&mut session, &cfg, "again"),
        SendOutcome::Refused(Refusal::ExecutionActive)
    );

    let requests = lock_unpoisoned(&stub.bodies);
    assert_eq!(requests.len(), 2);
    let follow: serde_json::Value = serde_json::from_slice(&requests[1]).unwrap();
    let messages = follow["messages"].as_array().unwrap();
    assert_eq!(messages[2]["tool_calls"].as_array().unwrap().len(), 2);
    assert!(messages[3]["content"].as_str().unwrap().contains("cleanup failed"));
    assert!(messages[4]["content"].as_str().unwrap().contains("cleanup failed"));
    drop(requests);

    let rows = events(&logger);
    let invocations = events_of(&rows, "native_invocation");
    let results = events_of(&rows, "native_result");
    assert_eq!(invocations.len(), 2);
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|result| result["status"] == "failed"));
    assert!(results.iter().all(|result| result["error_kind"] == "execution"));
    assert_eq!(events_of(&rows, "execution_start").len(), 2);
    assert_eq!(events_of(&rows, "execution_end").len(), 2);
    assert_eq!(events_of(&rows, "execution_attempt").len(), 0);
    let follow_start = events_of(&rows, "request_start")[1];
    for index in 0..2 {
        assert_eq!(follow_start["consumes"][index]["invocation_id"], invocations[index]["invocation_id"]);
        assert_eq!(follow_start["consumes"][index]["invocation_id"], results[index]["invocation_id"]);
    }

    // The batch left two unresolved charges; abandon both before checking
    // the Session barrier clears.
    while session.abandon_custody().is_some() {}
    session.poll();
    assert!(session.custody_status().is_none());
}

#[test]
fn native_replay_route_change_dispatches_next_request() {
    for change in ["model", "endpoint"] {
        let tmp = TempDir::new(&format!("native-route-{change}"));
        let stub = start_stub(vec![
            reply_shell(&shell_json("echo once", None, None)),
            reply_one("first final"),
            reply_one("changed final"),
        ]);
        let cfg = config(&tmp, &stub.base_url, true);
        let mock = Arc::new(MockExecutor::new());
        mock.script_outcome(ExecOutcome::Exited(0));
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            None,
            Some(mock.clone()),
        );
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        wait_dispatch(&mut session);
        let outcomes = wait_turn_end(&mut session);
        assert!(outcomes.iter().any(|outcome| matches!(outcome,
            Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
        )));
        let mut changed = cfg.clone();
        if change == "model" {
            changed.model = "other/model".to_string();
        } else {
            changed.base_url = format!("{}/other", stub.base_url);
        }
        session.set_config(changed.clone());
        assert_eq!(
            send(&mut session, &changed, "changed"),
            SendOutcome::Dispatched,
            "{change}: provider/model switching is attempted"
        );
        let outcomes = wait_turn_end(&mut session);
        assert!(outcomes.iter().any(|outcome| matches!(outcome,
            Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
        )));
        let requests = lock_unpoisoned(&stub.bodies);
        assert_eq!(requests.len(), 3);
        if change == "model" {
            let body: serde_json::Value = serde_json::from_slice(&requests[2]).unwrap();
            assert_eq!(body["model"], "other/model");
        }
        drop(requests);
        assert_eq!(mock.calls(), 1);
    }
}
