//! Model-directed trimming of long tool results (projection-only).
//!
//! The canonical history and recording stay untouched: this module keeps
//! per-call resolution state, renders first presentations and replacements,
//! parses the model's summary blocks, saves full outputs before replacement,
//! and strips consumed blocks from later projections.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Pending,
    Trimmed {
        summary: String,
        keep: Vec<(usize, usize)>,
        saved: PathBuf,
    },
    KeptAll,
    Declined,
}

impl State {
    pub(crate) fn is_resolved(&self) -> bool {
        !matches!(self, State::Pending)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Block {
    pub span: Range<usize>,
    pub call_id: String,
    pub keep: Option<String>,
    pub summary: String,
    pub valid: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ParsedResponse {
    pub blocks: Vec<Block>,
    pub standalone_keep_all: Option<Range<usize>>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Tracker {
    states: HashMap<String, State>,
    consumed: HashMap<usize, Vec<Range<usize>>>,
    presented: Option<Vec<String>>,
}

impl Tracker {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn state(&self, call_id: &str) -> Option<&State> {
        self.states.get(call_id)
    }

    pub(crate) fn is_unresolved(&self, call_id: &str) -> bool {
        !self
            .states
            .get(call_id)
            .is_some_and(State::is_resolved)
    }

    pub(crate) fn mark_pending(&mut self, call_id: &str) {
        if !self.states.contains_key(call_id) {
            self.states.insert(call_id.to_string(), State::Pending);
        }
    }

    pub(crate) fn set_state(&mut self, call_id: &str, state: State) {
        self.states.insert(call_id.to_string(), state);
    }

    pub(crate) fn begin_dispatch(&mut self, presented: Vec<String>) {
        self.presented = Some(presented);
    }

    pub(crate) fn fail_dispatch(&mut self) {
        self.presented = None;
    }

    pub(crate) fn take_presented(&mut self) -> Option<Vec<String>> {
        self.presented.take()
    }

    pub(crate) fn record_consumed(&mut self, history_index: usize, spans: Vec<Range<usize>>) {
        if spans.is_empty() {
            return;
        }
        self.consumed.entry(history_index).or_default().extend(spans);
    }

    pub(crate) fn consumed_spans(&self, history_index: usize) -> &[Range<usize>] {
        self.consumed
            .get(&history_index)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(crate) fn persisted_snapshot(&self) -> super::state::PersistedTrimTracker {
        use super::state::{PersistedSpan, PersistedTrimState, PersistedTrimTracker};
        let states = self
            .states
            .iter()
            .map(|(call_id, state)| {
                let persisted = match state {
                    State::Pending => PersistedTrimState::Pending,
                    State::Trimmed {
                        summary,
                        keep,
                        saved,
                    } => PersistedTrimState::Trimmed {
                        summary: summary.clone(),
                        keep: keep.clone(),
                        saved: saved.clone(),
                    },
                    State::KeptAll => PersistedTrimState::KeptAll,
                    State::Declined => PersistedTrimState::Declined,
                };
                (call_id.clone(), persisted)
            })
            .collect();
        let consumed = self
            .consumed
            .iter()
            .map(|(index, spans)| {
                (
                    *index,
                    spans
                        .iter()
                        .map(|span| PersistedSpan {
                            start: span.start,
                            end: span.end,
                        })
                        .collect(),
                )
            })
            .collect();
        PersistedTrimTracker { states, consumed }
    }

    /// Rebuild the tracker from a persisted snapshot. The exact inverse of
    /// [`Self::persisted_snapshot`]; the transient presented-call list starts
    /// empty.
    pub(crate) fn from_persisted(snapshot: super::state::PersistedTrimTracker) -> Self {
        use super::state::{PersistedSpan, PersistedTrimState, PersistedTrimTracker};
        let PersistedTrimTracker { states, consumed } = snapshot;
        let states = states
            .into_iter()
            .map(|(call_id, state)| {
                let restored = match state {
                    PersistedTrimState::Pending => State::Pending,
                    PersistedTrimState::Trimmed {
                        summary,
                        keep,
                        saved,
                    } => State::Trimmed {
                        summary,
                        keep,
                        saved,
                    },
                    PersistedTrimState::KeptAll => State::KeptAll,
                    PersistedTrimState::Declined => State::Declined,
                };
                (call_id, restored)
            })
            .collect();
        let consumed = consumed
            .into_iter()
            .map(|(index, spans)| {
                let ranges = spans
                    .into_iter()
                    .map(|span| {
                        let PersistedSpan { start, end } = span;
                        start..end
                    })
                    .collect();
                (index, ranges)
            })
            .collect();
        Self {
            states,
            consumed,
            presented: None,
        }
    }
}

/// Extract the producing command string from a native shell call's
/// `arguments_json`. Returns `None` when the JSON is unreadable or lacks a
/// string `command`, which leaves the result eligible for normal trimming.
pub(crate) fn command_from_arguments_json(arguments_json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(arguments_json).ok()?;
    value.get("command")?.as_str().map(str::to_string)
}

/// Split a shell command into tokens with basic quote awareness: single and
/// double quotes group their contents into the current token (the quotes
/// themselves are not kept), while whitespace and `| & ; ( ) < >` and
/// backtick separate tokens.
pub(crate) fn tokenize_command(command: &str) -> Vec<String> {
    fn is_separator(ch: char) -> bool {
        ch.is_whitespace() || matches!(ch, '|' | '&' | ';' | '(' | ')' | '<' | '>' | '`')
    }
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in command.chars() {
        if let Some(open) = quote {
            if ch == open {
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if is_separator(ch) {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Normalise one command token: backslashes become `/`, and repeated leading
/// `./` prefixes are stripped.
pub(crate) fn normalize_token(token: &str) -> String {
    let mut normalized = token.replace('\\', "/");
    while let Some(rest) = normalized.strip_prefix("./") {
        normalized = rest.to_string();
    }
    normalized
}

/// Whether the producing command references a listed bypass extension or
/// repo-relative path. One matching file anywhere in a multi-file command
/// bypasses the whole result.
pub(crate) fn command_bypasses(
    command: &str,
    extensions: &[String],
    paths: &[String],
) -> bool {
    if extensions.is_empty() && paths.is_empty() {
        return false;
    }
    let extensions: Vec<String> = extensions
        .iter()
        .map(|entry| entry.trim().to_lowercase())
        .filter(|entry| !entry.is_empty())
        .collect();
    let paths: Vec<String> = paths
        .iter()
        .map(|entry| normalize_token(entry.trim()).to_lowercase())
        .filter(|entry| !entry.is_empty())
        .collect();
    if extensions.is_empty() && paths.is_empty() {
        return false;
    }
    for token in tokenize_command(command) {
        let normalized = normalize_token(&token);
        if normalized.is_empty() {
            continue;
        }
        let lower = normalized.to_lowercase();
        if extensions.iter().any(|extension| lower.ends_with(extension)) {
            return true;
        }
        for path in &paths {
            if lower == *path || lower.ends_with(&format!("/{path}")) {
                return true;
            }
        }
    }
    false
}

/// Canonical lines used by both numbering and keep-line extraction: LF line
/// breaks are separators, CRLF's CR is part of the line ending, and a final
/// trailing newline does not create an extra empty line.
pub(crate) fn output_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

pub(crate) fn solicitation_note(call_ids: &[String]) -> String {
    let Some(first) = call_ids.first() else {
        return String::new();
    };
    let listed = call_ids.join(", ");
    format!(
        "[system note] The tool result(s) above are long: {listed}. For each, first add a summary in this format:\n<tool_result_sum call=\"{first}\">short summary</tool_result_sum>\nOptionally add keep=\"line ranges\" to keep exact lines. Or reply \"keep all\" for a result. If a result is irrelevant, say why. Then continue your task."
    )
}

pub(crate) fn first_presentation(call_id: &str, text: &str) -> String {
    let lines = output_lines(text);
    let width = lines.len().max(1).to_string().len();
    let mut out = format!("[tool result: {call_id}]");
    for (index, line) in lines.iter().enumerate() {
        out.push('\n');
        out.push_str(&format!("{:>width$}| {line}", index + 1, width = width));
    }
    out
}

pub(crate) fn replacement(
    call_id: &str,
    original: &str,
    summary: &str,
    keep: &[(usize, usize)],
    saved: &Path,
) -> String {
    let lines = output_lines(original);
    let width = lines.len().max(1).to_string().len();
    let mut out = format!("[tool result: {call_id}]\n{summary}");
    let mut covered = 0usize;
    for &(start, end) in keep {
        for number in start..=end {
            if let Some(line) = lines.get(number.saturating_sub(1)) {
                out.push('\n');
                out.push_str(&format!("{:>width$}| {line}", number, width = width));
                covered += 1;
            }
        }
    }
    if !keep.is_empty() && covered < lines.len() {
        out.push_str(&format!(
            "\nOther lines omitted. Full output: {}",
            saved.display()
        ));
    } else {
        out.push_str(&format!("\nFull output: {}", saved.display()));
    }
    out
}

fn parse_attributes(raw: &str) -> Option<HashMap<String, String>> {
    let bytes = raw.as_bytes();
    let mut index = 0usize;
    let mut attrs = HashMap::new();
    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let key_start = index;
        while index < bytes.len()
            && !bytes[index].is_ascii_whitespace()
            && bytes[index] != b'='
        {
            index += 1;
        }
        if index == key_start {
            return None;
        }
        let key = &raw[key_start..index];
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'=' {
            return None;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || (bytes[index] != b'"' && bytes[index] != b'\'') {
            return None;
        }
        let quote = bytes[index];
        index += 1;
        let value_start = index;
        while index < bytes.len() && bytes[index] != quote {
            index += 1;
        }
        if index >= bytes.len() {
            return None;
        }
        let value = raw[value_start..index].to_string();
        index += 1;
        if !matches!(key, "call" | "keep") {
            return None;
        }
        if attrs.insert(key.to_string(), value).is_some() {
            return None;
        }
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index < bytes.len() && bytes[index] != b'=' && bytes[index].is_ascii_whitespace() {
            continue;
        }
    }
    Some(attrs)
}

fn find_tag_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    for (offset, &byte) in bytes[start..].iter().enumerate() {
        if let Some(active) = quote {
            if byte == active {
                quote = None;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
        } else if byte == b'>' {
            return Some(start + offset);
        }
    }
    None
}

pub(crate) fn parse_response(text: &str) -> ParsedResponse {
    let mut parsed = ParsedResponse::default();
    const OPEN: &str = "<tool_result_sum";
    const CLOSE: &str = "</tool_result_sum>";
    let mut cursor = 0usize;
    while let Some(relative) = text[cursor..].find(OPEN) {
        let start = cursor + relative;
        let after_name = start + OPEN.len();
        let boundary = text[after_name..].chars().next();
        if !matches!(boundary, Some(ch) if ch.is_ascii_whitespace() || ch == '>') {
            cursor = after_name;
            continue;
        }
        let Some(tag_end) = find_tag_end(text, after_name) else {
            break;
        };
        let attrs_raw = &text[after_name..tag_end];
        let attrs = parse_attributes(attrs_raw);
        let body_start = tag_end + 1;
        let Some(close_rel) = text[body_start..].find(CLOSE) else {
            cursor = body_start;
            continue;
        };
        let close_start = body_start + close_rel;
        let span_end = close_start + CLOSE.len();
        if let Some(attrs) = attrs {
            if let Some(call_id) = attrs.get("call").filter(|id| !id.is_empty()) {
                let summary = text[body_start..close_start].trim().to_string();
                let valid = !summary.is_empty();
                parsed.blocks.push(Block {
                    span: start..span_end,
                    call_id: call_id.clone(),
                    keep: attrs.get("keep").cloned(),
                    summary,
                    valid,
                });
            }
        }
        cursor = span_end;
    }
    let mut line_start = 0usize;
    for segment in text.split_inclusive('\n') {
        let line_end = line_start + segment.len();
        let without_newline = segment.strip_suffix('\n').unwrap_or(segment);
        let content = without_newline.strip_suffix('\r').unwrap_or(without_newline);
        if content.trim().eq_ignore_ascii_case("keep all")
            && !parsed
                .blocks
                .iter()
                .any(|block| block.span.start < line_end && block.span.end > line_start)
        {
            parsed.standalone_keep_all = Some(line_start..line_end);
            break;
        }
        line_start = line_end;
    }
    parsed
}

pub(crate) enum KeepSpec {
    All,
    Ranges(Vec<(usize, usize)>),
}

pub(crate) fn parse_keep(raw: &str, line_count: usize) -> Result<KeepSpec, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(());
    }
    if trimmed.eq_ignore_ascii_case("all") {
        return Ok(KeepSpec::All);
    }
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut previous_end = 0usize;
    for item in trimmed.split(',') {
        let item = item.trim();
        if item.is_empty() {
            return Err(());
        }
        let (start_text, end_text) = match item.split_once('-') {
            Some((start, end)) => {
                if end.contains('-') {
                    return Err(());
                }
                (start.trim(), Some(end.trim()))
            }
            None => (item, None),
        };
        let parse_number = |part: &str| -> Result<usize, ()> {
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(());
            }
            let value = part.parse::<usize>().map_err(|_| ())?;
            if value == 0 {
                return Err(());
            }
            Ok(value)
        };
        let start = parse_number(start_text)?;
        let end = match end_text {
            Some(end) => parse_number(end)?,
            None => start,
        };
        if start > end || end > line_count || start <= previous_end {
            return Err(());
        }
        ranges.push((start, end));
        previous_end = end;
    }
    if ranges.is_empty() {
        return Err(());
    }
    Ok(KeepSpec::Ranges(ranges))
}

pub(crate) fn consume_block_span(text: &str, span: &Range<usize>) -> Range<usize> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut start = span.start.min(len);
    let mut end = span.end.min(len);
    let starts_line = start == 0 || bytes[start - 1] == b'\n';
    let ends_line = end == len || bytes[end] == b'\n' || bytes[end] == b'\r';
    if starts_line && ends_line {
        if end < len {
            if bytes[end] == b'\r' && end + 1 < len && bytes[end + 1] == b'\n' {
                end += 2;
            } else if bytes[end] == b'\n' {
                end += 1;
            }
        } else if start > 0 {
            if start >= 2 && bytes[start - 2] == b'\r' && bytes[start - 1] == b'\n' {
                start -= 2;
            } else {
                start -= 1;
            }
        }
    }
    start..end
}

fn strip_byte_range(text: &str, span: &Range<usize>) -> Range<usize> {
    let len = text.len();
    let mut start = span.start.min(len);
    let mut end = span.end.min(len);
    while start < len && !text.is_char_boundary(start) {
        start += 1;
    }
    while end > start && !text.is_char_boundary(end) {
        end -= 1;
    }
    start..end
}

/// Strip consumed spans (already expanded to whole standalone lines where
/// appropriate) from a response text. Canonical text is never modified.
pub(crate) fn strip_consumed(text: &str, spans: &[Range<usize>]) -> String {
    if spans.is_empty() {
        return text.to_string();
    }
    let mut sorted: Vec<Range<usize>> = spans
        .iter()
        .map(|span| strip_byte_range(text, span))
        .filter(|span| span.start < span.end)
        .collect();
    sorted.sort_by_key(|span| span.start);
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for span in sorted {
        if span.end <= cursor {
            continue;
        }
        let start = span.start.max(cursor);
        if start > cursor {
            out.push_str(&text[cursor..start]);
        }
        cursor = span.end;
    }
    if cursor < text.len() {
        out.push_str(&text[cursor..]);
    }
    out
}

pub(crate) fn sanitized_call_stem(call_id: &str) -> String {
    let mapped: String = call_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if mapped.is_empty() {
        "_".to_string()
    } else {
        mapped
    }
}

fn candidate_name(call_id: &str, attempt: u32) -> String {
    let stem = sanitized_call_stem(call_id);
    if attempt <= 1 {
        format!("{stem}.txt")
    } else {
        format!("{stem}-{attempt}.txt")
    }
}

pub(crate) fn candidate_saved_path(dir: &Path, call_id: &str) -> PathBuf {
    for attempt in 1u32.. {
        let path = dir.join(candidate_name(call_id, attempt));
        if !path.exists() {
            return path;
        }
    }
    unreachable!("collision suffixing is unbounded")
}

pub(crate) fn write_trimmed_result(
    dir: &Path,
    call_id: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    crate::temp::create_dir_all_private(dir).map_err(|error| error.to_string())?;
    for attempt in 1u32.. {
        let path = dir.join(candidate_name(call_id, attempt));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        match crate::temp::private_file_mode(&mut options).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(bytes).and_then(|_| file.flush()) {
                    let _ = std::fs::remove_file(&path);
                    return Err(error.to_string());
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    unreachable!("collision suffixing is unbounded")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_presentation_numbers_right_aligned_without_in_result_note() {
        let text = "first\nsecond\nthird";
        let rendered = first_presentation("call_3", text);
        assert_eq!(
            rendered,
            "[tool result: call_3]\n1| first\n2| second\n3| third"
        );
        assert!(!rendered.contains("[gev note:"));
        assert!(!rendered.contains("<tool_result_sum"));
        let many: String = (1..=12).map(|n| format!("line {n}\n")).collect();
        let rendered = first_presentation("call_42", &many);
        assert!(rendered.starts_with("[tool result: call_42]\n 1| line 1\n 2| line 2\n"));
        assert!(rendered.ends_with("\n12| line 12"));
        assert!(!rendered.contains("[gev note:"));
    }

    #[test]
    fn solicitation_note_names_calls_in_order_with_first_id_example() {
        assert_eq!(
            solicitation_note(&["call_1".to_string()]),
            "[system note] The tool result(s) above are long: call_1. For each, first add a summary in this format:\n<tool_result_sum call=\"call_1\">short summary</tool_result_sum>\nOptionally add keep=\"line ranges\" to keep exact lines. Or reply \"keep all\" for a result. If a result is irrelevant, say why. Then continue your task."
        );
        assert_eq!(
            solicitation_note(&["call_1".to_string(), "call_3".to_string()]),
            "[system note] The tool result(s) above are long: call_1, call_3. For each, first add a summary in this format:\n<tool_result_sum call=\"call_1\">short summary</tool_result_sum>\nOptionally add keep=\"line ranges\" to keep exact lines. Or reply \"keep all\" for a result. If a result is irrelevant, say why. Then continue your task."
        );
        assert_eq!(solicitation_note(&[]), "");
    }

    #[test]
    fn keep_parsing_validates_bounds_order_and_overlaps() {
        assert!(matches!(parse_keep("all", 10).unwrap(), KeepSpec::All));
        assert!(matches!(parse_keep(" ALL ", 10).unwrap(), KeepSpec::All));
        assert!(matches!(
            parse_keep("1, 3-4, 6", 10).unwrap(),
            KeepSpec::Ranges(ranges) if ranges == vec![(1, 1), (3, 4), (6, 6)]
        ));
        for invalid in [
            "", "0", "1,0", "11", "1-11", "5-3", "3-4,2", "1-3,2-4", "a", "1-2-3", ",",
        ] {
            assert!(parse_keep(invalid, 10).is_err(), "{invalid}");
        }
    }

    #[test]
    fn parse_response_finds_blocks_standalone_and_preserves_foreign_prose() {
        let text = "Prose\n<tool_result_sum call=\"call_1\" keep=\"1-2, 4\">Short one.</tool_result_sum>\nkeep all\n";
        let parsed = parse_response(text);
        assert_eq!(parsed.blocks.len(), 1);
        assert_eq!(parsed.blocks[0].call_id, "call_1");
        assert_eq!(parsed.blocks[0].keep.as_deref(), Some("1-2, 4"));
        assert_eq!(parsed.blocks[0].summary, "Short one.");
        assert!(parsed.blocks[0].valid);
        assert_eq!(parsed.standalone_keep_all, Some(text.find("keep all").unwrap()..text.len()));
        assert!(!parse_response("<tool_result_sum call=\"c\">   </tool_result_sum>").blocks[0]
            .valid);
    }

    #[test]
    fn replacement_renders_summary_kept_lines_and_pointer_variants() {
        let original = "one\ntwo\nthree\nfour";
        let saved = Path::new("sessions/x/trimmed-results/call_3.txt");
        let partial = replacement("call_3", original, "Summary.", &[(2, 3)], saved);
        assert_eq!(
            partial,
            "[tool result: call_3]\nSummary.\n2| two\n3| three\nOther lines omitted. Full output: sessions/x/trimmed-results/call_3.txt"
        );
        let summary_only = replacement("call_3", original, "Summary.", &[], saved);
        assert_eq!(
            summary_only,
            "[tool result: call_3]\nSummary.\nFull output: sessions/x/trimmed-results/call_3.txt"
        );
        let all = replacement("call_3", original, "Summary.", &[(1, 4)], saved);
        assert!(!all.contains("Other lines omitted."));
        assert!(all.contains("1| one\n2| two\n3| three\n4| four\nFull output:"));
    }

    #[test]
    fn strip_consumed_removes_only_spans_and_keeps_foreign_text() {
        let text = "Before.\n<tool_result_sum call=\"call_1\">Sum.</tool_result_sum>\nAfter keep all.";
        let parsed = parse_response(text);
        assert_eq!(parsed.blocks.len(), 1);
        let span = consume_block_span(text, &parsed.blocks[0].span);
        assert_eq!(strip_consumed(text, &[span]), "Before.\nAfter keep all.");
        assert_eq!(strip_consumed("plain prose", &[]), "plain prose");
        let line = "keep all\n";
        let parsed = parse_response(line);
        let range = parsed.standalone_keep_all.unwrap();
        assert_eq!(strip_consumed(line, &[range]), "");
    }

    #[test]
    fn sanitize_and_write_dedupes_without_overwriting() {
        let dir = crate::temp::TestDir::new("tool-trims-write");
        let target = dir.path().join("trimmed-results");
        let first = write_trimmed_result(&target, "call/3 x", b"first").unwrap();
        let second = write_trimmed_result(&target, "call/3 x", b"second").unwrap();
        assert_eq!(first.file_name().unwrap(), "call_3_x.txt");
        assert_eq!(second.file_name().unwrap(), "call_3_x-2.txt");
        assert_eq!(std::fs::read(&first).unwrap(), b"first");
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
    }

    #[test]
    fn tracker_states_and_in_flight_lifecycle() {
        let mut tracker = Tracker::new();
        assert!(tracker.is_unresolved("call_1"));
        tracker.mark_pending("call_1");
        assert!(!tracker.state("call_1").unwrap().is_resolved());
        tracker.begin_dispatch(vec!["call_1".to_string()]);
        tracker.fail_dispatch();
        assert!(tracker.take_presented().is_none());
        assert_eq!(tracker.state("call_1"), Some(&State::Pending));
        tracker.set_state("call_1", State::KeptAll);
        assert!(tracker.state("call_1").unwrap().is_resolved());
        tracker.mark_pending("call_1");
        assert_eq!(tracker.state("call_1"), Some(&State::KeptAll));
    }

    #[test]
    fn tokenizer_groups_quotes_splits_operators_and_normalizes_paths() {
        assert_eq!(
            tokenize_command(r#"cat "docs/My File.md" 'a b' src/main.rs"#),
            vec!["cat", "docs/My File.md", "a b", "src/main.rs"]
        );
        assert_eq!(
            tokenize_command("cat a | grep x && cat b; (echo c) < in > out `echo d`"),
            vec!["cat", "a", "grep", "x", "cat", "b", "echo", "c", "in", "out", "echo", "d"]
        );
        assert_eq!(
            normalize_token(r".\docs\A9-PLAN.md"),
            "docs/A9-PLAN.md"
        );
        assert_eq!(normalize_token("././src/x"), "src/x");
        assert_eq!(
            normalize_token(r"C:\repo\docs\A9-PLAN.md"),
            "C:/repo/docs/A9-PLAN.md"
        );
        assert_eq!(
            command_from_arguments_json(r#"{"command":"cat docs/A9-PLAN.md"}"#).as_deref(),
            Some("cat docs/A9-PLAN.md")
        );
        assert_eq!(command_from_arguments_json("not json"), None);
        assert_eq!(command_from_arguments_json(r#"{"cwd":"x"}"#), None);
    }

    #[test]
    fn command_bypass_matches_extensions_paths_absolute_and_multi_file_commands() {
        let extensions = vec![".MD".to_string()];
        let paths = vec!["docs/A9-PLAN.md".to_string(), "AGENTS.md".to_string()];
        assert!(command_bypasses("cat src/notes.md", &extensions, &[]));
        assert!(command_bypasses(r"cat .\docs\A9-PLAN.md", &extensions, &[]));
        assert!(command_bypasses(r#"cat "docs/A9-PLAN.md""#, &extensions, &[]));
        assert!(!command_bypasses("cat src/main.rs", &extensions, &paths));
        assert!(command_bypasses("cat docs/A9-PLAN.md", &[], &paths));
        assert!(command_bypasses(r#"cat "docs/A9-PLAN.md""#, &[], &paths));
        assert!(command_bypasses(r"cat .\docs\A9-PLAN.md", &[], &paths));
        assert!(command_bypasses(r"cat C:\repo\docs\A9-PLAN.md", &[], &paths));
        assert!(command_bypasses("cat docs/A9-PLAN.md src/main.rs", &[], &paths));
        assert!(command_bypasses("cat AGENTS.md", &[], &paths));
        assert!(!command_bypasses("cat src/main.rs", &[], &[]));
        assert!(!command_bypasses("echo docs/A9-PLAN.md.bak", &[], &paths));
    }
}
