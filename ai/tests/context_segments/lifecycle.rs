use gev_ai::ailog::AiLogger;
use gev_ai::client::{
    AiConfig, ContextManagement, SegmentRetention,
};
use gev_ai::session::segments::SOLICITATION_NOTE;
use gev_ai::session::{AnswerDisposition, Outcome, SendOutcome, Session};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use crate::reactive_recovery::{large_reply_usage, send_maybe_cap};
use crate::support::*;

#[cfg(unix)]
pub(crate) fn set_directory_modified(path: &std::path::Path, time: SystemTime) {
    let file = std::fs::File::open(path).unwrap();
    file.set_modified(time).unwrap();
}

#[cfg(windows)]
pub(crate) fn set_directory_modified(path: &std::path::Path, time: SystemTime) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, SetFileTime, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, OPEN_EXISTING,
    };
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_WRITE_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(handle, INVALID_HANDLE_VALUE, "open directory for mtime");
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let ticks = seconds.saturating_add(11_644_473_600).saturating_mul(10_000_000);
    let filetime = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let ok = unsafe { SetFileTime(handle, std::ptr::null(), std::ptr::null(), &filetime) };
    assert_ne!(ok, 0, "SetFileTime failed");
    unsafe {
        CloseHandle(handle);
    }
}

#[test]
fn profile_settings_change_activation_percent_and_interval_cadence() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    // Lower activation percent: 6% (60/1000) activates at 5% but not at
    // the default 7%; round 2 is therefore armed and closes rounds 1-2.
    let tmp = TempDir::new("knob-activation");
    let stub = start_stub(vec![
        reply_one_usage("answer one", 60),
        reply_one_usage("early checkpoint\ncheckpoint\nEarlier activation. Next.", 10),
    ]);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.checkpoint_activation_percent = 5;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    assert_eq!(send(&mut session, &cfg, "q1"), SendOutcome::Dispatched);
    assert_eq!(checkpoint_of(&wait_turn_end(&mut session)), None);
    assert_eq!(send(&mut session, &cfg, "q2"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((1, 2, Some("Earlier activation. Next.".to_string())))
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 2);
    let first: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    let second: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
    assert_eq!(note_count(&first), 0);
    assert_eq!(note_count(&second), 1);
    drop(bodies);

    // Different interval: with interval 2, segment 2 closes after rounds 3-4
    // instead of waiting for the fifth round after the first close.
    let tmp = TempDir::new("knob-interval");
    let stub = start_stub(vec![
        reply_one_usage("answer one", 70),
        reply_one_usage("first\ncheckpoint\nFirst interval segment. Next.", 10),
        reply_one_usage("answer three", 10),
        reply_one_usage("second\ncheckpoint\nSecond interval segment. Next.", 10),
    ]);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.checkpoint_interval_rounds = 2;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    let mut checkpoints = Vec::new();
    for round in 1..=4 {
        assert_eq!(send(&mut session, &cfg, &format!("interval q{round}")), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if let Some(cp) = checkpoint_of(&outcomes) {
            checkpoints.push(cp);
        }
    }
    assert_eq!(
        checkpoints,
        vec![
            (1, 2, Some("First interval segment. Next.".to_string())),
            (3, 4, Some("Second interval segment. Next.".to_string())),
        ]
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 4);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(
            note_count(&request),
            usize::from(index == 1 || index == 3),
            "request {}",
            index + 1
        );
    }
}

#[test]
fn profile_settings_move_collapse_trigger_and_target_stop() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("knob-collapse");
    let mut script = Vec::new();
    for round in 1..=11 {
        let reply = match round {
            5 => format!(
                "segment-one-KNOB {} boundary one\ncheckpoint\nKnob segment one. Next.",
                "a".repeat(1200)
            ),
            10 => format!(
                "segment-two-KNOB {} boundary two\ncheckpoint\nKnob segment two. Next.",
                "b".repeat(1200)
            ),
            11 => format!("current-KNOB {}", "c".repeat(1200)),
            _ => format!("answer-{round}-{}", "d".repeat(1200)),
        };
        let usage = match round {
            4 => 70,
            10 => 300,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.collapse_trigger_percent = 20;
    cfg.collapse_target_percent = 10;
    // This fixture pins custom trigger/target across both closed segments.
    cfg.collapse_protect_recent_segments = 0;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    let mut round11_collapses = Vec::new();
    for round in 1..=11 {
        assert_eq!(
            send(&mut session, &cfg, &format!("knob collapse q{round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 11 {
            round11_collapses = collapses_of(&outcomes);
        }
    }
    // 300/1000 is 30%: below the default 50% trigger but at/above the
    // configured 20% trigger; at target 10% both closed segments collapse.
    assert_eq!(
        round11_collapses
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(1, 5), (6, 10)]
    );
    let collapsed_events: Vec<serde_json::Value> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert_eq!(collapsed_events.len(), 2, "{collapsed_events:?}");
    let bodies = lock_unpoisoned(&stub.bodies);
    let body10_len = bodies[9].len() as u128;
    let first_removed = collapsed_events[0]["removed_bytes"].as_u64().unwrap() as u128;
    let after_first = body10_len.saturating_sub(first_removed);
    // After collapsing one segment the estimate is still above the
    // configured 10% target, while it would already be below default 40%.
    assert!(300u128 * after_first * 100 > 1000u128 * 10 * body10_len);
    assert!(300u128 * after_first * 100 <= 1000u128 * 40 * body10_len);
}

#[test]
fn segment_retention_days_sweeps_old_segments_keeps_logs_recent_and_live() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("retention-days");
    let root = tmp.0.join("sessions");
    std::fs::create_dir_all(&root).unwrap();
    let old_dir = root.join("20260101-010101-oldoldoldoldoldold");
    let recent_dir = root.join("20260101-020202-recentrecentrecent");
    let live_id = "0123456789abcdef";
    let live_dir = root.join(format!("20260101-030303-{live_id}"));
    for (dir, file) in [
        (&old_dir, "old.md"),
        (&recent_dir, "recent.md"),
        (&live_dir, "live.md"),
    ] {
        std::fs::create_dir_all(dir.join("segments")).unwrap();
        std::fs::write(dir.join("segments").join(file), b"segment body").unwrap();
        std::fs::write(dir.join("events.jsonl"), b"{}\n").unwrap();
    }
    std::fs::create_dir_all(old_dir.join("payloads")).unwrap();
    std::fs::write(old_dir.join("payloads").join("payload.bin"), b"log payload").unwrap();
    let now = SystemTime::now();
    let old_time = now - Duration::from_secs(10 * 24 * 60 * 60);
    set_directory_modified(&old_dir, old_time);
    set_directory_modified(&live_dir, old_time);
    set_directory_modified(&recent_dir, now);

    let live_session = Session::with_id(live_id.to_string());
    let mut cfg = config(&tmp, "http://127.0.0.1:1/v1");
    cfg.log_dir = Some(root.display().to_string());
    cfg.segment_retention = SegmentRetention::Days(7);
    live_session_for_set_config(live_session, &cfg);
    assert!(!old_dir.join("segments").join("old.md").exists());
    assert!(old_dir.join("events.jsonl").exists());
    assert!(old_dir.join("payloads").join("payload.bin").exists());
    assert!(recent_dir.join("segments").join("recent.md").exists());
    assert!(live_dir.join("segments").join("live.md").exists());

    // keep: an old session directory is left untouched.
    let keep_dir = root.join("20260101-040404-keepkeepkeepkeep");
    std::fs::create_dir_all(keep_dir.join("segments")).unwrap();
    std::fs::write(keep_dir.join("segments").join("keep.md"), b"keep").unwrap();
    std::fs::write(keep_dir.join("events.jsonl"), b"{}\n").unwrap();
    set_directory_modified(&keep_dir, old_time);
    let mut keep_cfg = cfg.clone();
    keep_cfg.segment_retention = SegmentRetention::Keep;
    let mut keep_session = Session::new();
    keep_session.set_config(keep_cfg);
    drop(keep_session);
    assert!(keep_dir.join("segments").join("keep.md").exists());
}

pub(crate) fn live_session_for_set_config(mut session: Session, cfg: &AiConfig) {
    session.set_config(cfg.clone());
}

#[test]
fn segment_retention_with_session_deletes_only_after_drop_and_keep_never_deletes() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("retention-with-session");
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut cfg = config(&tmp, "http://127.0.0.1:1/v1");
    cfg.segment_retention = SegmentRetention::WithSession;
    let mut session = Session::new();
    session.set_config(cfg);
    session.attach_logger(logger.clone()).unwrap();
    let segments = logger.session_dir().join("segments");
    std::fs::create_dir_all(&segments).unwrap();
    let segment_file = segments.join("live.md");
    std::fs::write(&segment_file, b"segment").unwrap();
    assert!(segment_file.exists(), "live session keeps its segment files");
    drop(session);
    assert!(!segment_file.exists(), "with-session removes after session end");
    assert!(logger.session_dir().join("events.jsonl").exists());

    let tmp = TempDir::new("retention-keep-drop");
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let cfg = config(&tmp, "http://127.0.0.1:1/v1");
    let mut session = Session::new();
    session.set_config(cfg);
    session.attach_logger(logger.clone()).unwrap();
    let segments = logger.session_dir().join("segments");
    std::fs::create_dir_all(&segments).unwrap();
    let segment_file = segments.join("kept.md");
    std::fs::write(&segment_file, b"segment").unwrap();
    drop(session);
    assert!(segment_file.exists(), "keep never removes segment files");
}

#[test]
fn changed_config_mid_session_governs_the_next_turn_cadence() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("knob-switch");
    let mut script = Vec::new();
    for round in 1..=7 {
        let reply = match round {
            5 => "first profile\ncheckpoint\nFirst profile segment. Next.".to_string(),
            7 => "second profile\ncheckpoint\nSecond profile segment. Next.".to_string(),
            _ => format!("answer {round}"),
        };
        script.push(reply_one_usage(&reply, if round == 4 { 70 } else { 10 }));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.checkpoint_interval_rounds = 5;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    for round in 1..=5 {
        assert_eq!(send(&mut session, &cfg, &format!("switch q{round}")), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if round == 5 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((1, 5, Some("First profile segment. Next.".to_string())))
            );
        }
    }
    // A mid-session profile switch installs a new resolved config; the
    // next turn uses its interval (2) instead of the previous 5.
    let mut switched = cfg.clone();
    switched.checkpoint_interval_rounds = 2;
    switched.profile_name = "switched".to_string();
    session.set_config(switched.clone());
    assert_eq!(send(&mut session, &switched, "switch q6"), SendOutcome::Dispatched);
    assert_eq!(checkpoint_of(&wait_turn_end(&mut session)), None);
    assert_eq!(send(&mut session, &switched, "switch q7"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((6, 7, Some("Second profile segment. Next.".to_string())))
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 7);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(
            note_count(&request),
            usize::from(index == 4 || index == 6),
            "request {}",
            index + 1
        );
    }
}

#[test]
fn context_management_off_is_silent_across_activation_and_collapse_pressure() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("mode-off-silent");
    let mut script = Vec::new();
    for round in 1..=14 {
        let reply = match round {
            5 => "off boundary one\ncheckpoint\nThis marker must be ignored. Next.".to_string(),
            10 => "off boundary two\ncheckpoint\nThis marker must be ignored too.".to_string(),
            _ => format!("off answer {round}"),
        };
        let usage = match round {
            4 => 70,
            11 => 900,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.context_management = ContextManagement::Off;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=14 {
        assert_eq!(
            send(&mut session, &cfg, &format!("off question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
        assert!(collapses_of(&outcomes).is_empty(), "round {round}");
        assert!(!outcomes.iter().any(|outcome| matches!(
            outcome,
            Outcome::Checkpoint { .. } | Outcome::Collapse { .. }
        )));
    }
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_no_checkpoint_activity(&logger, &bodies, 14);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(note_count(&request), 0, "request {}", index + 1);
    }
    let final_text = outbound_text(&bodies[13]);
    assert!(final_text.contains("off question 1"));
    assert!(final_text.contains("off question 14"));
    assert!(!final_text.contains("[rounds "));
    drop(bodies);
    let rows = events(&logger);
    assert!(
        rows.iter().all(|row| !matches!(
            row["kind"].as_str(),
            Some("checkpoint" | "collapsed" | "context_recovery")
        )),
        "{rows:?}"
    );
    assert_eq!(session.history().len(), 28);
}

#[test]
fn context_management_off_length_rejection_has_no_retry_and_later_ask_works() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("mode-off-recovery");
    let stub = start_stub(vec![
        openai_length_reply(),
        reply_one_usage("later answer after off error", 10),
    ]);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.context_management = ContextManagement::Off;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    assert_eq!(send(&mut session, &cfg, "off long question"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(!outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted { .. }
    )));
    let notices = notices_of(&outcomes);
    assert!(
        notices
            .iter()
            .any(|text| text.contains("error —") && text.contains("context_length_exceeded")),
        "{notices:?}"
    );
    assert!(
        notices
            .iter()
            .all(|text| !text.contains("rejected the request as too long")
                && !text.contains("compacted")
                && !text.contains("retried")),
        "{notices:?}"
    );
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1, "no retry while off");
    assert!(collapses_of(&outcomes).is_empty());
    assert_eq!(checkpoint_of(&outcomes), None);
    let rows = events(&logger);
    assert!(
        rows.iter().all(|row| !matches!(
            row["kind"].as_str(),
            Some("context_recovery" | "collapsed" | "checkpoint")
        )),
        "{rows:?}"
    );
    assert!(!logger.session_dir().join("segments").exists());

    assert_eq!(send(&mut session, &cfg, "later off question"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::AnswerCompleted {
            disposition: AnswerDisposition::Final,
            ..
        }
    )), "{outcomes:?}");
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
}

#[test]
fn context_management_off_emergency_ladder_trims_overbound_request_keeping_users() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("mode-off-overflow");
    let script = vec![
        large_reply_usage("OFF-BIG-ASSISTANT-1:", 10),
        large_reply_usage("OFF-BIG-ASSISTANT-2:", 10),
        reply_one_usage("off overflow answer three", 10),
    ];
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.context_management = ContextManagement::Off;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    let huge = format!("Q-OFF-BIG-MARKER{}", "q".repeat(7 * 1024 * 1024 + 512 * 1024));
    let mut all_notices = Vec::new();
    for round in 1..=3 {
        let question = if round == 1 {
            huge.clone()
        } else {
            format!("off overflow q{round}")
        };
        send_maybe_cap(&mut session, &cfg, &question);
        let outcomes = wait_turn_end(&mut session);
        assert!(
            outcomes.iter().any(|outcome| matches!(
                outcome,
                Outcome::AnswerCompleted {
                    disposition: AnswerDisposition::Final,
                    ..
                }
            )),
            "round {round} answered: {outcomes:?}"
        );
        assert_eq!(checkpoint_of(&outcomes), None, "round {round}");
        assert!(collapses_of(&outcomes).is_empty(), "round {round}");
        all_notices.extend(notices_of(&outcomes));
    }
    assert!(
        all_notices
            .iter()
            .any(|text| text.contains("context trimmed") && text.contains("dropped ")),
        "emergency ladder trimmed the overbound request: {all_notices:?}"
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_no_checkpoint_activity(&logger, &bodies, 3);
    for (index, body) in bodies.iter().enumerate() {
        assert!(
            body.len() <= 8 * 1024 * 1024,
            "request {} exceeds the 8 MiB bound: {}",
            index + 1,
            body.len()
        );
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(note_count(&request), 0, "request {}", index + 1);
    }
    let final_text = outbound_text(&bodies[2]);
    assert!(final_text.contains("Q-OFF-BIG-MARKER"));
    for round in 2..=3 {
        assert!(final_text.contains(&format!("off overflow q{round}")));
    }
    drop(bodies);
    assert_eq!(session.history().len(), 6);
    let rows = events(&logger);
    assert!(
        rows.iter().all(|row| !matches!(
            row["kind"].as_str(),
            Some("checkpoint" | "collapsed" | "context_recovery")
        )),
        "{rows:?}"
    );
}

#[test]
fn context_management_flip_on_off_on_preserves_state_and_resumes_collapse_and_checkpoints() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("mode-flip");
    let mut script = Vec::new();
    for round in 1..=5 {
        let reply = if round == 5 {
            "on-boundary-UNIQUE\ncheckpoint\nFirst on segment. Next.".to_string()
        } else {
            format!("on answer {round}")
        };
        let usage = if round == 4 { 70 } else { 10 };
        script.push(reply_one_usage(&reply, usage));
    }
    for round in 6..=8 {
        script.push(reply_one_usage(
            &format!("off-answer-{round}-UNIQUE\ncheckpoint\nOff ignored. Next."),
            900,
        ));
    }
    for resume in 1..=5 {
        let reply = if resume == 5 {
            "resumed-boundary-UNIQUE\ncheckpoint\nSecond on segment. Next.".to_string()
        } else {
            format!("resumed answer {resume}")
        };
        script.push(reply_one_usage(&reply, 10));
    }
    let stub = start_stub(script);
    let mut on_cfg = config(&tmp, &stub.base_url);
    on_cfg.context_window = Some(1000);
    // This fixture pins state resume with the single closed segment collapsing.
    on_cfg.collapse_protect_recent_segments = 0;
    on_cfg.context_management = ContextManagement::Checkpoint;
    let mut off_cfg = on_cfg.clone();
    off_cfg.context_management = ContextManagement::Off;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(on_cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=5 {
        assert_eq!(
            send(&mut session, &on_cfg, &format!("on question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 5 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((1, 5, Some("First on segment. Next.".to_string())))
            );
        } else {
            assert_eq!(checkpoint_of(&outcomes), None, "on round {round}");
        }
    }
    let segments_dir = logger.session_dir().join("segments");
    let first_files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(first_files.len(), 1, "{first_files:?}");
    let first_path = first_files[0].clone();
    let first_header = std::fs::read_to_string(&first_path)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_string();
    let count_kinds = |logger: &AiLogger| {
        let rows = events(logger);
        let count = |kind: &str| rows.iter().filter(|row| row["kind"] == kind).count();
        (count("checkpoint"), count("collapsed"), count("context_recovery"))
    };
    assert_eq!(count_kinds(&logger), (1, 0, 0));

    // Flip off: pressure crosses activation/collapse thresholds but the mode
    // is silent, does not collapse the earlier segment, and preserves state.
    session.set_config(off_cfg.clone());
    for off_round in 1..=3 {
        assert_eq!(
            send(&mut session, &off_cfg, &format!("off question {off_round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        assert_eq!(checkpoint_of(&outcomes), None, "off round {off_round}");
        assert!(collapses_of(&outcomes).is_empty(), "off round {off_round}");
        assert!(!outcomes.iter().any(|outcome| matches!(
            outcome,
            Outcome::Checkpoint { .. } | Outcome::Collapse { .. }
        )));
    }
    let off_files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(off_files, first_files, "off writes no new segment files");
    assert_eq!(count_kinds(&logger), (1, 0, 0), "off records no CM events");
    {
        let bodies = lock_unpoisoned(&stub.bodies);
        assert_eq!(bodies.len(), 8);
        for (offset, body) in bodies[5..8].iter().enumerate() {
            let request: serde_json::Value = serde_json::from_slice(body).unwrap();
            assert_eq!(note_count(&request), 0, "off request {}", offset + 1);
            let text = outbound_text(body);
            assert!(text.contains("on-boundary-UNIQUE"), "closed segment stays intact");
            assert!(!text.contains(&first_header), "off does not collapse segment one");
            assert!(!text.contains("[rounds "));
        }
    }

    // Flip back on: the first resumed request collapses the still-eligible
    // earlier segment and the cadence resumes for rounds 6-10.
    session.set_config(on_cfg.clone());
    let mut resumed_collapses = None;
    for resume in 1..=5 {
        assert_eq!(
            send(&mut session, &on_cfg, &format!("resume question {resume}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if resume == 1 {
            let collapses = collapses_of(&outcomes);
            assert_eq!(
                collapses
                    .iter()
                    .map(|(first, last, path)| (*first, *last, path.clone()))
                    .collect::<Vec<_>>(),
                vec![(1, 5, first_path.clone())],
                "earlier segment remains collapsible after off"
            );
            resumed_collapses = Some(collapses);
        } else {
            assert!(collapses_of(&outcomes).is_empty(), "resume round {resume}");
        }
        if resume == 5 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((6, 10, Some("Second on segment. Next.".to_string())))
            );
        } else {
            assert_eq!(checkpoint_of(&outcomes), None, "resume round {resume}");
        }
    }
    assert!(resumed_collapses.is_some());
    assert_eq!(count_kinds(&logger), (2, 1, 0));
    let final_files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(final_files.len(), 2, "{final_files:?}");

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 13);
    for (index, body) in bodies.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        let expected_note = index == 4 || index == 12;
        assert_eq!(
            note_count(&request),
            usize::from(expected_note),
            "request {} note",
            index + 1
        );
    }
    let resume_one_text = outbound_text(&bodies[8]);
    assert!(resume_one_text.contains(&first_header));
    assert!(!resume_one_text.contains("on-boundary-UNIQUE"));
    let final_text = outbound_text(&bodies[12]);
    assert!(final_text.contains(&first_header));
    assert!(!final_text.contains("on-boundary-UNIQUE"));
    assert_eq!(session.history().len(), 26);
}

#[test]
fn with_session_retention_keeps_files_when_state_was_saved_and_cleans_unsaved() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("state-retention-with-session");
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut cfg = config(&tmp, "http://127.0.0.1:1/v1");
    cfg.segment_retention = SegmentRetention::WithSession;
    let mut session = Session::new();
    session.set_config(cfg);
    session.attach_logger(logger.clone()).unwrap();
    session.enable_state_persistence();
    let base = logger.session_dir().to_path_buf();
    let files = [
        base.join("segments").join("kept.md"),
        base.join("trimmed-results").join("kept.txt"),
        base.join("artifacts").join("kept.txt"),
    ];
    for file in &files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"retained").unwrap();
    }
    session.save_state().unwrap();
    assert!(base.join("state.json").is_file());
    assert!(base.join("meta.json").is_file());
    drop(session);
    for file in &files {
        assert!(file.is_file(), "saved session retains {}", file.display());
    }
    assert!(base.join("state.json").is_file());
    assert!(base.join("events.jsonl").is_file());

    let tmp2 = TempDir::new("state-retention-unsaved");
    let logger2 = AiLogger::create(&tmp2.0.join("logs")).unwrap();
    let mut cfg2 = config(&tmp2, "http://127.0.0.1:1/v1");
    cfg2.segment_retention = SegmentRetention::WithSession;
    let mut unsaved = Session::new();
    unsaved.set_config(cfg2);
    unsaved.attach_logger(logger2.clone()).unwrap();
    let base2 = logger2.session_dir().to_path_buf();
    let unsaved_files = [
        base2.join("segments").join("drop.md"),
        base2.join("trimmed-results").join("drop.txt"),
        base2.join("artifacts").join("drop.txt"),
    ];
    for file in &unsaved_files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"cleanup").unwrap();
    }
    drop(unsaved);
    for file in &unsaved_files {
        assert!(!file.exists(), "unsaved session cleans {}", file.display());
    }
    assert!(base2.join("events.jsonl").is_file());
}

#[test]
fn session_retention_days_skips_state_dirs_and_sweeps_artifacts_otherwise() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("state-retention-days");
    let root = tmp.0.join("sessions");
    std::fs::create_dir_all(&root).unwrap();
    let resumable = root.join("20260101-010101-resumable0000000");
    let stale = root.join("20260101-020202-stale0000000000");
    for (dir, names) in [
        (&resumable, ["segments/keep.md", "trimmed-results/keep.txt", "artifacts/keep.txt"]),
        (&stale, ["segments/gone.md", "trimmed-results/gone.txt", "artifacts/gone.txt"]),
    ] {
        for name in names {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"content").unwrap();
        }
        std::fs::write(dir.join("events.jsonl"), b"{}\n").unwrap();
    }
    std::fs::write(resumable.join("state.json"), b"{\"schema_version\":1}\n").unwrap();
    let old = SystemTime::now() - Duration::from_secs(10 * 24 * 60 * 60);
    set_directory_modified(&resumable, old);
    set_directory_modified(&stale, old);

    let mut cfg = config(&tmp, "http://127.0.0.1:1/v1");
    cfg.log_dir = Some(root.display().to_string());
    cfg.segment_retention = SegmentRetention::Days(7);
    let mut session = Session::new();
    session.set_config(cfg);
    drop(session);

    for name in ["segments/keep.md", "trimmed-results/keep.txt", "artifacts/keep.txt", "state.json"] {
        assert!(resumable.join(name).is_file(), "resumable keeps {name}");
    }
    for name in ["segments/gone.md", "trimmed-results/gone.txt", "artifacts/gone.txt"] {
        assert!(!stale.join(name).exists(), "stale without state sweeps {name}");
    }
    assert!(stale.join("events.jsonl").is_file());
    assert!(stale.is_dir(), "days sweep never removes whole session directories");
}

#[test]
fn resumed_session_continues_rounds_cadence_collapse_and_same_state_dir() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("resume-continuation");
    let script = vec![
        reply_one_usage("a1", 10),
        reply_one_usage("a2", 70),
        reply_one_usage("a3\ncheckpoint\nseg one", 10),
        reply_one_usage("a4", 10),
        reply_one_usage("a5\ncheckpoint\nseg two", 10),
        reply_one_usage("a6", 600),
        reply_one_usage("a7\ncheckpoint\nseg three", 10),
        reply_one_usage("a8", 10),
        reply_one_usage("a9\ncheckpoint\nseg four", 10),
    ];
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.checkpoint_interval_rounds = 2;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    session.enable_state_persistence();
    let dir = logger.session_dir().to_path_buf();

    for round in 1..=7 {
        assert_eq!(
            send(&mut session, &cfg, &format!("question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 7 {
            let collapses = collapses_of(&outcomes);
            assert_eq!(collapses.len(), 1, "round 7 collapses segment 1: {outcomes:?}");
            assert_eq!((collapses[0].0, collapses[0].1), (1, 3));
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((6, 7, Some("seg three".to_string())))
            );
        }
    }
    let created = gev_ai::session::state::read_state(&dir).unwrap().created;
    let state_before = gev_ai::session::state::read_state(&dir).unwrap();
    assert_eq!(state_before.turns, 7);
    assert_eq!(state_before.rounds, 7);
    assert_eq!(state_before.segment_tracker.next_round, 8);
    assert_eq!(state_before.segment_tracker.segment_start_round, 8);
    assert!(state_before.segment_tracker.collapsed.contains(&1));
    assert_eq!(state_before.segment_tracker.closed.len(), 3);
    drop(session);
    let state_before = gev_ai::session::state::read_state(&dir).unwrap();
    assert_eq!(state_before.created, created);
    let segment_files_before = std::fs::read_dir(dir.join("segments")).unwrap().count();

    let mut resumed = Session::resume(&dir).unwrap();
    assert!(resumed.logger().is_none());
    assert!(resumed.config().is_none());
    assert!(resumed.state_persistence_enabled());
    assert_eq!(resumed.id(), state_before.session_id);
    resumed.set_config(cfg.clone());

    assert_eq!(
        send(&mut resumed, &cfg, "question 8"),
        SendOutcome::Dispatched
    );
    let outcomes8 = wait_turn_end(&mut resumed);
    assert_eq!(checkpoint_of(&outcomes8), None);
    assert_eq!(
        send(&mut resumed, &cfg, "question 9"),
        SendOutcome::Dispatched
    );
    let outcomes9 = wait_turn_end(&mut resumed);
    assert_eq!(
        checkpoint_of(&outcomes9),
        Some((8, 9, Some("seg four".to_string())))
    );

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 9);
    let body8 = outbound_text(&bodies[7]);
    let body9 = outbound_text(&bodies[8]);
    assert!(
        body8.contains("[rounds 1–3") && body8.contains("seg one"),
        "collapsed segment 1 index entry persists after resume: {body8}"
    );
    assert!(
        !body8.contains(SOLICITATION_NOTE),
        "no re-activation checkpoint note on resumed round 8: {body8}"
    );
    assert!(
        body9.contains(SOLICITATION_NOTE),
        "checkpoint cadence continues on resumed round 9: {body9}"
    );

    let after = gev_ai::session::state::read_state(&dir).unwrap();
    assert_eq!(after.created, created);
    assert_eq!(after.turns, 9);
    assert_eq!(after.rounds, 9);
    assert_eq!(after.segment_tracker.next_round, 10);
    assert_eq!(after.segment_tracker.closed.len(), 4);
    assert_eq!(after.segment_tracker.closed[3].first_round, 8);
    assert_eq!(after.segment_tracker.closed[3].last_round, 9);
    assert!(after.segment_tracker.collapsed.contains(&1));
    assert_eq!(after.last_answer.as_deref(), Some("a9\ncheckpoint\nseg four"));
    let meta = gev_ai::session::state::read_meta(&dir).unwrap();
    assert_eq!(meta.created, created);
    assert_eq!(meta.turns, 9);
    assert_eq!(meta.rounds, 9);
    let segment_files_after = std::fs::read_dir(dir.join("segments")).unwrap().count();
    assert_eq!(segment_files_after, segment_files_before + 1);
}

#[test]
fn failed_turn_preserves_previous_display_data_in_saved_state() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("resume-failed-turn");
    let stub = start_stub(vec![
        reply_one_usage("completed answer", 10),
        error_reply(500, "provider exploded"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.segment_retention = SegmentRetention::Keep;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    session.enable_state_persistence();
    let dir = logger.session_dir().to_path_buf();

    assert_eq!(
        send(&mut session, &cfg, "first question"),
        SendOutcome::Dispatched
    );
    let _ = wait_turn_end(&mut session);
    let first = gev_ai::session::state::read_state(&dir).unwrap();
    assert_eq!(first.last_answer.as_deref(), Some("completed answer"));
    let summary = first
        .last_turn_summary
        .clone()
        .expect("first completed turn summary saved");
    assert_eq!(summary.requests, 1);
    assert_eq!(first.turns, 1);

    assert_eq!(
        send(&mut session, &cfg, "second question"),
        SendOutcome::Dispatched
    );
    let outcomes = wait_turn_end(&mut session);
    assert!(
        outcomes
            .iter()
            .any(|outcome| matches!(outcome, Outcome::Notice(text) if text.contains("error —"))),
        "failed turn surfaces an error notice: {outcomes:?}"
    );
    let after = gev_ai::session::state::read_state(&dir).unwrap();
    assert_eq!(after.turns, 2);
    assert_eq!(after.history.len(), 3);
    assert_eq!(after.last_answer.as_deref(), Some("completed answer"));
    assert_eq!(after.last_turn_summary, Some(summary));
}
