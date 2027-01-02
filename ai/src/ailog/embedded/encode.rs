//! Two passes over borrowed evidence. Only the second pass owns data,
//! and it cannot grow the reserved allocation.
use super::*;
use serde_json::ser::Formatter;
use serde_json::Value;
type Result<T = ()> = io::Result<T>;
const BAD: io::ErrorKind = io::ErrorKind::InvalidData;

pub(super) struct Snapshot {
    pub revision: u64,
    patterns: Vec<String>,
}

impl Snapshot {
    pub fn title(&self, title: Option<&str>) -> Result<[u8; 32]> {
        let mut hash = Hash(Sha256::new());
        Encoder::new(&mut hash, self).nullable(title.filter(|s| !s.is_empty()))?;
        Ok(hash.0.finish())
    }
    pub fn repository(&self, v: Option<&Value>) -> Result<[u8; 32]> {
        let mut hash = Hash(Sha256::new());
        Encoder::new(&mut hash, self).json(v.unwrap_or(&Value::Null), 0)?;
        Ok(hash.0.finish())
    }
    // Two concurrent encoders, each with at most 32 KiB including
    // both raw and JSON-escaped spellings and the vector indices.
    pub fn get(set: &SecretSet) -> Option<Self> {
        let state = set.inner.lock().ok()?;
        let mut left = (32usize * 1024)
            .checked_sub(state.secrets.len().checked_mul(2 * size_of::<String>())?)?;
        let mut patterns = Vec::new();
        patterns.try_reserve_exact(state.secrets.len() * 2).ok()?;
        for raw in &state.secrets {
            left = left.checked_sub(raw.len().checked_mul(7)?.checked_add(2)?)?;
            patterns.push(raw.clone());
        }
        let revision = state.revision;
        drop(state);
        for i in 0..patterns.len() {
            let raw = &patterns[i];
            let mut bytes = Vec::with_capacity(6 * raw.len() + 2);
            serde_json::to_writer(&mut bytes, raw).ok()?;
            if bytes.len() != raw.len() + 2 {
                bytes.pop();
                bytes.remove(0);
                patterns.push(String::from_utf8(bytes).ok()?);
            }
        }
        patterns.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
        Some(Self { revision, patterns })
    }
}

pub(super) struct Encoder<'a> {
    out: &'a mut dyn Write,
    secrets: &'a Snapshot,
    hits: usize,
    work: usize,
    input: usize,
    request: bool,
}

impl<'a> Encoder<'a> {
    fn new(out: &'a mut dyn Write, secrets: &'a Snapshot) -> Self {
        Self {
            out,
            secrets,
            hits: 0,
            work: 64 * MIB,
            input: 4 * MIB,
            request: false,
        }
    }
    fn consume(&mut self, n: usize) -> Result {
        self.input = self.input.checked_sub(n).ok_or(BAD)?;
        Ok(())
    }
    fn matching(&mut self, tail: &str) -> Result<usize> {
        for pat in &self.secrets.patterns {
            self.work = self.work.checked_sub(1).ok_or(BAD)?;
            if tail.as_bytes()[0] == pat.as_bytes()[0] {
                self.work = self.work.checked_sub(pat.len()).ok_or(BAD)?;
                if tail.starts_with(pat) {
                    return Ok(pat.len());
                }
            }
        }
        Ok(0)
    }
    fn string(&mut self, s: &str, json: bool) -> Result {
        self.consume(s.len())?;
        if json {
            self.out.write_all(b"\"")?
        }
        let mut rest = s;
        let mut pos = 0;
        while pos < rest.len() && !self.secrets.patterns.is_empty() {
            let n = self.matching(&rest[pos..])?;
            if n == 0 {
                pos += rest[pos..].chars().next().unwrap().len_utf8();
                continue;
            }
            fragment(self.out, &rest[..pos], json)?;
            self.out.write_all(b"[redacted]")?;
            self.hits = self.hits.saturating_add(1);
            rest = &rest[pos + n..];
            pos = 0;
        }
        fragment(self.out, rest, json)?;
        if json {
            self.out.write_all(b"\"")?
        }
        Ok(())
    }
    pub fn field(&mut self, key: &str, value: impl serde::Serialize) -> Result {
        write!(self.out, ",\"{key}\":")?;
        serde_json::to_writer(&mut self.out, &value)?;
        Ok(())
    }
    pub fn text(&mut self, key: &str, value: &str) -> Result {
        write!(self.out, ",\"{key}\":")?;
        self.string(value, true)
    }
    pub fn optional(&mut self, key: &str, value: Option<&str>) -> Result {
        match value {
            Some(s) => self.text(key, s),
            None => self.field(key, ()),
        }
    }
    pub fn raw(&mut self, bytes: &'static [u8]) -> Result {
        self.out.write_all(bytes)
    }
    pub fn value(&mut self, key: &str, v: &Value) -> Result {
        write!(self.out, ",\"{key}\":")?;
        self.json(v, 0)
    }
    pub fn members(&mut self, v: &Value, depth: usize) -> Result {
        let mut comma = depth == 0;
        for (key, value) in v.as_object().ok_or(BAD)? {
            self.consume(key.len())?;
            if ["headers", "authorization", "env", "environment", "api_key"]
                .iter()
                .any(|k| key.eq_ignore_ascii_case(k))
            {
                return Err(BAD.into());
            }
            if depth == 0
                && matches!(
                    key.as_str(),
                    "ts" | "session_id"
                        | "kind"
                        | "redactions"
                        | "record_seq"
                        | "recording_incomplete"
                        | "first_loss_seq"
                        | "log_errors"
                )
            {
                return Err(BAD.into());
            }
            if !schema_key(key) && !self.secrets.patterns.is_empty() {
                for (i, _) in key.char_indices() {
                    if self.matching(&key[i..])? != 0 {
                        return Err(BAD.into());
                    }
                }
            }
            if comma {
                self.raw(b",")?
            }
            comma = true;
            serde_json::to_writer(&mut self.out, key)?;
            self.raw(b":")?;
            if self.request
                && depth == 4
                && key == "role"
                && matches!(value.as_str(), Some("system" | "user" | "assistant" | "tool"))
            {
                serde_json::to_writer(&mut self.out, value)?;
            } else if key == "arguments" && value.as_str().is_some_and(|text| {
                withhold_arguments(text, &self.secrets.patterns)
            }) {
                self.consume(value.as_str().unwrap().len())?;
                self.hits = self.hits.saturating_add(1);
                self.raw(br#""[redacted]""#)?;
            } else {
                self.json(value, depth + 1)?;
            }
        }
        Ok(())
    }
    fn json(&mut self, v: &Value, depth: usize) -> Result {
        self.consume(1)?;
        if depth > 32 {
            return Err(BAD.into());
        }
        match v {
            Value::String(s) => self.string(s, true),
            Value::Array(items) => {
                self.raw(b"[")?;
                for (i, item) in items.iter().enumerate() {
                    if i != 0 {
                        self.raw(b",")?
                    }
                    self.json(item, depth + 1)?;
                }
                self.raw(b"]")
            }
            Value::Object(_) => {
                self.raw(b"{")?;
                self.members(v, depth + 1)?;
                self.raw(b"}")
            }
            _ => Ok(serde_json::to_writer(&mut self.out, v)?),
        }
    }
    pub fn rendered(&mut self, value: &str) -> Result {
        self.consume(value.len())?;
        self.out.write_all(b",\"observation\":\"")?;
        fragment(self.out, value, true)?;
        self.out.write_all(b"\"")
    }
    pub fn prompt_hash(&mut self, s: &str) -> Result {
        let mut hash = Hash(Sha256::new());
        let mut projection = Encoder::new(&mut hash, self.secrets);
        projection.string(s, false)?;
        self.hits += projection.hits;
        self.field("system_prompt_extra_sha256", hex(hash.0.finish()))
    }
}

struct Hash(Sha256);
impl Write for Hash {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        self.0.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> Result {
        Ok(())
    }
}
fn hex(bytes: [u8; 32]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(64);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn schema_key(s: &str) -> bool {
    matches!(
        s,
        "model"
            | "messages"
            | "role"
            | "content"
            | "stream"
            | "stream_options"
            | "include_usage"
            | "provider"
            | "profile"
            | "profile_source"
            | "base_url"
            | "gev_version"
            | "api_key_env"
            | "auth"
            | "key_present"
            | "system_prompt_extra"
            | "system_prompt_extra_chars"
            | "context_policy"
            | "request_params"
            | "soft_cap_tokens"
            | "log_dir"
            | "host"
            | "file"
            | "title"
            | "repository"
            | "capabilities"
            | "shell"
            | "user_prompt_applied"
            | "host_prompt_kind"
            | "input_tokens"
            | "output_tokens"
            | "prompt_tokens"
            | "completion_tokens"
            | "total_tokens"
            | "cost"
            | "reasoning_tokens"
            | "completion_tokens_details"
            | "prompt_tokens_details"
            | "cached_tokens"
            | "temperature"
            | "max_tokens"
            | "top_p"
            | "tools" | "tool_calls" | "tool_call_id" | "tool_choice"
            | "function" | "type" | "id" | "name" | "arguments" | "description"
            | "parameters" | "properties" | "command" | "cwd" | "timeout_s"
            | "minimum" | "required" | "additionalProperties"
            | "native" | "protocol" | "finish_reason" | "reasoning" | "reasoning_content"
            | "reasoning_details" | "partial" | "message_index"
            | "turn_id" | "request_id" | "origin_turn" | "origin_request"
            | "ordinal" | "provider_index" | "provider_call_id" | "invocation_id"
            | "execution_id" | "status" | "slot_count" | "error_kind" | "raw_omitted"
            | "batch_id" | "files" | "classification" | "added_lines"
            | "removed_lines" | "binary" | "source" | "shell_segment_ordinal"
            | "write_ordinal" | "supplied_path" | "resolved_path" | "replacement_count"
            | "before_bytes" | "after_bytes" | "before_sha256" | "after_sha256"
            | "before_lines" | "after_lines" | "before_exists" | "file_index"
            | "batch_edit" | "create_edit" | "index" | "replacements" | "phase" | "cleanup_failed"
            | "range_edit" | "op" | "source_path" | "source_start" | "source_end"
            | "destination_path" | "destination_before" | "result" | "start" | "end" | "fingerprint"
            | "line_count" | "byte_count" | "failure" | "source_search" | "correction_offered"
            | "tool"
            | "artifact_status" | "artifact" | "path" | "persisted_bytes"
            | "persisted_lines" | "available_start_line" | "available_end_line"
            | "last_line_partial" | "omitted_start_line" | "omitted_end_line"
            | "omitted_bytes" | "omitted_lines" | "total_bytes" | "total_lines"
            | "segment" | "first_round" | "last_round" | "bytes" | "error" | "text"
            | "removed_bytes" | "segments_collapsed" | "bytes_shortened" | "reason"
    )
}

// serde_json's string formatter writes the quotes itself. Suppress only
// those delimiters so adjacent clean runs need no intermediate String.
struct Fragment;
impl Formatter for Fragment {
    fn begin_string<W: ?Sized + Write>(&mut self, _: &mut W) -> Result {
        Ok(())
    }
    fn end_string<W: ?Sized + Write>(&mut self, _: &mut W) -> Result {
        Ok(())
    }
}
fn fragment(mut out: &mut dyn Write, s: &str, json: bool) -> Result {
    if !json {
        return out.write_all(s.as_bytes());
    }
    serde::Serialize::serialize(
        s,
        &mut serde_json::Serializer::with_formatter(&mut out, Fragment),
    )?;
    Ok(())
}

pub(super) enum Payload<'a> {
    Request(&'a Value, &'a [u8]),
    Response(&'a str, &'a str, bool, Option<&'a NativeResponseRecord>, Option<&'a Narration>),
    Wire(&'a [u8]),
    Diff(Option<&'a str>),
}

impl Payload<'_> {
    fn omission(&self, snapshot: &Snapshot) -> Option<&'static str> {
        if let Self::Diff(text) = self {
            if text.is_none_or(|text| text.len() > crate::edit::DIFF_LIMIT) {
                return Some("omitted_size");
            }
            // Diff prefixes and newline normalization can split credentials
            // that span lines. Withhold the sidecar when literal scrubbing
            // cannot cover those transformations.
            if snapshot.patterns.iter().any(|secret| secret.contains(['\r', '\n'])) {
                return Some("unsafe_to_scrub");
            }
        }
        None
    }

    fn project(&self, e: &mut Encoder) -> Result {
        match self {
            Self::Diff(Some(text)) => e.string(text, false),
            Self::Diff(None) => Err(BAD.into()),
            Self::Request(v, wire) => {
                e.request = true;
                if wire.len() > 3 * MIB {
                    return Err(BAD.into());
                }
                e.json(v, 0)
            }
            Self::Response(content, reasoning, partial, native, narration) => {
                e.raw(b"{\"content\":")?;
                e.string(content, true)?;
                let content_redacted = e.hits != 0;
                let before = e.hits;
                e.text("reasoning", reasoning)?;
                let reasoning_redacted = e.hits != before;
                e.field("partial", partial)?;
                if let Some(native) = native {
                    e.value("native", &native.payload)?;
                }
                if let Some(narration) = narration {
                    let before = e.hits;
                    if !narration.detail_text().is_empty() {
                        e.text("reasoning_detail_text", narration.detail_text())?;
                    }
                    e.field("narration", narration.record(
                        [content.len(), reasoning.len()],
                        [content_redacted, reasoning_redacted, e.hits != before],
                        native.is_some_and(NativeResponseRecord::has_calls),
                    ))?;
                }
                e.raw(b"}")
            }
            // Byte-only compatibility API. Limit both bytes and container
            // fanout before parsing, inside the two-encoder admission limit.
            // Noncanonical input (including duplicate keys) is omitted.
            Self::Wire(wire) => {
                e.request = true;
                if wire.len() > 1024
                    || wire
                        .iter()
                        .filter(|b| matches!(b, b'{' | b'[' | b','))
                        .count()
                        > 32
                {
                    return Err(BAD.into());
                }
                let value: Value = serde_json::from_slice(wire)?;
                if !value.is_object() || serde_json::to_vec(&value)? != *wire {
                    return Err(BAD.into());
                }
                e.json(&value, 0)
            }
        }
    }
}

pub(super) struct Event<'a> {
    pub session: &'a str,
    pub kind: &'static str,
    pub class: Class,
    pub side: Option<(&'a str, Payload<'a>)>,
}

impl Event<'_> {
    pub fn prepare(
        &self,
        ledger: &Credits,
        snapshot: &Snapshot,
        fields: &impl Fn(&mut Encoder, bool) -> Result,
    ) -> Option<(Unit, bool)> {
        let stamp = rfc3339_utc(SystemTime::now());
        let header = format!(
            "{{\"ts\":\"{stamp}\",\"session_id\":\"{}\",\"kind\":\"{}\"",
            self.session, self.kind
        );
        let prefix = |w: &mut dyn Write, reduced| -> Result<usize> {
            w.write_all(header.as_bytes())?;
            let mut e = Encoder::new(w, snapshot);
            fields(&mut e, reduced)?;
            Ok(e.hits)
        };
        let key = if self.kind == "request_end" {
            "response"
        } else {
            "payload"
        };
        let is_diff = matches!(self.side, Some((_, Payload::Diff(_))));
        let mut omitted = None;
        let mut payload = None;
        if let Some((name, body)) = &self.side {
            let mut n = if is_diff {
                Counter(0, crate::edit::DIFF_LIMIT)
            } else {
                Counter::default()
            };
            let mut e = Encoder::new(&mut n, snapshot);
            omitted = body.omission(snapshot);
            if omitted.is_none() {
                match body.project(&mut e) {
                    Ok(()) => {
                        let hits = e.hits;
                        let len = match body {
                            Payload::Request(_, wire) | Payload::Wire(wire) if hits == 0 => wire.len(),
                            _ => n.0,
                        };
                        payload = Some((*name, body, len, hits));
                    }
                    Err(error) if is_diff => omitted = Some(diff_projection_failure(error)),
                    Err(_) => {}
                }
            }
        }
        for reduced in [false, true] {
            let mut count = Counter::default();
            let Ok(hits) = prefix(&mut count, reduced) else {
                continue;
            };
            // Covers both tails, digest, generated path, flags, counts and LF.
            let base = count.0.checked_add(if self.kind == "turn_end" {
                1024
            } else if self.side.is_some() {
                512
            } else {
                64
            })?;
            if let Some((name, body, len, changes)) = payload {
                if let Some(mut u) = Unit::new(
                    ledger,
                    self.class,
                    base.checked_add(len)?.checked_add(name.len())?,
                ) {
                    u.write_all(name.as_bytes()).ok()?;
                    u.name = name.len();
                    match body {
                        Payload::Request(_, wire) | Payload::Wire(wire) if changes == 0 => {
                            u.write_all(wire).ok()?
                        }
                        _ => body.project(&mut Encoder::new(&mut u, snapshot)).ok()?,
                    }
                    u.payload = u.data.len();
                    prefix(&mut u, reduced).ok()?;
                    u.success = u.data.len();
                    write!(u, ",\"{key}\":\"payloads/{name}\"").ok()?;
                    if is_diff {
                        u.write_all(b",\"diff_status\":\"stored\"").ok()?;
                    }
                    if changes > 0 {
                        u.write_all(b",\"redacted\":true").ok()?
                    }
                    if let Payload::Request(_, wire) | Payload::Wire(wire) = body {
                        let digest = sha256_hex(&u.data[u.name..u.payload]);
                        write!(u, ",\"sha256\":\"{digest}\"").ok()?;
                        if changes > 0 {
                            u.write_all(b",\"sha256_basis\":\"stored_payload\"").ok()?
                        }
                        if len != wire.len() {
                            write!(u, ",\"stored_bytes\":{len}").ok()?
                        }
                    }
                    finish(&mut u, hits.saturating_add(changes)).ok()?;
                    u.failure = u.data.len();
                    write!(u, ",\"{key}\":null,\"payload_omitted\":\"storage\",\"payload_status\":\"write_failure\"").ok()?;
                    if is_diff {
                        u.write_all(b",\"diff_status\":\"write_failure\"").ok()?;
                    }
                    finish(&mut u, hits).ok()?;
                    return Some((u, reduced));
                }
            }
            if let Some(mut u) = Unit::new(ledger, self.class, base) {
                prefix(&mut u, reduced).ok()?;
                if self.side.is_some() {
                    u.omitted = true;
                    let cause = omitted.unwrap_or_else(|| match payload {
                        None => "unsafe_or_oversized",
                        Some((_, _, len, _)) if len + base > 3 * MIB => "omitted_size",
                        _ => "queue_pressure",
                    });
                    write!(u, ",\"{key}\":null,\"payload_omitted\":\"unavailable\",\"payload_status\":\"{cause}\"").ok()?;
                    if is_diff {
                        write!(u, ",\"diff_status\":\"{cause}\"").ok()?;
                    }
                }
                finish(&mut u, hits).ok()?;
                u.failure = u.data.len();
                return Some((u, reduced || self.side.is_some()));
            }
        }
        None
    }
}
fn diff_projection_failure(error: io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::FileTooLarge {
        "omitted_size"
    } else {
        "unsafe_to_scrub"
    }
}

pub(in crate::ailog) fn scrub_diff(
    secrets: &SecretSet,
    text: Option<&str>,
) -> std::result::Result<(Vec<u8>, usize), &'static str> {
    let body = Payload::Diff(text);
    if text.is_none() {
        return Err("omitted_size");
    }
    let snapshot = Snapshot::get(secrets).ok_or("unsafe_to_scrub")?;
    if let Some(cause) = body.omission(&snapshot) {
        return Err(cause);
    }
    let mut count = Counter(0, crate::edit::DIFF_LIMIT);
    let mut e = Encoder::new(&mut count, &snapshot);
    body.project(&mut e).map_err(diff_projection_failure)?;
    let hits = e.hits;
    let mut bytes = Vec::with_capacity(count.0);
    body.project(&mut Encoder::new(&mut bytes, &snapshot)).map_err(|_| "unsafe_to_scrub")?;
    Ok((bytes, hits))
}

fn finish(u: &mut Unit, hits: usize) -> Result {
    if hits > 0 {
        write!(u, ",\"redactions\":{hits}")?
    }
    u.write_all(b"}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diff_preserves_metadata_when_only_the_sidecar_exhausts_credits() {
        let ledger = Credits::default();
        let _held = Unit::new(&ledger, Class::Lifecycle, 4 * MIB - 2 * FOOTER - 1024).unwrap();
        let snapshot = Snapshot::get(&SecretSet::new()).unwrap();
        let diff = "x".repeat(2048);
        let event = Event {
            session: "id",
            kind: "edit_applied",
            class: Class::Lifecycle,
            side: Some(("edit.diff", Payload::Diff(Some(&diff)))),
        };
        let (unit, degraded) = event.prepare(&ledger, &snapshot, &|e, _| {
            e.field("write_ordinal", 1)
        }).unwrap();
        assert!(degraded);
        let row: Value = serde_json::from_slice(&unit.data).unwrap();
        assert_eq!(row["diff_status"], "queue_pressure");
        assert_eq!(row["write_ordinal"], 1);
        assert!(row["payload"].is_null());
    }

    #[test]
    fn scrub_both_alternatives_before_submission() {
        let set = SecretSet::new();
        set.add(Some("secret"));
        set.add(Some("secret\nkey"));
        let snap = Snapshot::get(&set).unwrap();
        let ledger = Credits::default();
        let body = serde_json::json!({"messages":[{"role":"user","content":"secret\nkey"}]});
        let wire = serde_json::to_vec(&body).unwrap();
        let event = Event {
            session: "id",
            kind: "request_start",
            class: Class::Ordinary,
            side: Some(("a.json", Payload::Request(&body, &wire))),
        };
        let (u, lost) = event
            .prepare(&ledger, &snap, &|e, _| e.text("model", r#"secret\nkey"#))
            .unwrap();
        assert!(!lost);
        let all = std::str::from_utf8(&u.data).unwrap();
        assert!(!all.contains("secret"));
        assert!(!all.contains(&sha256_hex(&wire)));
        assert!(!all.contains("[redacted]key"));
        let v: Value = serde_json::from_slice(&u.data[u.payload..u.failure]).unwrap();
        assert_eq!(v["redactions"], 2);
        assert_eq!(v["sha256_basis"], "stored_payload");
        assert_eq!(v["sha256"], sha256_hex(&u.data[u.name..u.payload]));
        let unsafe_key = serde_json::json!({"mysecret":42});
        assert!(event
            .prepare(&ledger, &snap, &|e, _| e.value("usage", &unsafe_key))
            .is_none());
        drop(u);
        assert_eq!(ledger.lock().unwrap().regular.bytes, 0);
    }
}
impl Encoder<'_> {
    pub fn nullable(&mut self, s: Option<&str>) -> Result {
        if let Some(s) = s {
            self.string(s, true)
        } else {
            self.raw(b"null")
        }
    }
    pub fn ranges(&mut self, r: &[(usize, usize)]) -> Result {
        Ok(serde_json::to_writer(&mut self.out, r)?)
    }
    pub fn tag(&mut self, k: &str, v: &str) -> Result {
        match v {
            "answered" | "completed" | "error" | "cancelled" | "refused"
            | "malformed" | "denied" | "lines" | "section" | "find" | "timeout" | "success"
            | "failed" | "bash" | "pwsh" | "complete" | "omitted" | "none" | "ok" | "exited"
            | "signalled" | "timed_out" | "spawn_failed" | "uncertain" | "truncated"
            | "survivors_possible" | "powershell" | "zsh" | "sh" | "available"
            | "partial_cap" | "partial_quota" | "partial_queue" | "partial_write"
            | "omitted_storage_unavailable" | "omitted_storage_failure"
            | "omitted_quota_exhausted" | "omitted_file_limit"
            | "omitted_write_deadline" | "omitted_cancelled"
            | "omitted_reference_unfit" => {
                self.field(k, v)
            }
            _ => self.text(k, v),
        }
    }
}
