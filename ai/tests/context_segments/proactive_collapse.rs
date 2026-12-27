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
fn proactive_collapse_lands_at_target_oldest_first_and_is_monotonic() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("proactive-collapse");
    let mut script = Vec::new();
    for round in 1..=13 {
        let reply = match round {
            5 => format!(
                "segment-one-body-UNIQUE {} boundary one\ncheckpoint\nFinished segment one. Next.",
                "a".repeat(700)
            ),
            10 => format!(
                "segment-two-body-UNIQUE {} boundary two\ncheckpoint\nFinished segment two. Next.",
                "b".repeat(700)
            ),
            11 => format!("current-segment-UNIQUE {}", "c".repeat(700)),
            _ => format!("answer-{round}-{}", "d".repeat(300)),
        };
        let usage = match round {
            4 => 70,
            11 => 800,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    // This fixture pins oldest-first target landing across both closed segments; tail protection has its own tests.
    cfg.collapse_protect_recent_segments = 0;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    let mut round12_collapses = Vec::new();
    let mut round12_outcomes = Vec::new();
    for round in 1..=13 {
        let question = format!("collapse question {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if round == 12 {
            round12_collapses = collapses_of(&outcomes);
            round12_outcomes = outcomes.clone();
            assert!(
                !round12_collapses.is_empty(),
                "proactive collapse engaged: {outcomes:?}"
            );
            for pair in round12_collapses.windows(2) {
                assert!(
                    pair[0].1 < pair[1].0,
                    "collapses are oldest-first and non-overlapping: {round12_collapses:?}"
                );
            }
        } else if round == 13 {
            assert!(
                collapses_of(&outcomes).is_empty(),
                "low usage adds no new collapse: {outcomes:?}"
            );
        }
    }
    assert_eq!(round12_collapses[0].0, 1, "oldest segment collapses first");

    let collapsed_events: Vec<serde_json::Value> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert_eq!(
        collapsed_events.len(),
        round12_collapses.len(),
        "{collapsed_events:?}"
    );
    let mut removed_total = 0u64;
    for (event, collapse) in collapsed_events.iter().zip(round12_collapses.iter()) {
        assert!(event["segment"].as_u64().unwrap() > 0);
        assert_eq!(event["first_round"].as_u64(), Some(collapse.0));
        assert_eq!(event["last_round"].as_u64(), Some(collapse.1));
        assert_eq!(
            event["path"].as_str(),
            Some(collapse.2.to_string_lossy().as_ref())
        );
        let removed = event["removed_bytes"].as_u64().unwrap();
        assert!(removed > 0, "collapse records projected bytes removed");
        removed_total = removed_total.saturating_add(removed);
    }
    assert_eq!(
        removed_total as usize,
        round12_collapses
            .iter()
            .zip(collapsed_events.iter())
            .map(|(_, event)| event["removed_bytes"].as_u64().unwrap())
            .sum::<u64>() as usize
    );
    let summary = summary_of(&round12_outcomes).expect("turn summary");
    assert_eq!(summary.trim_segments, round12_collapses.len() as u64);
    assert_eq!(summary.trim_count, 0, "no byte-ladder trim needed");
    assert_eq!(summary.trim_bytes, removed_total);

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 13);
    let body11_len = bodies[10].len() as u128;
    let remaining = body11_len.saturating_sub(u128::from(removed_total));
    let target_hit = 800u128 * remaining * 100 <= 1000u128 * 40 * body11_len;
    assert!(
        target_hit || collapsed_events.len() == 2,
        "estimate must hit target or exhaust collapsible segments: target_hit={target_hit}, collapsed={}",
        collapsed_events.len()
    );

    let request12_text = outbound_text(&bodies[11]);
    for collapse in &round12_collapses {
        let file_text = std::fs::read_to_string(&collapse.2).unwrap();
        let header = file_text.lines().next().unwrap();
        assert!(
            request12_text.contains(header),
            "collapsed segment index entry appears in outbound projection: {header}"
        );
    }
    assert!(
        !request12_text.contains("segment-one-body-UNIQUE"),
        "collapsed oldest assistant text is omitted"
    );
    assert!(
        request12_text.contains("current-segment-UNIQUE"),
        "the current unclosed segment is untouched"
    );
    for round in 1..=12 {
        assert!(
            request12_text.contains(&format!("collapse question {round}")),
            "user message {round} survives collapse"
        );
    }

    // The collapsed projection is monotonic: a later low-usage request still
    // carries the same collapsed index entries and omits the collapsed bodies.
    let request13_text = outbound_text(&bodies[12]);
    let first_file_text = std::fs::read_to_string(&round12_collapses[0].2).unwrap();
    let first_header = first_file_text.lines().next().unwrap();
    assert!(request13_text.contains(first_header));
    assert!(!request13_text.contains("segment-one-body-UNIQUE"));

    // Canonical history and segment files stay complete.
    assert_eq!(session.history().len(), 26);
    let history_text = session
        .history()
        .iter()
        .map(|message| message.content().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(history_text.contains("segment-one-body-UNIQUE"));
    assert!(history_text.contains("segment-two-body-UNIQUE"));
    let first_file = std::fs::read_to_string(&round12_collapses[0].2).unwrap();
    assert!(first_file.contains("Finished segment one. Next."));
}

fn tail_protection_two_segment_script() -> Vec<String> {
    let mut script = Vec::new();
    for round in 1..=12 {
        let reply = match round {
            5 => format!(
                "tail-seg-one-UNIQUE {} boundary one\ncheckpoint\nFirst tail segment. Next.",
                "a".repeat(1200)
            ),
            10 => format!(
                "tail-seg-two-UNIQUE {} boundary two\ncheckpoint\nSecond tail segment. Next.",
                "b".repeat(1200)
            ),
            _ => format!("tail answer {round} {}", "d".repeat(200)),
        };
        let usage = match round {
            4 => 70,
            11 => 800,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    script
}

#[test]
fn proactive_collapse_protects_newest_closed_segment_by_default() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-tail-default");
    let stub = start_stub(tail_protection_two_segment_script());
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    let mut round12 = Vec::new();
    for round in 1..=12 {
        assert_eq!(
            send(&mut session, &cfg, &format!("tail question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 12 {
            round12 = outcomes;
        }
    }
    let collapses = collapses_of(&round12);
    assert_eq!(
        collapses
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(1, 5)],
        "only the oldest closed segment is eligible; newest stays protected"
    );
    let summary = summary_of(&round12).expect("turn summary");
    assert_eq!(summary.trim_segments, 1);
    let collapsed_events: Vec<serde_json::Value> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert_eq!(collapsed_events.len(), 1, "{collapsed_events:?}");
    assert_eq!(collapsed_events[0]["segment"], 1);
    let removed = collapsed_events[0]["removed_bytes"].as_u64().unwrap() as u128;

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 12);
    let request12 = outbound_text(&bodies[11]);
    let first_file_text = std::fs::read_to_string(&collapses[0].2).unwrap();
    let header = first_file_text.lines().next().unwrap();
    assert!(request12.contains(header));
    assert!(!request12.contains("tail-seg-one-UNIQUE"));
    assert!(
        request12.contains("tail-seg-two-UNIQUE"),
        "newest closed segment remains in full"
    );
    assert!(!request12.contains("[rounds 6–10 · saved at"));
    let anchor_bytes = bodies[10].len() as u128;
    assert!(
        800u128 * anchor_bytes.saturating_sub(removed) * 100
            > 1000u128 * 40 * anchor_bytes,
        "collapsing the oldest alone leaves the target unmet: removed={removed}, anchor={anchor_bytes}"
    );
    assert!(notices_of(&round12)
        .iter()
        .all(|notice| !notice.contains("could not be written")));
}

#[test]
fn proactive_collapse_releases_protected_segment_once_newer_closes() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-tail-release");
    let mut script = Vec::new();
    for round in 1..=21 {
        let reply = match round {
            5 => format!(
                "three-seg-one-UNIQUE {} boundary one\ncheckpoint\nFirst of three. Next.",
                "a".repeat(1000)
            ),
            10 => format!(
                "three-seg-two-UNIQUE {} boundary two\ncheckpoint\nSecond of three. Next.",
                "b".repeat(1000)
            ),
            15 => format!(
                "three-seg-three-UNIQUE {} boundary three\ncheckpoint\nThird of three. Next.",
                "c".repeat(1000)
            ),
            20 => format!(
                "three-seg-four-UNIQUE {} boundary four\ncheckpoint\nFourth of three. Next.",
                "d".repeat(1000)
            ),
            _ => format!("three answer {round} {}", "e".repeat(200)),
        };
        let usage = match round {
            4 => 70,
            15..=20 => 800,
            _ => 10,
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

    let mut round16 = Vec::new();
    let mut round21 = Vec::new();
    for round in 1..=21 {
        assert_eq!(
            send(&mut session, &cfg, &format!("three question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        match round {
            16 => round16 = outcomes,
            17..=20 => assert!(
                collapses_of(&outcomes).is_empty(),
                "no newly eligible segment before another closes: {round} {outcomes:?}"
            ),
            21 => round21 = outcomes,
            _ => {}
        }
    }
    let collapses16 = collapses_of(&round16);
    assert_eq!(
        collapses16
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(1, 5), (6, 10)],
        "oldest two collapse; newest is exempt"
    );
    let collapses21 = collapses_of(&round21);
    assert_eq!(
        collapses21
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(11, 15)],
        "previously protected segment becomes eligible once a newer segment closes"
    );

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 21);
    let request16 = outbound_text(&bodies[15]);
    assert!(!request16.contains("three-seg-one-UNIQUE"));
    assert!(!request16.contains("three-seg-two-UNIQUE"));
    assert!(request16.contains("three-seg-three-UNIQUE"));
    let second_header = std::fs::read_to_string(&collapses16[1].2)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_string();
    assert!(request16.contains(&second_header));

    let request21 = outbound_text(&bodies[20]);
    assert!(!request21.contains("three-seg-three-UNIQUE"));
    assert!(request21.contains("three-seg-four-UNIQUE"));
    let third_header = std::fs::read_to_string(&collapses21[0].2)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_string();
    assert!(request21.contains(&third_header));
}

#[test]
fn proactive_collapse_with_zero_protection_collapses_newest_segment() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-tail-zero");
    let stub = start_stub(tail_protection_two_segment_script());
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.collapse_protect_recent_segments = 0;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    let mut round12 = Vec::new();
    for round in 1..=12 {
        assert_eq!(
            send(&mut session, &cfg, &format!("zero tail question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 12 {
            round12 = outcomes;
        }
    }
    let collapses = collapses_of(&round12);
    assert_eq!(
        collapses
            .iter()
            .map(|(first, last, _)| (*first, *last))
            .collect::<Vec<_>>(),
        vec![(1, 5), (6, 10)],
        "protection off restores proactive collapse through the newest segment"
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 12);
    let request12 = outbound_text(&bodies[11]);
    assert!(!request12.contains("tail-seg-one-UNIQUE"));
    assert!(!request12.contains("tail-seg-two-UNIQUE"));
    for collapse in &collapses {
        let header = std::fs::read_to_string(&collapse.2)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .to_string();
        assert!(request12.contains(&header));
    }
}

#[test]
fn proactive_collapse_with_two_protection_skips_when_two_closed() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-tail-two");
    let stub = start_stub(tail_protection_two_segment_script());
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.collapse_protect_recent_segments = 2;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=12 {
        assert_eq!(
            send(&mut session, &cfg, &format!("two tail question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        assert!(
            collapses_of(&outcomes).is_empty(),
            "both closed segments protected at round {round}: {outcomes:?}"
        );
    }
    let collapsed_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert!(collapsed_events.is_empty(), "{collapsed_events:?}");
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 12);
    let request12 = outbound_text(&bodies[11]);
    assert!(request12.contains("tail-seg-one-UNIQUE"));
    assert!(request12.contains("tail-seg-two-UNIQUE"));
    assert!(!request12.contains("[rounds "));
}

#[test]
fn protected_fileless_segment_warns_only_once_eligible() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("collapse-tail-fileless");
    let mut script = Vec::new();
    for round in 1..=17 {
        let reply = match round {
            5 => format!(
                "fileless-protected-UNIQUE {} boundary one\ncheckpoint\nFirst fileless protected. Next.",
                "e".repeat(800)
            ),
            10 => format!(
                "fileless-second-UNIQUE {} boundary two\ncheckpoint\nSecond fileless protected. Next.",
                "f".repeat(800)
            ),
            15 => format!(
                "fileless-third-UNIQUE {} boundary three\ncheckpoint\nThird fileless protected. Next.",
                "g".repeat(800)
            ),
            _ => format!("fileless tail answer {round} {}", "h".repeat(200)),
        };
        let usage = match round {
            4 => 70,
            10 => 800,
            15 => 800,
            16 => 800,
            _ => 10,
        };
        script.push(reply_one_usage(&reply, usage));
    }
    let stub = start_stub(script);
    let mut cfg = config(&tmp, &stub.base_url);
    cfg.context_window = Some(1000);
    cfg.collapse_protect_recent_segments = 2;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=4 {
        assert_eq!(
            send(&mut session, &cfg, &format!("fileless tail q{round}")),
            SendOutcome::Dispatched
        );
        let _ = wait_turn_end(&mut session);
    }
    let segments_path = logger.session_dir().join("segments");
    std::fs::write(&segments_path, b"block segment directory").unwrap();
    assert_eq!(
        send(&mut session, &cfg, "fileless tail q5"),
        SendOutcome::Dispatched
    );
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((1, 5, Some("First fileless protected. Next.".to_string())))
    );
    assert!(segments_path.is_file(), "first segment write failed");
    std::fs::remove_file(&segments_path).unwrap();

    let fileless_warnings = |outcomes: &[Outcome]| -> Vec<String> {
        notices_of(outcomes)
            .into_iter()
            .filter(|notice| notice.contains("could not be written"))
            .collect()
    };
    let mut all_warnings = Vec::new();
    for round in 6..=17 {
        assert_eq!(
            send(&mut session, &cfg, &format!("fileless tail q{round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        let warnings = fileless_warnings(&outcomes);
        assert!(
            collapses_of(&outcomes).is_empty(),
            "fileless segment never collapses at round {round}: {outcomes:?}"
        );
        match round {
            10 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((6, 10, Some("Second fileless protected. Next.".to_string())))
            ),
            11 => assert!(
                warnings.is_empty(),
                "protected fileless segment emits no warning at round 11: {warnings:?}"
            ),
            15 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((11, 15, Some("Third fileless protected. Next.".to_string())))
            ),
            16 => {
                assert_eq!(warnings.len(), 1, "{warnings:?}");
                assert!(
                    warnings[0].contains("rounds 1–5")
                        && warnings[0].contains("kept in full")
                        && warnings[0].contains("could not be written"),
                    "{warnings:?}"
                );
            }
            17 => assert!(
                warnings.is_empty(),
                "warning fires only once after eligibility: {warnings:?}"
            ),
            _ => {}
        }
        all_warnings.extend(warnings);
    }
    assert_eq!(all_warnings.len(), 1, "{all_warnings:?}");
    let collapsed_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert!(collapsed_events.is_empty(), "{collapsed_events:?}");
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 17);
    let request17 = outbound_text(&bodies[16]);
    assert!(request17.contains("fileless-protected-UNIQUE"));
    assert!(request17.contains("fileless-second-UNIQUE"));
    assert!(request17.contains("fileless-third-UNIQUE"));
    assert!(!request17.contains("[rounds "));
}

#[test]
fn fileless_segment_is_never_collapsed_and_warns_once_before_newer_collapses() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("fileless-collapse");
    let mut script = Vec::new();
    for round in 1..=13 {
        let reply = match round {
            5 => format!(
                "fileless-body-UNIQUE {} boundary one\ncheckpoint\nFileless boundary. Next.",
                "e".repeat(500)
            ),
            10 => format!(
                "second-body-UNIQUE {} boundary two\ncheckpoint\nSecond boundary. Next.",
                "f".repeat(500)
            ),
            11 => format!("current-body-UNIQUE {}", "g".repeat(500)),
            _ => format!("answer-{round}-{}", "h".repeat(200)),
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
    // This fixture pins the fileless warning and the newer segment collapsing; tail protection has its own tests.
    cfg.collapse_protect_recent_segments = 0;
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=4 {
        assert_eq!(
            send(&mut session, &cfg, &format!("fileless question {round}")),
            SendOutcome::Dispatched
        );
        let _ = wait_turn_end(&mut session);
    }
    let segments_path = logger.session_dir().join("segments");
    std::fs::write(&segments_path, b"block segment directory").unwrap();
    assert_eq!(
        send(&mut session, &cfg, "fileless question 5"),
        SendOutcome::Dispatched
    );
    let outcomes = wait_turn_end(&mut session);
    assert_eq!(
        checkpoint_of(&outcomes),
        Some((1, 5, Some("Fileless boundary. Next.".to_string())))
    );
    assert!(segments_path.is_file(), "first segment write failed");
    std::fs::remove_file(&segments_path).unwrap();

    for round in 6..=11 {
        assert_eq!(
            send(&mut session, &cfg, &format!("fileless question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 10 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((6, 10, Some("Second boundary. Next.".to_string())))
            );
        }
    }
    assert!(segments_path.is_dir(), "second segment file landed");

    let mut all_warnings = Vec::new();
    for round in 12..=13 {
        assert_eq!(
            send(&mut session, &cfg, &format!("fileless question {round}")),
            SendOutcome::Dispatched
        );
        let outcomes = wait_turn_end(&mut session);
        if round == 12 {
            let collapses = collapses_of(&outcomes);
            assert_eq!(
                collapses.iter().map(|(first, last, _)| (*first, *last)).collect::<Vec<_>>(),
                vec![(6, 10)],
                "fileless segment 1 is skipped; segment 2 collapses"
            );
        }
        for notice in notices_of(&outcomes) {
            if notice.contains("could not be written") {
                all_warnings.push(notice);
            }
        }
    }
    assert_eq!(all_warnings.len(), 1, "{all_warnings:?}");
    assert!(
        all_warnings[0].contains("rounds 1–5")
            && all_warnings[0].contains("kept in full")
            && all_warnings[0].contains("could not be written"),
        "{all_warnings:?}"
    );

    let bodies = lock_unpoisoned(&stub.bodies);
    let request12 = String::from_utf8_lossy(&bodies[11]);
    assert!(
        request12.contains("fileless-body-UNIQUE"),
        "file-less segment remains in full"
    );
    assert!(
        !request12.contains("[rounds 1–5 · saved at"),
        "file-less segment has no collapsed index entry"
    );
    assert!(
        request12.contains("[rounds 6–10 · saved at"),
        "newer file-backed segment collapses"
    );
    let request13 = String::from_utf8_lossy(&bodies[12]);
    assert!(request13.contains("fileless-body-UNIQUE"));
    assert!(request13.contains("[rounds 6–10 · saved at"));
    drop(bodies);

    let collapsed_events: Vec<_> = events(&logger)
        .into_iter()
        .filter(|row| row["kind"] == "collapsed")
        .collect();
    assert_eq!(collapsed_events.len(), 1, "{collapsed_events:?}");
    assert_eq!(collapsed_events[0]["segment"], 2);
    assert_eq!(collapsed_events[0]["first_round"], 6);
    assert_eq!(collapsed_events[0]["last_round"], 10);
}
