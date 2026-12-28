use super::*;
use crate::client::{build_request_body, AiConfig, ChatMessage};
use serde_json::json;
const WAIT: Duration = Duration::from_secs(5);
fn root(tmp: &crate::temp::TestDir) -> PathBuf {
    #[cfg(unix)]
    return tmp.canonicalize().unwrap();
    #[cfg(windows)]
    return tmp.path().into();
}
fn target() -> TargetInfo {
    TargetInfo {
        kind: "document",
        ranges: vec![(1, 3)],
        breadcrumb: "key-canary-123".into(),
    }
}
fn end(request_id: u64) -> RequestEnd {
    RequestEnd {
        turn_id: 1,
        request_id,
        outcome: "completed",
        status: Some(200),
        duration_ms: 42,
        time_to_first_token_ms: None,
        usage: Some(json!({"prompt_tokens":7})),
        error: None,
        response: Some(ResponseData {
            content: "key-canary-123".into(),
            reasoning: "key-canary-123".into(),
            partial: false,
        }),
    }
}
fn events(data: &[u8]) -> Vec<Value> {
    assert!(data.ends_with(b"\n"));
    let text = std::str::from_utf8(data).unwrap();
    assert!(!text.contains("key-canary-123"));
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
#[test]
fn stored_bytes_and_late_totals_in_both_capability_modes() {
    static BUSY: AtomicBool = AtomicBool::new(false);
    for shell in [false, true] {
        let tmp = crate::temp::TestDir::new("embedded");
        let mut cfg = AiConfig {
            system_prompt_extra: "key-canary-123".into(),
            ..Default::default()
        };
        cfg.capabilities.shell = shell;
        let (log, receipt) = state::bootstrap(&root(&tmp), &new_session_id(), &BUSY, WAIT, || {
            Some((
                vec![Some("key-canary-123".into())],
                session_start_record(&cfg, "test", true, "logs", json!({"host":"cli"})),
            ))
        })
        .unwrap();
        log.configured_turn(
            1,
            "key-canary-123",
            &target(),
            &cfg,
            crate::context::HostPromptKind::Cli,
            true,
        );
        let mut originals = Vec::new();
        for (r, text) in [(1, "clean"), (2, "key-canary-123")] {
            let body = build_request_body(&cfg, &[ChatMessage::user(text.into())]);
            let wire = serde_json::to_vec(&body).unwrap();
            log.typed_request(1, r, &wire, &body, &cfg, &[]);
            originals.push(wire);
            if r == 2 {
                log.turn_end(1, "completed")
            }
            assert!(log.request_end(end(r)));
            assert!(!log.request_end(end(r)));
        }
        // Production close() caps its wait at 100 ms; on a slow
        // runner the drain worker can need longer to flush, which
        // failed this assert with Timeout on macos-15-intel despite
        // every event arriving. Begin close, wait for the flushed
        // session_end row, then collect the receipt.
        receipt.begin_close();
        let events_path = log.session_dir().join("events.jsonl");
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let flushed = std::fs::read_to_string(&events_path)
                .map(|text| text.contains("\"kind\":\"session_end\""))
                .unwrap_or(false);
            if flushed || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            receipt.close(Instant::now() + WAIT),
            RecordingStatus::Complete
        );
        log.metadata_update(Some("behind footer"));
        let dir = log.session_dir();
        let rows = events(&std::fs::read(dir.join("events.jsonl")).unwrap());
        assert_eq!(
            rows.iter()
                .map(|r| r["kind"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "session_start",
                "turn_start",
                "request_start",
                "request_end",
                "request_start",
                "turn_end",
                "request_end",
                "turn_amend",
                "session_end"
            ]
        );
        assert_eq!(
            rows[1]["effective"]["system_prompt_extra_sha256"],
            sha256_hex(b"[redacted]")
        );
        for (row, original) in [&rows[2], &rows[4]].into_iter().zip(originals) {
            let bytes = std::fs::read(dir.join(row["payload"].as_str().unwrap())).unwrap();
            assert_eq!(row["bytes"], original.len());
            assert_eq!(row["sha256"], sha256_hex(&bytes));
            if row["request_id"] == 1 {
                assert_eq!(original, bytes);
                assert!(row.get("sha256_basis").is_none() && row.get("stored_bytes").is_none());
            } else {
                assert_ne!(row["sha256"], sha256_hex(&original));
                assert_eq!(row["sha256_basis"], "stored_payload");
                assert_eq!(row["stored_bytes"], bytes.len());
            }
        }
        for item in std::fs::read_dir(dir.join("payloads")).unwrap() {
            assert!(!std::fs::read_to_string(item.unwrap().path())
                .unwrap()
                .contains("key-canary-123"));
        }
        assert_eq!(rows[7]["usage"]["input_tokens"], 14);
        assert_eq!(rows[8]["requests"], 2);
        assert!(!BUSY.load(Ordering::Acquire));
    }
}

#[path = "fault_tests.rs"]
mod fault_tests;

fn producer(log: &AiLogger) -> &Producer {
    let Storage::Embedded(p) = &log.storage else {
        panic!()
    };
    p
}
fn empty(l: &Credits) {
    let l = l.lock().unwrap();
    for u in [l.regular, l.ordinary, l.footer] {
        assert_eq!((u.bytes, u.slots), (0, 0))
    }
}

#[test]
fn readiness_edges_release_the_single_permit() {
    static BUSY: AtomicBool = AtomicBool::new(false);
    let open = || Some(("logical".into(), ()));
    let drain = |(), rx: Receiver<()>| rx.recv().is_err();
    assert!(launch_with(
        &BUSY,
        WAIT,
        open,
        drain,
        |_, _| Err(DENIED.into()),
        Instant::elapsed
    )
    .is_none());
    assert!(!BUSY.load(Ordering::Acquire));
    let (entered, started) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::sync_channel(1);
    let (done, exit) = mpsc::sync_channel(1);
    assert!(launch_with(
        &BUSY,
        Duration::ZERO,
        move || {
            entered.send(()).unwrap();
            resume.recv_timeout(WAIT).unwrap();
            open()
        },
        drain,
        |b, f| b
            .spawn(move || {
                f();
                done.send(()).unwrap()
            })
            .map(drop),
        Instant::elapsed
    )
    .is_none());
    started.recv_timeout(WAIT).unwrap();
    assert!(BUSY.load(Ordering::Acquire));
    release.send(()).unwrap();
    exit.recv_timeout(WAIT).unwrap();
    assert!(!BUSY.load(Ordering::Acquire));
    // Ready has arrived, but acceptance just crossed the cutoff.
    let (done, exit) = mpsc::sync_channel(1);
    assert!(launch_with(
        &BUSY,
        WAIT,
        open,
        drain,
        |b, f| b
            .spawn(move || {
                f();
                done.send(()).unwrap()
            })
            .map(drop),
        |_| WAIT
    )
    .is_none());
    exit.recv_timeout(WAIT).unwrap();
    assert!(!BUSY.load(Ordering::Acquire));
    let tmp = crate::temp::TestDir::new("failed-open");
    let base = root(&tmp).join("file");
    std::fs::write(&base, []).unwrap();
    let called = AtomicBool::new(false);
    for id in ["../bad", "0123456789abcdef"] {
        assert!(state::bootstrap(&base, id, &BUSY, WAIT, || {
            called.store(true, Ordering::Release);
            None
        })
        .is_none());
    }
    assert!(!called.load(Ordering::Acquire));
}

#[test]
fn concurrent_encoders_stale_revision_and_seal() {
    for seal in [false, true] {
        let (log, close, rx) = queued();
        let ledger = producer(&log).ledger.clone();
        let (ready, wait) = mpsc::sync_channel(2);
        let mut threads = vec![];
        let mut releases = vec![];
        for _ in 0..2 {
            let log = log.clone();
            let (release, resume) = mpsc::sync_channel(1);
            releases.push(release);
            let ready = ready.clone();
            threads.push(std::thread::spawn(move || {
                let escaped = "\u{0001}".repeat(128 * 1024);
                let second = AtomicBool::new(false);
                producer(&log).submit("metadata_update", Ordinary, Action::Plain, None, |e, _| {
                    e.text("title", "late-secret")?;
                    e.text("detail", &escaped)?;
                    if second.swap(true, Ordering::Relaxed) {
                        ready.send(()).unwrap();
                        resume.recv_timeout(WAIT).unwrap();
                    }
                    Ok(())
                })
            }));
        }
        for _ in 0..2 {
            wait.recv_timeout(WAIT).unwrap()
        }
        let peak = ledger.lock().unwrap().ordinary;
        assert_eq!(peak.slots, 2);
        assert!((1536 * 1024..1538 * 1024).contains(&peak.bytes));
        log.metadata_update(Some("third encoder"));
        if seal {
            log.session_end()
        } else {
            log.add_secret(Some("late-secret"))
        }
        for r in releases {
            r.send(()).unwrap()
        }
        for t in threads {
            assert_eq!(t.join().unwrap(), !seal)
        }
        drop(close);
        let rows: Vec<_> = rx
            .into_iter()
            .map(|u| events(&u.data).pop().unwrap())
            .collect();
        assert_eq!(rows.len(), if seal { 3 } else { 2 });
        if seal {
            assert_eq!(rows[1]["unfinished"], true)
        }
        assert_eq!(rows.last().unwrap()["kind"], "session_end");
        assert!(log.log_errors() >= if seal { 2 } else { 3 });
        empty(&ledger);
    }
}
#[test]
fn bounded_projection_omission_and_failed_start_claims() {
    let (log, close, rx) = queued();
    let l = producer(&log).ledger.clone();
    log.turn_start(1, "question", &target(), Value::Null);
    log.add_secret(Some("~"));
    let cfg = AiConfig::default();
    let body = build_request_body(&cfg, &[ChatMessage::user("a".repeat(3 * MIB))]);
    log.typed_request(1, 1, &serde_json::to_vec(&body).unwrap(), &body, &cfg, &[]);
    let mut answer = end(1);
    answer.usage = Some(json!({"prompt_tokens":5,"detail":"a".repeat(4*MIB+1)}));
    assert!(log.request_end(answer));
    log.request_start(1, 2, b"{invalid", "p", "m", "url");
    assert!(log.request_end(end(2)));
    // Denied start still has one logical terminal claim and no orphan.
    let busy = 3 * MIB - l.lock().unwrap().ordinary.bytes;
    let held = Unit::new(&l, Ordinary, busy).unwrap();
    log.request_start(1, 3, b"{}", "p", "m", "url");
    drop(held);
    assert!(log.request_end(end(3)));
    assert!(!log.request_end(end(3)));
    log.turn_end(1, "completed");
    drop(close);
    let rows: Vec<_> = rx
        .into_iter()
        .map(|u| {
            assert_eq!(u.data.capacity(), u._charge.bytes);
            assert!(!std::str::from_utf8(&u.data)
                .unwrap()
                .contains("key-canary-123"));
            events(&u.data[u.payload..u.failure]).pop().unwrap()
        })
        .collect();
    for i in [2, 4] {
        assert_eq!(rows[i].get("payload"), Some(&Value::Null));
        assert!(rows[i].get("sha256").is_none());
        assert_eq!(rows[i]["payload_omitted"], "unavailable");
    }
    assert_eq!(rows[3]["details_omitted"], true);
    assert_eq!(rows[6]["requests"], 3);
    assert_eq!(rows[6]["usage"]["input_tokens"], 19);
    assert_eq!(rows.len(), 8);
    assert!(log.log_errors() >= 5);
    empty(&l)
}
#[test]
fn disconnected_receiver_and_abandoned_construction_return_credit() {
    let (log, close, rx) = queued();
    let l = producer(&log).ledger.clone();
    drop(rx);
    log.metadata_update(Some("not appended"));
    assert_eq!(log.log_errors(), 1);
    drop(close);
    empty(&l);
    let (log, close, rx) = queued();
    let l = producer(&log).ledger.clone();
    let writing = AtomicBool::new(false);
    assert!(
        !producer(&log).submit("metadata_update", Ordinary, Action::Plain, None, |e, _| {
            assert!(!writing.swap(true, Ordering::Relaxed), "encoder failure");
            e.text("title", "x")
        })
    );
    assert_eq!(l.lock().unwrap().ordinary.slots, 0);
    drop(close);
    drop(rx);
    empty(&l)
}

#[test]
fn seeded_metadata_and_pending_claims_stay_bounded() {
    let (sender, rx) = mpsc::sync_channel(SLOTS);
    let (_, done) = mpsc::sync_channel(1);
    let pipe = Pipe {
        sender,
        dir: PathBuf::new(),
        done,
    };
    let (log, close) = state::attach(&new_session_id(), pipe, Arc::default(), Arc::default(), || {
        Some((
            vec![Some("key-canary-123".into())],
            json!({"title":"original","repository":{"name":"origin"}}),
        ))
    })
    .unwrap();
    log.metadata_update(Some("original"));
    log.repository_update(Some(json!({"name":"origin"})));
    for _ in 0..2 {
        log.metadata_update(None);
        log.repository_update(None)
    }
    for turn in 1..=10 {
        log.turn_start(turn, "question", &target(), Value::Null);
        if turn == 1 {
            log.request_start(1, 1, b"{}", "p", "m", "url")
        }
        log.turn_end(turn, "answered")
    }
    assert!(log.request_end(end(1)));
    assert!(!log.request_end(end(1)));
    log.turn_start(11, "ok", &target(), Value::Null);
    log.turn_end(11, "answered");
    log.turn_start(1, "replay", &target(), Value::Null);
    drop(close);
    let rows: Vec<_> = rx
        .into_iter()
        .map(|u| events(&u.data[u.payload..u.failure]).pop().unwrap())
        .collect();
    let count = |kind: &str| rows.iter().filter(|v| v["kind"] == kind).count();
    assert_eq!(count("metadata_update"), 1);
    assert_eq!(count("repository_update"), 1);
    assert_eq!(count("turn_start"), 10);
    assert_eq!(count("turn_amend"), 1);
    assert_eq!(count("request_end"), 1);
    assert_eq!(rows.last().unwrap()["turns"], 10);
    assert!(rows.iter().all(|v| v["turn_id"] != 10));
}
#[test]
fn oversized_snapshot_withholds_evidence_without_truncating_protection() {
    let (log, close, rx) = queued();
    let huge = "K".repeat(65537);
    log.add_secret(Some(&huge));
    assert!(log.secret_set().snapshot().contains(&huge));
    log.metadata_update(Some("nonpublishable"));
    drop(close);
    assert!(log.log_errors() > 0);
    assert_eq!(rx.into_iter().count(), 2);
}

#[test]
fn racing_ends_have_one_claim_even_after_seal() {
    for sealed in [true, false] {
        let (log, receipt, rx) = queued();
        log.turn_start(1, "question", &target(), Value::Null);
        log.request_start(1, 1, b"{}", "p", "m", "url");
        if sealed {
            log.session_end()
        }
        let gate = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                gate.wait();
                log.request_end(end(1))
            });
            let mut cancel = end(1);
            cancel.outcome = "cancelled";
            gate.wait();
            assert_ne!(log.request_end(cancel), worker.join().unwrap());
        });
        log.turn_end(1, "answered");
        drop(receipt);
        let kinds: Vec<_> = rx
            .into_iter()
            .map(|u| {
                let row: Value = serde_json::from_slice(&u.data[u.payload..u.failure]).unwrap();
                row["kind"].as_str().unwrap().to_owned()
            })
            .collect();
        assert_eq!(kinds.last().unwrap(), "session_end");
        assert_eq!(
            kinds.iter().filter(|s| *s == "request_end").count(),
            usize::from(!sealed)
        );
        assert_eq!(
            kinds.iter().filter(|s| *s == "recording_health").count(),
            usize::from(sealed)
        );
    }
}

#[test]
fn saturation_keeps_two_footer_slots_and_suppresses_orphan_execution_end() {
    let (log, receipt, rx) = queued();
    let ledger = producer(&log).ledger.clone();
    let in_flight = rx.recv().unwrap();
    for i in 0..57 {
        log.metadata_update(Some(&format!("title-{i}")))
    }
    log.turn_start(1, "q", &target(), Value::Null);
    for execution_id in 1..=4 {
        assert!(log.execution_attempt(ExecutionAttemptRecord {
            turn_id: 1,
            execution_id,
            disposition: "refused".into(),
            reason: "key-canary-123".into()
        }));
    }
    {
        let l = ledger.lock().unwrap();
        assert_eq!(
            (l.ordinary.slots, l.regular.slots, l.footer.slots),
            (56, 62, 2)
        );
    }
    log.execution_start(ExecutionStartRecord {
        turn_id: 1,
        execution_id: 5,
        origin_turn: 1,
        origin_request: 1,
        command: "key-canary-123".into(),
        dialect: "bash".into(),
        executable: "bash".into(),
        cwd: ".".into(),
        timeout_s: 1,
        timeout_clamped: false,
        process_started: false,
    });
    drop(in_flight);
    assert!(log.execution_end(ExecutionEndRecord {
        turn_id: 1,
        execution_id: 5,
        outcome: "completed".into(),
        exit_code: Some(0),
        duration_ms: 3,
        raw_bytes_observed: 0,
        sanitised_bytes_produced: 0,
        retained_bytes: 0,
        omitted_bytes: 0,
        sanitised_lines_produced: 0,
        retained_lines: 0,
        omitted_lines: 0,
        cleanup: "complete".into(),
        capture_status: "complete".into(),
        artifact_status: "none".into()
    }));
    drop(receipt);
    let rows: Vec<_> = rx
        .into_iter()
        .map(|u| events(&u.data).pop().unwrap())
        .collect();
    assert_eq!(rows.len(), 63);
    assert_eq!(rows[61]["kind"], "recording_health");
    assert_eq!(rows[62]["kind"], "session_end");
    assert!(!rows.iter().any(|r| r["kind"] == "execution_end"));
    empty(&ledger)
}

#[test]
fn logical_gaps_and_overflow_are_sticky_even_without_shell() {
    for shell in [false, true] {
        let (log, close, rx) = queued();
        log.turn_start(7, "q", &target(), json!({"capabilities":{"shell":shell}}));
        let p = producer(&log);
        p.submit("metadata_update", Ordinary, Action::Plain, None, |_, _| {
            Err(DENIED.into())
        });
        for id in 1..=2 {
            log.request_start(7, id, b"{}", "p", "m", "url");
            let mut e = end(id);
            e.turn_id = 7;
            e.usage = Some(json!({"prompt_tokens":u64::MAX, "input_tokens":0, "cost":1.0e308}));
            assert!(log.request_end(e));
            let mut e = end(id);
            e.turn_id = 7;
            assert!(!log.request_end(e));
        }
        log.turn_end(7, "answered");
        drop(close);
        let units: Vec<_> = rx.into_iter().collect();
        assert_eq!(
            units.iter().map(|u| u.progress.seq).collect::<Vec<_>>(),
            [1, 2, 4, 5, 6, 7, 8, 9]
        );
        let mut before = vec![];
        units[1]
            .progress
            .suffix(&mut before, &DiskLoss::default())
            .unwrap();
        assert_eq!(
            String::from_utf8(before).unwrap().contains("record_seq"),
            shell
        );
        for u in &units[2..] {
            assert_eq!(u.progress.first, Some(3));
            assert_eq!(u.progress.dropped, 1);
        }
        let footer = units.last().unwrap();
        assert_eq!(footer.progress.details, 1);
        assert!(events(&footer.data)[0]["usage"].is_null());
    }
}

#[test]
fn seal_accounts_for_worker_before_entry_and_spawn_rollback() {
    for rollback in [true, false] {
        let (log, close, rx) = queued();
        log.turn_start(7, "q", &target(), Value::Null);
        log.scheduled(7, (4, 19, 2), false);
        if rollback {
            log.scheduled(7, (4, 19, 2), true);
        }
        log.turn_end(7, "cancelled");
        drop(close);
        let footer = rx.into_iter().last().unwrap();
        assert_eq!(footer.progress.open_executions, usize::from(!rollback));
        assert_eq!(footer.progress.first.is_none(), rollback);
    }
}
