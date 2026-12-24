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
            need_line: None,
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
            log.typed_request(1, r, &wire, &body, &cfg);
            originals.push(wire);
            if r == 2 {
                log.turn_end(1, "completed")
            }
            assert!(log.request_end(end(r)));
            assert!(!log.request_end(end(r)));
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
