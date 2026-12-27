use gev_ai::ailog::{AiLogger, TargetInfo};
use gev_ai::client::{
    AiConfig, AiProviders, Capabilities, ChatMessage, ContextManagement, SegmentRetention,
};
use gev_ai::context::system_content;
use gev_ai::exec::mock::MockExecutor;
use gev_ai::exec::{
    CaptureStatus, CleanupStatus, ExecDialect, ExecOutcome, ExecScope, OutputExcerpt,
    ResolvedShell,
};
use gev_ai::session::segments::SOLICITATION_NOTE;
use gev_ai::session::{AnswerDisposition, Outcome, SendOutcome, Session};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use crate::support::*;

#[test]
fn two_boundaries_arm_only_selected_requests_write_files_and_strip_later_messages() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("two-boundaries");
    let mut script = Vec::new();
    for round in 1..=11 {
        let reply = match round {
            1 => "plain one\ncheckpoint\nordinary prose checkpoint".to_string(),
            5 => "boundary one\ncheckpoint\nFinished segment one. Next step two.".to_string(),
            10 => "boundary two\ncheckpoint\nFinished segment two. Next step three.".to_string(),
            _ => format!("answer {round}"),
        };
        // Round 4 crosses 7% of the declared window, arming round 5.
        script.push(reply_one_usage(&reply, if round == 4 { 70 } else { 10 }));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=11 {
        let question = format!("question {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        match round {
            5 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    1,
                    5,
                    Some("Finished segment one. Next step two.".to_string())
                ))
            ),
            10 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    6,
                    10,
                    Some("Finished segment two. Next step three.".to_string())
                ))
            ),
            _ => assert_eq!(checkpoint_of(&outcomes), None),
        }
    }

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 11);
    let requests: Vec<serde_json::Value> = bodies
        .iter()
        .map(|body| serde_json::from_slice(body).unwrap())
        .collect();
    for (index, request) in requests.iter().enumerate() {
        let armed = index == 4 || index == 9;
        let messages = request["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if armed {
            assert_eq!(last["role"], "user");
            assert_eq!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        } else {
            assert_ne!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        }
        let note_count = messages
            .iter()
            .filter(|message| message["content"] == SOLICITATION_NOTE)
            .count();
        assert_eq!(
            note_count,
            usize::from(armed),
            "note appears exactly in armed request {}",
            index + 1
        );
    }
    // Request 6 re-sends boundary assistant message from round 5, stripped;
    // the non-armed round-1 checkpoint prose stays untouched.
    let sixth = requests[5]["messages"].as_array().unwrap();
    assert_eq!(sixth[2]["content"], "plain one\ncheckpoint\nordinary prose checkpoint");
    assert_eq!(sixth[10]["content"], "boundary one");
    assert!(!sixth[10]["content"].as_str().unwrap().contains("checkpoint"));
    // Request 11 re-sends boundary assistant message from round 10, stripped.
    let eleventh = requests[10]["messages"].as_array().unwrap();
    assert_eq!(eleventh[2]["content"], "plain one\ncheckpoint\nordinary prose checkpoint");
    assert_eq!(eleventh[10]["content"], "boundary one");
    assert_eq!(eleventh[20]["content"], "boundary two");
    drop(bodies);

    let segments_dir = logger.session_dir().join("segments");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    assert_eq!(files.len(), 2, "{files:?}");
    let first_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("Finished-segment-one"))
        .expect("first segment file");
    let second_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("Finished-segment-two"))
        .expect("second segment file");
    let first_text = std::fs::read_to_string(first_file).unwrap();
    let second_text = std::fs::read_to_string(second_file).unwrap();
    assert!(first_text.starts_with(&format!(
        "[rounds 1–5 · saved at {}]\nFinished segment one. Next step two.\n",
        first_file.display()
    )));
    assert!(first_text.contains("## Conversation"));
    assert!(first_text.contains("## Executions"));
    assert!(first_text.contains("question 1"));
    assert!(first_text.contains("plain one\ncheckpoint\nordinary prose checkpoint"));
    assert!(first_text.contains("boundary one\ncheckpoint\nFinished segment one. Next step two."));
    assert!(second_text.starts_with(&format!(
        "[rounds 6–10 · saved at {}]\nFinished segment two. Next step three.\n",
        second_file.display()
    )));
    assert!(second_text.contains("question 6"));
    assert!(second_text.contains("boundary two\ncheckpoint\nFinished segment two. Next step three."));

    let rows = events(&logger);
    let checkpoints: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "checkpoint")
        .collect();
    assert_eq!(checkpoints.len(), 2, "{rows:?}");
    assert_eq!(checkpoints[0]["segment"], 1);
    assert_eq!(checkpoints[0]["first_round"], 1);
    assert_eq!(checkpoints[0]["last_round"], 5);
    assert_eq!(
        checkpoints[0]["text"],
        "Finished segment one. Next step two."
    );
    assert_eq!(
        checkpoints[0]["path"],
        first_file.display().to_string()
    );
    assert!(checkpoints[0]["error"].is_null());
    assert_eq!(
        checkpoints[0]["bytes"].as_u64().unwrap() as usize,
        first_text.len()
    );
    assert_eq!(checkpoints[1]["segment"], 2);
    assert_eq!(checkpoints[1]["first_round"], 6);
    assert_eq!(checkpoints[1]["last_round"], 10);
    assert_eq!(
        checkpoints[1]["text"],
        "Finished segment two. Next step three."
    );
    assert_eq!(
        checkpoints[1]["path"],
        second_file.display().to_string()
    );
    assert_eq!(
        checkpoints[1]["bytes"].as_u64().unwrap() as usize,
        second_text.len()
    );
}


#[test]
fn recording_off_uses_the_same_session_directory_stamp_scheme() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("recording-off");
    let home = tmp.0.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _env = EnvGuard::set(&[("HOME", home.clone()), ("USERPROFILE", home.clone())]);
    let mut script = Vec::new();
    for round in 1..=5 {
        let reply = if round == 5 {
            "checkpoint off\ncheckpoint\nOff session done. Next.".to_string()
        } else {
            format!("off answer {round}")
        };
        script.push(reply_one_usage(&reply, if round == 4 { 70 } else { 10 }));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let id = "rec-off-seg-id";
    let mut session = Session::with_id(id.to_string());
    session.set_config(cfg.clone());
    for round in 1..=5 {
        let question = format!("off q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if round == 5 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    1,
                    5,
                    Some("Off session done. Next.".to_string())
                ))
            );
        }
    }
    let sessions = home.join(".gev").join("sessions");
    let dirs: Vec<PathBuf> = std::fs::read_dir(&sessions)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    let name = dirs[0].file_name().unwrap().to_string_lossy().to_string();
    assert!(name.ends_with(&format!("-{id}")), "{name}");
    let stamp = &name[..name.len() - id.len() - 1];
    assert_eq!(stamp.len(), 15, "{stamp}");
    assert_eq!(stamp.as_bytes()[8], b'-', "{stamp}");
    assert!(stamp[..8].bytes().all(|b| b.is_ascii_digit()), "{stamp}");
    assert!(stamp[9..].bytes().all(|b| b.is_ascii_digit()), "{stamp}");
    let segments = dirs[0].join("segments");
    let files: Vec<_> = std::fs::read_dir(&segments)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0]
        .file_name()
        .unwrap()
        .to_string_lossy()
        .contains("_Off-session-done.md"));
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.starts_with("[rounds 1–5 · saved at "));
}

#[test]
fn cancelled_armed_batch_restores_arm_and_later_round_closes() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("cancelled-armed");
    let mut script: Vec<String> = (1..=4)
        .map(|round| {
            reply_one_usage(
                &format!("answer {round}"),
                if round == 4 { 70 } else { 10 },
            )
        })
        .collect();
    script.push(tool_reply(
        &[native_call(0, "cancel_me", r#"{"command":"echo pending"}"#)],
        "discarded boundary\ncheckpoint\nDiscarded boundary. Next.",
        (10, 2),
    ));
    script.push(reply_one("after cancel no marker"));
    script.push(reply_one(
        "recovered\ncheckpoint\nRecovered after cancel. Next step.",
    ));
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.capabilities = Capabilities { shell: true };
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let exe = tmp.0.path().join("shellbin");
    std::fs::write(&exe, b"dummy-shell-executable-fixture").unwrap();
    let scope = ExecScope::new(
        tmp.0.path().to_path_buf(),
        ResolvedShell {
            dialect: ExecDialect::Bash,
            executable: exe,
        },
        Vec::new(),
    );
    let mock = Arc::new(MockExecutor::new());
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    session.attach_exec_scope(scope).unwrap();
    session.attach_executor(mock.clone()).unwrap();

    for round in 1..=4 {
        let question = format!("question {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None);
    }

    let release = gate_worker(&mut session);
    assert_eq!(send(&mut session, &cfg, "question 5"), SendOutcome::Dispatched);
    let mut initial = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let batch = session.poll();
        let dispatched = batch.iter().any(|outcome| {
            matches!(
                outcome,
                Outcome::AnswerCompleted {
                    disposition: AnswerDisposition::ToolBatch,
                    ..
                }
            )
        });
        initial.extend(batch);
        if dispatched {
            break;
        }
        assert!(Instant::now() < deadline, "armed batch did not arrive: {initial:?}");
        std::thread::sleep(Duration::from_millis(3));
    }
    assert_eq!(
        checkpoint_of(&initial),
        None,
        "close is not finalized before the batch commits"
    );
    assert!(!session.cancel().answer_had_text);
    release.send(()).unwrap();
    wait_until("custody settlement", Duration::from_secs(5), || {
        session.execution_hold().is_none()
    });

    assert_eq!(send(&mut session, &cfg, "question 6"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        None,
        "restored first arm misses once and arms the re-ask"
    );

    assert_eq!(send(&mut session, &cfg, "question 7"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((
            1,
            7,
            Some("Recovered after cancel. Next step.".to_string())
        ))
    );

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 7);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        let messages = request["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if index >= 4 {
            assert_eq!(last["role"], "user", "request {}", index + 1);
            assert_eq!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        } else {
            assert_ne!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        }
    }
    drop(bodies);

    let segments_dir = logger.session_dir().join("segments");
    let files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.starts_with(&format!(
        "[rounds 1–7 · saved at {}]\nRecovered after cancel. Next step.\n",
        files[0].display()
    )));
    assert!(text.contains("question 6"));
    assert!(text.contains("Recovered after cancel. Next step."));
    assert!(!text.contains("Discarded boundary"));

    let rows = events(&logger);
    let checkpoints: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "checkpoint")
        .collect();
    assert_eq!(checkpoints.len(), 1, "{rows:?}");
    assert_eq!(checkpoints[0]["segment"], 1);
    assert_eq!(checkpoints[0]["first_round"], 1);
    assert_eq!(checkpoints[0]["last_round"], 7);
    assert_eq!(checkpoints[0]["text"], "Recovered after cancel. Next step.");
}

#[test]
fn failed_segment_write_keeps_close_and_records_error_event() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("write-failure");
    let mut script = Vec::new();
    for round in 1..=5 {
        let reply = if round == 5 {
            "still closes\ncheckpoint\nWrite fails but close stays. Next.".to_string()
        } else {
            format!("answer {round}")
        };
        script.push(reply_one_usage(&reply, if round == 4 { 70 } else { 10 }));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    // Make the lazy segments directory creation fail.
    std::fs::write(logger.session_dir().join("segments"), b"not a directory").unwrap();
    let mut last = Vec::new();
    for round in 1..=5 {
        let question = format!("failure q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        last = wait_turn_end(&mut session);
    }
    assert_eq!(
        checkpoint_of(&last),
        Some((
            1,
            5,
            Some("Write fails but close stays. Next.".to_string())
        ))
    );
    let rows = events(&logger);
    let checkpoint = rows
        .iter()
        .find(|row| row["kind"] == "checkpoint")
        .expect("checkpoint event");
    assert_eq!(checkpoint["segment"], 1);
    assert!(checkpoint["path"].is_null());
    assert!(checkpoint["error"].as_str().is_some());
    assert_eq!(checkpoint["bytes"], 0);
    assert_eq!(
        checkpoint["text"],
        "Write fails but close stays. Next."
    );
}

#[test]
fn light_session_with_window_never_activates_or_checkpoints() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("light");
    let script: Vec<String> = (1..=12)
        .map(|round| reply_one_usage(&format!("answer {round}"), 60))
        .collect();
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=12 {
        let question = format!("light q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_no_checkpoint_activity(&logger, bodies.as_slice(), 12);
}

#[test]
fn no_window_session_never_activates_or_checkpoints() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("no-window");
    let script: Vec<String> = (1..=12)
        .map(|round| reply_one_usage(&format!("answer {round}"), 100_000))
        .collect();
    let stub = start_stub(script);
    let cfg = config(&tmp, &stub.base_url);
    assert_eq!(cfg.context_window, None);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=12 {
        let question = format!("no-window q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_no_checkpoint_activity(&logger, bodies.as_slice(), 12);
}

#[test]
fn late_crossing_at_round_twelve_arms_thirteen_then_next_segment_closes_five_later() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("late-crossing");
    let mut script = Vec::new();
    for round in 1..=18 {
        let usage = if round == 12 { 70 } else { 60 };
        let reply = match round {
            13 => "late boundary one\ncheckpoint\nLate boundary one. Next.".to_string(),
            18 => "late boundary two\ncheckpoint\nLate boundary two. Next.".to_string(),
            _ => format!("answer {round}"),
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=18 {
        let question = format!("late q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        match round {
            13 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    1,
                    13,
                    Some("Late boundary one. Next.".to_string())
                ))
            ),
            18 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    14,
                    18,
                    Some("Late boundary two. Next.".to_string())
                ))
            ),
            _ => assert_eq!(checkpoint_of(&outcomes), None, "round {round}"),
        }
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 18);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        let armed = index == 12 || index == 17;
        assert_eq!(
            note_count(&request),
            usize::from(armed),
            "request {}",
            index + 1
        );
        let messages = request["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if armed {
            assert_eq!(last["role"], "user", "request {}", index + 1);
            assert_eq!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        } else {
            assert_ne!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        }
    }
    drop(bodies);

    let segments_dir = logger.session_dir().join("segments");
    let files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(files.len(), 2, "{files:?}");
    let first_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("Late-boundary-one"))
        .expect("first late segment file");
    let second_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("Late-boundary-two"))
        .expect("second late segment file");
    let first_text = std::fs::read_to_string(first_file).unwrap();
    let second_text = std::fs::read_to_string(second_file).unwrap();
    assert!(first_text.starts_with(&format!(
        "[rounds 1–13 · saved at {}]\nLate boundary one. Next.\n",
        first_file.display()
    )));
    assert!(second_text.starts_with(&format!(
        "[rounds 14–18 · saved at {}]\nLate boundary two. Next.\n",
        second_file.display()
    )));

    let rows = events(&logger);
    let checkpoints: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "checkpoint")
        .collect();
    assert_eq!(checkpoints.len(), 2, "{rows:?}");
    assert_eq!(checkpoints[0]["segment"], 1);
    assert_eq!(checkpoints[0]["first_round"], 1);
    assert_eq!(checkpoints[0]["last_round"], 13);
    assert_eq!(checkpoints[0]["text"], "Late boundary one. Next.");
    assert_eq!(checkpoints[1]["segment"], 2);
    assert_eq!(checkpoints[1]["first_round"], 14);
    assert_eq!(checkpoints[1]["last_round"], 18);
    assert_eq!(checkpoints[1]["text"], "Late boundary two. Next.");
}

#[test]
fn early_crossing_at_round_two_arms_round_three_and_closes_promptly() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("early-crossing");
    let stub = start_stub(vec![
        reply_one_usage("answer 1", 60),
        reply_one_usage("answer 2", 70),
        reply_one_usage(
            "early boundary\ncheckpoint\nEarly boundary. Next.",
            10,
        ),
    ]);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=3 {
        let question = format!("early q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if round == 3 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    1,
                    3,
                    Some("Early boundary. Next.".to_string())
                ))
            );
        } else {
            assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
        }
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 3);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        let armed = index == 2;
        assert_eq!(
            note_count(&request),
            usize::from(armed),
            "request {}",
            index + 1
        );
        let messages = request["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if armed {
            assert_eq!(last["role"], "user", "request {}", index + 1);
            assert_eq!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        } else {
            assert_ne!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        }
    }
    drop(bodies);

    let segments_dir = logger.session_dir().join("segments");
    let files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.starts_with(&format!(
        "[rounds 1–3 · saved at {}]\nEarly boundary. Next.\n",
        files[0].display()
    )));
    let rows = events(&logger);
    let checkpoints: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "checkpoint")
        .collect();
    assert_eq!(checkpoints.len(), 1, "{rows:?}");
    assert_eq!(checkpoints[0]["segment"], 1);
    assert_eq!(checkpoints[0]["first_round"], 1);
    assert_eq!(checkpoints[0]["last_round"], 3);
    assert_eq!(checkpoints[0]["text"], "Early boundary. Next.");
}
