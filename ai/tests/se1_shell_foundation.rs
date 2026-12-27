//! SE1 — shell-execution foundation, end-to-end through `Session`
//! with blocking fake providers, mock executors and native Windows probes.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// ---- 1. Disabled capability ----

#[test]
fn se1_disabled_shell_reply_is_final_text_and_prompt_unchanged() {
    let tmp = TempDir::new("disabled");
    let request_text = legacy_shell_text(&shell_json("echo should-not-run", None, None));
    let stub = start_stub(vec![reply_one(&request_text)]);
    let cfg = config(&tmp, &stub.base_url, false);
    let logger = make_logger(&tmp);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "run it"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(
        outcomes
            .iter()
            .any(|o| matches!(o, Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. })),
        "disabled SHELL text is a final answer: {outcomes:?}"
    );
    assert_eq!(mock.calls(), 0, "zero executor calls");
    // Exact bytes in history.
    let last_assistant = session
        .history()
        .iter()
        .rev()
        .find(|m| matches!(m, gev_ai::client::Message::Assistant { .. }))
        .expect("assistant history entry");
    assert_eq!(last_assistant.content(), request_text, "exact reply bytes stay in history");
    // No shell budget consumed: no shell aggregate fields in the turn.
    let evs = events(&logger);
    let turn_end = events_of(&evs, "turn_end");
    assert_eq!(turn_end.len(), 1);
    assert!(turn_end[0].get("shell_attempts").is_none());
    assert!(turn_end[0].get("shell_executions").is_none());
    assert!(events_of(&evs, "execution_start").is_empty());
    assert!(events_of(&evs, "execution_attempt").is_empty());
    // Prompt is byte-identical to pre-SE1 and carries no SHELL grammar.
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert_eq!(system, system_content(&cfg));
    assert!(!system.contains("<:SHELL_Start:>"));
}

#[test]
fn se1_f_capability_snapshot_survives_profile_edit_and_next_turn_uses_fresh_config() {
    let tmp = TempDir::new("se1f-snapshot");
    let request_text = shell_json("echo once", None, None);
    let stub = start_stub(vec![
        reply_shell(&request_text),
        reply_one("done"),
        reply_one(&legacy_shell_text(&request_text)),
    ]);
    let enabled = config(&tmp, &stub.base_url, true);
    let disabled = config(&tmp, &stub.base_url, false);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &enabled,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock.clone()),
    );
    assert_eq!(send(&mut session, &enabled, "first"), SendOutcome::Dispatched);
    session.set_config(disabled.clone());
    wait_dispatch(&mut session);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(mock.calls(), 1, "admitted shell snapshot survives");
    assert!(outcomes.iter().any(|o| matches!(
        o,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )));

    // The new capability cannot replay a conversation with native calls.
    assert_eq!(send(&mut session, &disabled, "second"), SendOutcome::Refused(Refusal::ReplayRequiresReset));
    session.reset();
    assert_eq!(send(&mut session, &disabled, "second"), SendOutcome::Dispatched);
    session.set_config(enabled.clone());
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(mock.calls(), 1, "subsequent turn does not execute under disabled shell");
    assert!(!outcomes
        .iter()
        .any(|o| matches!(o, Outcome::ExecutionCompleted { .. })));
    assert!(outcomes.iter().any(|o| matches!(
        o,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )));
    let last_assistant = session
        .history()
        .iter()
        .rev()
        .find(|m| matches!(m, gev_ai::client::Message::Assistant { .. }))
        .expect("assistant history entry");
    assert_eq!(last_assistant.content(), legacy_shell_text(&request_text));
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 3);
}

// ---- 2. Enabled without an executor ----

#[test]
fn se1_logger_absence_changes_nothing_about_result_delivery() {
    let tmp = TempDir::new("nolog");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo hi", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.script_result_with(
        ExecOutcome::Exited(0),
        OutputExcerpt {
            text: "no-log-output".to_string(),
            raw_bytes_observed: 13,
            sanitised_bytes_produced: 13,
            retained_bytes: 13,
            omitted_bytes: 0,
            sanitised_lines_produced: 1,
            retained_lines: 1,
            omitted_lines: 0,
            capture: CaptureStatus::Complete,
        },
        CleanupStatus::Complete,
        0,
    );
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    wait_dispatch(&mut session);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|o| matches!(
        o,
        Outcome::ExecutionCompleted { result, .. }
            if result.outcome == "exited" && result.exit_code == Some(0)
    )));
    assert!(outcomes.iter().any(|o| matches!(
        o,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )));
    assert_eq!(mock.calls(), 1);
    let obs = observations(&session);
    assert_eq!(obs.len(), 1);
    assert!(obs[0].contains("no-log-output"), "{}", obs[0]);
}

#[test]
fn enabled_without_executor_advertises_and_reports_tool_error() {
    let tmp = TempDir::new("noexec");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo hi", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        None,
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(outcome,
        Outcome::ExecutionRefused { reason, .. } if reason.contains("no shell executor attached")
    )));
    assert!(!outcomes.iter().any(|outcome| matches!(outcome,
        Outcome::ExecutionCompleted { .. }
    )));
    assert!(session.live_dispatch().is_none());
    let requests = lock_unpoisoned(&stub.bodies);
    assert_eq!(requests.len(), 2);
    let body: serde_json::Value = serde_json::from_slice(&requests[0]).unwrap();
    assert_eq!(body["tools"][0]["function"]["name"], "shell");
    let follow: serde_json::Value = serde_json::from_slice(&requests[1]).unwrap();
    let messages = follow["messages"].as_array().unwrap();
    assert!(messages.iter().any(|message| {
        message["role"] == "tool"
            && message["content"].as_str().is_some_and(|text| text.contains("no shell executor attached"))
    }));
    let evs = events(&logger);
    let attempts = events_of(&evs, "execution_attempt");
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0]["disposition"], "refused");
}

// ---- 3. Strict grammar through the Session ----

#[test]
fn se1_strict_grammar_malformed_attempts_run_nothing_and_record() {
    let tmp = TempDir::new("grammar");
    let malformed = [
        "{bad json".to_string(),
        r#"{"command":"x","env":{}}"#.to_string(),
        r#"{"command":"x","command":"y"}"#.to_string(),
        r#"{"command":"x","timeout_s":"5"}"#.to_string(),
        r#"{"command":"x","timeout_s":0}"#.to_string(),
    ];
    let mut script: Vec<String> = malformed.iter().map(|args| reply_shell(args)).collect();
    script.push(reply_one("done"));
    let stub = start_stub(script);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(mock.calls(), 0, "nothing runs for malformed requests");
    assert!(!outcomes
        .iter()
        .any(|o| matches!(o, Outcome::ExecutionCompleted { .. })));
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, Outcome::ExecutionRefused { .. }))
            .count(),
        malformed.len()
    );
    let discarded = outcomes
        .iter()
        .filter(|o| matches!(o, Outcome::AnswerCompleted { disposition: AnswerDisposition::ToolBatch, .. }))
        .count();
    assert_eq!(discarded, malformed.len(), "{outcomes:?}");
    let evs = events(&logger);
    let attempts = events_of(&evs, "execution_attempt");
    assert_eq!(attempts.len(), malformed.len());
    for attempt in &attempts {
        assert_eq!(attempt["executed"], false);
        assert_eq!(attempt["disposition"], "refused");
    }
    assert!(events_of(&evs, "execution_start").is_empty());
    assert!(events_of(&evs, "execution_end").is_empty());
    let turn_end = &events_of(&evs, "turn_end")[0];
    assert_eq!(turn_end["shell_attempts"], malformed.len() as u64);
    assert_eq!(turn_end["shell_executions"], 0);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), malformed.len() + 1);
}

// ---- 4. SHELL arbitration and inert retired NEED text ----

#[test]
fn retired_shell_and_need_text_are_inert() {
    // Both retired envelopes are ordinary content on an advertised turn.
    {
        let tmp = TempDir::new("arb-a");
        let both = format!("{}\nNEED: lines 1-1", legacy_shell_text(&shell_json("echo hi", None, None)));
        let stub = start_stub(vec![reply_one(&both)]);
        let cfg = config(&tmp, &stub.base_url, true);
        let logger = make_logger(&tmp);
        let mock = Arc::new(MockExecutor::new());
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            Some(logger.clone()),
            Some(mock.clone()),
        );
        assert_eq!(send(&mut session, &cfg, "q"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert!(outcomes.iter().any(|o| matches!(o, Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. })));
        let evs = events(&logger);
        assert!(events_of(&evs, "retrieval").is_empty());
        assert!(events_of(&evs, "execution_attempt").is_empty());
        assert_eq!(mock.calls(), 0);
    }
    // (b) Valid SHELL request containing NEED-like text: SHELL
    // request runs verbatim; retired NEED syntax is inert.
    {
        let tmp = TempDir::new("arb-b");
        let req = shell_json("echo 'NEED: lines 1-1'", None, None);
        let stub = start_stub(vec![reply_shell(&req), reply_one("done")]);
        let cfg = config(&tmp, &stub.base_url, true);
        let logger = make_logger(&tmp);
        let mock = Arc::new(MockExecutor::new());
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            Some(logger.clone()),
            Some(mock.clone()),
        );
        assert_eq!(send(&mut session, &cfg, "q"), SendOutcome::Dispatched);
        let (outs, _, view) = wait_dispatch(&mut session);
        assert!(outs.iter().any(|o| matches!(o, Outcome::AnswerCompleted { disposition: AnswerDisposition::ToolBatch, .. })));
        assert_eq!(view.command.text, "echo 'NEED: lines 1-1'");
        let _ = wait_turn_end(&mut session);
        assert_eq!(mock.calls(), 1);
        assert_eq!(events_of(&events(&logger), "retrieval").len(), 0);
    }
    // (c) Retired NEED-only reply with shell enabled: ordinary final
    // answer, no fetch/redispatch and no execution.
    {
        let tmp = TempDir::new("arb-c");
        let stub = start_stub(vec![reply_one("NEED: lines 1-1")]);
        let cfg = config(&tmp, &stub.base_url, true);
        let logger = make_logger(&tmp);
        let mock = Arc::new(MockExecutor::new());
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            Some(logger.clone()),
            Some(mock.clone()),
        );
        assert_eq!(send(&mut session, &cfg, "q"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert!(outcomes.iter().any(|o| matches!(
            o,
            Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
        )));
        assert!(events_of(&events(&logger), "retrieval").is_empty());
        assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1, "no redispatch");
        assert_eq!(mock.calls(), 0);
        let last_assistant = session
            .history()
            .iter()
            .rev()
            .find(|m| matches!(m, gev_ai::client::Message::Assistant { .. }))
            .unwrap();
        assert_eq!(last_assistant.content(), "NEED: lines 1-1");
    }
}

// ---- 5. Direct dispatch lifecycle ----

#[test]
fn historical_denial_is_readable_as_json() {
    let rows = parse_events(
        r#"{"kind":"execution_attempt","execution_id":7,"executed":false,"disposition":"denied","reason":"host denied"}"#,
    );
    let attempts = events_of(&rows, "execution_attempt");
    assert_eq!(attempts[0]["disposition"], "denied");
    assert_eq!(attempts[0]["executed"], false);
}

#[test]
fn se1_dispatch_prepares_exact_request_and_hides_environment() {
    let tmp = TempDir::new("dispatch");
    std::fs::create_dir_all(tmp.0.join("sub2")).unwrap();
    let req_text = shell_json("echo hi", Some("sub/../sub2"), Some(999));
    let stub = start_stub(vec![reply_shell(&req_text), reply_one("done")]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let (_outs, id, view) = wait_dispatch(&mut session);
    let expected_cwd = resolve_lexical_path(&tmp.0, Path::new("sub2"));
    assert_eq!(view.execution_id, id);
    assert_eq!(view.command.text, "echo hi");
    assert_eq!(view.dialect, ExecDialect::Bash);
    assert_eq!(view.cwd.text, expected_cwd.to_str().unwrap());
    let json = format!("{view:?}");
    assert!(!json.contains("\"env\""), "{json}");
    assert!(!json.contains("kept-value"), "{json}");
    assert!(!json.contains("token-value"), "{json}");
    assert!(!json.contains("SECRET_TOKEN"), "{json}");
    assert!(!json.contains("BASH_ENV"), "{json}");

    let outcomes = wait_turn_end(&mut session);
    assert_eq!(mock.calls(), 1, "exactly one call");
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let prepared = &requests[0];
    assert_eq!(prepared.dispatch_id, view.dispatch_id);
    assert_eq!(prepared.execution_id, id);
    assert_eq!(prepared.command, "echo hi");
    assert_eq!(prepared.cwd, expected_cwd);
    assert_eq!(prepared.shell.dialect, ExecDialect::Bash);
    assert_eq!(prepared.shell.executable, shell_file(&tmp));
    assert_eq!(prepared.timeout, Duration::from_secs(999));
    assert!(!prepared.timeout_clamped);
    let get = |name: &str| {
        prepared
            .env
            .iter()
            .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(name))
            .map(|(_, v)| v.to_string_lossy().into_owned())
    };
    assert_eq!(get("PATH").as_deref(), Some("/usr/bin"));
    assert_eq!(get("KEEP").as_deref(), Some("kept-value"));
    assert_eq!(get("GIT_PAGER").as_deref(), Some("cat"), "deterministic addition");
    assert_eq!(get("BASH_ENV"), None);
    assert_eq!(get("ENV"), None);
    assert_eq!(get("GEV_AI_LOG_DIR"), None);
    assert_eq!(get("SECRET_TOKEN"), None);
    assert_eq!(get("OPENROUTER_API_KEY"), None);

    assert!(outcomes.iter().any(|o| matches!(
        o,
        Outcome::ExecutionCompleted { execution_id, result }
            if *execution_id == id
                && result.outcome == "exited"
                && result.exit_code == Some(0)
                && result.cleanup == "complete"
                && !result.timeout_clamped
    )));
    let evs = events(&logger);
    let starts = events_of(&evs, "execution_start");
    let ends = events_of(&evs, "execution_end");
    assert_eq!(starts.len(), 1);
    assert_eq!(ends.len(), 1);
    assert_eq!(starts[0]["turn_id"], 1);
    assert_eq!(starts[0]["execution_id"], id.0);
    assert_eq!(starts[0]["origin_turn"], 1);
    assert_eq!(starts[0]["origin_request"], 1);
    assert_eq!(starts[0]["command"], "echo hi");
    assert_eq!(starts[0]["dialect"], "bash");
    assert_eq!(starts[0]["executable"].as_str().unwrap(), shell_file(&tmp).to_string_lossy());
    assert_eq!(starts[0]["cwd"].as_str().unwrap(), expected_cwd.to_string_lossy());
    assert_eq!(starts[0]["timeout_s"], 999);
    assert_eq!(starts[0]["timeout_clamped"], false);
    assert_eq!(starts[0]["process_started"], false);
    assert_eq!(ends[0]["execution_id"], id.0);
    assert_eq!(ends[0]["outcome"], "exited");
    assert_eq!(ends[0]["exit_code"], 0);
    assert_eq!(ends[0]["cleanup"], "complete");
    assert_eq!(ends[0]["capture_status"], "complete");
    assert_eq!(ends[0]["artifact_status"], "none");
    let turn_end = &events_of(&evs, "turn_end")[0];
    assert_eq!(turn_end["shell_attempts"], 1);
    assert_eq!(turn_end["shell_executions"], 1);
    assert!(turn_end["shell_duration_ms"].as_u64().is_some());
}

#[test]
fn stale_id_cannot_cancel_repeated_dispatch() {
    let tmp = TempDir::new("stale");
    let same = shell_json("echo same", None, None);
    let stub = start_stub(vec![reply_shell(&same), reply_shell(&same), reply_one("done")]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let (_, first, a) = wait_dispatch(&mut session);
    let release = gate_worker(&mut session);
    let (batch, second, b) = wait_dispatch(&mut session);
    assert!(batch.iter().any(
        |o| matches!(o, Outcome::ExecutionCompleted {execution_id,..} if *execution_id == first)
    ));
    assert_ne!(a.dispatch_id, b.dispatch_id);
    assert_ne!(first, second);
    assert_eq!((a.origin.request, b.origin.request), (1, 2));
    assert!(!session.cancel_execution(first));
    assert!(session.cancel_execution(second));
    release.send(()).unwrap();
    let end = wait_turn_end(&mut session);
    assert!(end.iter().any(
        |o| matches!(o, Outcome::ExecutionCompleted { execution_id, result }
        if *execution_id == second && result.outcome == "cancelled")
    ));
    assert_eq!(mock.calls(), 1);
    assert!(!session.cancel_execution(second));
}

#[test]
fn se1_missing_executable_spawn_fails() {
    // Missing executable at worker start: SpawnFailed, nothing
    // substituted, start/end pair still written (dispatched).
    {
        let tmp = TempDir::new("badexe");
        let stub = start_stub(vec![
            reply_shell(&shell_json("echo hi", None, None)),
            reply_one("done"),
        ]);
        let cfg = config(&tmp, &stub.base_url, true);
        let logger = make_logger(&tmp);
        let mock = Arc::new(MockExecutor::new());
        let missing = shell_file(&tmp);
        let mut session = shell_session(
            &cfg,
            scope(&tmp, missing.clone()),
            Some(logger.clone()),
            Some(mock.clone()),
        );
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let release = gate_worker(&mut session);
        wait_dispatch(&mut session);
        std::fs::remove_file(missing).unwrap();
        release.send(()).unwrap();
        let outcomes = wait_turn_end(&mut session);
        assert!(outcomes.iter().any(|o| matches!(
            o,
            Outcome::ExecutionCompleted { result, .. }
                if result.outcome == "spawn_failed"
                    && result.reason.as_deref().unwrap_or("").contains("shell executable does not exist")
        )), "{outcomes:?}");
        assert_eq!(mock.calls(), 0, "executor never called on preparation failure");
        let evs = events(&logger);
        assert_eq!(events_of(&evs, "execution_start").len(), 1);
        let ends = events_of(&evs, "execution_end");
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0]["outcome"], "spawn_failed");
        let obs = observations(&session);
        assert!(obs.iter().any(|o| o.contains("spawn failed")), "{obs:?}");
    }
}

// ---- 6. Identity / legitimate repetition ----

#[test]
fn se1_same_command_two_responses_two_executions_two_origins() {
    let tmp = TempDir::new("repeat");
    let same = shell_json("echo same", None, None);
    let stub = start_stub(vec![
        reply_shell(&same),
        reply_one("one"),
        reply_shell(&same),
        reply_one("two"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock.clone()),
    );
    for _answer in ["one", "two"] {
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let (_outs, _, view) = wait_dispatch(&mut session);
        assert_eq!(view.command.text, "echo same");
        let outs = wait_turn_end(&mut session);
        assert!(outs.iter().any(|o| matches!(o, Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. })));
    }
    assert_eq!(mock.calls(), 2, "legitimate repetition is never suppressed");
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    assert_ne!(requests[0].execution_id, requests[1].execution_id);
    assert_eq!(requests[0].execution_id, ExecutionId(1));
    assert_eq!(requests[1].execution_id, ExecutionId(2));
    let evs = events(&logger);
    let starts = events_of(&evs, "execution_start");
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0]["turn_id"], 1);
    assert_eq!(starts[0]["origin_turn"], 1);
    assert_eq!(starts[0]["origin_request"], 1);
    assert_eq!(starts[1]["turn_id"], 2);
    assert_eq!(starts[1]["origin_turn"], 2);
    assert_eq!(starts[1]["origin_request"], 1);
    // Origin matches the logged request_start (turn_id, request_id).
    let req_starts = events_of(&evs, "request_start");
    assert!(req_starts.iter().any(|r| r["turn_id"] == 1 && r["request_id"] == 1));
    assert!(req_starts.iter().any(|r| r["turn_id"] == 2 && r["request_id"] == 1));
    assert_eq!(events_of(&evs, "execution_end").len(), 2);
}

// ---- 7. Cancellation ----

#[test]
fn se1_cancellation_during_blocking_execute_and_precancelled_control() {
    // Session-level cancellation during a blocking mock execute.
    {
        let tmp = TempDir::new("cancel");
        let stub = start_stub(vec![
            reply_shell(&shell_json("echo block", None, None)),
            reply_one("done"),
        ]);
        let cfg = config(&tmp, &stub.base_url, true);
        let logger = make_logger(&tmp);
        let mock = Arc::new(MockExecutor::new().blocking_until_cancelled());
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            Some(logger.clone()),
            Some(mock.clone()),
        );
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let (_outs, id, _view) = wait_dispatch(&mut session);
        wait_until("mock entered execute", Duration::from_secs(5), || {
            mock.calls() == 1
        });
        assert!(session.cancel_execution(id));
        let outcomes = wait_turn_end(&mut session);
        let completed: Vec<&Outcome> = outcomes
            .iter()
            .filter(|o| matches!(o, Outcome::ExecutionCompleted { .. }))
            .collect();
        assert_eq!(completed.len(), 1, "exactly one terminal result: {outcomes:?}");
        assert!(matches!(
            completed[0],
            Outcome::ExecutionCompleted { result, .. } if result.outcome == "cancelled"
        ));
        assert!(mock.controls()[0].is_cancelled());
        let evs = events(&logger);
        assert_eq!(events_of(&evs, "execution_start").len(), 1);
        let ends = events_of(&evs, "execution_end");
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0]["outcome"], "cancelled");
    }
    // Contract-level pre-cancelled control: Cancelled, one result,
    // matching start/end records.
    {
        let tmp = TempDir::new("precancel");
        let logger = make_logger(&tmp);
        let mock = MockExecutor::new();
        mock.script_outcome(ExecOutcome::Exited(0));
        let control = ExecControl::new();
        control.cancel();
        let request = PreparedExecRequest {
            execution_id: ExecutionId(99),
            dispatch_id: gev_ai::exec::DispatchId::mint(),
            command: "echo pre".to_string(),
            shell: ResolvedShell {
                dialect: ExecDialect::Sh,
                executable: shell_file(&tmp),
            },
            cwd: tmp.0.path().to_path_buf(),
            env: Vec::new(),
            timeout: Duration::from_secs(120),
            timeout_clamped: false,
            output_limits: Default::default(),
            spill: None,
        };
        write_execution_start(Some(&logger), 1, (1, 1), &request);
        let result = mock.execute(
            request,
            control,
            Arc::new(gev_ai::exec::NullSink),
        );
        write_execution_end(Some(&logger), 1, &result);
        assert_eq!(result.outcome, ExecOutcome::Cancelled);
        assert_eq!(mock.calls(), 1);
        assert_eq!(mock.cancelled_at_entry(), 1);
        assert_eq!(result.execution_id, ExecutionId(99));
        let evs = events(&logger);
        assert_eq!(events_of(&evs, "execution_start").len(), 1);
        let ends = events_of(&evs, "execution_end");
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0]["execution_id"], 99);
        assert_eq!(ends[0]["outcome"], "cancelled");
    }
}

// ---- 8. Drop / custody ----

#[test]
fn se1_drop_custody_transfers_and_joiner_records_end_with_and_without_logger() {
    // With a logger: the joiner writes execution_end after Session
    // drop, observed through the events file with a bounded wait.
    {
        let tmp = TempDir::new("custody-log");
        let stub = start_stub(vec![reply_shell(&shell_json("echo custody", None, None))]);
        let cfg = config(&tmp, &stub.base_url, true);
        let logger = make_logger(&tmp);
        let mock = Arc::new(MockExecutor::new().blocking_until_cancelled());
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            Some(logger.clone()),
            Some(mock.clone()),
        );
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let (_outs, id, _view) = wait_dispatch(&mut session);
        wait_until("mock entered execute", Duration::from_secs(5), || {
            mock.calls() == 1
        });
        // execution_start is already written by the worker.
        wait_until("execution_start record", Duration::from_secs(5), || {
            !events_of(&events(&logger), "execution_start").is_empty()
        });
        drop(session);
        wait_until("custody joiner execution_end", Duration::from_secs(10), || {
            !events_of(&events(&logger), "execution_end").is_empty()
        });
        assert!(
            mock.controls()[0].is_cancelled(),
            "custody transfer observes the cancel flag"
        );
        let evs = events(&logger);
        assert_eq!(events_of(&evs, "execution_start").len(), 1);
        let ends = events_of(&evs, "execution_end");
        assert_eq!(ends.len(), 1, "joiner writes the single end record");
        assert_eq!(ends[0]["execution_id"], id.0);
        assert_eq!(ends[0]["outcome"], "cancelled");
        assert_eq!(mock.calls(), 1, "one execution, no duplicate");
    }
    // Without a logger: custody transfer still cancels and joins the
    // worker (no log record, no panic, no leak of the worker).
    {
        let tmp = TempDir::new("custody-nolog");
        let stub = start_stub(vec![reply_shell(&shell_json("echo custody", None, None))]);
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
            Some(executor.clone()),
        );
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        wait_dispatch(&mut session);
        wait_until("executor entered", Duration::from_secs(5), || {
            entered.load(Ordering::SeqCst)
        });
        drop(session);
        wait_until("executor finished after custody cancel", Duration::from_secs(10), || {
            finished.load(Ordering::SeqCst)
        });
        let c = lock_unpoisoned(&control).clone().expect("control observed");
        assert!(c.is_cancelled());
    }
}

struct BadMetadataExecutor;

impl ShellExecutor for BadMetadataExecutor {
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
        let text = "z".repeat(60 * 1024);
        let len = text.len();
        let mut result = ExecResult::new(ExecutionId(999), ExecOutcome::Exited(0));
        result.duration = Duration::from_millis(1);
        result.timeout_clamped = !req.timeout_clamped;
        result.output = OutputExcerpt {
            text,
            raw_bytes_observed: len,
            sanitised_bytes_produced: len,
            retained_bytes: len,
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
fn se1_session_owns_identity_clamp_and_enforces_output_limits() {
    let tmp = TempDir::new("meta-limits");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo big", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(Arc::new(BadMetadataExecutor)),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let (_, id, _) = wait_dispatch(&mut session);
    let outcomes = wait_turn_end(&mut session);
    let summary = outcomes
        .iter()
        .find_map(|o| match o {
            Outcome::ExecutionCompleted { execution_id, result } => {
                assert_eq!(*execution_id, id, "Session id wins over executor result id");
                Some(result)
            }
            _ => None,
        })
        .expect("completion outcome");
    assert!(!summary.timeout_clamped, "Session clamp metadata wins");
    assert_eq!(summary.capture, "truncated");
    assert_eq!(summary.raw_bytes_observed, 60 * 1024);
    assert_eq!(summary.sanitised_bytes_produced, 60 * 1024);
    assert!(summary.retained_bytes <= 50 * 1024);
    assert_eq!(
        summary.retained_bytes + summary.omitted_bytes,
        summary.sanitised_bytes_produced
    );
    assert_eq!(
        summary.retained_lines + summary.omitted_lines,
        summary.sanitised_lines_produced
    );
    let obs = observations(&session);
    assert_eq!(obs.len(), 1);
    assert!(obs[0].contains("[output truncated: 61440 raw bytes observed"));
    assert!(obs[0].contains("sanitised UTF-8 61440 bytes produced"));
    assert!(obs[0].len() < 60 * 1024, "observation stays bounded: {}", obs[0].len());
    let evs = events(&logger);
    let start = &events_of(&evs, "execution_start")[0];
    assert_eq!(start["execution_id"], id.0);
    assert_eq!(start["timeout_clamped"], false);
    let end = &events_of(&evs, "execution_end")[0];
    assert_eq!(end["execution_id"], id.0);
    assert_eq!(end["raw_bytes_observed"], 60 * 1024);
    assert_eq!(end["sanitised_bytes_produced"], 60 * 1024);
    assert_eq!(end["retained_bytes"], summary.retained_bytes);
    assert_eq!(end["omitted_bytes"], summary.omitted_bytes);
    assert_eq!(end["sanitised_lines_produced"], 1);
    assert_eq!(end["retained_lines"], 1);
    assert_eq!(end["omitted_lines"], 0);
    assert_eq!(
        end["sanitised_bytes_produced"].as_u64().unwrap(),
        end["retained_bytes"].as_u64().unwrap()
            + end["omitted_bytes"].as_u64().unwrap()
    );
}

#[test]
fn se1_cli_command_host_prompt_stays_generation_only() {
    let tmp = TempDir::new("cli-command");
    let shell_reply = legacy_shell_text(&shell_json("echo should-not-run", None, None));
    let stub = start_stub(vec![reply_one(&shell_reply)]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock.clone()),
    );
    session.set_host_prompt("generate a command only".to_string(), HostPromptKind::CliCommand);
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    session.set_host_prompt(String::new(), HostPromptKind::Cli);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(mock.calls(), 0, "gev -c never executes");
    assert!(outcomes.iter().any(|o| matches!(
        o,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )));
    assert!(!outcomes
        .iter()
        .any(|o| matches!(o, Outcome::ExecutionCompleted { .. })));
    let last_assistant = session
        .history()
        .iter()
        .rev()
        .find(|m| matches!(m, gev_ai::client::Message::Assistant { .. }))
        .unwrap();
    assert_eq!(last_assistant.content(), shell_reply);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert_eq!(system, "generate a command only");
    assert!(!system.contains("<:SHELL_Start:>"));
    assert!(!system.contains("SHELL request"));
}
