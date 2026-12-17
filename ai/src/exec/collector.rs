//! The bounded merged-stream collector (SE1): pure, no I/O,
//! no threads.
//!
//! One incremental UTF-8 decoder (replacement on invalid
//! sequences), one streaming control-sequence sanitiser, and a
//! fixed-size head+tail retention window (25% head / 75% tail).
//! Counts are tracked over the whole observed stream; feed the
//! same byte stream in any chunking and the finished excerpt is
//! identical.

use super::{CaptureStatus, OutputExcerpt, OutputLimits};

/// Fixed decode window: the collector never materialises more
/// than this many input bytes at once.
const DECODE_WINDOW: usize = 4096;

fn count_lines(text: &str) -> usize {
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
    sanitizer: Sanitizer,
    // Observed (whole stream) accounting.
    observed_bytes: usize,
    observed_newlines: usize,
    observed_has_text: bool,
    observed_ends_newline: bool,
    // Retention state.
    truncated: bool,
    full: String,
    head: String,
    tail: String,
    peak_working: usize,
}

impl BoundedCollector {
    pub fn new(limits: OutputLimits) -> BoundedCollector {
        BoundedCollector {
            limits,
            decode_pending: Vec::new(),
            sanitizer: Sanitizer::new(),
            observed_bytes: 0,
            observed_newlines: 0,
            observed_has_text: false,
            observed_ends_newline: false,
            truncated: false,
            full: String::new(),
            head: String::new(),
            tail: String::new(),
            peak_working: 0,
        }
    }

    /// The accounted live working-memory bytes (retained buffers +
    /// decoder/sanitiser scratch), peaked over the stream.
    pub fn peak_working_memory_bytes(&self) -> usize {
        self.peak_working
    }

    pub fn observed_bytes(&self) -> usize {
        self.observed_bytes
    }

    fn account(&mut self, extra: usize) {
        let live = self.full.len()
            + self.head.len()
            + self.tail.len()
            + self.decode_pending.len()
            + extra;
        if live > self.peak_working {
            self.peak_working = live;
        }
    }

    pub fn push(&mut self, chunk: &[u8]) {
        self.observed_bytes += chunk.len();
        let mut pos = 0usize;
        while pos < chunk.len() {
            let take = (chunk.len() - pos).min(DECODE_WINDOW);
            let window = &chunk[pos..pos + take];
            pos += take;
            let mut buf: Vec<u8> =
                Vec::with_capacity(self.decode_pending.len() + window.len());
            buf.extend_from_slice(&self.decode_pending);
            self.decode_pending.clear();
            buf.extend_from_slice(window);
            self.decode_buffer(&buf);
        }
    }

    fn decode_buffer(&mut self, buf: &[u8]) {
        let mut slice = buf;
        while !slice.is_empty() {
            match std::str::from_utf8(slice) {
                Ok(s) => {
                    self.sanitize_and_feed(s);
                    break;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    if valid > 0 {
                        let s = std::str::from_utf8(&slice[..valid])
                            .expect("valid_up_to guarantees valid UTF-8");
                        self.sanitize_and_feed(s);
                    }
                    match e.error_len() {
                        Some(len) => {
                            self.sanitize_and_feed("\u{fffd}");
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
    }

    fn sanitize_and_feed(&mut self, text: &str) {
        let mut out = String::with_capacity(text.len());
        self.sanitizer.feed(text, &mut out);
        if out.is_empty() {
            return;
        }
        self.account(out.len());
        self.feed_sanitized(&out);
    }

    fn feed_sanitized(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.observed_newlines += s.bytes().filter(|b| *b == b'\n').count();
        self.observed_has_text = true;
        self.observed_ends_newline = s.ends_with('\n');

        if !self.truncated {
            let combined_len = self.full.len() + s.len();
            if combined_len <= self.limits.max_bytes {
                let mut candidate = String::with_capacity(combined_len);
                candidate.push_str(&self.full);
                candidate.push_str(s);
                if count_lines(&candidate) <= self.limits.max_lines {
                    self.full = candidate;
                    self.account(0);
                    return;
                }
                self.begin_truncated(candidate);
                return;
            }
            let mut candidate = String::with_capacity(combined_len);
            candidate.push_str(&self.full);
            candidate.push_str(s);
            self.begin_truncated(candidate);
            return;
        }
        self.append_tail(s);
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

    fn trim_tail(&mut self) {
        let tail_bytes = self.limits.tail_bytes();
        if self.tail.len() > tail_bytes {
            let drain_to = Self::char_boundary_ceil(&self.tail, self.tail.len() - tail_bytes);
            self.tail.drain(..drain_to);
        }
        let tail_lines = self.limits.tail_lines();
        if tail_lines == 0 {
            self.tail.clear();
            return;
        }
        let lines = count_lines(&self.tail);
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
    }

    fn append_tail(&mut self, s: &str) {
        self.tail.push_str(s);
        self.trim_tail();
        self.account(s.len());
    }

    fn begin_truncated(&mut self, full: String) {
        let head_bytes = self.limits.head_bytes();
        let byte_limit = Self::char_boundary_floor(&full, head_bytes.min(full.len()));
        let line_limit = Self::line_prefix_end(&full, self.limits.head_lines());
        let head_end = byte_limit.min(line_limit);
        self.head = full[..head_end].to_string();
        let tail_bytes = self.limits.tail_bytes();
        let mut tail_start = full.len().saturating_sub(tail_bytes).max(head_end);
        tail_start = Self::char_boundary_ceil(&full, tail_start);
        self.tail = full[tail_start..].to_string();
        self.truncated = true;
        self.full = String::new();
        self.trim_tail();
        let extra = full.len();
        self.account(extra);
    }

    pub fn finish(mut self) -> OutputExcerpt {
        if !self.decode_pending.is_empty() {
            let pending = std::mem::take(&mut self.decode_pending);
            let lossy = String::from_utf8_lossy(&pending).into_owned();
            self.sanitize_and_feed(&lossy);
        }
        let observed_lines = if self.observed_has_text {
            self.observed_newlines
                + usize::from(!self.observed_ends_newline)
        } else {
            0
        };
        let (text, capture) = if self.truncated {
            let mut text = String::with_capacity(self.head.len() + self.tail.len());
            text.push_str(&self.head);
            text.push_str(&self.tail);
            (text, CaptureStatus::Truncated)
        } else {
            (self.full, CaptureStatus::Complete)
        };
        let retained_bytes = text.len();
        let retained_lines = count_lines(&text);
        OutputExcerpt {
            text,
            observed_bytes: self.observed_bytes,
            retained_bytes,
            omitted_bytes: self.observed_bytes.saturating_sub(retained_bytes),
            observed_lines,
            retained_lines,
            omitted_lines: observed_lines.saturating_sub(retained_lines),
            capture,
        }
    }
}

/// Convenience: collect one complete byte slice.
pub fn collect(bytes: &[u8], limits: OutputLimits) -> OutputExcerpt {
    let mut c = BoundedCollector::new(limits);
    c.push(bytes);
    c.finish()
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

    #[test]
    fn untruncated_output_is_retained_exactly() {
        let out = collect(b"hello\nworld\n", OutputLimits::default());
        assert_eq!(out.text, "hello\nworld\n");
        assert_eq!(out.capture, CaptureStatus::Complete);
        assert_eq!(out.observed_bytes, 12);
        assert_eq!(out.retained_bytes, 12);
        assert_eq!(out.omitted_bytes, 0);
        assert_eq!(out.observed_lines, 2);
        assert_eq!(out.retained_lines, 2);
        assert_eq!(out.omitted_lines, 0);
    }

    #[test]
    fn head_tail_split_at_the_line_cap_is_25_75() {
        // 8 lines, cap 4 lines: head = first 1 line, tail = last 3.
        let text: String = (1..=8).map(|i| format!("line{i}\n")).collect();
        let out = collect(text.as_bytes(), limits(4, 1024));
        assert_eq!(out.text, "line1\nline6\nline7\nline8\n");
        assert_eq!(out.capture, CaptureStatus::Truncated);
        assert_eq!(out.observed_lines, 8);
        assert_eq!(out.retained_lines, 4);
        assert_eq!(out.omitted_lines, 4);
        assert_eq!(out.observed_bytes, text.len());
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
        assert_eq!(out.observed_bytes, 100);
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
        assert_eq!(out.observed_bytes, bytes);
        assert_eq!(out.observed_lines, 1);
        assert_eq!(out.retained_lines, 1);
        assert_eq!(out.omitted_lines, 0);
        assert_eq!(out.omitted_bytes, bytes - 40);
    }

    #[test]
    fn invalid_utf8_is_replaced_without_losing_count_accuracy() {
        let bytes = b"ok\xff\xfe!\n";
        let out = collect(bytes, OutputLimits::default());
        assert!(out.text.contains("ok"), "{}", out.text);
        assert!(out.text.contains('\u{fffd}'), "{}", out.text);
        assert_eq!(out.observed_bytes, bytes.len(), "raw byte count is exact");
        assert_eq!(
            out.text.len(),
            2 + 2 * 3 + 2,
            "replacement chars expand UTF-8"
        );
        assert_eq!(out.observed_lines, 1);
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
        assert_eq!(split.observed_bytes, whole.observed_bytes);
        assert_eq!(split.observed_lines, whole.observed_lines);
    }

    #[test]
    fn control_sequences_are_stripped_across_chunk_boundaries() {
        let bytes = b"\x1b[31mred\x1b[0m \x1b]0;title\x07tail\r\n";
        let out = collect(bytes, OutputLimits::default());
        assert_eq!(out.text, "red tail\n");
        assert_eq!(out.observed_bytes, bytes.len());
        // Same stream byte-by-byte produces the same excerpt.
        let mut c = BoundedCollector::new(OutputLimits::default());
        for b in bytes {
            c.push(&[*b]);
        }
        let one_by_one = c.finish();
        assert_eq!(one_by_one.text, out.text);
        assert_eq!(one_by_one.observed_bytes, out.observed_bytes);
        assert_eq!(one_by_one.observed_lines, out.observed_lines);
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
            "collector peak working memory for a 10 MiB stream: {peak} bytes (observed {} bytes, retained {} bytes)",
            out.observed_bytes, out.retained_bytes
        );
        assert_eq!(out.observed_bytes, fed);
        assert_eq!(out.capture, CaptureStatus::Truncated);
        assert_eq!(out.retained_bytes, 50 * 1024);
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
        assert_eq!(out.observed_bytes, 4);
        assert_eq!(out.observed_lines, 1);
        assert_eq!(out.retained_bytes, 0);
        assert_eq!(out.omitted_bytes, 4);
        // Exact fit at both limits is not truncation.
        let exact = collect(b"abc\n", limits(1, 4));
        assert_eq!(exact.capture, CaptureStatus::Complete);
        assert_eq!(exact.text, "abc\n");
        assert_eq!(exact.observed_lines, 1);
    }
}
