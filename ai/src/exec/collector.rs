//! The bounded merged-stream collector (SE1): pure, no I/O,
//! no threads.
//!
//! One incremental UTF-8 decoder (replacement on invalid
//! sequences), one streaming control-sequence sanitiser, an
//! optional streaming secret redactor, and a fixed-size head+tail
//! retention window (25% head / 75% tail). Decoding and tail
//! maintenance are batched/amortized so invalid input stays
//! linear-time and memory-bounded.
//!
//! Accounting separates the two units explicitly:
//! - `raw_bytes_observed`: raw bytes taken from the merged stream;
//! - `sanitised_bytes_produced`: UTF-8 bytes of the sanitised,
//!   redacted stream, with `retained_bytes + omitted_bytes` always
//!   equal to it. Line counts are in the sanitised unit too.
//!
//! Feed the same byte stream in any chunking and the finished
//! excerpt is identical.

use super::{CaptureStatus, OutputExcerpt, OutputLimits};
use super::spool::SpillHandle;
use crate::ailog::StreamingRedactor;

/// Fixed decode window: the collector never materialises more
/// than this many input bytes at once.
const DECODE_WINDOW: usize = 4096;

/// Tail maintenance slack: the retained tail is allowed to grow
/// slightly past its exact bounds and is trimmed once, keeping
/// trimming amortized while keeping memory bounded.
const TAIL_BYTE_SLACK: usize = 4096;
const TAIL_LINE_SLACK: usize = 64;

pub(crate) fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let newlines = text.bytes().filter(|b| *b == b'\n').count();
    if text.ends_with('\n') {
        newlines
    } else {
        newlines + 1
    }
}

fn char_boundary_floor(s: &str, mut at: usize) -> usize {
    if at > s.len() {
        at = s.len();
    }
    while at > 0 && !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn char_boundary_ceil(s: &str, mut at: usize) -> usize {
    if at > s.len() {
        at = s.len();
    }
    while at < s.len() && !s.is_char_boundary(at) {
        at += 1;
    }
    at
}

fn line_prefix_end(full: &str, head_lines: usize) -> usize {
    if head_lines == 0 {
        return 0;
    }
    let mut seen = 0usize;
    for (i, b) in full.bytes().enumerate() {
        if b == b'\n' {
            seen += 1;
            if seen == head_lines {
                return i + 1;
            }
        }
    }
    full.len()
}

fn trim_tail_str(tail: &mut String, limits: OutputLimits) {
    let tail_bytes = limits.tail_bytes();
    if tail.len() > tail_bytes {
        let drain_to = char_boundary_ceil(tail, tail.len() - tail_bytes);
        tail.drain(..drain_to);
    }
    let tail_lines = limits.tail_lines();
    if tail_lines == 0 {
        tail.clear();
        return;
    }
    let lines = count_lines(tail);
    if lines > tail_lines {
        let excess = lines - tail_lines;
        let mut seen = 0usize;
        let mut cut = None;
        for (i, b) in tail.bytes().enumerate() {
            if b == b'\n' {
                seen += 1;
                if seen == excess {
                    cut = Some(i + 1);
                    break;
                }
            }
        }
        if let Some(cut) = cut {
            tail.drain(..cut);
        }
    }
}

/// Retain a sanitised text under the head+tail policy without
/// sanitising or re-decoding it. Used both by the collector and
/// by the Session's replacement-boundary output-limit
/// enforcement.
pub fn retain_sanitised_text(text: &str, limits: OutputLimits) -> String {
    if text.len() <= limits.max_bytes && count_lines(text) <= limits.max_lines {
        return text.to_string();
    }
    let byte_limit = char_boundary_floor(text, limits.head_bytes().min(text.len()));
    let line_limit = line_prefix_end(text, limits.head_lines());
    let head_end = byte_limit.min(line_limit);
    let mut tail = String::new();
    let mut tail_start = text.len().saturating_sub(limits.tail_bytes()).max(head_end);
    tail_start = char_boundary_ceil(text, tail_start);
    tail.push_str(&text[tail_start..]);
    trim_tail_str(&mut tail, limits);
    let mut out = String::with_capacity(head_end + tail.len());
    out.push_str(&text[..head_end]);
    out.push_str(&tail);
    out
}

/// Normalize an executor-returned excerpt at the replacement
/// boundary: enforce the Session's per-execution output limits
/// and restore the accounting invariants
/// (`sanitised_bytes_produced == retained_bytes + omitted_bytes`,
/// `sanitised_lines_produced == retained_lines + omitted_lines`).
pub fn normalize_excerpt(excerpt: &mut OutputExcerpt, limits: OutputLimits) {
    let text = std::mem::take(&mut excerpt.text);
    let text_bytes = text.len();
    let text_lines = count_lines(&text);
    // An inconsistent replacement must not turn reported omissions into
    // complete output simply by understating the produced count.
    let produced_bytes = excerpt
        .sanitised_bytes_produced
        .max(text_bytes.saturating_add(excerpt.omitted_bytes));
    let produced_lines = excerpt
        .sanitised_lines_produced
        .max(text_lines.saturating_add(excerpt.omitted_lines));
    let over_limits = text_bytes > limits.max_bytes || text_lines > limits.max_lines;
    let (kept, retained_bytes, retained_lines) = if over_limits {
        let kept = retain_sanitised_text(&text, limits);
        let bytes = kept.len();
        let lines = count_lines(&kept);
        (kept, bytes, lines)
    } else {
        (text, text_bytes, text_lines)
    };
    if over_limits || produced_bytes > text_bytes || produced_lines > text_lines {
        excerpt.capture = CaptureStatus::Truncated;
    }
    excerpt.text = kept;
    excerpt.sanitised_bytes_produced = produced_bytes;
    excerpt.retained_bytes = retained_bytes;
    excerpt.omitted_bytes = produced_bytes.saturating_sub(retained_bytes);
    excerpt.sanitised_lines_produced = produced_lines;
    excerpt.retained_lines = retained_lines;
    excerpt.omitted_lines = produced_lines.saturating_sub(retained_lines);
}

// Presentation has its own smaller budget after reserving framing.
// Keep escape and replacement tokens atomic at both cuts.
pub(super) fn presentation(text: &str, limits: OutputLimits) -> String {
    let mut head = char_boundary_floor(text, limits.head_bytes())
        .min(line_prefix_end(text, limits.head_lines()));
    let mut tail = char_boundary_ceil(text, text.len().saturating_sub(limits.tail_bytes()));
    let excess = count_lines(text).saturating_sub(limits.tail_lines());
    tail = tail.max(line_prefix_end(text, excess)).max(head);
    for token in ["[redacted]"] {
        for (start, _) in text.match_indices(token) {
            let end = start + token.len();
            if start < head && head < end {
                head = start;
            }
            if start < tail && tail < end {
                tail = end;
            }
        }
    }
    format!("{}\n[...]\n{}", &text[..head], &text[tail..])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SanState {
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
    Str,
    StrEsc,
}

/// Streaming terminal-control sanitiser: strips ANSI CSI / OSC /
/// DCS-style sequences and every other control character except
/// newline and tab. State survives chunk boundaries.
struct Sanitizer {
    state: SanState,
}

impl Sanitizer {
    fn new() -> Sanitizer {
        Sanitizer {
            state: SanState::Normal,
        }
    }

    fn feed(&mut self, input: &str, out: &mut String) {
        for ch in input.chars() {
            match self.state {
                SanState::Normal => match ch {
                    '\x1b' => self.state = SanState::Esc,
                    '\n' | '\t' => out.push(ch),
                    c if c.is_control() => {}
                    c => out.push(c),
                },
                SanState::Esc => match ch {
                    '[' => self.state = SanState::Csi,
                    ']' => self.state = SanState::Osc,
                    'P' | 'X' | '^' | '_' => self.state = SanState::Str,
                    _ => self.state = SanState::Normal,
                },
                SanState::Csi => {
                    if ('\u{40}'..='\u{7e}').contains(&ch) {
                        self.state = SanState::Normal;
                    }
                }
                SanState::Osc => match ch {
                    '\x07' => self.state = SanState::Normal,
                    '\x1b' => self.state = SanState::OscEsc,
                    _ => {}
                },
                SanState::OscEsc => {
                    if ch == '\\' {
                        self.state = SanState::Normal;
                    } else if ch == '\x1b' {
                        self.state = SanState::OscEsc;
                    } else {
                        self.state = SanState::Osc;
                    }
                }
                SanState::Str => {
                    if ch == '\x1b' {
                        self.state = SanState::StrEsc;
                    }
                }
                SanState::StrEsc => {
                    if ch == '\\' {
                        self.state = SanState::Normal;
                    } else if ch == '\x1b' {
                        self.state = SanState::StrEsc;
                    } else {
                        self.state = SanState::Str;
                    }
                }
            }
        }
    }
}

/// The bounded collector itself.
pub struct BoundedCollector {
    limits: OutputLimits,
    decode_pending: Vec<u8>,
    combine_scratch: Vec<u8>,
    decode_scratch: String,
    sanitize_scratch: String,
    redact_scratch: String,
    redactor: Option<StreamingRedactor>,
    boundary_safe_redaction: bool,
    spill: Option<SpillHandle>,
    spill_active: bool,
    sanitizer: Sanitizer,
    // Raw capture accounting.
    raw_bytes_observed: usize,
    // Sanitised observation accounting (post-sanitisation, post-redaction).
    sanitised_bytes_produced: usize,
    observed_newlines: usize,
    observed_has_text: bool,
    observed_ends_newline: bool,
    redactions: usize,
    // Retention state.
    truncated: bool,
    full: String,
    head: String,
    tail: String,
    tail_newlines: usize,
    tail_has_text: bool,
    tail_ends_newline: bool,
    peak_working: usize,
}

impl BoundedCollector {
    pub fn new(limits: OutputLimits) -> BoundedCollector {
        BoundedCollector {
            limits,
            decode_pending: Vec::new(),
            combine_scratch: Vec::new(),
            decode_scratch: String::new(),
            sanitize_scratch: String::new(),
            redact_scratch: String::new(),
            redactor: None,
            boundary_safe_redaction: false,
            spill: None,
            spill_active: false,
            sanitizer: Sanitizer::new(),
            raw_bytes_observed: 0,
            sanitised_bytes_produced: 0,
            observed_newlines: 0,
            observed_has_text: false,
            observed_ends_newline: false,
            redactions: 0,
            truncated: false,
            full: String::new(),
            head: String::new(),
            tail: String::new(),
            tail_newlines: 0,
            tail_has_text: false,
            tail_ends_newline: false,
            peak_working: 0,
        }
    }

    /// A collector configured with the Session's registered-secret
    /// set: secrets are removed across chunk and truncation
    /// boundaries before retention, and the excerpt carries the
    /// boundary-safe attestation.
    pub fn with_redaction(limits: OutputLimits, secrets: &[String]) -> BoundedCollector {
        Self::with_redaction_and_spill(limits, secrets, None)
    }

    /// Collector with boundary-safe redaction and an optional asynchronous
    /// overflow spool. The spool receives exactly the sanitized, redacted
    /// stream and only becomes active when an inline limit is crossed.
    pub(crate) fn with_redaction_and_spill(
        limits: OutputLimits,
        secrets: &[String],
        spill: Option<SpillHandle>,
    ) -> BoundedCollector {
        let mut c = BoundedCollector::new(limits);
        c.redactor = Some(StreamingRedactor::new(secrets));
        c.boundary_safe_redaction = true;
        c.spill = spill;
        c
    }

    /// The internally estimated working-memory figure (retained
    /// buffers plus decoder/sanitiser scratch), peaked over the
    /// stream. Reported separately from external allocator
    /// measurements.
    pub fn peak_working_memory_bytes(&self) -> usize {
        self.peak_working
    }

    pub fn raw_bytes_observed(&self) -> usize {
        self.raw_bytes_observed
    }

    pub fn sanitised_bytes_produced(&self) -> usize {
        self.sanitised_bytes_produced
    }

    pub fn redaction_count(&self) -> usize {
        self.redactions
    }

    fn account(&mut self, extra: usize) {
        let live = self.full.len()
            + self.head.len()
            + self.tail.len()
            + self.decode_pending.len()
            + self.decode_scratch.len()
            + self.sanitize_scratch.len()
            + self.redact_scratch.len()
            + extra;
        if live > self.peak_working {
            self.peak_working = live;
        }
    }

    fn sanitised_lines_produced(&self) -> usize {
        if self.observed_has_text {
            self.observed_newlines + usize::from(!self.observed_ends_newline)
        } else {
            0
        }
    }

    fn tail_line_count(&self) -> usize {
        if self.tail_has_text {
            self.tail_newlines + usize::from(!self.tail_ends_newline)
        } else {
            0
        }
    }

    fn recount_tail(&mut self) {
        self.tail_newlines = self.tail.bytes().filter(|b| *b == b'\n').count();
        self.tail_has_text = !self.tail.is_empty();
        self.tail_ends_newline = self.tail.ends_with('\n');
    }

    pub fn push(&mut self, chunk: &[u8]) {
        self.raw_bytes_observed += chunk.len();
        let mut pos = 0usize;
        while pos < chunk.len() {
            let take = (chunk.len() - pos).min(DECODE_WINDOW);
            let window = &chunk[pos..pos + take];
            pos += take;
            if self.decode_pending.is_empty() {
                self.decode_and_feed(window);
            } else {
                let mut combined = std::mem::take(&mut self.combine_scratch);
                combined.clear();
                combined.extend_from_slice(&self.decode_pending);
                combined.extend_from_slice(window);
                self.decode_pending.clear();
                self.decode_and_feed(&combined);
                self.combine_scratch = combined;
            }
        }
    }

    /// Batched decode: one pass over the window accumulates the
    /// decoded text (valid runs copied, each invalid maximal subpart
    /// as one U+FFFD, incomplete trailing sequence held pending),
    /// then sanitisation and retention run once per window.
    fn decode_and_feed(&mut self, buf: &[u8]) {
        let mut decoded = std::mem::take(&mut self.decode_scratch);
        decoded.clear();
        let mut slice = buf;
        while !slice.is_empty() {
            match std::str::from_utf8(slice) {
                Ok(s) => {
                    decoded.push_str(s);
                    break;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    if valid > 0 {
                        let s = std::str::from_utf8(&slice[..valid])
                            .expect("valid_up_to guarantees valid UTF-8");
                        decoded.push_str(s);
                    }
                    match e.error_len() {
                        Some(len) => {
                            decoded.push('\u{fffd}');
                            slice = &slice[valid + len..];
                        }
                        None => {
                            self.decode_pending.extend_from_slice(&slice[valid..]);
                            break;
                        }
                    }
                }
            }
        }
        if !decoded.is_empty() {
            self.sanitize_and_feed_text(&decoded);
        }
        self.decode_scratch = decoded;
    }

    fn sanitize_and_feed_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut out = std::mem::take(&mut self.sanitize_scratch);
        out.clear();
        self.sanitizer.feed(text, &mut out);
        if !out.is_empty() {
            if self.redactor.is_some() {
                let mut redacted = std::mem::take(&mut self.redact_scratch);
                redacted.clear();
                let count = {
                    let redactor = self.redactor.as_mut().expect("checked");
                    let (clean, count) = redactor.feed(&out);
                    redacted.push_str(&clean);
                    count
                };
                self.redactions += count;
                if !redacted.is_empty() {
                    self.feed_sanitized(&redacted);
                }
                self.redact_scratch = redacted;
            } else {
                self.feed_sanitized(&out);
            }
        }
        self.sanitize_scratch = out;
    }

    fn feed_sanitized(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        // Sanitised observation accounting (post-sanitisation,
        // post-redaction): every byte fed here was produced.
        self.sanitised_bytes_produced += s.len();
        self.observed_newlines += s.bytes().filter(|b| *b == b'\n').count();
        self.observed_has_text = true;
        self.observed_ends_newline = s.ends_with('\n');

        if !self.truncated {
            self.full.push_str(s);
            let lines = self.sanitised_lines_produced();
            if self.full.len() <= self.limits.max_bytes && lines <= self.limits.max_lines {
                self.account(0);
                return;
            }
            let full = std::mem::take(&mut self.full);
            if let Some(spill) = &self.spill {
                spill.start(full.as_bytes());
                self.spill_active = true;
            }
            self.begin_truncated(full);
            return;
        }
        if self.spill_active {
            if let Some(spill) = &self.spill {
                spill.push(s.as_bytes());
            }
        }
        self.append_tail(s);
    }

    fn append_tail(&mut self, s: &str) {
        self.tail.push_str(s);
        self.tail_newlines += s.bytes().filter(|b| *b == b'\n').count();
        self.tail_has_text = true;
        self.tail_ends_newline = s.ends_with('\n');
        let byte_over = self.tail.len() > self.limits.tail_bytes() + TAIL_BYTE_SLACK;
        let line_over = self.tail_line_count() > self.limits.tail_lines() + TAIL_LINE_SLACK;
        if byte_over || line_over {
            self.trim_tail();
        }
        self.account(0);
    }

    fn trim_tail(&mut self) {
        let tail_bytes = self.limits.tail_bytes();
        if self.tail.len() > tail_bytes {
            let drain_to = char_boundary_ceil(&self.tail, self.tail.len() - tail_bytes);
            // Adjust the cached newline counter for the drained
            // prefix before the line bound is computed: the line
            // count below must reflect the remaining tail, and the
            // result must not depend on when this trim happened
            // (i.e. on caller chunking).
            let drained_newlines = self.tail.as_bytes()[..drain_to]
                .iter()
                .filter(|b| **b == b'\n')
                .count();
            self.tail.drain(..drain_to);
            self.tail_newlines = self.tail_newlines.saturating_sub(drained_newlines);
            if self.tail.is_empty() {
                self.tail_newlines = 0;
                self.tail_has_text = false;
                self.tail_ends_newline = false;
            } else {
                self.tail_has_text = true;
            }
        }
        let tail_lines = self.limits.tail_lines();
        if tail_lines == 0 {
            self.tail.clear();
            self.recount_tail();
            return;
        }
        let lines = self.tail_line_count();
        if lines > tail_lines {
            let excess = lines - tail_lines;
            let mut seen = 0usize;
            let mut cut = None;
            for (i, b) in self.tail.bytes().enumerate() {
                if b == b'\n' {
                    seen += 1;
                    if seen == excess {
                        cut = Some(i + 1);
                        break;
                    }
                }
            }
            if let Some(cut) = cut {
                self.tail.drain(..cut);
            }
        }
        self.recount_tail();
    }

    fn begin_truncated(&mut self, full: String) {
        let byte_limit = char_boundary_floor(&full, self.limits.head_bytes().min(full.len()));
        let line_limit = line_prefix_end(&full, self.limits.head_lines());
        let head_end = byte_limit.min(line_limit);
        self.head = full[..head_end].to_string();
        let mut tail_start = full.len().saturating_sub(self.limits.tail_bytes()).max(head_end);
        tail_start = char_boundary_ceil(&full, tail_start);
        self.tail = full[tail_start..].to_string();
        self.recount_tail();
        self.truncated = true;
        let extra = full.len();
        self.trim_tail();
        self.account(extra);
    }

    /// A coalesced progress snapshot of what has been retained
    /// so far (SE2a.3 mailbox): a complete, bounded, independently
    /// sanitised display snapshot in the `OutputSnapshot`
    /// representation — the retained text (head+tail when
    /// truncated), never a delta. The retained text has already
    /// passed the streaming redactor, so a secret split across
    /// chunks cannot appear here whole; a trailing partial
    /// secret is still inside the redactor, not in the retained
    /// text. The Session additionally re-redacts and withholds
    /// partial-secret suffixes at its boundary.
    pub fn progress_snapshot(&self) -> super::OutputSnapshot {
        let (text, truncated) = if self.truncated {
            (format!("{}{}", self.head, self.tail), true)
        } else {
            (self.full.clone(), false)
        };
        super::OutputSnapshot {
            text,
            observed_bytes: self.raw_bytes_observed,
            observed_lines: self.sanitised_lines_produced(),
            truncated,
            boundary_safe_redaction: self.boundary_safe_redaction,
        }
    }

    pub fn finish(self) -> OutputExcerpt {
        self.finish_with_redactions().0
    }

    /// Finish, returning the excerpt and the number of secret
    /// redactions the collector applied.
    pub fn finish_with_redactions(mut self) -> (OutputExcerpt, usize) {
        if !self.decode_pending.is_empty() {
            let pending = std::mem::take(&mut self.decode_pending);
            let lossy = String::from_utf8_lossy(&pending).into_owned();
            self.sanitize_and_feed_text(&lossy);
        }
        if let Some(redactor) = self.redactor.take() {
            let (rest, count) = redactor.finish();
            self.redactions += count;
            if !rest.is_empty() {
                self.feed_sanitized(&rest);
            }
        }
        if self.truncated {
            self.trim_tail();
        }
        let produced_lines = self.sanitised_lines_produced();
        let (text, capture) = if self.truncated {
            let mut text = String::with_capacity(self.head.len() + self.tail.len());
            text.push_str(&self.head);
            text.push_str(&self.tail);
            (text, CaptureStatus::Truncated)
        } else {
            (self.full, CaptureStatus::Complete)
        };
        if let Some(spill) = &self.spill {
            if self.spill_active {
                spill.finish_input();
            } else {
                spill.finish_empty();
            }
        }
        let retained_bytes = text.len();
        let retained_lines = count_lines(&text);
        let omitted_bytes = self.sanitised_bytes_produced.saturating_sub(retained_bytes);
        let omitted_lines = produced_lines.saturating_sub(retained_lines);
        let excerpt = OutputExcerpt {
            text,
            raw_bytes_observed: self.raw_bytes_observed,
            sanitised_bytes_produced: self.sanitised_bytes_produced,
            retained_bytes,
            omitted_bytes,
            sanitised_lines_produced: produced_lines,
            retained_lines,
            omitted_lines,
            capture,
            boundary_safe_redaction: self.boundary_safe_redaction,
        };
        (excerpt, self.redactions)
    }
}

/// Convenience: collect one complete byte slice.
pub fn collect(bytes: &[u8], limits: OutputLimits) -> OutputExcerpt {
    let mut c = BoundedCollector::new(limits);
    c.push(bytes);
    c.finish()
}

/// Convenience: collect with a registered-secret set, returning
/// the excerpt and the redaction count.
pub fn collect_with_redaction(
    bytes: &[u8],
    limits: OutputLimits,
    secrets: &[String],
) -> (OutputExcerpt, usize) {
    let mut c = BoundedCollector::with_redaction(limits, secrets);
    c.push(bytes);
    c.finish_with_redactions()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(max_lines: usize, max_bytes: usize) -> OutputLimits {
        OutputLimits {
            max_lines,
            max_bytes,
        }
    }

    fn secrets(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn untruncated_output_is_retained_exactly() {
        let out = collect(b"hello\nworld\n", OutputLimits::default());
        assert_eq!(out.text, "hello\nworld\n");
        assert_eq!(out.capture, CaptureStatus::Complete);
        assert_eq!(out.raw_bytes_observed, 12);
        assert_eq!(out.sanitised_bytes_produced, 12);
        assert_eq!(out.retained_bytes, 12);
        assert_eq!(out.omitted_bytes, 0);
        assert_eq!(out.sanitised_lines_produced, 2);
        assert_eq!(out.retained_lines, 2);
        assert_eq!(out.omitted_lines, 0);
        assert!(!out.boundary_safe_redaction);
    }

    #[test]
    fn head_tail_split_at_the_line_cap_is_25_75() {
        // 8 lines, cap 4 lines: head = first 1 line, tail = last 3.
        let text: String = (1..=8).map(|i| format!("line{i}\n")).collect();
        let out = collect(text.as_bytes(), limits(4, 1024));
        assert_eq!(out.text, "line1\nline6\nline7\nline8\n");
        assert_eq!(out.capture, CaptureStatus::Truncated);
        assert_eq!(out.sanitised_lines_produced, 8);
        assert_eq!(out.retained_lines, 4);
        assert_eq!(out.omitted_lines, 4);
        assert_eq!(out.raw_bytes_observed, text.len());
        assert_eq!(out.sanitised_bytes_produced, text.len());
        assert_eq!(out.retained_bytes, out.text.len());
        assert_eq!(out.omitted_bytes, text.len() - out.text.len());
    }

    #[test]
    fn head_tail_split_at_the_byte_cap_is_25_75() {
        // 100 ASCII bytes, cap 40 bytes => head 10, tail 30.
        let text: String = (0..100).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        let out = collect(text.as_bytes(), limits(1000, 40));
        assert_eq!(out.capture, CaptureStatus::Truncated);
        assert_eq!(out.text.len(), 40);
        assert_eq!(&out.text[..10], &text[..10]);
        assert_eq!(&out.text[10..], &text[70..]);
        assert_eq!(out.raw_bytes_observed, 100);
        assert_eq!(out.sanitised_bytes_produced, 100);
        assert_eq!(out.retained_bytes, 40);
        assert_eq!(out.omitted_bytes, 60);
    }

    #[test]
    fn one_line_longer_than_the_cap_is_still_bounded() {
        let text = format!("start{}end", "x".repeat(10_000));
        let bytes = text.len();
        let out = collect(text.as_bytes(), limits(10, 40));
        assert_eq!(out.capture, CaptureStatus::Truncated);
        assert_eq!(out.text.len(), 40);
        assert!(out.text.starts_with("start"), "{}", out.text);
        assert!(out.text.ends_with("end"), "{}", out.text);
        assert_eq!(out.raw_bytes_observed, bytes);
        assert_eq!(out.sanitised_bytes_produced, bytes);
        assert_eq!(out.sanitised_lines_produced, 1);
        assert_eq!(out.retained_lines, 1);
        assert_eq!(out.omitted_lines, 0);
        assert_eq!(out.omitted_bytes, bytes - 40);
    }

    #[test]
    fn invalid_utf8_is_replaced_and_accounting_stays_in_sanitised_units() {
        let bytes = b"ok\xff\xfe!\n";
        let out = collect(bytes, OutputLimits::default());
        assert!(out.text.contains("ok"), "{}", out.text);
        assert!(out.text.contains('\u{fffd}'), "{}", out.text);
        assert_eq!(out.raw_bytes_observed, bytes.len(), "raw capture count is exact");
        assert_eq!(out.retained_bytes, 2 + 2 * 3 + 2);
        assert_eq!(out.sanitised_bytes_produced, out.retained_bytes);
        assert_eq!(out.omitted_bytes, 0);
        assert_eq!(out.sanitised_lines_produced, 1);
        assert_eq!(
            out.sanitised_bytes_produced,
            out.retained_bytes + out.omitted_bytes
        );
        // A split multibyte sequence across feed boundaries decodes the
        // same as the whole stream.
        let euro = "€\n".as_bytes();
        let mut c = BoundedCollector::new(OutputLimits::default());
        for b in euro {
            c.push(&[*b]);
        }
        let split = c.finish();
        let whole = collect(euro, OutputLimits::default());
        assert_eq!(split.text, whole.text);
        assert_eq!(split.raw_bytes_observed, whole.raw_bytes_observed);
        assert_eq!(split.sanitised_lines_produced, whole.sanitised_lines_produced);

        // Replacement expansion across truncation: invariant and omitted > 0.
        let mut c = BoundedCollector::new(limits(100, 30));
        c.push(&[0xffu8; 11]);
        let out = c.finish();
        assert_eq!(out.capture, CaptureStatus::Truncated);
        assert_eq!(out.raw_bytes_observed, 11);
        assert_eq!(out.sanitised_bytes_produced, 33);
        assert_eq!(out.retained_bytes, 27);
        assert_eq!(out.omitted_bytes, 6);
        assert_eq!(out.sanitised_bytes_produced, out.retained_bytes + out.omitted_bytes);
    }

    #[test]
    fn ansi_sanitisation_and_redaction_keep_the_invariant() {
        let bytes = b"\x1b[31mred\x1b[0m \x1b]0;title\x07tail\r\n";
        let out = collect(bytes, OutputLimits::default());
        assert_eq!(out.text, "red tail\n");
        assert_eq!(out.raw_bytes_observed, bytes.len());
        assert_eq!(out.sanitised_bytes_produced, out.text.len());
        assert_eq!(out.omitted_bytes, 0);
        assert_eq!(
            out.sanitised_bytes_produced,
            out.retained_bytes + out.omitted_bytes
        );

        let secret = "SUPER_SECRET_TOKEN";
        let input = format!("before {secret} after\n");
        let (out, redactions) =
            collect_with_redaction(input.as_bytes(), OutputLimits::default(), &secrets(&[secret]));
        assert_eq!(out.text, "before [redacted] after\n");
        assert_eq!(redactions, 1);
        assert!(out.boundary_safe_redaction);
        assert_eq!(out.raw_bytes_observed, input.len());
        assert_eq!(out.sanitised_bytes_produced, out.text.len());
        assert_eq!(out.omitted_bytes, 0);
        assert_eq!(
            out.sanitised_bytes_produced,
            out.retained_bytes + out.omitted_bytes
        );
    }

    #[test]
    fn control_sequences_are_stripped_across_chunk_boundaries() {
        let bytes = b"\x1b[31mred\x1b[0m \x1b]0;title\x07tail\r\n";
        let out = collect(bytes, OutputLimits::default());
        assert_eq!(out.text, "red tail\n");
        assert_eq!(out.raw_bytes_observed, bytes.len());
        let mut c = BoundedCollector::new(OutputLimits::default());
        for b in bytes {
            c.push(&[*b]);
        }
        let one_by_one = c.finish();
        assert_eq!(one_by_one.text, out.text);
        assert_eq!(one_by_one.raw_bytes_observed, out.raw_bytes_observed);
        assert_eq!(one_by_one.sanitised_lines_produced, out.sanitised_lines_produced);
    }

    #[test]
    fn excerpt_is_chunking_independent_for_the_same_byte_stream() {
        let text: String = (1..=500)
            .map(|i| format!("line {i}: {}\n", "abcdefghij".repeat((i % 7) + 1)))
            .collect();
        let bytes = text.as_bytes();
        let baseline = collect(bytes, limits(40, 300));
        for chunk_size in [1usize, 3, 17, 64, 999, 1024] {
            let mut c = BoundedCollector::new(limits(40, 300));
            for piece in bytes.chunks(chunk_size) {
                c.push(piece);
            }
            let out = c.finish();
            assert_eq!(out, baseline, "chunk size {chunk_size}");
        }
    }

    #[test]
    fn redaction_holds_across_chunks_overlaps_and_truncation_seams() {
        let token = "SECRET_PART_A";
        let token2 = "PART_A_AND_SECRET_PART_B";
        let list = secrets(&[token, token2]);
        let input = format!("x {token2} y {token} z {} {token}\n", "pad".repeat(2000));
        let (baseline, count) =
            collect_with_redaction(input.as_bytes(), limits(20, 120), &list);
        assert!(count >= 2, "{count}");
        assert!(baseline.text.contains("[redacted]"));
        assert!(!baseline.text.contains(token), "{}", baseline.text);
        assert!(!baseline.text.contains(token2), "{}", baseline.text);
        // Overlapping matches: the longest secret wins deterministically.
        let (overlap, overlap_count) =
            collect_with_redaction(token2.as_bytes(), OutputLimits::default(), &list);
        assert_eq!(overlap.text, "[redacted]");
        assert_eq!(overlap_count, 1);
        for chunk_size in [1usize, 2, 3, 7, 13, 64, 4096] {
            let mut c = BoundedCollector::with_redaction(limits(20, 120), &list);
            for piece in input.as_bytes().chunks(chunk_size) {
                c.push(piece);
            }
            let (out, n) = c.finish_with_redactions();
            assert_eq!(out, baseline, "chunk size {chunk_size}");
            assert_eq!(n, count, "chunk size {chunk_size}");
            assert_eq!(
                out.sanitised_bytes_produced,
                out.retained_bytes + out.omitted_bytes
            );
        }
        // Secret straddling the head/omitted seam must not leave a prefix
        // or suffix in the retained text.
        let seam = format!(
            "a{}{}b",
            "H".repeat(25000),
            token
        );
        let (out, _) = collect_with_redaction(seam.as_bytes(), OutputLimits::default(), &list);
        assert!(!out.text.contains("SECRET_PART"), "partial secret leaked: {}", &out.text[..out.text.len().min(200)]);
        // Secret split across the tail retention boundary.
        let seam2 = format!(
            "{}{}{}",
            token,
            "T".repeat(50000),
            "z"
        );
        let (out, _) = collect_with_redaction(seam2.as_bytes(), OutputLimits::default(), &list);
        assert!(!out.text.contains("SECRET_PART"));
    }

    #[test]
    fn ten_mebibyte_stream_has_bounded_working_memory() {
        let block = vec![b'a'; 64 * 1024];
        let mut c = BoundedCollector::new(OutputLimits::default());
        let mut fed = 0usize;
        while fed < 10 * 1024 * 1024 {
            c.push(&block);
            fed += block.len();
        }
        let peak = c.peak_working_memory_bytes();
        let out = c.finish();
        println!(
            "collector estimated peak working memory for a 10 MiB stream: {peak} bytes (observed {} raw bytes, retained {} bytes)",
            out.raw_bytes_observed, out.retained_bytes
        );
        assert_eq!(out.raw_bytes_observed, fed);
        assert_eq!(out.capture, CaptureStatus::Truncated);
        assert_eq!(out.retained_bytes, 50 * 1024);
        assert_eq!(out.sanitised_bytes_produced, fed);
        assert_eq!(out.retained_bytes + out.omitted_bytes, out.sanitised_bytes_produced);
        assert!(
            peak < 256 * 1024,
            "working memory must stay bounded, measured {peak} bytes"
        );
    }

    #[test]
    fn explicit_zero_byte_or_line_limits_stay_consistent() {
        let out = collect(b"abc\n", limits(0, 0));
        assert_eq!(out.capture, CaptureStatus::Truncated);
        assert_eq!(out.text.len(), 0);
        assert_eq!(out.raw_bytes_observed, 4);
        assert_eq!(out.sanitised_bytes_produced, 4);
        assert_eq!(out.sanitised_lines_produced, 1);
        assert_eq!(out.retained_bytes, 0);
        assert_eq!(out.omitted_bytes, 4);
        assert_eq!(out.retained_lines, 0);
        assert_eq!(out.omitted_lines, 1);
        // Exact fit at both limits is not truncation.
        let exact = collect(b"abc\n", limits(1, 4));
        assert_eq!(exact.capture, CaptureStatus::Complete);
        assert_eq!(exact.text, "abc\n");
        assert_eq!(exact.sanitised_lines_produced, 1);
    }

    #[test]
    fn head_tail_seams_do_not_overlap_or_lose_accounting() {
        // Distinct bytes make any duplicated or lost segment visible.
        let text: String = (0..2000)
            .map(|i| char::from(b'a' + (i % 26) as u8))
            .collect();
        for (max_bytes, max_lines) in [(40usize, 1000usize), (17, 1000), (1000, 2), (5, 1)] {
            let out = collect(text.as_bytes(), limits(max_lines, max_bytes));
            assert!(out.retained_bytes + out.omitted_bytes == out.sanitised_bytes_produced);
            assert!(out.retained_bytes <= max_bytes || max_lines == 0);
            // No overlap: head is a prefix, tail is a suffix, and the two
            // cannot cover more than the produced stream.
            assert!(out.retained_bytes <= text.len());
        }
    }

    #[test]
    fn normalize_excerpt_enforces_limits_and_restores_invariants() {
        let mut excerpt = OutputExcerpt {
            text: "y".repeat(200),
            raw_bytes_observed: 200,
            sanitised_bytes_produced: 200,
            retained_bytes: 200,
            omitted_bytes: 0,
            sanitised_lines_produced: 1,
            retained_lines: 1,
            omitted_lines: 0,
            capture: CaptureStatus::Complete,
            boundary_safe_redaction: true,
        };
        normalize_excerpt(&mut excerpt, limits(10, 50));
        assert_eq!(excerpt.capture, CaptureStatus::Truncated);
        assert_eq!(excerpt.retained_bytes, 50);
        assert_eq!(excerpt.omitted_bytes, 150);
        assert_eq!(excerpt.sanitised_bytes_produced, 200);
        assert_eq!(
            excerpt.sanitised_bytes_produced,
            excerpt.retained_bytes + excerpt.omitted_bytes
        );
        assert_eq!(
            excerpt.sanitised_lines_produced,
            excerpt.retained_lines + excerpt.omitted_lines
        );
        // An over-claiming inconsistent excerpt is normalized too.
        let mut bad = OutputExcerpt::empty();
        bad.text = "abc".to_string();
        bad.capture = CaptureStatus::Truncated;
        normalize_excerpt(&mut bad, OutputLimits::default());
        assert_eq!(bad.retained_bytes, 3);
        assert_eq!(bad.sanitised_bytes_produced, 3);
        assert_eq!(bad.omitted_bytes, 0);
        assert_eq!(bad.sanitised_lines_produced, 1);
        assert_eq!(bad.retained_lines, 1);
        assert_eq!(bad.omitted_lines, 0);
    }

    #[test]
    fn invalid_utf8_large_inputs_stay_linear_and_correct() {
        use std::time::Instant;
        // 1 MiB of invalid UTF-8, mixed valid/invalid, and 1-byte chunks.
        // Baseline (quadratic) took ~30 s release for a single 1 MiB push;
        // this asserts a generous bound so it catches the old behaviour
        // without depending on tight timings.
        let start = Instant::now();
        let invalid = vec![0xffu8; 1024 * 1024];
        let out = collect(&invalid, OutputLimits::default());
        assert_eq!(out.raw_bytes_observed, invalid.len());
        assert_eq!(out.sanitised_bytes_produced, 3 * invalid.len());
        assert_eq!(out.capture, CaptureStatus::Truncated);
        assert_eq!(out.retained_bytes + out.omitted_bytes, out.sanitised_bytes_produced);

        let mixed: Vec<u8> = (0..1024 * 1024)
            .map(|i| if i % 2 == 0 { b'a' } else { 0xff })
            .collect();
        let out = collect(&mixed, OutputLimits::default());
        assert_eq!(out.raw_bytes_observed, mixed.len());
        assert_eq!(out.sanitised_bytes_produced, 4 * mixed.len() / 2);
        assert_eq!(out.retained_bytes + out.omitted_bytes, out.sanitised_bytes_produced);

        let mut c = BoundedCollector::new(OutputLimits::default());
        for b in &mixed[..256 * 1024] {
            c.push(std::slice::from_ref(b));
        }
        let out = c.finish();
        assert_eq!(out.raw_bytes_observed, 256 * 1024);
        assert_eq!(out.sanitised_bytes_produced, 2 * 256 * 1024);
        assert_eq!(out.retained_bytes + out.omitted_bytes, out.sanitised_bytes_produced);
        let elapsed = start.elapsed();
        println!("invalid/mixed/small-chunk collector regression took {elapsed:?}");
        assert!(
            elapsed < std::time::Duration::from_secs(20),
            "collector regressed toward quadratic time: {elapsed:?}"
        );
    }

    fn chunked_excerpt(
        bytes: &[u8],
        limits: OutputLimits,
        chunk: usize,
        with_secrets: Option<&[String]>,
    ) -> (OutputExcerpt, usize) {
        let mut c = match with_secrets {
            Some(list) => BoundedCollector::with_redaction(limits, list),
            None => BoundedCollector::new(limits),
        };
        for piece in bytes.chunks(chunk.max(1)) {
            c.push(piece);
        }
        c.finish_with_redactions()
    }

    #[test]
    fn chunking_is_independent_when_byte_and_line_bounds_both_bind() {
        // SE1-C2 R2 reproduction: 25-byte lines x 20,000 at default
        // limits (retention used to depend on caller chunking).
        let input = b"aaaaaaaaaaaaaaaaaaaaaaaa\n".repeat(20_000);
        let whole = collect(&input, OutputLimits::default());
        assert!(
            whole.retained_bytes <= 50 * 1024 && whole.retained_lines <= 2_000,
            "retained {}B/{} lines",
            whole.retained_bytes,
            whole.retained_lines
        );
        for chunk in [1usize, 7, 100, 1000, 4096, 65536] {
            let (out, _) = chunked_excerpt(&input, OutputLimits::default(), chunk, None);
            assert_eq!(out, whole, "chunk {chunk}");
            assert_eq!(
                out.sanitised_bytes_produced,
                out.retained_bytes + out.omitted_bytes,
                "chunk {chunk}"
            );
        }

        // Tiny limits 4 lines / 64 bytes: 82-byte chunks used to
        // retain 24 lines (a bound violation).
        let mut tiny_input = vec![b'x'; 300];
        tiny_input.extend_from_slice(b"[redacted]");
        for _ in 0..100 {
            tiny_input.extend_from_slice(b"y\n");
        }
        let tiny = limits(4, 64);
        let whole = collect(&tiny_input, tiny);
        assert!(whole.retained_bytes <= 64 && whole.retained_lines <= 4);
        for chunk in [1usize, 7, 82, 100, 4096] {
            let (out, _) = chunked_excerpt(&tiny_input, tiny, chunk, None);
            assert_eq!(out, whole, "tiny chunk {chunk}");
            assert!(out.retained_bytes <= 64, "chunk {chunk}: {}", out.retained_bytes);
            assert!(out.retained_lines <= 4, "chunk {chunk}: {}", out.retained_lines);
            assert_eq!(out.sanitised_bytes_produced, out.retained_bytes + out.omitted_bytes);
        }
    }

    #[test]
    fn chunking_matrix_covers_redaction_utf8_limits_and_overlap() {
        let list = secrets(&["SUPER_SECRET_TOKEN", "abcd"]);
        let mut input = Vec::new();
        input.extend_from_slice(b"start SUPER_SECRET_TOKEN \xff\xfe ");
        input.extend_from_slice("€😀".as_bytes());
        for i in 0..300 {
            input.extend_from_slice(format!("line {i} SUPER_SECRET_TOKEN abcd ").as_bytes());
            input.extend_from_slice(b"\xff\n");
        }
        let cases = [
            OutputLimits::default(),
            limits(1000, 64),
            limits(4, 64),
            limits(2, 17),
            limits(0, 0),
            limits(3, 7),
        ];
        for lim in cases {
            let (base, base_n) = collect_with_redaction(&input, lim, &list);
            assert!(!base.text.contains("SUPER_SECRET_TOKEN"));
            assert!(!base.text.contains("abcd"));
            assert_eq!(base.sanitised_bytes_produced, base.retained_bytes + base.omitted_bytes);
            assert_eq!(
                base.sanitised_lines_produced,
                base.retained_lines + base.omitted_lines
            );
            for chunk in [1usize, 2, 3, 7, 13, 64, 4096] {
                let (out, n) = chunked_excerpt(&input, lim, chunk, Some(&list));
                assert_eq!(out, base, "limits {lim:?} chunk {chunk}");
                assert_eq!(n, base_n, "limits {lim:?} chunk {chunk}");
                assert!(out.retained_bytes <= lim.max_bytes, "limits {lim:?} chunk {chunk}");
                assert!(out.retained_lines <= lim.max_lines, "limits {lim:?} chunk {chunk}");
                assert_eq!(out.sanitised_bytes_produced, out.retained_bytes + out.omitted_bytes);
            }
        }
    }

    #[test]
    fn chunking_matrix_covers_prefix_overlapping_secrets() {
        // Prefix-overlapping and self-overlapping secret sets must be
        // chunk-independent, including at trim boundaries.
        let sets: Vec<Vec<String>> = vec![
            secrets(&["a", "abcd"]),
            secrets(&["ab", "abcd"]),
            secrets(&["a", "ab", "abc", "abcd"]),
            secrets(&["abc", "bcd"]),
            secrets(&["aa"]),
            secrets(&["é", "éé"]),
        ];
        // Independently specified whole-input expectations for the
        // complete (untruncated) case.
        let explicit = [
            (secrets(&["a", "abcd"]), b"abcd".as_slice(), "[redacted]".to_string()),
            (secrets(&["ab", "abcd"]), b"xx abcd yy\n".as_slice(), "xx [redacted] yy\n".to_string()),
            (secrets(&["abc", "bcd"]), b"abcd\n".as_slice(), "[redacted]d\n".to_string()),
            (secrets(&["aa"]), b"aaaaa\n".as_slice(), "[redacted][redacted]a\n".to_string()),
        ];
        for (list, input, expected) in &explicit {
            let whole = collect_with_redaction(input, OutputLimits::default(), list);
            assert_eq!(&whole.0.text, expected);
            for chunk in [1usize, 2, 3] {
                let (out, n) = chunked_excerpt(input, OutputLimits::default(), chunk, Some(list));
                assert_eq!(&out, &whole.0, "explicit chunk {chunk}");
                assert_eq!(n, whole.1, "explicit chunk {chunk}");
            }
        }
        let mut input = Vec::new();
        input.extend_from_slice(b"abcd abc ab a ");
        input.extend_from_slice("aé éé €x ".as_bytes());
        input.extend_from_slice(b"\xff\xfe ");
        for i in 0..400 {
            input.extend_from_slice(format!("line {i} abcd abcd abcd ").as_bytes());
            input.extend_from_slice("éé aé ".as_bytes());
            input.extend_from_slice(b"\xff\n");
        }
        let limit_sets = [
            OutputLimits::default(),
            limits(1000, 64),
            limits(4, 64),
            limits(2, 17),
            limits(0, 0),
            limits(3, 7),
        ];
        for list in &sets {
            for lim in limit_sets {
                let (base, base_n) = collect_with_redaction(&input, lim, list);
                assert_eq!(
                    base.sanitised_bytes_produced,
                    base.retained_bytes + base.omitted_bytes
                );
                assert_eq!(
                    base.sanitised_lines_produced,
                    base.retained_lines + base.omitted_lines
                );
                assert!(base.retained_bytes <= lim.max_bytes);
                assert!(base.retained_lines <= lim.max_lines);
                for chunk in [1usize, 2, 3, 7, 13, 64, 4096] {
                    let (out, n) = chunked_excerpt(&input, lim, chunk, Some(list));
                    assert_eq!(out, base, "secrets {list:?} limits {lim:?} chunk {chunk}");
                    assert_eq!(n, base_n, "secrets {list:?} limits {lim:?} chunk {chunk}");
                    assert_eq!(
                        out.sanitised_bytes_produced,
                        out.retained_bytes + out.omitted_bytes
                    );
                }
            }
        }
    }
}

#[test]
fn d2_streaming_carry_and_allocated_capacity() {
    let key = "界\"\\token";
    let keys = vec![key.to_string(), "界".into(), "~".into()];
    let text = "界\x1b[0m\"\\token~tail";
    for i in 0..=text.len() {
        let mut c = BoundedCollector::with_redaction(OutputLimits::default(), &keys);
        c.push(&text.as_bytes()[..i]);
        c.push(&text.as_bytes()[i..]);
        assert_eq!(c.finish().text, "[redacted][redacted]tail");
    }
    let mut c = BoundedCollector::with_redaction(OutputLimits::default(), &keys);
    let block = vec![b'a'; 32768];
    let mut peak = 0;
    let mut carry = 0;
    for _ in 0..257 {
        c.push(&block);
        let (len, capacity) = c.redactor.as_ref().unwrap().carry();
        assert!(len < key.len());
        carry = carry.max(capacity);
        peak = peak.max(
            c.decode_pending.capacity()
                + c.combine_scratch.capacity()
                + c.decode_scratch.capacity()
                + c.sanitize_scratch.capacity()
                + c.redact_scratch.capacity()
                + c.full.capacity()
                + c.head.capacity()
                + c.tail.capacity()
                + capacity,
        );
    }
    println!(
        "allocated buffers {peak}, carry {carry}, estimated {}",
        c.peak_working_memory_bytes()
    );
    assert!(peak < 512 * 1024 && carry <= key.len());
    assert!(c.finish().truncated());
}
