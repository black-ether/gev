//! Native batch draining, cancellation, logical rounds, and replay routing.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

fn schedule_call(index: usize, id: &str, args: &str) -> serde_json::Value {
    let mut call = native_call(index, id, args);
    call["function"]["name"] = "schedule".into();
    call
}

#[test]
fn edit_requires_both_host_permission_and_the_profile_switch() {
    use gev_ai::client::{Message, ToolResultError};

    for (opt_in, profile_on) in [(false, true), (true, false)] {
        let tmp = TempDir::new("edit-not-advertised");
        let path = tmp.0.join("fixture.txt");
        std::fs::write(&path, "original").unwrap();
        let stub = start_stub(vec![
            tool_reply(
                &[
                    edit_call(0, "unsupported-edit", "fixture.txt", "original", "changed"),
                    native_call(1, "shell", r#"{"command":"ordinary shell call"}"#),
                ],
                "",
                (0, 0),
            ),
            reply_one("done"),
        ]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.edit_tool = profile_on;
        let mock = Arc::new(MockExecutor::new());
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            None,
            Some(mock.clone()),
        );
        session.set_host_prompt(String::new(), gev_ai::context::HostPromptKind::Cli);
        if opt_in {
            session.enable_embedded_cli_edits();
        }
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert!(!outcomes
            .iter()
            .any(|event| matches!(event, Outcome::ExecutionRefused { .. })));
        let results = session
            .history()
            .iter()
            .find_map(|message| match message {
                Message::ToolResults(results) => Some(results),
                _ => None,
            })
            .unwrap();
        assert_eq!(results[0].error, Some(ToolResultError::UnknownTool));
        let first: serde_json::Value =
            serde_json::from_slice(&lock_unpoisoned(&stub.bodies)[0]).unwrap();
        assert_eq!(first["tools"].as_array().unwrap().len(), 1);
        assert_eq!(first["tools"][0]["function"]["name"], "shell");
        assert_eq!(mock.calls(), 1);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "original");
    }
}

#[test]
fn embedded_cli_nudges_prose_shell_and_edit_even_with_legacy_execution_enabled() {
    let tmp = TempDir::new("edit-native-only");
    let path = tmp.0.join("fixture.txt");
    std::fs::write(&path, "original").unwrap();
    let shell_prose = r#"{"name":"shell","arguments":{"command":"prose must not run"}}"#;
    let edit_prose = r#"{"name":"edit","arguments":{"path":"fixture.txt","edits":[{"old":"original","new":"changed"}]}}"#;
    let stub = start_stub(vec![
        reply_one(shell_prose),
        reply_one(edit_prose),
        reply_one("done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.textual_tool_calls_execute = true;
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock.clone()),
    );
    session.enable_embedded_cli_edits();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    wait_turn_end(&mut session);
    assert_eq!(mock.calls(), 0);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "original");
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 3);
    for (index, prose, tool) in [(1, shell_prose, "shell"), (2, edit_prose, "edit")] {
        let follow: serde_json::Value = serde_json::from_slice(&bodies[index]).unwrap();
        let messages = follow["messages"].as_array().unwrap();
        assert!(messages
            .iter()
            .any(|message| message["role"] == "assistant" && message["content"] == prose));
        assert!(messages
            .iter()
            .all(|message| message.get("tool_calls").is_none() && message["role"] != "tool"));
        assert!(messages.last().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains(&format!("through the {tool} tool")));
    }
}

#[test]
fn edit_mismatch_reaches_the_model_with_the_complete_diagnostic_and_original_id() {
    use gev_ai::client::{Message, ToolStatus};

    let tmp = TempDir::new("edit-diagnostic");
    let path = tmp.0.join("fixture.txt");
    std::fs::write(&path, "unique start\n    value = 1;\nunique end\n").unwrap();
    let stub = start_stub(vec![
        tool_reply(
            &[edit_call(
                0,
                "provider-miss-id",
                "fixture.txt",
                "unique start\n    value = 2;\nunique end",
                "new",
            )],
            "",
            (0, 0),
        ),
        reply_one("done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, false);
    cfg.max_inline_output_bytes = 32;
    cfg.max_inline_output_lines = 1;
    cfg.intelligent_tool_result_trim = gev_ai::client::IntelligentToolResultTrim::On;
    cfg.intelligent_tool_result_trim_threshold_bytes = 1;
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, None);
    session.enable_embedded_cli_edits();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    wait_turn_end(&mut session);
    let result = session
        .history()
        .iter()
        .find_map(|message| match message {
            Message::ToolResults(results) => results.first(),
            _ => None,
        })
        .unwrap();
    assert_eq!(result.status, ToolStatus::Refused);
    assert_eq!(result.provider_call_id, "provider-miss-id");
    assert!(
        result
            .bounded_text
            .contains("unique start\n    value = 1;\nunique end"),
        "{}",
        result.bounded_text
    );
    assert!(result.bounded_text.contains("Nothing written to the target."));
    let follow: serde_json::Value =
        serde_json::from_slice(&lock_unpoisoned(&stub.bodies)[1]).unwrap();
    let messages = follow["messages"].as_array().unwrap();
    assert!(messages
        .iter()
        .any(|message| message["tool_call_id"] == "provider-miss-id"
            && message["content"] == result.bounded_text));
}

#[test]
fn edit_waits_for_prior_schedule_settlement_and_orders_later_submissions() {
    use gev_ai::client::{Message, ToolStatus};
    use gev_ai::schedule::{ScheduleError, ScheduleKind, ScheduleReceipt, ScheduleTrigger};
    use std::sync::mpsc;

    let tmp = TempDir::new("edit-schedule");
    let path = tmp.0.join("fixture.txt");
    std::fs::write(&path, "before").unwrap();
    let second = tmp.0.join("second.txt");
    std::fs::write(&second, "initial").unwrap();
    let stub = start_stub(vec![
        tool_reply(
            &[
                schedule_call(0, "prior", r#"{"delay":10,"action":"tada"}"#),
                edit_call_with(
                    1,
                    "edit",
                    &serde_json::json!({"files": [
                        {"path":"fixture.txt","edits":[{"old":"before","new":"after"}]},
                        {"path":"second.txt","edits":[{"old":"initial","new":"edited"}]},
                    ]}),
                ),
                schedule_call(2, "later", r#"{"delay":11,"action":"tada"}"#),
            ],
            "",
            (0, 0),
        ),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, false);
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, None);
    session.enable_embedded_cli_edits();
    let (submitted, submissions) = mpsc::channel();
    let submit_path = path.clone();
    session
        .attach_schedule_submitter(Arc::new(move |request, _, _| {
            let (finish, receiver) = mpsc::channel();
            submitted
                .send((
                    request.delay_seconds(),
                    std::fs::read_to_string(&submit_path).unwrap(),
                    finish,
                ))
                .unwrap();
            Ok(receiver)
        }))
        .unwrap();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let mut prior = None;
    drive_until(&mut session, |_| {
        prior = submissions.try_recv().ok();
        prior.is_some()
    });
    let (delay, snapshot, finish) = prior.unwrap();
    assert_eq!((delay, snapshot.as_str()), (10, "before"));
    assert!(session.poll().is_empty());
    assert!(submissions.try_recv().is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before");
    assert_eq!(std::fs::read_to_string(&second).unwrap(), "initial");
    finish
        .send(Err(ScheduleError::Unconfirmed("lost response".into())))
        .unwrap();
    let mut later = None;
    drive_until(&mut session, |_| {
        later = submissions.try_recv().ok();
        later.is_some()
    });
    let (delay, snapshot, finish) = later.unwrap();
    assert_eq!((delay, snapshot.as_str()), (11, "after"));
    assert_eq!(std::fs::read_to_string(&second).unwrap(), "edited");
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1);
    finish
        .send(Ok(ScheduleReceipt {
            job_id: "later-job".into(),
            trigger: ScheduleTrigger::Once { delay: 11 },
            action: ScheduleKind::Tada,
        }))
        .unwrap();
    wait_turn_end(&mut session);
    let results = session
        .history()
        .iter()
        .find_map(|message| match message {
            Message::ToolResults(results) => Some(results),
            _ => None,
        })
        .unwrap();
    assert_eq!(results[0].status, ToolStatus::Failed);
    assert!(results[0]
        .bounded_text
        .contains("Check `gev jobs` before requesting another submission"));
    assert_eq!(results[1].status, ToolStatus::Succeeded);
    assert!(results[2].bounded_text.contains("later-job"));
}

#[test]
fn edit_checks_same_batch_shell_custody_after_settlement() {
    use gev_ai::client::{Message, ToolResultError, ToolStatus};
    use gev_ai::exec::CustodyPhase;

    for phase in [Some(CustodyPhase::Unresolved), None, Some(CustodyPhase::Reclaimed), Some(CustodyPhase::Abandoned)] {
        let released = matches!(phase, Some(CustodyPhase::Reclaimed | CustodyPhase::Abandoned));
        let tmp = TempDir::new("edit-custody");
        let path = tmp.0.join("fixture.txt");
        std::fs::write(&path, "original").unwrap();
        let mut inspect = native_call(
            2,
            "range-inspect",
            r#"{"op":"inspect","source":{"path":"fixture.txt","start":1,"end":1,"first":"changed","last":"changed"}}"#,
        );
        inspect["function"]["name"] = "edit".into();
        let stub = start_stub(vec![
            tool_reply(
                &[
                    native_call(0, "shell", r#"{"command":"worker"}"#),
                    edit_call_with(
                        1,
                        "edit",
                        &serde_json::json!({"files": [
                            {"path":"fixture.txt","edits":[{"old":"original","new":"changed"}]}
                        ]}),
                    ),
                    inspect,
                    edit_call_with(3, "create", &serde_json::json!({
                        "op":"create","path":"new.txt","content":"utf8 λ",
                    })),
                ],
                "",
                (0, 0),
            ),
            reply_one("done"),
        ]);
        let cfg = config(&tmp, &stub.base_url, true);
        let executor: Arc<dyn ShellExecutor> = if let Some(phase) = phase {
            let mock = Arc::new(MockExecutor::new());
            mock.mint_custody_in_phase(phase);
            mock
        } else {
            ProbeExecutor::new(|req, _| {
                let mut result = ExecResult::new(req.execution_id, ExecOutcome::Exited(0));
                result.cleanup = CleanupStatus::SurvivorsPossible;
                result
            })
        };
        let logger = make_logger(&tmp);
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), Some(logger.clone()), Some(executor));
        session.enable_embedded_cli_edits();
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(std::fs::read_to_string(path).unwrap(), if released { "changed" } else { "original" });
        assert_eq!(
            outcomes
                .iter()
                .filter(|event| matches!(event, Outcome::ExecutionCompleted { .. }))
                .count(),
            1
        );
        let results = session
            .history()
            .iter()
            .find_map(|message| match message {
                Message::ToolResults(results) => Some(results),
                _ => None,
            })
            .unwrap();
        if released {
            assert_eq!(results[1].status, ToolStatus::Succeeded);
        } else {
            assert_eq!(results[1].status, ToolStatus::Refused);
            assert_eq!(results[1].error, Some(ToolResultError::Custody));
            let report: serde_json::Value = serde_json::from_str(&results[1].bounded_text).unwrap();
            assert_eq!(report["files"][0]["status"], "not_attempted");
            assert!(results[1].bounded_text.contains("custody or cleanup is unresolved"));
        }
        let rows = events(&logger);
        let range = events_of(&rows, "native_result").into_iter()
            .find(|row| row["provider_call_id"] == "range-inspect").unwrap();
        assert_eq!(range["range_edit"]["op"], "inspect");
        assert_eq!(range["range_edit"]["source_start"], 1);
        assert_eq!(range["range_edit"]["correction_offered"], false);
        if released {
            assert_eq!(range["status"], "succeeded");
            assert!(range["range_edit"].get("failure").is_none());
        } else {
            assert_eq!(range["status"], "refused");
            assert_eq!(range["range_edit"]["failure"], "custody");
            assert!(range["range_edit"].get("result").is_none());
        }
        let created = events_of(&rows, "native_result").into_iter()
            .find(|row| row["provider_call_id"] == "create").unwrap();
        if released {
            assert_eq!(std::fs::read_to_string(tmp.0.join("new.txt")).unwrap(), "utf8 λ");
            assert_eq!(created["create_edit"]["files"][0]["status"], "committed");
        } else {
            assert!(!tmp.0.join("new.txt").exists());
            assert_eq!(created["error_kind"], "custody");
            assert_eq!(created["create_edit"]["files"][0]["status"], "not_attempted");
        }
        assert_eq!(session.abandon_custody().is_none(), released);
    }
}

#[test]
fn edit_cancellation_skips_pending_writes_and_preserves_a_committed_exchange() {
    use gev_ai::client::{Message, NativeArguments, ToolStatus};
    use gev_ai::schedule::{ScheduleKind, ScheduleReceipt, ScheduleTrigger};
    use std::sync::mpsc;

    for commit_first in [false, true] {
        let tmp = TempDir::new("edit-cancel");
        let path = tmp.0.join("fixture.txt");
        std::fs::write(&path, "original").unwrap();
        let stub = start_stub(vec![tool_reply(
            &[
                schedule_call(0, "gate", r#"{"delay":10,"action":"tada"}"#),
                edit_call_with(
                    1,
                    "first",
                    &serde_json::json!({"files": [
                        {"path":"fixture.txt","edits":[{"old":"original","new":"first write"}]}
                    ]}),
                ),
                edit_call(2, "second", "fixture.txt", "first write", "second write"),
            ],
            "",
            (0, 0),
        )]);
        let cfg = config(&tmp, &stub.base_url, false);
        let logger = make_logger(&tmp);
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            Some(logger.clone()),
            None,
        );
        session.enable_embedded_cli_edits();
        session.enable_state_persistence();
        let (submitted, submissions) = mpsc::channel();
        session
            .attach_schedule_submitter(Arc::new(move |_, _, cancelled| {
                let (finish, receiver) = mpsc::channel();
                submitted.send((finish, cancelled)).unwrap();
                Ok(receiver)
            }))
            .unwrap();
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let mut submission = None;
        drive_until(&mut session, |_| {
            submission = submissions.try_recv().ok();
            submission.is_some()
        });
        let (finish, cancelled) = submission.unwrap();
        if commit_first {
            finish
                .send(Ok(ScheduleReceipt {
                    job_id: "gate-job".into(),
                    trigger: ScheduleTrigger::Once { delay: 10 },
                    action: ScheduleKind::Tada,
                }))
                .unwrap();
            drive_until(&mut session, |_| {
                std::fs::read_to_string(&path).unwrap() == "first write"
            });
        }
        session.cancel();
        assert!(cancelled.load(Ordering::Acquire));
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            if commit_first {
                "first write"
            } else {
                "original"
            }
        );
        assert!(session.poll().is_empty());
        assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1);
        session.save_state().unwrap();
        drop(session);
        let rows = events(&logger);
        let results = events_of(&rows, "native_result");
        let status = |id| {
            results
                .iter()
                .find(|row| row["provider_call_id"] == id)
                .unwrap()["status"]
                .as_str()
                .unwrap()
        };
        assert_eq!(
            status("first"),
            if commit_first {
                "succeeded"
            } else {
                "cancelled"
            }
        );
        assert_eq!(status("second"), "cancelled");
        if commit_first {
            let resumed = Session::resume(logger.session_dir()).unwrap();
            assert!(resumed.history().iter().any(|message| matches!(message,
                Message::Assistant { calls, .. } if matches!(&calls[1].decoded_arguments, Ok(NativeArguments::Edit(_)))
            )));
            let results = resumed
                .history()
                .iter()
                .find_map(|message| match message {
                    Message::ToolResults(results) => Some(results),
                    _ => None,
                })
                .unwrap();
            assert_eq!(results[1].status, ToolStatus::Succeeded);
            let report: serde_json::Value = serde_json::from_str(&results[1].bounded_text).unwrap();
            assert_eq!(report["files"][0]["status"], "committed");
            assert_eq!(results[2].status, ToolStatus::Cancelled);
        }
    }
}

#[test]
fn native_create_waits_for_a_shell_created_parent_before_following_shell_reads_it() {
    let tmp = TempDir::new("create-barrier");
    let workspace = tmp.0.path().to_owned();
    let stub = start_stub(vec![
        tool_reply(
            &[
                native_call(0, "prepare", r#"{"command":"create parent"}"#),
                edit_call_with(
                    1,
                    "create",
                    &serde_json::json!({
                        "op":"create","path":"parent/new.txt","content":"λ\r\nend",
                    }),
                ),
                native_call(2, "read", r#"{"command":"read file"}"#),
            ],
            "",
            (0, 0),
        ),
        reply_one("done"),
    ]);
    let executor = ProbeExecutor::new(move |request, _| {
        let parent = workspace.join("parent");
        let output = if request.command == "create parent" {
            std::fs::create_dir(&parent).unwrap();
            "ready".into()
        } else {
            std::fs::read_to_string(parent.join("new.txt")).unwrap()
        };
        text_result(request.execution_id, ExecOutcome::Exited(0), &output)
    });
    let cfg = config(&tmp, &stub.base_url, true);
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(executor));
    session.enable_embedded_cli_edits();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes
        .iter()
        .any(|outcome| matches!(outcome, Outcome::FileChanges {
        source: gev_ai::session::FileChangeSource::DirectEdit, files, ..
    } if files[0].classification == gev_ai::session::FileChangeClassification::Created)));
    assert_eq!(
        std::fs::read(tmp.0.join("parent/new.txt")).unwrap(),
        "λ\r\nend".as_bytes()
    );
    let requests = lock_unpoisoned(&stub.bodies);
    let follow: serde_json::Value = serde_json::from_slice(&requests[1]).unwrap();
    let messages = follow["messages"].as_array().unwrap();
    assert!(messages
        .iter()
        .any(|message| message["tool_call_id"] == "read"
            && message["content"].as_str().unwrap().contains('λ')));
}

#[test]
fn schedule_mixed_batch_orders_submissions_and_waits_for_every_result() {
    use gev_ai::schedule::{ScheduleKind, ScheduleReceipt, ScheduleTrigger};
    use std::sync::mpsc;

    let tmp = TempDir::new("native-schedule-drain");
    let stub = start_stub(vec![
        tool_reply(
            &[
                schedule_call(0, "first", r#"{"delay":10,"action":"tada"}"#),
                native_call(1, "shell", r#"{"command":"echo shell"}"#),
                schedule_call(2, "second", r#"{"delay":11,"action":"tada"}"#),
                schedule_call(3, "invalid", r#"{"delay":1,"delay":2,"action":"tada"}"#),
            ],
            "",
            (10, 2),
        ),
        reply_one("both scheduled"),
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
    let (submitted, requests) = mpsc::channel();
    session
        .attach_schedule_submitter(Arc::new(move |request, _origin, cancelled| {
            let (finish, result) = mpsc::channel();
            submitted.send((request, cancelled, finish)).unwrap();
            Ok(result)
        }))
        .unwrap();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    drive_until(&mut session, |batch| {
        batch
            .iter()
            .any(|event| matches!(event, Outcome::ExecutionCompleted { .. }))
    });
    let (first, _, finish) = requests.try_recv().unwrap();
    assert_eq!(first.delay_seconds(), 10);
    assert!(requests.try_recv().is_err());
    assert_eq!(mock.calls(), 1);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1);

    finish
        .send(Ok(ScheduleReceipt {
            job_id: "job-first".into(),
            trigger: ScheduleTrigger::Once { delay: 10 },
            action: ScheduleKind::Tada,
        }))
        .unwrap();
    let receipts = drive_until(&mut session, |batch| {
        batch
            .iter()
            .any(|event| matches!(event, Outcome::ScheduleAccepted(_)))
    });
    assert!(receipts.iter().any(
        |event| matches!(event, Outcome::ScheduleAccepted(receipt) if receipt.job_id == "job-first")
    ));
    let (second, _, finish) = requests.try_recv().unwrap();
    assert_eq!(second.delay_seconds(), 11);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1);
    finish
        .send(Err(gev_ai::schedule::ScheduleError::Unconfirmed(
            "lost response".into(),
        )))
        .unwrap();
    wait_turn_end(&mut session);
    assert!(requests.try_recv().is_err());

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 2);
    let first: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    let follow: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
    assert_eq!(first["tools"], follow["tools"]);
    assert_eq!(first["tools"][0]["function"]["name"], "shell");
    assert_eq!(first["tools"][1]["function"]["name"], "schedule");
    let messages = follow["messages"].as_array().unwrap();
    let tools: Vec<_> = messages
        .iter()
        .filter(|msg| msg["role"] == "tool")
        .collect();
    assert_eq!(
        tools
            .iter()
            .map(|msg| msg["tool_call_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["first", "shell", "second", "invalid"]
    );
    assert_eq!(tools[0]["content"], r#"{"job_id":"job-first"}"#);
    assert!(tools[2]["content"]
        .as_str()
        .unwrap()
        .contains("Check `gev jobs` before requesting another submission"));
    assert!(tools[3]["content"]
        .as_str()
        .unwrap()
        .contains("duplicate field"));
}

#[test]
fn schedule_disabled_and_unsolicited_calls_have_no_side_effect() {
    let tmp = TempDir::new("native-schedule-disabled");
    for shell in [false, true] {
        let mut replies = vec![tool_reply(
            &[schedule_call(
                0,
                "blocked",
                r#"{"delay":10,"action":"tada"}"#,
            )],
            "",
            (0, 0),
        )];
        if shell {
            replies.push(reply_one("refusal handled"));
        }
        let stub = start_stub(replies);
        let mut cfg = config(&tmp, &stub.base_url, shell);
        cfg.schedule_tool = false;
        let mock = Arc::new(MockExecutor::new());
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            None,
            Some(mock.clone()),
        );
        session
            .attach_schedule_submitter(Arc::new(|_, _, _| panic!("schedule was disabled")))
            .unwrap();
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let events = wait_turn_end(&mut session);
        assert_eq!(mock.calls(), 0);

        let bodies = lock_unpoisoned(&stub.bodies);
        if shell {
            assert_eq!(bodies.len(), 2);
            let follow: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
            assert_eq!(follow["tools"].as_array().unwrap().len(), 1);
            assert_eq!(follow["tools"][0]["function"]["name"], "shell");
            assert!(follow["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|msg| msg["tool_call_id"] == "blocked"
                    && msg["content"]
                        .as_str()
                        .unwrap()
                        .contains("schedule was not advertised")));
        } else {
            assert_eq!(bodies.len(), 1);
            assert!(events.iter().any(
                |event| matches!(event, Outcome::Notice(text) if text.contains("unsolicited"))
            ));
        }
    }

    let stub = start_stub(vec![
        tool_reply(
            &[native_call(
                0,
                "blocked-shell",
                r#"{"command":"echo must not run"}"#,
            )],
            "",
            (0, 0),
        ),
        reply_one("refusal handled"),
    ]);
    let cfg = config(&tmp, &stub.base_url, false);
    let mock = Arc::new(MockExecutor::new());
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock.clone()),
    );
    session
        .attach_schedule_submitter(Arc::new(|_, _, _| panic!("no schedule call")))
        .unwrap();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    wait_turn_end(&mut session);
    assert_eq!(mock.calls(), 0);
    let bodies = lock_unpoisoned(&stub.bodies);
    let follow: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
    assert_eq!(follow["tools"].as_array().unwrap().len(), 1);
    assert_eq!(follow["tools"][0]["function"]["name"], "schedule");
    assert!(follow["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|msg| msg["tool_call_id"] == "blocked-shell"
            && msg["content"]
                .as_str()
                .unwrap()
                .contains("shell was not advertised")));
}

#[test]
fn edit_waits_for_cancelled_turn_schedule_and_reports_its_outcome() {
    use gev_ai::schedule::{ScheduleError, ScheduleKind, ScheduleReceipt, ScheduleTrigger};
    use std::sync::mpsc;

    for settlement in [
        Ok(ScheduleReceipt {
            job_id: "late-job".into(),
            trigger: ScheduleTrigger::Once { delay: 10 },
            action: ScheduleKind::Tada,
        }),
        Err(ScheduleError::Unconfirmed("lost response".into())),
    ] {
        let accepted = settlement.is_ok();
        let tmp = TempDir::new("edit-after-cancelled-schedule");
        let path = tmp.0.join("fixture.txt");
        std::fs::write(&path, "before").unwrap();
        let stub = start_stub(vec![
            tool_reply(
                &[schedule_call(0, "schedule", r#"{"delay":10,"action":"tada"}"#)],
                "",
                (0, 0),
            ),
            tool_reply(
                &[edit_call(0, "edit", "fixture.txt", "before", "after")],
                "",
                (0, 0),
            ),
            reply_one("done"),
        ]);
        let cfg = config(&tmp, &stub.base_url, false);
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, None);
        session.enable_embedded_cli_edits();
        let (submitted, requests) = mpsc::channel();
        session
            .attach_schedule_submitter(Arc::new(move |_, _, cancelled| {
                let (finish, result) = mpsc::channel();
                submitted.send((cancelled, finish)).unwrap();
                Ok(result)
            }))
            .unwrap();
        assert_eq!(send(&mut session, &cfg, "schedule"), SendOutcome::Dispatched);
        let mut submission = None;
        drive_until(&mut session, |_| {
            submission = requests.try_recv().ok();
            submission.is_some()
        });
        let (cancelled, finish) = submission.unwrap();
        session.cancel();
        assert!(cancelled.load(Ordering::Acquire));

        assert_eq!(send(&mut session, &cfg, "edit"), SendOutcome::Dispatched);
        drive_until(&mut session, |outcomes| {
            outcomes.iter().any(|outcome| matches!(
                outcome,
                Outcome::AnswerCompleted { disposition: AnswerDisposition::ToolBatch, .. }
            ))
        });
        assert!(session.poll().is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "before");

        finish.send(settlement).unwrap();
        let outcomes = wait_turn_end(&mut session);
        let reported = outcomes.iter().position(|outcome| match outcome {
            Outcome::ScheduleAccepted(receipt) => accepted && receipt.job_id == "late-job",
            Outcome::Notice(text) => !accepted && text.contains("outcome unconfirmed")
                && text.contains("gev jobs") && text.contains("lost response"),
            _ => false,
        }).expect("late schedule outcome");
        let edited = outcomes.iter().position(|outcome| matches!(
            outcome, Outcome::NativeToolSettled { status: gev_ai::client::ToolStatus::Succeeded, .. }
        )).expect("edit settled");
        assert!(reported < edited);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "after");
    }
}

#[test]
fn schedule_cancellation_signals_the_worker_and_never_starts_queued_calls() {
    use std::sync::mpsc;

    let tmp = TempDir::new("native-schedule-cancelled");
    let stub = start_stub(vec![tool_reply(
        &[
            schedule_call(0, "first", r#"{"delay":10,"action":"tada"}"#),
            schedule_call(1, "queued", r#"{"delay":10,"action":"tada"}"#),
        ],
        "",
        (0, 0),
    )]);
    let cfg = config(&tmp, &stub.base_url, false);
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, None);
    let (submitted, requests) = mpsc::channel();
    session
        .attach_schedule_submitter(Arc::new(move |_, _, cancelled| {
            let (finish, result) = mpsc::channel();
            submitted.send((cancelled, finish)).unwrap();
            Ok(result)
        }))
        .unwrap();
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    drive_until(&mut session, |batch| {
        batch.iter().any(|event| {
            matches!(
                event,
                Outcome::AnswerCompleted {
                    disposition: AnswerDisposition::ToolBatch,
                    ..
                }
            )
        })
    });
    let (cancelled, finish) = requests.try_recv().unwrap();
    assert!(!cancelled.load(Ordering::Acquire));
    session.cancel();
    assert!(cancelled.load(Ordering::Acquire));
    drop(finish);
    assert!(matches!(
        session.poll().as_slice(),
        [Outcome::Notice(text)] if text.contains("outcome unconfirmed")
    ));
    assert!(session.poll().is_empty());
    assert!(requests.try_recv().is_err());
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1);
}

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
