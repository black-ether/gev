//! Research logging for the AI ask panel
//! (GEV-Phase 1 — Observability): optional, persistent
//! records of AI sessions, for research use.
//!
//! Logging remains optional and OFF unless a host requests
//! it (the CLI's `--log`, or the editor's configured log
//! destination). A requested recording uses, in order:
//! the `GEV_AI_LOG_DIR` environment variable (when
//! non-empty), `log_dir` in `ai.toml` (when non-empty),
//! or the canonical persistent root `<home>/.gev/sessions`
//! unless `log_dir` is explicitly empty (recording
//! disabled). With logging off, nothing here is
//! constructed and no directory is created. With it on,
//! each gev run gets a session directory
//! `<log_dir>/<YYYYMMDD-HHMMSS>-<id>/` holding
//! `events.jsonl` (one JSON object per event) and
//! `payloads/` (sidecar files: the exact request bodies
//! sent, the assembled responses, the fetched chunks),
//! referenced from the events by relative path. The log
//! is separate from the conversation: the panel's history
//! and transcript never read it.
//!
//! Hygiene: the API key never enters a record. Headers
//! are never recorded; the logger is handed the key
//! value only so it can scrub — every event line and
//! payload is scanned and any occurrence of a known
//! key is replaced with `[redacted]` before writing.
//! The replacement is marked, never silent: an event
//! whose own line was scrubbed carries a `redactions`
//! count, and an event whose payload sidecar was
//! altered carries `redacted: true`.
//!
//! A turn's records can also complete out of order:
//! when a conversation is cleared mid-stream, its
//! `turn_end` is written before the in-flight request
//! (or retrieval) lands. The late record is still
//! written in full, and a `turn_amend` event then
//! corrects the turn's stored totals — and the
//! session's — append-only, in place of nothing.
//!
//! Failure discipline: every write is best-effort. An
//! I/O error is counted (see `session_end`'s
//! `log_errors`) and swallowed; logging can never
//! fail a request, the panel, or the process.

mod embedded;
mod shutdown;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use embedded::BlockedRecording;
pub use embedded::{bootstrap_embedded_logger, RecordingClose, RecordingStatus};
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub use embedded::{bootstrap_recording_fixture, RecordingFault};
pub use shutdown::{ExecutionShutdown, ShutdownDecision, ShutdownPending, ShutdownRow, ShutdownSummary};

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// -----------------------------------------------------
// Registered secrets and redaction
// -----------------------------------------------------

/// Sort secrets longest-first (then lexicographically) and
/// drop duplicates. Longest-first makes overlapping matches
/// deterministic: the longest matching secret at a position
/// wins. All non-empty registered secrets are supported: there
/// is no minimum secret-length restriction.
fn normalize_secrets(secrets: &[String]) -> Vec<String> {
    let mut out: Vec<String> = secrets
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    out.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    out.dedup();
    out
}

/// The shared registered-secret set: hosts and the Session
/// register credentials here; the logger, collector and
/// progress redactor all read from the same set. Redaction
/// therefore works whether or not persistent logging is on.
///
/// The set carries a revision that advances whenever a new
/// secret is registered. Boundary-safe redaction of truncated
/// output is only valid for the exact secret-set snapshot it was
/// collected against; consumers compare revisions to decide
/// whether truncated output can still be trusted.
#[derive(Clone, Default)]
pub struct SecretSet {
    inner: Arc<Mutex<SecretState>>,
}

#[derive(Default)]
struct SecretState {
    secrets: Vec<String>,
    revision: u64,
}

impl std::fmt::Debug for SecretSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretSet")
            .field("count", &self.snapshot().len())
            .finish()
    }
}

impl SecretSet {
    pub fn new() -> SecretSet {
        SecretSet::default()
    }

    /// Register one secret value. Every non-empty value is
    /// scrubbed; there is no minimum-length restriction. Empty
    /// values are ignored (there is nothing to scrub for them).
    /// A newly registered secret advances the set's revision.
    pub fn add(&self, secret: Option<&str>) {
        let Some(secret) = secret else { return };
        if secret.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        if !inner.secrets.iter().any(|s| s == secret) {
            inner.secrets.push(secret.to_string());
            inner.revision += 1;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.inner.lock().unwrap().secrets.is_empty()
    }

    /// The current revision of the secret set.
    pub fn revision(&self) -> u64 {
        self.inner.lock().unwrap().revision
    }

    /// A deterministic snapshot, longest secret first.
    pub fn snapshot(&self) -> Vec<String> {
        self.snapshot_with_revision().0
    }

    /// A deterministic snapshot together with its revision,
    /// taken under one lock so the secrets and revision are
    /// always consistent with each other.
    pub fn snapshot_with_revision(&self) -> (Vec<String>, u64) {
        let inner = self.inner.lock().unwrap();
        (normalize_secrets(&inner.secrets), inner.revision)
    }

    /// Merge another set's secrets into this one.
    pub fn merge_from(&self, other: &SecretSet) {
        for secret in other.snapshot() {
            self.add(Some(&secret));
        }
    }

    /// Whole-string redaction.
    pub fn redact(&self, text: &str) -> (String, usize) {
        redact_with(&self.snapshot(), text)
    }
}

/// Whole-string redaction with a normalized (longest-first)
/// secret list. Returns the cleaned string and the number of
/// replacements.
pub fn redact_with(secrets: &[String], text: &str) -> (String, usize) {
    if secrets.is_empty() || text.is_empty() {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut count = 0usize;
    let mut i = 0usize;
    while i < text.len() {
        let rest = &text[i..];
        if let Some(secret) = secrets.iter().find(|s| !s.is_empty() && rest.starts_with(s.as_str())) {
            out.push_str("[redacted]");
            i += secret.len();
            count += 1;
        } else {
            let ch = rest.chars().next().expect("non-empty rest");
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    (out, count)
}

/// Streaming redaction: holds back a suffix of at most
/// `longest_secret - 1` bytes at every feed boundary so a
/// secret split across chunks is still replaced as a whole.
/// `finish` flushes the held suffix (redacting any shorter
/// secret fully contained in it).
pub struct StreamingRedactor {
    secrets: Vec<String>,
    longest: usize,
    pending: String,
}

impl StreamingRedactor {
    pub fn new(secrets: &[String]) -> StreamingRedactor {
        let secrets = normalize_secrets(secrets);
        let longest = secrets.iter().map(|s| s.len()).max().unwrap_or(0);
        StreamingRedactor {
            secrets,
            longest,
            pending: String::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn carry(&self) -> (usize, usize) {
        (self.pending.len(), self.pending.capacity())
    }

    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty()
    }

    pub fn feed(&mut self, text: &str) -> (String, usize) {
        if self.secrets.is_empty() {
            return (text.to_string(), 0);
        }
        let mut buf = std::mem::take(&mut self.pending);
        buf.push_str(text);
        let mut out = String::with_capacity(buf.len());
        let mut count = 0usize;
        let mut i = 0usize;
        while i < buf.len() {
            let rest = &buf[i..];
            if let Some(secret) = self.secrets.iter().find(|s| rest.starts_with(s.as_str())) {
                // A shorter match that is a proper prefix of what
                // could still become a longer registered secret must
                // wait for more input (or end of stream): whole-input
                // redaction picks the longest match at this position.
                if self
                    .secrets
                    .iter()
                    .any(|t| t.len() > rest.len() && t.starts_with(rest))
                {
                    break;
                }
                out.push_str("[redacted]");
                i += secret.len();
                count += 1;
                continue;
            }
            if buf.len() - i < self.longest {
                break;
            }
            let ch = rest.chars().next().expect("non-empty rest");
            out.push(ch);
            i += ch.len_utf8();
        }
        self.pending = buf[i..].to_string();
        (out, count)
    }

    pub fn finish(self) -> (String, usize) {
        redact_with(&self.secrets, &self.pending)
    }
}

/// Scrub string values inside a JSON value tree before
/// serialization. Field names, identifiers, numbers and
/// booleans are never touched, so scrubbing cannot corrupt
/// JSON structure or record envelope fields. Returns the
/// number of replacements.
fn scrub_json_values(value: &mut serde_json::Value, secrets: &[String]) -> usize {
    if secrets.is_empty() {
        return 0;
    }
    match value {
        serde_json::Value::String(s) => {
            let (clean, count) = redact_with(secrets, s);
            if count > 0 {
                *s = clean;
            }
            count
        }
        serde_json::Value::Array(items) => items
            .iter_mut()
            .map(|v| scrub_json_values(v, secrets))
            .sum(),
        serde_json::Value::Object(map) => map
            .values_mut()
            .map(|v| scrub_json_values(v, secrets))
            .sum(),
        _ => 0,
    }
}

// -----------------------------------------------------
// Small std-only primitives: SHA-256 (for payload
// fingerprints) and UTC timestamps (no new deps).
// -----------------------------------------------------

/// SHA-256 of `data`, as lowercase hex.
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total: u64,
}

const SHA_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Sha256 {
    fn new() -> Sha256 {
        Sha256 {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0; 64],
            buf_len: 0,
            total: 0,
        }
    }

    fn digest(data: &[u8]) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(data);
        h.finish()
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let (block, rest) = data.split_at(64);
            let mut b = [0u8; 64];
            b.copy_from_slice(block);
            self.compress(&b);
            data = rest;
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finish(mut self) -> [u8; 32] {
        let bit_len = self.total.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buf_len != 56 {
            self.update(&[0]);
        }
        // The length append must not count toward the
        // message length: feed it through the buffer
        // machinery directly.
        let len_bytes = bit_len.to_be_bytes();
        for b in len_bytes {
            self.buf[self.buf_len] = b;
            self.buf_len += 1;
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
            self.state[0],
            self.state[1],
            self.state[2],
            self.state[3],
            self.state[4],
            self.state[5],
            self.state[6],
            self.state[7],
        );
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

/// Days since the Unix epoch → (year, month, day),
/// Howard Hinnant's civil-from-days algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// An RFC 3339 UTC timestamp with milliseconds:
/// `2026-12-05T13:45:06.123Z`.
pub fn rfc3339_utc(t: SystemTime) -> String {
    let dur = t.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let secs = dur.as_secs();
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let tod = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        tod / 3600,
        (tod / 60) % 60,
        tod % 60,
        dur.subsec_millis()
    )
}

/// The session-directory stamp: `20261205-134506` (UTC).
fn dir_stamp(t: SystemTime) -> String {
    let dur = t.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let secs = dur.as_secs();
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let tod = secs % 86_400;
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        tod / 3600,
        (tod / 60) % 60,
        tod % 60
    )
}

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A session id from std only: the current time, the
/// process id, and an atomic counter, mixed and
/// hex-encoded. Unique per logger in practice; it is
/// an identifier, not a security token.
pub fn new_session_id() -> String {
    let n = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mixed = nanos
        ^ (std::process::id() as u64).rotate_left(23)
        ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    format!("{mixed:016x}")
}

// -----------------------------------------------------
// Usage aggregation: the components the turn/session
// totals sum, pulled from a provider usage object
// wherever that provider puts them.
// -----------------------------------------------------

#[derive(Debug, Default, Clone)]
struct UsageSums {
    incomplete: bool,
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
    reasoning: Option<u64>,
    cost: Option<f64>,
}

fn u64_at(u: &serde_json::Value, paths: &[&str]) -> Option<u64> {
    paths.iter().find_map(|p| u.pointer(p).and_then(|v| v.as_u64()))
}

impl UsageSums {
    fn add(&mut self, u: &serde_json::Value) {
        fn acc(slot: &mut Option<u64>, v: Option<u64>) {
            if let Some(v) = v {
                *slot = Some(slot.unwrap_or(0).saturating_add(v));
            }
        }
        acc(&mut self.input, u64_at(u, &["/prompt_tokens", "/input_tokens"]));
        acc(
            &mut self.output,
            u64_at(u, &["/completion_tokens", "/output_tokens"]),
        );
        acc(
            &mut self.cache_read,
            u64_at(
                u,
                &[
                    "/prompt_tokens_details/cached_tokens",
                    "/cache_read_input_tokens",
                    "/cached_tokens",
                ],
            ),
        );
        acc(
            &mut self.cache_write,
            u64_at(
                u,
                &[
                    "/cache_creation_input_tokens",
                    "/prompt_tokens_details/cache_creation_tokens",
                    "/cache_write_tokens",
                ],
            ),
        );
        acc(
            &mut self.reasoning,
            u64_at(
                u,
                &["/completion_tokens_details/reasoning_tokens", "/reasoning_tokens"],
            ),
        );
        if let Some(c) = u.get("cost").and_then(|c| c.as_f64()) {
            self.cost = Some(self.cost.unwrap_or(0.0) + c);
        }
    }

    fn absorb(&mut self, other: &UsageSums) {
        if self.incomplete {
            return;
        }
        let mut failed = other.incomplete;
        let mut acc = |slot: &mut Option<u64>, v: Option<u64>| {
            if let Some(v) = v {
                *slot = slot.unwrap_or(0).checked_add(v);
                failed |= slot.is_none();
            }
        };
        acc(&mut self.input, other.input);
        acc(&mut self.output, other.output);
        acc(&mut self.cache_read, other.cache_read);
        acc(&mut self.cache_write, other.cache_write);
        acc(&mut self.reasoning, other.reasoning);
        if let Some(c) = other.cost {
            let sum = self.cost.unwrap_or(0.0) + c;
            failed |= !sum.is_finite();
            self.cost = Some(sum);
        }
        self.incomplete = failed;
    }

    /// The sums as a JSON object; a component appears
    /// only when at least one usage object reported it.
    fn to_json(&self) -> serde_json::Value {
        if self.incomplete {
            return serde_json::Value::Null;
        }
        let mut o = serde_json::Map::new();
        if let Some(v) = self.input {
            o.insert("input_tokens".into(), v.into());
        }
        if let Some(v) = self.output {
            o.insert("output_tokens".into(), v.into());
        }
        if let Some(v) = self.cache_read {
            o.insert("cache_read_tokens".into(), v.into());
        }
        if let Some(v) = self.cache_write {
            o.insert("cache_write_tokens".into(), v.into());
        }
        if let Some(v) = self.reasoning {
            o.insert("reasoning_tokens".into(), v.into());
        }
        if let Some(v) = self.cost {
            o.insert("cost".into(), serde_json::json!(v));
        }
        serde_json::Value::Object(o)
    }
}

#[derive(Default, Clone)]
struct TurnAgg {
    started: Option<Instant>,
    requests: u64,
    need_rounds: u64,
    fetched_lines: u64,
    fetched_bytes: u64,
    shell_attempts: u64,
    shell_executions: u64,
    shell_duration_ms: u64,
    usage: UsageSums,
}

/// The outcome of a payload write: whether the
/// sidecar landed, and whether scrubbing changed its
/// bytes (so the event referencing it can carry
/// `redacted: true`).
struct PayloadWrite {
    written: bool,
    redacted: bool,
}

struct Inner {
    file: Option<std::fs::File>,
    secrets: SecretSet,
    errors: u64,
    turns: HashMap<u64, TurnAgg>,
    /// A turn's aggregates after its `turn_end`, kept
    /// so a request or retrieval that lands late (its
    /// conversation was cleared mid-stream) can still
    /// correct them — via a `turn_amend` event — and
    /// the session totals.
    finalized: HashMap<u64, TurnAgg>,
    ended_requests: HashSet<(u64, u64)>,
    ended_executions: HashSet<u64>,
    attempted_executions: HashSet<u64>,
    session_turns: u64,
    session_requests: u64,
    session_need_rounds: u64,
    session_usage: UsageSums,
    session_end_written: bool,
    /// The conversation title this log has recorded:
    /// `None` = no title-bearing record yet, `Some(None)`
    /// = explicitly recorded as cleared, `Some(Some(t))`
    /// = recorded as `t`. Used to suppress redundant
    /// `metadata_update` events (e.g. a title already in
    /// `session_start`, or a reset when already cleared).
    recorded_title: Option<Option<String>>,
    /// The repository metadata this log has recorded:
    /// `None` = no repository-bearing record yet,
    /// `Some(None)` = explicitly recorded as unavailable
    /// (null), `Some(Some(v))` = recorded as the
    /// metadata value `v`. Used to suppress redundant
    /// `repository_update` events.
    recorded_repository: Option<Option<serde_json::Value>>,
}

/// The ask target as `turn_start` records it.
#[derive(Debug, Clone)]
pub struct TargetInfo {
    /// `section`, `selection`, `gap`, or `document`
    /// (a `view`-policy ask with no target: no ranges,
    /// no breadcrumb).
    pub kind: &'static str,
    /// The target's merged 1-based inclusive ranges.
    pub ranges: Vec<(usize, usize)>,
    /// The full breadcrumb (`file › parent › section`).
    pub breadcrumb: String,
}

/// A completed request's assembled response, as the
/// response sidecar records it.
#[derive(Debug, Clone)]
pub struct ResponseData {
    /// The full answer text (for a non-2xx response,
    /// the provider's error body).
    pub content: String,
    /// The full reasoning text, when the provider
    /// streamed any.
    pub reasoning: String,
    /// The raw `NEED:` line, when the reply was one
    /// AND the turn's NEED capability was enabled —
    /// i.e. the line was an executed retrieval
    /// request (C2). A reply containing NEED-shaped
    /// text under a disabled capability is ordinary
    /// answer text (**syntactic NEED text**, never
    /// executed) and records `None` here; its full
    /// text still stands in `content`.
    pub need_line: Option<String>,
    /// The stream ended early (cancelled, or an error
    /// mid-stream): the text is what arrived.
    pub partial: bool,
}

/// Everything `request_end` records about one API
/// request. Written exactly once per request: the
/// first caller (the client worker, or the panel
/// claiming a cancellation) wins.
#[derive(Debug)]
pub struct RequestEnd {
    pub turn_id: u64,
    pub request_id: u64,
    /// `completed`, `error`, or `cancelled`.
    pub outcome: &'static str,
    /// The HTTP status, when a response arrived.
    pub status: Option<u16>,
    /// Send → stream end (or error), milliseconds.
    pub duration_ms: u64,
    /// Send → first streamed delta carrying reasoning
    /// or content, when one arrived.
    pub time_to_first_token_ms: Option<u64>,
    /// The provider's usage object, verbatim.
    pub usage: Option<serde_json::Value>,
    /// The user-facing error text, when failed.
    pub error: Option<String>,
    /// The assembled response (stored as a sidecar).
    pub response: Option<ResponseData>,
}

/// The handle the client worker carries: where to
/// record this request's end.
#[derive(Clone)]
pub struct RequestTrace {
    pub logger: Arc<AiLogger>,
    pub turn_id: u64,
    pub request_id: u64,
    /// The turn's effective NEED capability (C2): the
    /// worker's request-end classification may record
    /// a response's NEED line as an executed retrieval
    /// request only when the capability was enabled
    /// for the turn. With it disabled, NEED-shaped
    /// text in a response is **syntactic NEED text**
    /// — ordinary answer text — and is never recorded
    /// as a retrieval request. Non-session spawn paths
    /// construct traces with this enabled, preserving
    /// the legacy classification.
    pub need_enabled: bool,
}

/// One started execution's `execution_start` record (A8/B6).
/// `process_started` is false at dispatch: the record marks
/// committed execution dispatch, not confirmation that the OS
/// process started; a spawn failure is represented by the
/// matching `execution_end` outcome.
#[derive(Debug, Clone)]
pub struct ExecutionStartRecord {
    pub turn_id: u64,
    pub execution_id: u64,
    pub origin_turn: u64,
    pub origin_request: u64,
    pub command: String,
    pub dialect: String,
    pub executable: String,
    pub cwd: String,
    pub timeout_s: u64,
    pub timeout_clamped: bool,
    pub process_started: bool,
}

/// One started execution's terminal `execution_end` record.
#[derive(Debug, Clone)]
pub struct ExecutionEndRecord {
    pub turn_id: u64,
    pub execution_id: u64,
    pub outcome: String,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    /// Raw byte count observed from the merged stream.
    pub raw_bytes_observed: usize,
    /// Sanitised UTF-8 bytes produced (post-sanitisation, post-redaction).
    pub sanitised_bytes_produced: usize,
    /// Sanitised bytes retained in the excerpt (`retained + omitted == produced`).
    pub retained_bytes: usize,
    pub omitted_bytes: usize,
    /// Lines in the sanitised stream.
    pub sanitised_lines_produced: usize,
    pub retained_lines: usize,
    pub omitted_lines: usize,
    pub redactions: usize,
    pub cleanup: String,
    pub capture_status: String,
    pub artifact_status: String,
}

/// One non-dispatched attempt's `execution_attempt` record.
#[derive(Debug, Clone)]
pub struct ExecutionAttemptRecord {
    pub turn_id: u64,
    pub execution_id: u64,
    pub disposition: String,
    pub reason: String,
}

/// How a payload sidecar's bytes are interpreted. The producer
/// states this explicitly; it is never inferred from payload shape
/// (plain retrieval text that happens to be `true`, `null` or
/// `1234` is still plain text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PayloadKind {
    /// Structured JSON: scrubbed structurally (string values only).
    Json,
    /// Plain text: scrubbed by the text path.
    Text,
}

/// One session's logger. All methods are best-effort
/// and never fail the caller; see the module docs.
pub struct AiLogger {
    dir: PathBuf,
    session_id: String,
    secrets: SecretSet,
    storage: Storage,
}

enum Storage {
    Sync(Mutex<Inner>),
    Embedded(Box<embedded::Producer>),
}

/// Never serialized into a provider message.
#[derive(serde::Serialize)]
pub(crate) struct Consumption {
    pub origin_turn: u64,
    pub origin_request: u64,
    /// Zero-based in messages, including the system message.
    pub message_index: usize,
    #[serde(flatten)]
    pub source: Feedback,
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Feedback {
    Output {
        execution_id: u64,
    },
    Refusal {
        execution_id: u64,
    },
    Fetched {
        retrieval_id: u64,
    },
    MustAnswer {
        #[serde(skip_serializing_if = "Option::is_none")]
        execution_id: Option<u64>,
    },
}

pub(crate) struct BorrowedEnd<'a> {
    pub host_timing: bool,
    pub turn_id: u64,
    pub request_id: u64,
    pub outcome: &'static str,
    pub status: Option<u16>,
    pub duration_ms: u64,
    pub time_to_first_token_ms: Option<u64>,
    pub usage: Option<&'a serde_json::Value>,
    pub error: Option<&'a str>,
    pub response: Option<(&'a str, &'a str, Option<&'a str>, bool)>,
}

impl AiLogger {
    pub(crate) fn terminal_loss(&self) {
        if let Storage::Embedded(p) = &self.storage {
            p.errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    pub(crate) fn terminal(
        &self,
        rec: ExecutionEndRecord,
        evidence: crate::exec::terminal::Evidence<'_>,
    ) {
        if let Storage::Embedded(p) = &self.storage {
            p.end(&rec, Some(evidence));
        } else {
            self.execution_end(rec);
        }
    }

    pub(crate) fn scheduled(&self, turn: u64, registration: (u64, u64, u64), rollback: bool) {
        if let Storage::Embedded(p) = &self.storage {
            p.scheduled(turn, registration, rollback);
        }
    }

    pub(crate) fn dispatch_start(
        &self,
        origin: (u64, u64),
        req: &crate::exec::PreparedExecRequest,
    ) {
        if let Storage::Embedded(p) = &self.storage {
            p.execute(embedded::Start {
                turn: origin.0,
                execution: req.execution_id.0,
                origin,
                dispatch: Some(req.dispatch_id.0),
                command: &req.command,
                dialect: req.shell.dialect.as_str(),
                executable: req.shell.executable.to_str(),
                cwd: req.cwd.to_str(),
                timeout: req.timeout.as_secs(),
                clamped: req.timeout_clamped,
                process_started: false,
            });
        }
    }

    pub(crate) fn refusal(&self, rec: ExecutionAttemptRecord, request: u64) {
        if let Storage::Embedded(p) = &self.storage {
            p.attempt(&rec, Some(request));
        } else {
            self.execution_attempt(rec);
        }
    }

    pub(crate) fn is_embedded(&self) -> bool {
        matches!(self.storage, Storage::Embedded(_))
    }

    pub(crate) fn record_end(&self, end: BorrowedEnd<'_>) -> bool {
        if let Storage::Embedded(p) = &self.storage {
            return p.answer(&end);
        }
        self.request_end(RequestEnd {
            turn_id: end.turn_id,
            request_id: end.request_id,
            outcome: end.outcome,
            status: end.status,
            duration_ms: end.duration_ms,
            time_to_first_token_ms: end.time_to_first_token_ms,
            usage: end.usage.cloned(),
            error: end.error.map(str::to_owned),
            response: end
                .response
                .map(|(content, reasoning, need_line, partial)| ResponseData {
                    content: content.into(),
                    reasoning: reasoning.into(),
                    need_line: need_line.map(str::to_owned),
                    partial,
                }),
        })
    }

    pub(crate) fn configured_turn(
        &self,
        id: u64,
        q: &str,
        target: &TargetInfo,
        cfg: &crate::client::AiConfig,
        host: crate::context::HostPromptKind,
        applied: bool,
    ) {
        if let Storage::Embedded(p) = &self.storage {
            return p.turn(id, q, target, None, Some((cfg, host, applied)));
        }
        self.turn_start(id, q, target, turn_effective_record(cfg, host, applied))
    }

    pub(crate) fn typed_request(
        &self,
        t: u64,
        r: u64,
        wire: &[u8],
        body: &serde_json::Value,
        cfg: &crate::client::AiConfig,
        link: Option<&Consumption>,
    ) {
        if let Storage::Embedded(p) = &self.storage {
            return p.request(
                t,
                r,
                wire,
                Some(body),
                &cfg.provider_name,
                &cfg.model,
                &cfg.base_url,
                link,
            );
        }
        self.request_start(t, r, wire, &cfg.provider_name, &cfg.model, &cfg.base_url)
    }

    fn synchronous(&self) -> &Mutex<Inner> {
        match &self.storage {
            Storage::Sync(inner) => inner,
            Storage::Embedded(_) => unreachable!(),
        }
    }

    /// Create the session directory under `base`
    /// (`<base>/<stamp>-<id>/` plus its `payloads/`)
    /// and open its `events.jsonl`. `None` when the
    /// directory or file cannot be created — logging
    /// then simply stays off.
    pub fn create(base: &Path) -> Option<Arc<AiLogger>> {
        Self::create_with_id(base, &new_session_id())
    }

    /// Create the session logger under the session's
    /// own identity (PG3): the directory name and every
    /// event carry `session_id` — the executing
    /// session's id — so the log and the runtime events
    /// name the same session with the same value.
    pub fn create_with_id(base: &Path, session_id: &str) -> Option<Arc<AiLogger>> {
        let session_id = session_id.to_string();
        let dir = base.join(format!("{}-{}", dir_stamp(SystemTime::now()), session_id));
        // SE2-B1: gev-owned recording directories are created
        // owner-only (0700 on Unix, creation-time only — a
        // pre-existing user-selected base is never chmodded),
        // and the events file is created 0600.
        crate::temp::create_dir_all_private(&dir.join("payloads")).ok()?;
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        let file = crate::temp::private_file_mode(&mut options)
            .open(dir.join("events.jsonl"))
            .ok()?;
        let secrets = SecretSet::new();
        Some(Arc::new(AiLogger {
            secrets: secrets.clone(),
            dir,
            session_id,
            storage: Storage::Sync(Mutex::new(Inner {
                file: Some(file),
                secrets,
                errors: 0,
                turns: HashMap::new(),
                finalized: HashMap::new(),
                ended_requests: HashSet::new(),
                ended_executions: HashSet::new(),
                attempted_executions: HashSet::new(),
                session_turns: 0,
                session_requests: 0,
                session_need_rounds: 0,
                session_usage: UsageSums::default(),
                session_end_written: false,
                recorded_title: None,
                recorded_repository: None,
            })),
        }))
    }

    /// The session directory (`<log_dir>/<stamp>-<id>`).
    pub fn session_dir(&self) -> &Path {
        &self.dir
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Hand the logger a credential value to scrub
    /// from everything it records. The value itself is
    /// kept only in memory, only for this.
    pub fn add_secret(&self, secret: Option<&str>) {
        self.secrets.add(secret);
    }

    /// The shared secret set this logger scrubs with: a
    /// Session attaching this logger can adopt it so
    /// registrations made on either side protect the
    /// model-facing observation path as well.
    pub fn secret_set(&self) -> SecretSet {
        self.secrets.clone()
    }

    /// How many record writes have failed so far.
    pub fn log_errors(&self) -> u64 {
        if let Storage::Embedded(p) = &self.storage {
            return p.errors.load(Ordering::Acquire);
        }
        self.synchronous().lock().unwrap().errors
    }

    // -- scrubbing ------------------------------------

    /// Scrub `bytes` as plain text, returning the cleaned bytes
    /// and how many secret occurrences were replaced. Both the
    /// raw secret bytes and their JSON-escaped representation
    /// are scrubbed, so a secret containing quotes,
    /// backslashes, newlines or tabs cannot leak through a
    /// serialized payload.
    fn scrub_bytes_with(secrets: &[String], bytes: &[u8]) -> (Vec<u8>, usize) {
        let mut out = bytes.to_vec();
        let mut count = 0;
        for secret in secrets {
            let (next, hits) = replace_all(&out, secret.as_bytes(), b"[redacted]");
            out = next;
            count += hits;
            if let Ok(quoted) = serde_json::to_string(secret) {
                let escaped = quoted
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or("");
                if !escaped.is_empty() && escaped.as_bytes() != secret.as_bytes() {
                    let (next, hits) = replace_all(&out, escaped.as_bytes(), b"[redacted]");
                    out = next;
                    count += hits;
                }
            }
        }
        (out, count)
    }

    /// Scrub one payload sidecar. A payload declared structured JSON
    /// is scrubbed structurally: only string values are rewritten, so
    /// keys, numbers, booleans, nulls and JSON syntax are never
    /// corrupted (a secret equal to `true`, `null`, `1234` or a
    /// field name cannot break the payload). When no string value
    /// changes, the original bytes are written unchanged. A payload
    /// declared structured JSON that cannot be parsed is omitted
    /// rather than silently passed through an unsafe representation.
    /// A plain-text payload is always scrubbed through the plain-text
    /// byte-level path. Returns `None` when a sensitive payload
    /// cannot be persisted without compromising its structure.
    fn scrub_payload(
        secrets: &[String],
        bytes: &[u8],
        kind: PayloadKind,
    ) -> Option<(Vec<u8>, usize)> {
        if secrets.is_empty() {
            return Some((bytes.to_vec(), 0));
        }
        match kind {
            PayloadKind::Json => {
                let mut value = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
                let count = scrub_json_values(&mut value, secrets);
                if count == 0 {
                    return Some((bytes.to_vec(), 0));
                }
                let out = serde_json::to_vec(&value).ok()?;
                // Defensive: a structurally scrubbed payload must
                // still parse as JSON; otherwise omit it.
                if serde_json::from_slice::<serde_json::Value>(&out).is_err() {
                    return None;
                }
                Some((out, count))
            }
            PayloadKind::Text => Some(Self::scrub_bytes_with(secrets, bytes)),
        }
    }

    // -- writing (callers hold the lock) ---------------

    fn write_event(inner: &mut Inner, session_id: &str, kind: &str, mut fields: serde_json::Value) {
        // Scrub sensitive field VALUES before serialization: field
        // names, envelope fields (ts/session_id/kind), identifiers,
        // numbers and booleans are never rewritten. Secrets with JSON
        // escapes therefore cannot leak via serialization, and short
        // secrets cannot corrupt JSON structure.
        let secrets = inner.secrets.snapshot();
        let redactions = scrub_json_values(&mut fields, &secrets);
        let mut obj = serde_json::Map::new();
        obj.insert("ts".into(), rfc3339_utc(SystemTime::now()).into());
        obj.insert("session_id".into(), session_id.into());
        obj.insert("kind".into(), kind.into());
        if let serde_json::Value::Object(map) = fields {
            for (k, v) in map {
                obj.insert(k, v);
            }
        }
        if redactions > 0 {
            let previous = obj
                .get("redactions")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            obj.insert(
                "redactions".into(),
                previous.saturating_add(redactions as u64).into(),
            );
        }
        let line = serde_json::Value::Object(obj).to_string();
        let Some(file) = inner.file.as_mut() else {
            inner.errors += 1;
            return;
        };
        if writeln!(file, "{line}").and_then(|_| file.flush()).is_err() {
            inner.errors += 1;
        }
    }

    fn write_payload(
        inner: &mut Inner,
        dir: &Path,
        name: &str,
        bytes: &[u8],
        kind: PayloadKind,
    ) -> PayloadWrite {
        let secrets = inner.secrets.snapshot();
        let Some((scrubbed, redactions)) = Self::scrub_payload(&secrets, bytes, kind) else {
            // A sensitive payload that cannot be persisted without
            // compromising its structure or privacy is omitted
            // explicitly (the referencing event records a null
            // payload) rather than written corrupted or unsanitised.
            return PayloadWrite {
                written: false,
                redacted: true,
            };
        };
        let redacted = redactions > 0;
        // SE2-B1: payload sidecars are created owner-only
        // (0600 on Unix, creation-time mode).
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        let write_result = crate::temp::private_file_mode(&mut options)
            .open(dir.join("payloads").join(name))
            .and_then(|mut f| std::io::Write::write_all(&mut f, &scrubbed));
        match write_result {
            Ok(()) => PayloadWrite {
                written: true,
                redacted,
            },
            Err(_) => {
                inner.errors += 1;
                PayloadWrite {
                    written: false,
                    redacted,
                }
            }
        }
    }

    /// The `turn_amend` fields: a finalized turn's
    /// corrected cumulative totals — the same aggregate
    /// shape `turn_end` carries — plus why the
    /// correction happened.
    fn amend_fields(turn_id: u64, reason: &str, agg: &TurnAgg) -> serde_json::Value {
        let mut fields = serde_json::json!({
            "turn_id": turn_id,
            "reason": reason,
            "requests": agg.requests,
            "need_rounds": agg.need_rounds,
            "usage": agg.usage.to_json(),
            "fetched_lines": agg.fetched_lines,
            "fetched_bytes": agg.fetched_bytes,
        });
        if agg.shell_attempts > 0 || agg.shell_executions > 0 || agg.shell_duration_ms > 0 {
            fields["shell_attempts"] = agg.shell_attempts.into();
            fields["shell_executions"] = agg.shell_executions.into();
            fields["shell_duration_ms"] = agg.shell_duration_ms.into();
        }
        fields
    }

    // -- events ----------------------------------------

    /// Record the session's start: the gev version,
    /// the file under view, and the effective AI
    /// configuration (the caller assembles the fields;
    /// the key is never among them). A `title` field,
    /// when present, is the conversation title at log
    /// start (string, or null when none is established)
    /// and seeds the log's recorded-title state so a
    /// later attach does not duplicate it.
    pub fn session_start(&self, fields: serde_json::Value) {
        if self.is_embedded() {
            return; // Already admitted by bootstrap.
        }
        let mut inner = self.synchronous().lock().unwrap();
        if let Some(title) = fields.get("title") {
            inner.recorded_title = Some(match title {
                serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
                _ => None,
            });
        }
        if let Some(repository) = fields.get("repository") {
            inner.recorded_repository = Some(match repository {
                serde_json::Value::Null => None,
                other => Some(other.clone()),
            });
        }
        Self::write_event(&mut inner, &self.session_id, "session_start", fields);
    }

    /// Record a repository-metadata change: `Some(value)` is
    /// the full repository metadata object, `None` is an
    /// explicit unavailable/outside-repository null. The
    /// additive `repository_update` event carries a single
    /// `repository` field (object or null), independent of
    /// the conversation-title `metadata_update` event and of
    /// the native session identity. When the log's recorded
    /// repository value already equals the requested one (for
    /// instance because `session_start` carried it), no event
    /// is written.
    pub fn repository_update(&self, repository: Option<serde_json::Value>) {
        if let Storage::Embedded(p) = &self.storage {
            return p.repository(repository.as_ref());
        }
        let mut inner = self.synchronous().lock().unwrap();
        let target = match repository {
            Some(serde_json::Value::Null) | None => None,
            Some(value) => Some(value),
        };
        if inner.recorded_repository.as_ref() == Some(&target) {
            return;
        }
        let value = match &target {
            Some(value) => value.clone(),
            None => serde_json::Value::Null,
        };
        Self::write_event(
            &mut inner,
            &self.session_id,
            "repository_update",
            serde_json::json!({ "repository": value }),
        );
        inner.recorded_repository = Some(target);
    }

    /// Record a conversation-title change: `Some(title)`
    /// on establishment/regeneration, `None` on an
    /// explicit clear. The additive `metadata_update`
    /// event carries `title` as a string or null, so a
    /// sequential reader knows the current title without
    /// reconstructing the conversation. When the log's
    /// recorded title already equals the requested one
    /// (for instance because `session_start` carried it),
    /// no event is written.
    pub fn metadata_update(&self, title: Option<&str>) {
        if let Storage::Embedded(p) = &self.storage {
            return p.title(title);
        }
        let mut inner = self.synchronous().lock().unwrap();
        let target = title.filter(|t| !t.is_empty()).map(str::to_string);
        if inner.recorded_title.as_ref() == Some(&target) {
            return;
        }
        let fields = match &target {
            Some(title) => serde_json::json!({ "title": title }),
            None => serde_json::json!({ "title": serde_json::Value::Null }),
        };
        Self::write_event(&mut inner, &self.session_id, "metadata_update", fields);
        inner.recorded_title = Some(target);
    }

    /// Record a user turn's start: the question
    /// verbatim and the target it was asked about.
    /// `effective` is the C1 per-turn effective
    /// resolution record (see `turn_effective_record`);
    /// a Null value writes no `effective` field, which
    /// keeps pre-C1-shaped records byte-identical.
    pub fn turn_start(
        &self,
        turn_id: u64,
        question: &str,
        target: &TargetInfo,
        effective: serde_json::Value,
    ) {
        if let Storage::Embedded(p) = &self.storage {
            return p.turn(turn_id, question, target, Some(&effective), None);
        }
        let mut inner = self.synchronous().lock().unwrap();
        inner.turns.insert(
            turn_id,
            TurnAgg {
                started: Some(Instant::now()),
                ..TurnAgg::default()
            },
        );
        let ranges: Vec<serde_json::Value> = target
            .ranges
            .iter()
            .map(|(a, b)| serde_json::json!([a, b]))
            .collect();
        let mut fields = serde_json::json!({
            "turn_id": turn_id,
            "question": question,
            "target": {
                "kind": target.kind,
                "ranges": ranges,
                "breadcrumb": target.breadcrumb,
            },
        });
        if !effective.is_null() {
            fields["effective"] = effective;
        }
        Self::write_event(
            &mut inner,
            &self.session_id,
            "turn_start",
            fields,
        );
    }

    /// Record an API request's start: the complete
    /// outbound body goes to a payload sidecar (the
    /// exact bytes given here — the client sends these
    /// very bytes), fingerprinted in the event.
    pub fn request_start(
        &self,
        turn_id: u64,
        request_id: u64,
        body: &[u8],
        provider: &str,
        model: &str,
        base_url: &str,
    ) {
        if let Storage::Embedded(p) = &self.storage {
            return p.request(
                turn_id,
                request_id,
                body,
                None,
                provider,
                model,
                base_url,
                None,
            );
        }
        let name = format!("t{turn_id}-r{request_id}-request.json");
        let sha = sha256_hex(body);
        let mut inner = self.synchronous().lock().unwrap();
        let written = Self::write_payload(&mut inner, &self.dir, &name, body, PayloadKind::Json);
        let mut fields = serde_json::json!({
            "turn_id": turn_id,
            "request_id": request_id,
            "provider": provider,
            "model": model,
            "base_url": base_url,
            "payload": if written.written { serde_json::json!(format!("payloads/{name}")) } else { serde_json::Value::Null },
            "bytes": body.len(),
            "sha256": sha,
        });
        if written.written && written.redacted {
            fields["redacted"] = true.into();
        }
        Self::write_event(&mut inner, &self.session_id, "request_start", fields);
    }

    /// Record an API request's end (see `RequestEnd`).
    /// Exactly-once per (turn, request): a second call
    /// for the same request is a no-op and returns
    /// false — the client worker and the panel's
    /// cancellation path race to claim it.
    pub fn request_end(&self, end: RequestEnd) -> bool {
        if let Storage::Embedded(p) = &self.storage {
            return p.answer(&BorrowedEnd {
                host_timing: false,
                turn_id: end.turn_id,
                request_id: end.request_id,
                outcome: end.outcome,
                status: end.status,
                duration_ms: end.duration_ms,
                time_to_first_token_ms: end.time_to_first_token_ms,
                usage: end.usage.as_ref(),
                error: end.error.as_deref(),
                response: end.response.as_ref().map(|v| {
                    (
                        v.content.as_str(),
                        v.reasoning.as_str(),
                        v.need_line.as_deref(),
                        v.partial,
                    )
                }),
            });
        }
        let mut inner = self.synchronous().lock().unwrap();
        if !inner.ended_requests.insert((end.turn_id, end.request_id)) {
            return false;
        }
        let mut response_ref = serde_json::Value::Null;
        let mut response_redacted = false;
        if let Some(resp) = &end.response {
            let name = format!("t{}-r{}-response.json", end.turn_id, end.request_id);
            let body = serde_json::json!({
                "content": resp.content,
                "reasoning": resp.reasoning,
                "need": resp.need_line,
                "partial": resp.partial,
            })
            .to_string();
            let written = Self::write_payload(
                &mut inner,
                &self.dir,
                &name,
                body.as_bytes(),
                PayloadKind::Json,
            );
            if written.written {
                response_ref = format!("payloads/{name}").into();
                response_redacted = written.redacted;
            }
        }
        let mut amend = None;
        if let Some(agg) = inner.turns.get_mut(&end.turn_id) {
            agg.requests += 1;
            if let Some(u) = &end.usage {
                agg.usage.add(u);
            }
        } else if let Some(agg) = inner.finalized.get_mut(&end.turn_id) {
            // The turn already ended (its conversation
            // was cleared mid-stream): correct the
            // stored totals here, the session's below
            // (once this borrow ends), and append the
            // correction as a `turn_amend` after this
            // event.
            agg.requests += 1;
            if let Some(u) = &end.usage {
                agg.usage.add(u);
            }
            amend = Some(Self::amend_fields(end.turn_id, "late_request_end", agg));
        }
        if amend.is_some() {
            inner.session_requests += 1;
            if let Some(u) = &end.usage {
                inner.session_usage.add(u);
            }
        }
        let mut fields = serde_json::json!({
            "turn_id": end.turn_id,
            "request_id": end.request_id,
            "outcome": end.outcome,
            "status": end.status,
            "duration_ms": end.duration_ms,
            "time_to_first_token_ms": end.time_to_first_token_ms,
            "usage": end.usage.clone().unwrap_or(serde_json::Value::Null),
            "error": end.error,
            "response": response_ref,
        });
        if response_redacted {
            fields["redacted"] = true.into();
        }
        Self::write_event(&mut inner, &self.session_id, "request_end", fields);
        if let Some(fields) = amend {
            Self::write_event(&mut inner, &self.session_id, "turn_amend", fields);
        }
        true
    }

    /// Record one NEED retrieval: the request verbatim
    /// (kind + argument, plus the raw reply line when
    /// known) and the complete result text — exactly
    /// what was appended to the conversation — as a
    /// sidecar.
    #[allow(clippy::too_many_arguments)]
    pub fn retrieval(
        &self,
        turn_id: u64,
        retrieval_id: u64,
        request_id: u64,
        kind: &str,
        argument: &str,
        raw_line: Option<&str>,
        result_text: &str,
        lines: usize,
        duration_ms: u64,
    ) {
        if let Storage::Embedded(p) = &self.storage {
            return p.retrieval(
                turn_id,
                retrieval_id,
                request_id,
                kind,
                argument,
                raw_line,
                result_text,
                lines,
                duration_ms,
            );
        }
        let name = format!("t{turn_id}-ret{retrieval_id}-result.txt");
        let mut inner = self.synchronous().lock().unwrap();
        let written = Self::write_payload(
            &mut inner,
            &self.dir,
            &name,
            result_text.as_bytes(),
            PayloadKind::Text,
        );
        let mut amend = None;
        if let Some(agg) = inner.turns.get_mut(&turn_id) {
            agg.need_rounds += 1;
            agg.fetched_lines += lines as u64;
            agg.fetched_bytes += result_text.len() as u64;
        } else if let Some(agg) = inner.finalized.get_mut(&turn_id) {
            // Late, like a late `request_end`: correct
            // the stored totals here, the session's
            // below, and append a `turn_amend`.
            agg.need_rounds += 1;
            agg.fetched_lines += lines as u64;
            agg.fetched_bytes += result_text.len() as u64;
            amend = Some(Self::amend_fields(turn_id, "late_retrieval", agg));
        }
        if amend.is_some() {
            inner.session_need_rounds += 1;
        }
        let mut fields = serde_json::json!({
            "turn_id": turn_id,
            "retrieval_id": retrieval_id,
            "request_id": request_id,
            "need": {
                "kind": kind,
                "argument": argument,
                "raw": raw_line,
            },
            "payload": if written.written { serde_json::json!(format!("payloads/{name}")) } else { serde_json::Value::Null },
            "lines": lines,
            "bytes": result_text.len(),
            "duration_ms": duration_ms,
        });
        if written.written && written.redacted {
            fields["redacted"] = true.into();
        }
        Self::write_event(&mut inner, &self.session_id, "retrieval", fields);
        if let Some(fields) = amend {
            Self::write_event(&mut inner, &self.session_id, "turn_amend", fields);
        }
    }

    /// Record a shell execution's committed dispatch
    /// (`execution_start`). Written at worker start before the
    /// executor is called; `process_started` is false because
    /// this marks dispatch, not confirmed OS process start.
    pub fn execution_start(&self, rec: ExecutionStartRecord) {
        if let Storage::Embedded(p) = &self.storage {
            return p.execute(embedded::Start {
                turn: rec.turn_id,
                execution: rec.execution_id,
                origin: (rec.origin_turn, rec.origin_request),
                dispatch: None,
                command: &rec.command,
                dialect: &rec.dialect,
                executable: Some(&rec.executable),
                cwd: Some(&rec.cwd),
                timeout: rec.timeout_s,
                clamped: rec.timeout_clamped,
                process_started: rec.process_started,
            });
        }
        let mut inner = self.synchronous().lock().unwrap();
        let mut amend = None;
        if let Some(agg) = inner.turns.get_mut(&rec.turn_id) {
            agg.shell_attempts += 1;
            agg.shell_executions += 1;
        } else if let Some(agg) = inner.finalized.get_mut(&rec.turn_id) {
            agg.shell_attempts += 1;
            agg.shell_executions += 1;
            amend = Some(Self::amend_fields(rec.turn_id, "late_execution_start", agg));
        }
        let fields = serde_json::json!({
            "turn_id": rec.turn_id,
            "execution_id": rec.execution_id,
            "origin_turn": rec.origin_turn,
            "origin_request": rec.origin_request,
            "command": rec.command,
            "dialect": rec.dialect,
            "executable": rec.executable,
            "cwd": rec.cwd,
            "timeout_s": rec.timeout_s,
            "timeout_clamped": rec.timeout_clamped,
            "process_started": rec.process_started,
        });
        Self::write_event(&mut inner, &self.session_id, "execution_start", fields);
        if let Some(fields) = amend {
            Self::write_event(&mut inner, &self.session_id, "turn_amend", fields);
        }
    }

    /// Record a non-dispatched shell attempt (`execution_attempt`):
    /// exactly once per execution id, `executed: false`, with the
    /// disposition (`refused` / `malformed`, historically also `denied`) and reason.
    /// Never accompanied by start/end records.
    pub fn execution_attempt(&self, rec: ExecutionAttemptRecord) -> bool {
        if let Storage::Embedded(p) = &self.storage {
            return p.attempt(&rec, None);
        }
        let mut inner = self.synchronous().lock().unwrap();
        if !inner.attempted_executions.insert(rec.execution_id) {
            return false;
        }
        let mut amend = None;
        if let Some(agg) = inner.turns.get_mut(&rec.turn_id) {
            agg.shell_attempts += 1;
        } else if let Some(agg) = inner.finalized.get_mut(&rec.turn_id) {
            agg.shell_attempts += 1;
            amend = Some(Self::amend_fields(rec.turn_id, "late_execution_attempt", agg));
        }
        let fields = serde_json::json!({
            "turn_id": rec.turn_id,
            "execution_id": rec.execution_id,
            "executed": false,
            "disposition": rec.disposition,
            "reason": rec.reason,
        });
        Self::write_event(&mut inner, &self.session_id, "execution_attempt", fields);
        if let Some(fields) = amend {
            Self::write_event(&mut inner, &self.session_id, "turn_amend", fields);
        }
        true
    }

    /// Record a started execution's terminal result
    /// (`execution_end`): exactly once per execution id; a second
    /// call is a no-op returning false.
    pub fn execution_end(&self, rec: ExecutionEndRecord) -> bool {
        if let Storage::Embedded(p) = &self.storage {
            return p.end(&rec, None);
        }
        let mut inner = self.synchronous().lock().unwrap();
        if !inner.ended_executions.insert(rec.execution_id) {
            return false;
        }
        let mut amend = None;
        if let Some(agg) = inner.turns.get_mut(&rec.turn_id) {
            agg.shell_duration_ms += rec.duration_ms;
        } else if let Some(agg) = inner.finalized.get_mut(&rec.turn_id) {
            agg.shell_duration_ms += rec.duration_ms;
            amend = Some(Self::amend_fields(rec.turn_id, "late_execution_end", agg));
        }
        let fields = serde_json::json!({
            "turn_id": rec.turn_id,
            "execution_id": rec.execution_id,
            "outcome": rec.outcome,
            "exit_code": rec.exit_code,
            "duration_ms": rec.duration_ms,
            "raw_bytes_observed": rec.raw_bytes_observed,
            "sanitised_bytes_produced": rec.sanitised_bytes_produced,
            "retained_bytes": rec.retained_bytes,
            "omitted_bytes": rec.omitted_bytes,
            "sanitised_lines_produced": rec.sanitised_lines_produced,
            "retained_lines": rec.retained_lines,
            "omitted_lines": rec.omitted_lines,
            "redactions": rec.redactions,
            "cleanup": rec.cleanup,
            "capture_status": rec.capture_status,
            "artifact_status": rec.artifact_status,
        });
        Self::write_event(&mut inner, &self.session_id, "execution_end", fields);
        if let Some(fields) = amend {
            Self::write_event(&mut inner, &self.session_id, "turn_amend", fields);
        }
        true
    }

    /// Record a user turn's end: the outcome and the
    /// turn's aggregates, summed from the request and
    /// retrieval records this logger has seen.
    pub fn turn_end(&self, turn_id: u64, outcome: &str) {
        if let Storage::Embedded(p) = &self.storage {
            return p.finish(turn_id, outcome);
        }
        let mut inner = self.synchronous().lock().unwrap();
        let agg = inner.turns.remove(&turn_id).unwrap_or_default();
        let duration_ms = agg
            .started
            .map(|t| t.elapsed().as_millis() as u64)
            .unwrap_or(0);
        inner.session_turns += 1;
        inner.session_requests += agg.requests;
        inner.session_need_rounds += agg.need_rounds;
        let usage = agg.usage.clone();
        inner.session_usage.absorb(&usage);
        // Keep the finalized totals: a request or
        // retrieval that lands after this point (its
        // conversation was cleared mid-stream) corrects
        // them — and the session's — through a
        // `turn_amend` event, never by rewriting this
        // one.
        inner.finalized.insert(turn_id, agg.clone());
        let mut fields = serde_json::json!({
            "turn_id": turn_id,
            "outcome": outcome,
            "requests": agg.requests,
            "need_rounds": agg.need_rounds,
            "usage": usage.to_json(),
            "duration_ms": duration_ms,
            "fetched_lines": agg.fetched_lines,
            "fetched_bytes": agg.fetched_bytes,
        });
        // Additive shell aggregates: omitted entirely when the
        // turn had no shell activity, keeping shell-off logs
        // byte-identical to pre-SE1 output.
        if agg.shell_attempts > 0 || agg.shell_executions > 0 || agg.shell_duration_ms > 0 {
            fields["shell_attempts"] = agg.shell_attempts.into();
            fields["shell_executions"] = agg.shell_executions.into();
            fields["shell_duration_ms"] = agg.shell_duration_ms.into();
        }
        Self::write_event(
            &mut inner,
            &self.session_id,
            "turn_end",
            fields,
        );
    }

    /// Record the session's end (turn count and
    /// totals). Best-effort and once-only: also called
    /// from `Drop`, so an explicit call is optional.
    pub fn session_end(&self) {
        if let Storage::Embedded(p) = &self.storage {
            return p.seal();
        }
        let mut inner = self.synchronous().lock().unwrap();
        if inner.session_end_written {
            return;
        }
        inner.session_end_written = true;
        let fields = serde_json::json!({
            "turns": inner.session_turns,
            "requests": inner.session_requests,
            "need_rounds": inner.session_need_rounds,
            "usage": inner.session_usage.to_json(),
            "log_errors": inner.errors,
        });
        Self::write_event(&mut inner, &self.session_id, "session_end", fields);
    }
}

impl Drop for AiLogger {
    fn drop(&mut self) {
        self.session_end();
    }
}

/// Replace every occurrence of `needle` in `hay` with
/// `repl` (byte-level; the payloads are text, but this
/// never has to care), returning the result and the
/// replacement count.
fn replace_all(hay: &[u8], needle: &[u8], repl: &[u8]) -> (Vec<u8>, usize) {
    if needle.is_empty() || hay.len() < needle.len() {
        return (hay.to_vec(), 0);
    }
    let mut out = Vec::with_capacity(hay.len());
    let mut count = 0;
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if &hay[i..i + needle.len()] == needle {
            out.extend_from_slice(repl);
            i += needle.len();
            count += 1;
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out.extend_from_slice(&hay[i..]);
    (out, count)
}

/// The request parameters both hosts record on
/// `session_start`: the asks the request builder
/// actually sends. No top-level `usage` ask exists in
/// any request since the GROQ-USAGE-FIX gate retired,
/// so the record names only the standard asks.
pub fn standard_request_params() -> serde_json::Value {
    serde_json::json!({
        "stream": true,
        "stream_options": { "include_usage": true },
    })
}

/// The C1 per-turn effective-resolution record
/// (§9.6): everything needed to reproduce which
/// configuration a turn ran under, without duplicating
/// prompt text — the layer-1 prompt is fingerprinted
/// (SHA-256 + char count), never copied. Written on
/// every `turn_start`, so a profile edit between turns
/// shows up as a changed record on the next turn.
///
/// E1: the fingerprint fields describe the CONFIGURED
/// layer 1; whether it was actually APPLIED to the
/// turn's wire prompt is a separate fact
/// (`user_prompt_applied`), computed by the session
/// from the same composition rule the dispatcher
/// applies. Under the default profile the CLI's
/// configured extra is pinned out of the wire prompt,
/// and `gev -c` never takes layer 1 — recording the
/// hash alone overclaimed both as effective.
pub fn turn_effective_record(
    cfg: &crate::client::AiConfig,
    host_prompt_kind: crate::context::HostPromptKind,
    user_prompt_applied: bool,
) -> serde_json::Value {
    serde_json::json!({
        "profile": cfg.profile_name,
        "profile_source": if cfg.profile_name == crate::profile::DEFAULT_PROFILE {
            "builtin"
        } else {
            "file"
        },
        "provider": cfg.provider_name,
        "model": cfg.model,
        "context_policy": cfg.context_policy.as_str(),
        "capabilities": { "need": cfg.capabilities.need },
        "system_prompt_extra_sha256": sha256_hex(cfg.system_prompt_extra.as_bytes()),
        "system_prompt_extra_chars": cfg.system_prompt_extra.chars().count(),
        "user_prompt_applied": user_prompt_applied,
        "host_prompt_kind": host_prompt_kind.as_str(),
    })
}

/// Assemble the `session_start` record both hosts
/// write: the shared fields, in the hosts' shared
/// shape, with the host's own fields (`host` for the
/// CLI, `file` for the editor) merged in from `extra`.
/// The key itself is never a field; `key_present`
/// records only that one was resolved.
pub fn session_start_record(
    cfg: &crate::client::AiConfig,
    gev_version: &str,
    key_present: bool,
    log_dir: &str,
    extra: serde_json::Value,
) -> serde_json::Value {
    let mut fields = serde_json::json!({
        "gev_version": gev_version,
        "provider": cfg.provider_name,
        "base_url": cfg.base_url,
        "model": cfg.model,
        "api_key_env": cfg.api_key_env,
        "auth": cfg.auth.as_str(),
        "key_present": key_present,
        "system_prompt_extra": cfg.system_prompt_extra,
        "system_prompt_extra_chars": cfg.system_prompt_extra.chars().count(),
        "context_policy": cfg.context_policy.as_str(),
        // C1 (§9.6): the profile identity is additive
        // on session_start; the per-turn record below
        // carries the full effective resolution.
        "profile": cfg.profile_name,
        "profile_source": if cfg.profile_name == crate::profile::DEFAULT_PROFILE {
            "builtin"
        } else {
            "file"
        },
        "request_params": standard_request_params(),
        "soft_cap_tokens": crate::session::SOFT_CAP_TOKENS,
        "max_fetch_rounds": crate::session::MAX_FETCH_ROUNDS,
        "log_dir": log_dir,
    });
    if let (Some(base), Some(extra)) = (fields.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    fields
}

/// The logger bootstrap both hosts run, in one place:
/// create the logger under `base`, then — only once
/// creation has succeeded — invoke `produce` to
/// resolve the secrets to scrub and the
/// `session_start` record, register the secrets, and
/// record the start. `None` when the logger cannot
/// be created — logging then stays off, as before,
/// and `produce` is never invoked: credential
/// resolution (which can read the credential store,
/// and on the keyring backend prompt) must not happen
/// for a logger that will never exist (E1). Hosts
/// keep their own directory resolution and their own
/// wording for that failure.
pub fn bootstrap_logger(
    base: &Path,
    session_id: &str,
    produce: impl FnOnce() -> (Vec<Option<String>>, serde_json::Value),
) -> Option<Arc<AiLogger>> {
    let logger = AiLogger::create_with_id(base, session_id)?;
    let (secrets, session_start) = produce();
    for secret in &secrets {
        logger.add_secret(secret.as_deref());
    }
    logger.session_start(session_start);
    Some(logger)
}

/// The explicit-destination resolution before the canonical
/// default is considered: an explicit empty `log_dir` is the
/// recording-disable setting, while an unset `log_dir` is
/// simply an unspecified destination.
pub enum ConfiguredLogDir {
    Override(PathBuf),
    Disabled,
    Unspecified,
}

pub fn configured_log_dir_with(
    config_log_dir: Option<&str>,
    get: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> ConfiguredLogDir {
    // Existing precedence: a set, non-empty GEV_AI_LOG_DIR beats
    // ai.toml's log_dir. An empty env var is ignored, and a
    // non-UTF-8 or empty value does not override the config.
    if let Some(v) = get("GEV_AI_LOG_DIR") {
        if let Some(v) = v.to_str() {
            let v = v.trim();
            if !v.is_empty() {
                return ConfiguredLogDir::Override(PathBuf::from(v));
            }
        }
    }
    match config_log_dir {
        Some(v) if v.trim().is_empty() => ConfiguredLogDir::Disabled,
        Some(v) => ConfiguredLogDir::Override(PathBuf::from(v.trim())),
        None => ConfiguredLogDir::Unspecified,
    }
}

/// Resolve an explicit custom destination only (`GEV_AI_LOG_DIR`
/// beats `ai.toml`'s `log_dir`). An explicit empty `log_dir`
/// disables recording; `None` means no explicit destination was
/// configured (logging stays off for hosts that require opt-in,
/// such as the editor). No directory is created.
pub fn resolve_explicit_log_dir(config_log_dir: Option<&str>) -> Option<PathBuf> {
    resolve_explicit_log_dir_with(config_log_dir, &|name| std::env::var_os(name))
}

/// Pure explicit-destination resolution for tests and shared
/// host use.
pub fn resolve_explicit_log_dir_with(
    config_log_dir: Option<&str>,
    get: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    match configured_log_dir_with(config_log_dir, get) {
        ConfiguredLogDir::Override(path) => Some(path),
        ConfiguredLogDir::Disabled | ConfiguredLogDir::Unspecified => None,
    }
}

/// Resolve a requested recording's destination: the explicit
/// override (`GEV_AI_LOG_DIR` beats `ai.toml`'s `log_dir`), else
/// the canonical persistent root `<home>/.gev/sessions`. An
/// explicit empty `log_dir` disables recording even when a host
/// requested it. `None` means no destination could be resolved
/// (no override, explicit disable, or no home directory). Path
/// resolution never creates a directory.
pub fn resolve_log_dir(config_log_dir: Option<&str>) -> Option<PathBuf> {
    resolve_log_dir_with(config_log_dir, &|name| std::env::var_os(name))
}

/// Pure requested-recording resolution for tests and shared host
/// use.
pub fn resolve_log_dir_with(
    config_log_dir: Option<&str>,
    get: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    match configured_log_dir_with(config_log_dir, get) {
        ConfiguredLogDir::Override(path) => Some(path),
        ConfiguredLogDir::Disabled => None,
        ConfiguredLogDir::Unspecified => crate::paths::sessions_dir_with(get),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_start_record_carries_the_shared_fields_and_merges_host_fields() {
        let cfg = crate::client::AiConfig {
            provider_name: "prov".to_string(),
            model: "m1".to_string(),
            system_prompt_extra: "extra".to_string(),
            ..Default::default()
        };
        let record = session_start_record(
            &cfg,
            "9.9",
            true,
            "/tmp/logs",
            serde_json::json!({"host": "gev-cli"}),
        );
        assert_eq!(record["gev_version"], "9.9");
        assert_eq!(record["provider"], "prov");
        assert_eq!(record["model"], "m1");
        assert_eq!(record["key_present"], true);
        assert_eq!(record["system_prompt_extra_chars"], 5);
        assert_eq!(record["log_dir"], "/tmp/logs");
        assert_eq!(record["host"], "gev-cli");
        assert_eq!(
            record["request_params"],
            serde_json::json!({"stream": true, "stream_options": {"include_usage": true}})
        );
        // The editor's extra field merges the same way.
        let record = session_start_record(
            &cfg,
            "9.9",
            false,
            "/tmp/logs",
            serde_json::json!({"file": {"path": "a.rs", "language": "Rust"}}),
        );
        assert_eq!(record["file"]["path"], "a.rs");
        assert_eq!(record["key_present"], false);
    }

    #[test]
    fn c1_turn_start_carries_the_effective_record_without_prompt_text() {
        // §9.6: the per-turn record names the profile,
        // provider, model and policy in force and
        // fingerprints the layer-1 prompt — the prompt
        // text itself is never duplicated into
        // turn_start.
        let (logger, dir, _guard) = temp_logger(None);
        let mut cfg = crate::client::AiConfig::default();
        cfg.profile_name = "research".to_string();
        cfg.provider_name = "Alpha".to_string();
        cfg.model = "alpha/one".to_string();
        cfg.system_prompt_extra = "secret sauce instructions".to_string();
        let effective = turn_effective_record(&cfg, crate::context::HostPromptKind::Cli, true);
        let target = TargetInfo {
            kind: "document",
            ranges: vec![],
            breadcrumb: String::new(),
        };
        logger.turn_start(1, "q?", &target, effective);
        logger.session_end();
        let events = read_events(&dir);
        let start = events
            .iter()
            .find(|e| e["kind"] == "turn_start")
            .expect("a turn_start record");
        let eff = &start["effective"];
        assert_eq!(eff["profile"], "research");
        assert_eq!(eff["profile_source"], "file");
        assert_eq!(eff["provider"], "Alpha");
        assert_eq!(eff["model"], "alpha/one");
        assert_eq!(eff["host_prompt_kind"], "cli");
        assert_eq!(eff["system_prompt_extra_chars"], 25);
        assert_eq!(
            eff["system_prompt_extra_sha256"],
            sha256_hex(b"secret sauce instructions")
        );
        assert_eq!(eff["user_prompt_applied"], true);
        // C2: the effective NEED capability is part
        // of the per-turn record.
        assert_eq!(eff["capabilities"]["need"], true);
        cfg.capabilities.need = false;
        let effective = turn_effective_record(&cfg, crate::context::HostPromptKind::Cli, true);
        assert_eq!(effective["capabilities"]["need"], false);
        assert!(
            !start.to_string().contains("secret sauce"),
            "the prompt text is not duplicated: {start}"
        );
    }

    #[test]
    fn e1_effective_record_distinguishes_configured_from_applied() {
        // E1: a configured layer 1 that the
        // composition rule kept OUT of the wire
        // prompt (the default-profile CLI pin, or
        // `gev -c`) must not read as effective: the
        // fingerprint stays (it identifies the
        // configuration) and `user_prompt_applied`
        // carries the wire truth.
        let mut cfg = crate::client::AiConfig::default();
        cfg.system_prompt_extra = "legacy instructions".to_string();
        let pinned = turn_effective_record(&cfg, crate::context::HostPromptKind::Cli, false);
        assert_eq!(pinned["user_prompt_applied"], false);
        assert_eq!(
            pinned["system_prompt_extra_sha256"],
            sha256_hex(b"legacy instructions"),
            "the configured fingerprint is still recorded"
        );
        let command = turn_effective_record(
            &cfg,
            crate::context::HostPromptKind::CliCommand,
            false,
        );
        assert_eq!(command["user_prompt_applied"], false);
        assert_eq!(command["host_prompt_kind"], "cli-command");
    }

    #[test]
    fn bootstrap_logger_writes_session_start_and_scrubs_secrets() {
        let base = crate::temp::TestDir::new("gev-bootstrap-test");
        let logger = bootstrap_logger(&base, "bootstrap-test-session", || {
            let record = session_start_record(
                &crate::client::AiConfig::default(),
                "9.9",
                true,
                "label",
                serde_json::json!({"note": "the key is sk-test-secret"}),
            );
            (vec![Some("sk-test-secret".to_string()), None], record)
        })
        .expect("logger is created under a writable temp dir");
        let events = std::fs::read_to_string(logger.session_dir().join("events.jsonl"))
            .expect("events.jsonl exists after session_start");
        assert!(events.contains("\"session_start\""), "got: {events}");
        assert!(
            events.contains("\"bootstrap-test-session\""),
            "the log carries the session's own identity: {events}"
        );
        assert!(
            logger
                .session_dir()
                .to_string_lossy()
                .ends_with("bootstrap-test-session"),
            "the session directory is named with the session identity"
        );
        assert!(!events.contains("sk-test-secret"), "secret leaked: {events}");
        assert!(events.contains("[redacted]"), "redaction marked: {events}");
        drop(logger);
    }

    #[test]
    fn bootstrap_logger_never_invokes_produce_when_creation_fails() {
        // An uncreatable base: a regular file standing
        // where a parent directory would have to be.
        let dir = crate::temp::TestDir::new("gev-bootstrap-blocker");
        let file = dir.join("blocker");
        std::fs::write(&file, b"not a directory").expect("blocker file written");
        let base = file.join("logs");
        let invoked = std::cell::Cell::new(false);
        let logger = bootstrap_logger(&base, "bootstrap-test-session", || {
            invoked.set(true);
            (Vec::new(), serde_json::json!({}))
        });
        assert!(logger.is_none(), "creation under a file must fail");
        assert!(
            !invoked.get(),
            "produce must not run when creation fails (E1: no credential resolution)"
        );
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // A multi-block message (56 bytes: padding
        // spills into a second block).
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // A long input, hashed incrementally the way
        // the one-shot path chunks it.
        let big = vec![b'a'; 1_000_000];
        assert_eq!(
            sha256_hex(&big),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn rfc3339_known_instants() {
        assert_eq!(
            rfc3339_utc(UNIX_EPOCH),
            "1970-01-01T00:00:00.000Z"
        );
        assert_eq!(
            rfc3339_utc(UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)),
            "2023-11-14T22:13:20.123Z"
        );
        // A leap day.
        assert_eq!(
            rfc3339_utc(UNIX_EPOCH + Duration::from_secs(1_709_164_800)),
            "2024-02-29T00:00:00.000Z"
        );
    }

    fn fake_log_env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<std::ffi::OsString> {
        let map: std::collections::HashMap<String, std::ffi::OsString> = pairs
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string(),
                    std::ffi::OsString::from(v),
                )
            })
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn resolve_log_dir_precedence_default_and_disable() {
        let home = fake_log_env(&[("HOME", "/home/tester")]);
        // Requested recording with no custom destination resolves
        // to the canonical persistent root under the home chain.
        assert_eq!(
            resolve_log_dir_with(None, &home),
            Some(PathBuf::from("/home/tester/.gev/sessions"))
        );
        // An env override beats ai.toml and the default.
        let env_override = fake_log_env(&[
            ("HOME", "/home/tester"),
            ("GEV_AI_LOG_DIR", "/srv/logs"),
        ]);
        assert_eq!(
            resolve_log_dir_with(Some("/tmp/config-logs"), &env_override),
            Some(PathBuf::from("/srv/logs"))
        );
        // A config override beats the default.
        assert_eq!(
            resolve_log_dir_with(Some("rel/dir"), &home),
            Some(PathBuf::from("rel/dir"))
        );
        // Blank env is ignored (existing precedence): config then
        // default apply.
        let blank_env = fake_log_env(&[("HOME", "/home/tester"), ("GEV_AI_LOG_DIR", "  ")]);
        assert_eq!(
            resolve_log_dir_with(Some("/tmp/config-logs"), &blank_env),
            Some(PathBuf::from("/tmp/config-logs"))
        );
        assert_eq!(
            resolve_log_dir_with(None, &blank_env),
            Some(PathBuf::from("/home/tester/.gev/sessions"))
        );
        // An explicitly empty/blank log_dir disables recording,
        // even when the host requested it.
        assert_eq!(resolve_log_dir_with(Some(""), &home), None);
        assert_eq!(resolve_log_dir_with(Some("  "), &home), None);
        assert_eq!(
            resolve_explicit_log_dir_with(Some(""), &home),
            None
        );
        // The editor's explicit-destination path never invents the
        // default: unspecified or disabled stays off.
        assert_eq!(resolve_explicit_log_dir_with(None, &home), None);
        assert_eq!(
            resolve_explicit_log_dir_with(Some("/tmp/config-logs"), &home),
            Some(PathBuf::from("/tmp/config-logs"))
        );
        // No home and no override/disable: no destination exists.
        let no_home = fake_log_env(&[]);
        assert_eq!(resolve_log_dir_with(None, &no_home), None);
    }

    #[test]
    fn resolution_and_off_do_not_create_directories() {
        let guard = crate::temp::TestDir::new("gev-ailog-resolve");
        let root = guard.join("home");
        let home_text = root.display().to_string();
        let env = fake_log_env(&[("HOME", &home_text)]);
        assert_eq!(
            resolve_log_dir_with(None, &env),
            Some(root.join(".gev").join("sessions"))
        );
        assert_eq!(resolve_explicit_log_dir_with(None, &env), None);
        assert_eq!(resolve_explicit_log_dir_with(Some(""), &env), None);
        assert!(
            !root.exists(),
            "resolution alone creates no ~/.gev or session directories"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn concurrent_sessions_are_isolated_under_one_base() {
        let base = crate::temp::TestDir::new("gev-ailog-concurrent");
        let base_path = base.path().to_path_buf();
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let mut threads = Vec::new();
        for i in 0..4 {
            let base = base_path.clone();
            let barrier = barrier.clone();
            threads.push(std::thread::spawn(move || {
                let session_id = format!("concurrent-session-{i}");
                barrier.wait();
                let logger = AiLogger::create_with_id(&base, &session_id)
                    .expect("a concurrent logger creates its own session directory");
                logger.session_start(serde_json::json!({"host": format!("host-{i}")}));
                let dir = logger.session_dir().to_path_buf();
                drop(logger);
                (session_id, dir)
            }));
        }
        let mut dirs = Vec::new();
        for thread in threads {
            let (session_id, dir) = thread.join().expect("logger thread joins");
            assert!(
                dir.to_string_lossy().ends_with(&session_id),
                "session directory carries its native id: {dir:?}"
            );
            let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
            assert!(events.contains(&session_id), "own events: {events}");
            for other in 0..4 {
                let other_id = format!("concurrent-session-{other}");
                if other_id != session_id {
                    assert!(
                        !events.contains(&other_id),
                        "another session's events leaked into {session_id}: {events}"
                    );
                }
            }
            dirs.push(dir);
        }
        dirs.sort();
        dirs.dedup();
        assert_eq!(dirs.len(), 4, "every session has its own directory: {dirs:?}");
        let entries: Vec<_> = std::fs::read_dir(&base)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(entries.len(), 4, "one directory per session: {entries:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn transport_timing_precedes_blocked_trace_and_terminal_event() {
        use crate::client::{spawn_request_traced_with_facts, AiConfig, AiEvent, RequestFacts};
        use std::sync::{atomic::AtomicBool, mpsc};
        use std::time::{Duration, Instant};

        let (logger, _, _base) = temp_logger(None);
        let trace = RequestTrace {
            logger: logger.clone(),
            turn_id: 1,
            request_id: 1,
            need_enabled: true,
        };
        let lock = logger.synchronous().lock().unwrap();
        let facts = RequestFacts::new();
        let (tx, rx) = mpsc::channel();
        // Invalid URL gives a deterministic transport error without network access.
        let cfg = AiConfig {
            base_url: "invalid url".into(),
            ..Default::default()
        };
        let worker = spawn_request_traced_with_facts(
            cfg,
            None,
            vec![],
            tx,
            Arc::new(AtomicBool::new(false)),
            Some(trace),
            Some(facts.clone()),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let timing = loop {
            if let Some(timing) = facts.observation().0 {
                break timing;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(timing.1, None);
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        drop(lock);
        worker.join().unwrap();
        assert!(matches!(rx.recv().unwrap(), AiEvent::Error(_)));
        assert_eq!(facts.observation().0, Some(timing));
    }

    fn temp_logger(secret: Option<&str>) -> (Arc<AiLogger>, PathBuf, crate::temp::TestDir) {
        let base = crate::temp::TestDir::new("gev-ailog-test");
        let logger = AiLogger::create(base.path()).expect("logger created");
        if let Some(s) = secret {
            logger.add_secret(Some(s));
        }
        let dir = logger.session_dir().to_path_buf();
        (logger, dir, base)
    }

    fn read_events(dir: &Path) -> Vec<serde_json::Value> {
        let text = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn recording_dirs_and_files_are_owner_only_under_umask_022() {
        // SE2-B1 regression: gev-owned recording directories
        // are created 0700 and recording files (events +
        // payload sidecars) 0600, even under a permissive
        // umask 022. Modes are creation-time only.
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let previous = unsafe { libc::umask(0o022) };
        let (logger, dir, _guard) = temp_logger(None);
        logger.session_start(serde_json::json!({"provider": "stub"}));
        let target = TargetInfo {
            kind: "section",
            ranges: vec![(1, 3)],
            breadcrumb: "x.rs › fn a".into(),
        };
        logger.turn_start(1, "q", &target, serde_json::Value::Null);
        logger.request_start(1, 1, br#"{"model":"m"}"#, "stub", "m", "http://x/v1");
        logger.request_end(RequestEnd {
            turn_id: 1,
            request_id: 1,
            outcome: "completed",
            status: Some(200),
            duration_ms: 1,
            time_to_first_token_ms: None,
            usage: None,
            error: None,
            response: Some(ResponseData {
                content: "the answer".into(),
                reasoning: String::new(),
                need_line: None,
                partial: false,
            }),
        });
        logger.session_end();
        let modes = (
            mode(&dir),
            mode(&dir.join("payloads")),
            mode(&dir.join("events.jsonl")),
            mode(&dir.join("payloads/t1-r1-request.json")),
            mode(&dir.join("payloads/t1-r1-response.json")),
        );
        unsafe { libc::umask(previous) };
        assert_eq!(modes.0, 0o700, "session recording directory");
        assert_eq!(modes.1, 0o700, "payloads directory");
        assert_eq!(modes.2, 0o600, "events file");
        assert_eq!(modes.3, 0o600, "request sidecar");
        assert_eq!(modes.4, 0o600, "response sidecar");
    }

    #[test]
    fn events_and_payloads_are_written_and_scrubbed() {
        let secret = "sk-test-1234567890";
        let (logger, dir, _guard) = temp_logger(Some(secret));
        logger.session_start(serde_json::json!({"provider": "stub"}));
        let target = TargetInfo {
            kind: "section",
            ranges: vec![(1, 3)],
            breadcrumb: "x.rs › fn a".into(),
        };
        // The secret appears in the question and the
        // request body: it must reach neither file.
        logger.turn_start(1, &format!("what about {secret}?"), &target, serde_json::Value::Null);
        let body = format!(r#"{{"model":"m","note":"{secret}"}}"#);
        logger.request_start(1, 1, body.as_bytes(), "stub", "m", "http://x/v1");
        let claimed = logger.request_end(RequestEnd {
            turn_id: 1,
            request_id: 1,
            outcome: "completed",
            status: Some(200),
            duration_ms: 42,
            time_to_first_token_ms: Some(7),
            usage: Some(serde_json::json!({
                "prompt_tokens": 10, "completion_tokens": 4,
                "prompt_tokens_details": {"cached_tokens": 6},
                "completion_tokens_details": {"reasoning_tokens": 2}
            })),
            error: None,
            response: Some(ResponseData {
                content: "the answer".into(),
                reasoning: "thought".into(),
                need_line: None,
                partial: false,
            }),
        });
        assert!(claimed, "the first claim wins");
        // A second claim for the same request is a
        // no-op (the cancel race's other side).
        let again = logger.request_end(RequestEnd {
            turn_id: 1,
            request_id: 1,
            outcome: "cancelled",
            status: None,
            duration_ms: 1,
            time_to_first_token_ms: None,
            usage: None,
            error: None,
            response: None,
        });
        assert!(!again, "exactly one request_end per request");
        logger.turn_end(1, "answered");
        logger.session_end();

        let events = read_events(&dir);
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            ["session_start", "turn_start", "request_start", "request_end", "turn_end", "session_end"]
        );
        let end = &events[3];
        assert_eq!(end["outcome"], "completed");
        assert_eq!(end["usage"]["prompt_tokens_details"]["cached_tokens"], 6);
        assert_eq!(end["response"], "payloads/t1-r1-response.json");
        let turn = &events[4];
        assert_eq!(turn["requests"], 1);
        assert_eq!(turn["usage"]["input_tokens"], 10);
        assert_eq!(turn["usage"]["cache_read_tokens"], 6);
        assert_eq!(turn["usage"]["reasoning_tokens"], 2);
        // The sidecars: request bytes (scrubbed) and
        // the assembled response.
        let sidecar = std::fs::read_to_string(dir.join("payloads/t1-r1-request.json")).unwrap();
        assert!(sidecar.contains("[redacted]"), "body scrubbed: {sidecar}");
        let resp: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("payloads/t1-r1-response.json")).unwrap())
                .unwrap();
        assert_eq!(resp["content"], "the answer");
        assert_eq!(resp["partial"], false);
        // The secret is nowhere on disk.
        let all = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        assert!(!all.contains(secret), "events scrubbed");
        assert!(!sidecar.contains(secret), "payload scrubbed");
        assert_eq!(logger.log_errors(), 0);
    }

    #[test]
    fn cancelled_request_sequence_records_the_partial() {
        let (logger, dir, _guard) = temp_logger(None);
        let target = TargetInfo {
            kind: "gap",
            ranges: vec![(5, 9)],
            breadcrumb: "x.rs".into(),
        };
        logger.turn_start(1, "q?", &target, serde_json::Value::Null);
        logger.request_start(1, 1, b"{}", "stub", "m", "http://x/v1");
        assert!(logger.request_end(RequestEnd {
            turn_id: 1,
            request_id: 1,
            outcome: "cancelled",
            status: Some(200),
            duration_ms: 900,
            time_to_first_token_ms: Some(120),
            usage: None,
            error: None,
            response: Some(ResponseData {
                content: "half an ans".into(),
                reasoning: String::new(),
                need_line: None,
                partial: true,
            }),
        }));
        logger.turn_end(1, "cancelled");
        let events = read_events(&dir);
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["turn_start", "request_start", "request_end", "turn_end"]);
        assert_eq!(events[2]["outcome"], "cancelled");
        assert_eq!(events[3]["outcome"], "cancelled");
        let resp: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("payloads/t1-r1-response.json")).unwrap())
                .unwrap();
        assert_eq!(resp["partial"], true);
        assert_eq!(resp["content"], "half an ans");
    }

    #[test]
    fn redaction_is_explicitly_marked() {
        let secret = "sk-test-1234567890";
        let (logger, dir, _guard) = temp_logger(Some(secret));
        let target = TargetInfo {
            kind: "section",
            ranges: vec![(1, 3)],
            breadcrumb: "x.rs › fn a".into(),
        };
        // The secret in the question marks the
        // turn_start line itself.
        logger.turn_start(1, &format!("what about {secret}?"), &target, serde_json::Value::Null);
        // The secret in the request body alters the
        // sidecar request_start references.
        let body = format!(r#"{{"model":"m","note":"{secret}"}}"#);
        logger.request_start(1, 1, body.as_bytes(), "stub", "m", "http://x/v1");
        // The secret in the response alters
        // request_end's sidecar; in a retrieval
        // result, the retrieval event's.
        assert!(logger.request_end(RequestEnd {
            turn_id: 1,
            request_id: 1,
            outcome: "completed",
            status: Some(200),
            duration_ms: 42,
            time_to_first_token_ms: Some(7),
            usage: Some(serde_json::json!({"prompt_tokens": 10, "completion_tokens": 4})),
            error: None,
            response: Some(ResponseData {
                content: format!("the key is {secret}"),
                reasoning: String::new(),
                need_line: Some("NEED: lines 1-2".into()),
                partial: false,
            }),
        }));
        logger.retrieval(
            1,
            1,
            1,
            "lines",
            "1-2",
            Some("NEED: lines 1-2"),
            &format!("fetched {secret} text"),
            2,
            3,
        );
        logger.turn_end(1, "answered");
        logger.session_end();

        let events = read_events(&dir);
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            [
                "turn_start",
                "request_start",
                "request_end",
                "retrieval",
                "turn_end",
                "session_end"
            ]
        );
        // Still scrubbed inline — and now counted.
        assert_eq!(events[0]["question"], "what about [redacted]?");
        assert_eq!(events[0]["redactions"], 1, "the question's secret: {}", events[0]);
        assert_eq!(events[1]["redacted"], true, "body sidecar altered: {}", events[1]);
        assert_eq!(events[2]["redacted"], true, "response sidecar altered: {}", events[2]);
        assert_eq!(events[3]["redacted"], true, "retrieval sidecar altered: {}", events[3]);
        // The secret travelled in no event line of its
        // own here, so none of these three gained a
        // `redactions` count…
        for e in &events[1..4] {
            assert!(e.get("redactions").is_none(), "payload mark only: {e}");
        }
        // …and the events that carried no secret at
        // all gained no marker of either kind.
        for e in &events[4..] {
            assert!(e.get("redacted").is_none(), "unmarked: {e}");
            assert!(e.get("redactions").is_none(), "uncounted: {e}");
        }
    }

    #[test]
    fn no_secret_run_has_no_redaction_marks() {
        // A secret is registered but never appears:
        // every event must be exactly what the logger
        // wrote before marking existed — no `redacted`,
        // no `redactions`, anywhere.
        let (logger, dir, _guard) = temp_logger(Some("sk-never-appears"));
        let target = TargetInfo {
            kind: "section",
            ranges: vec![(1, 3)],
            breadcrumb: "x.rs › fn a".into(),
        };
        logger.session_start(serde_json::json!({"provider": "stub"}));
        logger.turn_start(1, "a clean question?", &target, serde_json::Value::Null);
        logger.request_start(1, 1, br#"{"model":"m"}"#, "stub", "m", "http://x/v1");
        assert!(logger.request_end(RequestEnd {
            turn_id: 1,
            request_id: 1,
            outcome: "completed",
            status: Some(200),
            duration_ms: 5,
            time_to_first_token_ms: Some(1),
            usage: Some(serde_json::json!({"prompt_tokens": 3, "completion_tokens": 2})),
            error: None,
            response: Some(ResponseData {
                content: "clean answer".into(),
                reasoning: String::new(),
                need_line: None,
                partial: false,
            }),
        }));
        logger.retrieval(1, 1, 1, "lines", "1-2", Some("NEED: lines 1-2"), "clean text", 1, 1);
        logger.turn_end(1, "answered");
        logger.session_end();
        let events = read_events(&dir);
        assert_eq!(events.len(), 7);
        for e in &events {
            assert!(e.get("redacted").is_none(), "no payload mark: {e}");
            assert!(e.get("redactions").is_none(), "no line count: {e}");
        }
    }

    #[test]
    fn late_request_end_amends_the_finalized_turn() {
        let (logger, dir, _guard) = temp_logger(None);
        let target = TargetInfo {
            kind: "section",
            ranges: vec![(1, 3)],
            breadcrumb: "x.rs › fn a".into(),
        };
        logger.turn_start(1, "q?", &target, serde_json::Value::Null);
        logger.request_start(1, 1, b"{}", "stub", "m", "http://x/v1");
        assert!(logger.request_end(RequestEnd {
            turn_id: 1,
            request_id: 1,
            outcome: "completed",
            status: Some(200),
            duration_ms: 10,
            time_to_first_token_ms: Some(2),
            usage: Some(serde_json::json!({"prompt_tokens": 10, "completion_tokens": 4})),
            error: None,
            response: None,
        }));
        // The conversation is cleared mid-stream: the
        // turn ends with only request 1 accounted.
        logger.turn_end(1, "cancelled");
        // The in-flight worker's end lands afterwards.
        logger.request_start(1, 2, b"{}", "stub", "m", "http://x/v1");
        assert!(logger.request_end(RequestEnd {
            turn_id: 1,
            request_id: 2,
            outcome: "cancelled",
            status: Some(200),
            duration_ms: 30,
            time_to_first_token_ms: Some(5),
            usage: Some(serde_json::json!({"prompt_tokens": 20, "completion_tokens": 6})),
            error: None,
            response: None,
        }));
        logger.session_end();

        let events = read_events(&dir);
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            [
                "turn_start",
                "request_start",
                "request_end",
                "turn_end",
                "request_start",
                "request_end",
                "turn_amend",
                "session_end"
            ]
        );
        // turn_end kept the totals as they stood when
        // it was written — append-only, not rewritten.
        assert_eq!(events[3]["requests"], 1);
        assert_eq!(events[3]["usage"]["input_tokens"], 10);
        // The amend carries the corrected cumulative
        // totals for the turn.
        let amend = &events[6];
        assert_eq!(amend["turn_id"], 1);
        assert_eq!(amend["reason"], "late_request_end");
        assert_eq!(amend["requests"], 2);
        assert_eq!(amend["need_rounds"], 0);
        assert_eq!(amend["usage"]["input_tokens"], 30);
        assert_eq!(amend["usage"]["output_tokens"], 10);
        // And the session totals include the late
        // request too.
        let end = &events[7];
        assert_eq!(end["requests"], 2);
        assert_eq!(end["usage"]["input_tokens"], 30);
        assert_eq!(end["usage"]["output_tokens"], 10);
    }

    #[test]
    fn repository_update_is_additive_seeded_and_deduplicated() {
        let (logger, dir, _guard) = temp_logger(None);
        let repo = serde_json::json!({
            "working_dir": "/tmp/r",
            "root": "/tmp/r",
            "name": "r",
            "branch": "main",
            "detached": false,
            "head": "0123456789abcdef0123456789abcdef01234567",
            "file_status": {
                "state": "clean", "staged": false, "unstaged": false,
                "index": null, "worktree": null
            }
        });
        let mut modified = repo.clone();
        modified["file_status"]["state"] = "modified".into();
        modified["file_status"]["unstaged"] = true.into();

        logger.session_start(serde_json::json!({
            "host": "test",
            "title": null,
            "repository": repo.clone()
        }));
        // Same value as session_start: no redundant update.
        logger.repository_update(Some(repo.clone()));
        // Change: exactly one update.
        logger.repository_update(Some(modified.clone()));
        logger.repository_update(Some(modified.clone()));
        // Transition out of a repository: explicit null, deduplicated.
        logger.repository_update(None);
        logger.repository_update(Some(serde_json::Value::Null));
        // Transition back in.
        logger.repository_update(Some(modified.clone()));

        let events = read_events(&dir);
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            [
                "session_start",
                "repository_update",
                "repository_update",
                "repository_update"
            ]
        );
        assert_eq!(events[0]["repository"], repo);
        assert!(events[0]["title"].is_null());
        assert_eq!(events[1]["repository"]["file_status"]["state"], "modified");
        assert!(events[2]["repository"].is_null());
        assert_eq!(events[3]["repository"], modified);
        // Repository metadata never overloads the title event.
        assert!(events.iter().all(|e| e["kind"] != "metadata_update"));
        // Every event carries the native session identity.
        for event in &events {
            assert_eq!(event["session_id"], logger.session_id());
        }
    }

    #[test]
    fn late_retrieval_amends_the_finalized_turn() {
        let (logger, dir, _guard) = temp_logger(None);
        let target = TargetInfo {
            kind: "section",
            ranges: vec![(1, 3)],
            breadcrumb: "x.rs › fn a".into(),
        };
        logger.turn_start(1, "q?", &target, serde_json::Value::Null);
        logger.request_start(1, 1, b"{}", "stub", "m", "http://x/v1");
        assert!(logger.request_end(RequestEnd {
            turn_id: 1,
            request_id: 1,
            outcome: "completed",
            status: Some(200),
            duration_ms: 10,
            time_to_first_token_ms: Some(2),
            usage: Some(serde_json::json!({"prompt_tokens": 10, "completion_tokens": 4})),
            error: None,
            response: Some(ResponseData {
                content: "NEED: lines 1-2".into(),
                reasoning: String::new(),
                need_line: Some("NEED: lines 1-2".into()),
                partial: false,
            }),
        }));
        logger.turn_end(1, "cancelled");
        // The fetch that was in flight when the
        // conversation was cleared lands late.
        logger.retrieval(
            1,
            1,
            1,
            "lines",
            "1-2",
            Some("NEED: lines 1-2"),
            "line one\nline two",
            2,
            4,
        );
        logger.session_end();

        let events = read_events(&dir);
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            [
                "turn_start",
                "request_start",
                "request_end",
                "turn_end",
                "retrieval",
                "turn_amend",
                "session_end"
            ]
        );
        assert_eq!(events[3]["need_rounds"], 0);
        let amend = &events[5];
        assert_eq!(amend["turn_id"], 1);
        assert_eq!(amend["reason"], "late_retrieval");
        assert_eq!(amend["requests"], 1);
        assert_eq!(amend["need_rounds"], 1);
        assert_eq!(amend["fetched_lines"], 2);
        assert_eq!(amend["fetched_bytes"], 17);
        let end = &events[6];
        assert_eq!(end["requests"], 1);
        assert_eq!(end["need_rounds"], 1);
    }

    #[test]
    fn execution_records_scrub_json_escapable_secrets_structurally() {
        let secret = "SECRET\"QUOTE\\SLASH\nNEWLINE\tTAB";
        let (logger, dir, _guard) = temp_logger(Some(secret));
        logger.execution_start(ExecutionStartRecord {
            turn_id: 1,
            execution_id: 1,
            origin_turn: 1,
            origin_request: 1,
            command: format!("echo {secret}"),
            dialect: "bash".to_string(),
            executable: "/bin/bash".to_string(),
            cwd: "/tmp".to_string(),
            timeout_s: 120,
            timeout_clamped: false,
            process_started: false,
        });
        let raw = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        assert!(raw.lines().count() == 1);
        let line = raw.lines().next().unwrap();
        for serialized in [
            secret.to_string(),
            serde_json::to_string(secret).unwrap().trim_matches('"').to_string(),
        ] {
            assert!(
                !line.contains(&serialized),
                "escaped secret leaked in raw line: {line}"
            );
        }
        let record: serde_json::Value = serde_json::from_str(line).expect("valid JSON record");
        assert_eq!(record["kind"], "execution_start");
        assert_eq!(record["execution_id"], 1);
        assert_eq!(record["timeout_clamped"], false);
        assert_eq!(record["command"], "echo [redacted]");
        assert!(record["redactions"].as_u64().unwrap_or(0) >= 1);
        // Payload escaped-form scrubbing: a secret with JSON-escaped
        // characters inside a serialized request body is scrubbed too.
        logger.request_start(
            1,
            1,
            format!(
                "{{\"model\":\"m\",\"note\":{}}}",
                serde_json::to_string(secret).unwrap()
            )
            .as_bytes(),
            "stub",
            "m",
            "http://x/v1",
        );
        let sidecar = std::fs::read_to_string(dir.join("payloads/t1-r1-request.json")).unwrap();
        assert!(!sidecar.contains(secret), "raw secret in payload: {sidecar}");
        let escaped = serde_json::to_string(secret).unwrap();
        let escaped_inner = escaped.trim_matches('"');
        assert!(
            !sidecar.contains(escaped_inner),
            "escaped secret in payload: {sidecar}"
        );
        assert!(sidecar.contains("[redacted]"), "{sidecar}");
    }

    #[test]
    fn short_secrets_are_protected_and_cannot_corrupt_records() {
        // Non-empty secrets of 1..4 characters all scrub string values;
        // empty values are the only ignored input. Structural JSON
        // (kinds, field names, numbers, booleans) is never rewritten.
        for secret in ["", "z", "qz", "wqz", "vwqz"] {
            let (logger, dir, _guard) = temp_logger(Some(secret));
            logger.session_start(serde_json::json!({"host": "short"}));
            let command = if secret.is_empty() {
                "echo hello".to_string()
            } else {
                format!("echo value-{secret}-end")
            };
            logger.execution_start(ExecutionStartRecord {
                turn_id: 1,
                execution_id: 7,
                origin_turn: 1,
                origin_request: 1,
                command: command.clone(),
                dialect: "bash".to_string(),
                executable: "/bin/bash".to_string(),
                cwd: "/tmp".to_string(),
                timeout_s: 120,
                timeout_clamped: false,
                process_started: false,
            });
            let raw = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
            let events: Vec<serde_json::Value> = raw
                .lines()
                .map(|l| serde_json::from_str(l).expect("short secret must not corrupt JSON"))
                .collect();
            let start = events
                .iter()
                .find(|e| e["kind"] == "execution_start")
                .expect("execution_start record");
            assert_eq!(start["timeout_clamped"], false);
            assert_eq!(start["execution_id"], 7);
            assert_eq!(start["kind"], "execution_start");
            if secret.is_empty() {
                assert_eq!(start["command"], "echo hello");
            } else {
                let command = start["command"].as_str().unwrap();
                assert!(
                    !command.contains(secret),
                    "short secret {secret:?} not scrubbed: {command}"
                );
                assert!(command.contains("[redacted]"), "{command}");
            }
            }
    }

    #[test]
    fn sidecar_scrub_is_structural_for_json_literals_and_keys() {
        // Secrets equal to JSON literals, numbers or field names must
        // not corrupt the payload: the JSON stays valid and structural
        // metadata is preserved.
        for secret in ["true", "false", "null", "1234", "model", "content"] {
            let (logger, dir, _guard) = temp_logger(Some(secret));
            let body = serde_json::json!({
                "model": "stub/model",
                "messages": [{"role": "user", "content": "hello"}],
                "stream": true,
                "other": false,
                "z": null,
                "n": 1234,
                "text": format!("has {secret} inside")
            });
            logger.request_start(1, 1, body.to_string().as_bytes(), "p", "m", "http://x");
            let sidecar =
                std::fs::read_to_string(dir.join("payloads/t1-r1-request.json")).unwrap();
            let parsed: serde_json::Value =
                serde_json::from_str(&sidecar).expect("sidecar must stay valid JSON");
            assert_eq!(parsed["stream"], true);
            assert_eq!(parsed["other"], false);
            assert_eq!(parsed["z"], serde_json::Value::Null);
            assert_eq!(parsed["n"], 1234);
            assert!(parsed["model"].is_string(), "key preserved: {sidecar}");
            assert!(parsed["messages"][0]["content"].is_string(), "{sidecar}");
            assert!(
                !parsed["text"].as_str().unwrap().contains(secret),
                "string value not scrubbed: {sidecar}"
            );
            assert_eq!(parsed["text"], "has [redacted] inside");
            // Event line stays valid JSON too.
            let event_lines = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
            for line in event_lines.lines().filter(|l| !l.trim().is_empty()) {
                serde_json::from_str::<serde_json::Value>(line).expect("valid event line");
            }
            }
        // A \u-escaped secret decodes before structural scrubbing.
        let (logger, dir, _guard) = temp_logger(Some("SECRET_TOKEN_99"));
        logger.request_start(
            1,
            1,
            br#"{"content":"\u0053ECRET_TOKEN_99"}"#,
            "p",
            "m",
            "http://x",
        );
        let sidecar = std::fs::read_to_string(dir.join("payloads/t1-r1-request.json")).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&sidecar).unwrap();
        assert_eq!(parsed["content"], "[redacted]");
        // Plain-text retrieval sidecar uses the text-redaction path.
        let (logger, dir, _guard) = temp_logger(Some("PLAIN_SECRET_X"));
        logger.retrieval(
            1,
            1,
            1,
            "lines",
            "1-2",
            None,
            "line one PLAIN_SECRET_X line two",
            2,
            3,
        );
        let text = std::fs::read_to_string(dir.join("payloads/t1-ret1-result.txt")).unwrap();
        assert!(!text.contains("PLAIN_SECRET_X"), "{text}");
        assert!(text.contains("[redacted]"), "{text}");
    }

    fn run_streaming(secrets: &[String], chunks: &[&str]) -> (String, usize) {
        let mut redactor = StreamingRedactor::new(secrets);
        let mut out = String::new();
        let mut count = 0;
        for chunk in chunks {
            let (clean, n) = redactor.feed(chunk);
            out.push_str(&clean);
            count += n;
        }
        let (clean, n) = redactor.finish();
        out.push_str(&clean);
        count += n;
        (out, count)
    }

    fn split_streaming(secrets: &[String], input: &str, split: usize) -> (String, usize) {
        let mut redactor = StreamingRedactor::new(secrets);
        let (a, n1) = redactor.feed(&input[..split]);
        let (b, n2) = redactor.feed(&input[split..]);
        let (c, n3) = redactor.finish();
        (format!("{a}{b}{c}"), n1 + n2 + n3)
    }

    #[test]
    fn streaming_redaction_is_chunk_independent_with_prefix_overlapping_secrets() {
        // (secrets, input, explicitly specified expected output)
        let cases: Vec<(Vec<&str>, &str, &str)> = vec![
            (vec!["a", "abcd"], "abcd", "[redacted]"),
            (vec!["abcd", "a"], "abcd", "[redacted]"),
            (vec!["ab", "abcd"], "xx abcd yy", "xx [redacted] yy"),
            (
                vec!["a", "ab", "abc", "abcd"],
                "abcd abc ab a",
                "[redacted] [redacted] [redacted] [redacted]",
            ),
            (vec!["abc", "bcd"], "abcd", "[redacted]d"),
            (vec!["aa"], "aaaaa", "[redacted][redacted]a"),
            (vec!["a", "abcd"], "abcd abcd abcd", "[redacted] [redacted] [redacted]"),
            // Incomplete longer match at end of stream resolves to the
            // shorter registered secret.
            (vec!["a", "abcd"], "xx ab", "xx [redacted]b"),
            (vec!["ab", "abcd"], "xx ab", "xx [redacted]"),
            // Multibyte secrets, including prefix overlap and splits.
            (vec!["é", "aé"], "aéx", "[redacted]x"),
            (vec!["é", "éé"], "ééx", "[redacted]x"),
            (vec!["€x", "a€x"], "a€x b€x", "[redacted] b[redacted]"),
        ];
        for (secret_refs, input, expected) in &cases {
            let input: &str = input;
            let list: Vec<String> = secret_refs.iter().map(|s| s.to_string()).collect();
            let normalized = normalize_secrets(&list);
            let (whole, whole_n) = redact_with(&normalized, input);
            assert_eq!(&whole, expected, "whole reference for {input:?}");
            let single = run_streaming(&list, &[input]);
            assert_eq!(single, (expected.to_string(), whole_n), "single feed {input:?}");
            // Every possible split point (char boundaries only).
            for (idx, _) in input.char_indices().skip(1) {
                let split = split_streaming(&list, input, idx);
                assert_eq!(split, single, "split {idx} of {input:?}");
            }
            // Single-character chunks.
            let chars: Vec<&str> = input.char_indices().map(|(i, c)| &input[i..i + c.len_utf8()]).collect();
            let per_char = run_streaming(&list, &chars);
            assert_eq!(per_char, single, "char chunks of {input:?}");
            // Irregular chunk sizes (including chunks shorter than a
            // held prefix).
            for size in [1usize, 2, 3, 5] {
                let mut pieces = Vec::new();
                let mut rest = input;
                while !rest.is_empty() {
                    let mut cut = 0;
                    for (i, c) in rest.char_indices() {
                        if i >= size && i > cut {
                            break;
                        }
                        cut = i + c.len_utf8();
                    }
                    pieces.push(&rest[..cut]);
                    rest = &rest[cut..];
                }
                let chunked = run_streaming(&list, &pieces);
                assert_eq!(chunked, single, "chunk size {size} of {input:?}");
            }
        }
    }

    #[test]
    fn plain_text_retrieval_scalars_always_take_the_text_redaction_path() {
        for secret in ["true", "false", "null", "1234"] {
            let payloads = [
                secret.to_string(),
                format!(" {secret} "),
                format!("  {secret}\n"),
                format!("\"{secret}\""),
                format!("[\"{secret}\",\"other\"]"),
                format!("{{\"k\": \"{secret}\"}}"),
            ];
            for (i, payload) in payloads.iter().enumerate() {
                let (logger, dir, _guard) = temp_logger(Some(secret));
                logger.retrieval(1, 1, 1, "lines", "1", None, payload, 1, 0);
                let sidecar =
                    std::fs::read_to_string(dir.join("payloads/t1-ret1-result.txt")).unwrap();
                assert!(
                    !sidecar.contains(secret),
                    "plain-text retrieval payload {payload:?} leaked secret {secret:?} (case {i})"
                );
                assert!(sidecar.contains("[redacted]"), "{sidecar}");
                let events = read_events(&dir);
                let ret = events
                    .iter()
                    .find(|e| e["kind"] == "retrieval")
                    .expect("retrieval record");
                assert_eq!(ret["redacted"], true, "{ret}");
                    }
        }
        // Genuine structured JSON keeps structure, keys, booleans,
        // numbers and validity while scrubbing string values.
        for secret in ["true", "false", "null", "1234"] {
            let (logger, dir, _guard) = temp_logger(Some(secret));
            let body = serde_json::json!({
                "model": "m",
                "stream": true,
                "other": false,
                "z": null,
                "n": 1234,
                "text": format!("value {secret} end")
            });
            logger.request_start(1, 1, body.to_string().as_bytes(), "p", "m", "http://x");
            let sidecar =
                std::fs::read_to_string(dir.join("payloads/t1-r1-request.json")).unwrap();
            let parsed: serde_json::Value =
                serde_json::from_str(&sidecar).expect("structured payload stays valid JSON");
            assert_eq!(parsed["stream"], true);
            assert_eq!(parsed["other"], false);
            assert_eq!(parsed["z"], serde_json::Value::Null);
            assert_eq!(parsed["n"], 1234);
            assert_eq!(parsed["model"], "m");
            assert_eq!(parsed["text"], "value [redacted] end");
            }
        // A payload declared structured JSON that cannot be parsed is
        // omitted rather than written unsanitised.
        let (logger, dir, _guard) = temp_logger(Some("SECRET_TOKEN_99"));
        let broken = b"{\"content\":\"SECRET_TOKEN_99\"";
        logger.request_start(1, 1, broken, "p", "m", "http://x");
        assert!(
            !dir.join("payloads/t1-r1-request.json").exists(),
            "malformed structured payload must be omitted"
        );
        let events = read_events(&dir);
        let req = events
            .iter()
            .find(|e| e["kind"] == "request_start")
            .expect("request_start record");
        assert!(req["payload"].is_null(), "{req}");
        let all = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        assert!(!all.contains("SECRET_TOKEN_99"), "secret leaked: {all}");
    }
}
