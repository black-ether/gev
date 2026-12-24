//! Test-only LF reader. A footer never manufactures a missing tool result.
use super::*;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Default, Debug, PartialEq)]
struct Prefix {
    buffer: Vec<u8>,
    starts: BTreeSet<(u64, u64, u64)>,
    requests: BTreeSet<(u64, u64)>,
    links: Vec<Value>,
    usage: Vec<Value>,
    seq: u64,
    gaps: usize,
    closed: bool,
}

impl Prefix {
    fn feed(&mut self, bytes: &[u8], session: &str, dir: &Path) {
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            assert!(!self.closed);
            self.buffer.extend_from_slice(part);
            if !part.ends_with(b"\n") {
                continue;
            }
            let r: Value = serde_json::from_slice(&self.buffer).unwrap();
            self.buffer.clear();
            if r["session_id"] != session {
                self.gaps += 1;
                continue;
            }
            self.seq += 1;
            if let Some(n) = r["record_seq"].as_u64() {
                if n != self.seq {
                    self.gaps += 1;
                }
                self.seq = n;
            }
            if r["recording_incomplete"] == true {
                self.gaps += 1;
            }
            let t = r["turn_id"].as_u64().unwrap_or(0);
            let rid = (t, r["request_id"].as_u64().unwrap_or(0));
            let eid = (
                t,
                r["execution_id"].as_u64().unwrap_or(0),
                r["dispatch_id"].as_u64().unwrap_or(0),
            );
            match r["kind"].as_str().unwrap() {
                "request_start" => {
                    assert!(self.requests.insert(rid));
                    if let Some(link) = r.get("consumes") {
                        self.links.push(link.clone());
                    }
                }
                "request_end" => {
                    if !self.requests.remove(&rid) {
                        self.gaps += 1;
                    }
                    self.usage.push(r["usage"].clone());
                }
                "execution_start" => {
                    assert!(self.starts.insert(eid));
                }
                "execution_end" => {
                    if !self.starts.remove(&eid) {
                        self.gaps += 1;
                    }
                }
                "session_end" => self.closed = true,
                _ => {}
            }
            for key in ["payload", "response"] {
                let Some(value) = r.get(key) else {
                    continue;
                };
                let Some(name) = value.as_str() else {
                    self.gaps += 1;
                    continue;
                };
                assert!(name.starts_with("payloads/") && Path::new(name).components().count() == 2);
                let Ok(data) = std::fs::read(dir.join(name)) else {
                    self.gaps += 1;
                    continue;
                };
                if let Some(digest) = r.get("sha256") {
                    if digest != &gev_ai::ailog::sha256_hex(&data) {
                        self.gaps += 1;
                    }
                }
                if name.ends_with(".json") {
                    serde_json::from_slice::<Value>(&data).unwrap();
                } else {
                    std::str::from_utf8(&data).unwrap();
                }
            }
        }
    }
}

pub(super) fn check(log: &AiLogger) {
    let bytes = std::fs::read(log.session_dir().join("events.jsonl")).unwrap();
    let mut whole = Prefix::default();
    whole.feed(&bytes, log.session_id(), log.session_dir());
    assert!(whole.closed && whole.gaps == 0 && whole.buffer.is_empty());
    assert!(whole.starts.is_empty() && whole.requests.is_empty());
    assert_eq!(whole.links.len(), 4);
    assert_eq!(whole.usage.len(), 5);
    for size in [1, 7, 65536] {
        let mut split = Prefix::default();
        for part in bytes.chunks(size) {
            split.feed(part, log.session_id(), log.session_dir());
        }
        assert_eq!(split, whole);
    }
}

#[test]
fn d2_split_unknowns_torn_suffix_and_lost_counterparts() {
    let tmp = TempDir::new("prefix");
    std::fs::create_dir(tmp.0.join("payloads")).unwrap();
    std::fs::write(tmp.0.join("payloads/a.json"), b"{}").unwrap();
    let rows = [
        json!({"kind":"execution_start","session_id":"a","turn_id":7,"execution_id":4,"dispatch_id":19,"record_seq":1}),
        json!({"kind":"execution_end","session_id":"b","turn_id":7,"execution_id":4,"dispatch_id":19}),
        json!({"kind":"turn_amend","session_id":"a","shell_duration_ms":1,"record_seq":3}),
        json!({"kind":"future","session_id":"a","title":"界","payload":null}),
        json!({"kind":"request_start","session_id":"a","turn_id":9,"request_id":1,"payload":"payloads/a.json","sha256":"bad"}),
        json!({"kind":"request_end","session_id":"a","turn_id":9,"request_id":1,"response":"payloads/missing","usage":{"prompt_tokens":0}}),
        json!({"kind":"execution_shutdown","scope":"row","session_id":"a","origin_turn":7,"origin_request":2,"execution_id":4,"dispatch_id":19,"custody_id":31}),
        json!({"kind":"execution_shutdown","scope":"summary","session_id":"a","exit_status":3,"rows_admitted":1}),
        json!({"kind":"session_end","session_id":"a"}),
    ];
    let mut bytes = Vec::new();
    for row in rows {
        serde_json::to_writer(&mut bytes, &row).unwrap();
        bytes.push(b'\n');
    }
    let mut whole = Prefix::default();
    whole.feed(&bytes, "a", &tmp.0);
    assert!(whole.closed && whole.starts.contains(&(7, 4, 19)));
    assert_eq!(whole.gaps, 5);
    assert_eq!(whole.usage, [json!({"prompt_tokens":0})]);
    for split in 0..bytes.len() {
        let mut replay = Prefix::default();
        replay.feed(&bytes[..split], "a", &tmp.0);
        replay.feed(&[], "a", &tmp.0);
        assert!(!replay.closed);
        replay.feed(&bytes[split..], "a", &tmp.0);
        assert_eq!(replay, whole);
    }
    let footer_start = bytes[..bytes.len()-1].iter().rposition(|byte| *byte == b'\n').unwrap() + 1;
    let mut torn = Prefix::default();
    torn.feed(&bytes[..footer_start + 10], "a", &tmp.0);
    assert!(!torn.closed);
    assert_eq!(torn.starts, whole.starts);
    assert_eq!(torn.usage, whole.usage);
    assert_eq!(torn.buffer.len(), 10);
    let large = format!(
        "{}\n",
        json!({"kind":"metadata_update","session_id":"a","title":"界".repeat(50000)})
    );
    let mut replay = Prefix::default();
    for chunk in large.as_bytes().chunks(65536) {
        replay.feed(chunk, "a", &tmp.0);
    }
    assert_eq!(replay.seq, 1);
    assert!(replay.buffer.is_empty());
}

pub(super) fn check_live(log: &AiLogger) {
    wait_until("flushed execution start", Duration::from_secs(5), || {
        let bytes = std::fs::read(log.session_dir().join("events.jsonl")).unwrap();
        let mut prefix = Prefix::default();
        prefix.feed(&bytes, log.session_id(), log.session_dir());
        assert_eq!(prefix.gaps, 0);
        !prefix.closed && prefix.starts.len() == 1
    });
}
