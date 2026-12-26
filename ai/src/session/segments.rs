//! Context-management segment/checkpoint machinery (Part 1).
//!
//! Tracks session-global provider rounds, activates checkpointing on
//! prompt usage, solicits checkpoints on the configured cadence, extracts
//! checkpoint blocks from armed responses, and renders/writes the
//! per-segment reading copy. Nothing here removes history from outbound
//! requests except stripping a recorded checkpoint block from the boundary
//! assistant message.

use std::collections::{BTreeMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
#[cfg(unix)]
use std::time::{Duration, UNIX_EPOCH};

use super::file_tracking::FileChange;
use super::*;

/// Once activated, a segment closes every five provider rounds.
pub const SEGMENT_ROUNDS: u64 = 5;

/// Prompt-usage threshold that activates checkpointing, as a percentage of
/// the declared context window (integer comparison).
pub const EARLY_TRIGGER_PERCENT: u64 = 7;

/// The solicitation note, appended verbatim as its own trailing user
/// message in the outbound projection of an armed request.
pub const SOLICITATION_NOTE: &str = "[gev harness note, not from the user] Continue your task as normal. At the end of this reply, add a checkpoint of 1–2 short sentences: progress so far—what has been done or learned, and what you'll do next. Use this format:\ncheckpoint\n<your 1–2 sentences>";

pub(crate) const MARKER: &str = "checkpoint";

/// A closing segment's captured facts, ready to render and record.
pub(crate) struct ClosedContent {
    pub segment_number: u64,
    pub first_round: u64,
    pub last_round: u64,
    pub text: Option<String>,
    pub commands: Vec<String>,
    pub file_batches: Vec<Vec<FileChange>>,
}

/// A retained record of one closed segment. Part 2 can inspect whether a
/// segment landed file-less; the boundary index records the assistant
/// history message that may need checkpoint stripping.
#[derive(Clone, Debug)]
pub struct ClosedSegment {
    pub segment_number: u64,
    pub first_round: u64,
    pub last_round: u64,
    pub text: Option<String>,
    pub file: Option<PathBuf>,
    pub error: Option<String>,
    pub bytes: usize,
    pub boundary_index: Option<usize>,
}

/// A close decision produced when an armed response completes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SegmentClose {
    pub first_round: u64,
    pub last_round: u64,
    pub text: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArmPhase {
    First,
    Reask,
}

#[derive(Clone, Copy)]
struct InFlight {
    round: u64,
    armed: Option<ArmPhase>,
}

/// Session-global cadence and segment metadata.
pub(crate) struct Tracker {
    next_round: u64,
    segment_start_round: u64,
    segments_closed: u64,
    activation_pending: bool,
    arm: Option<ArmPhase>,
    in_flight: Option<InFlight>,
    history_start: usize,
    commands: Vec<String>,
    file_batches: Vec<Vec<FileChange>>,
    strip_boundaries: HashSet<usize>,
    closed: Vec<ClosedSegment>,
}

impl Tracker {
    pub(crate) fn new() -> Self {
        Self {
            next_round: 1,
            segment_start_round: 1,
            segments_closed: 0,
            activation_pending: false,
            arm: None,
            in_flight: None,
            history_start: 0,
            commands: Vec::new(),
            file_batches: Vec::new(),
            strip_boundaries: HashSet::new(),
            closed: Vec::new(),
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn is_strip_boundary(&self, index: usize) -> bool {
        self.strip_boundaries.contains(&index)
    }

    pub(crate) fn history_start(&self) -> usize {
        self.history_start
    }

    fn cadence_round_armed(&self, round: u64) -> bool {
        self.segments_closed > 0
            && round >= self.segment_start_round
            && round - self.segment_start_round + 1 == SEGMENT_ROUNDS
    }

    /// Whether the next request to be dispatched carries the note.
    pub(crate) fn next_request_armed(&self) -> bool {
        self.arm.is_some()
            || (self.segments_closed == 0 && self.activation_pending)
            || self.cadence_round_armed(self.next_round)
    }

    /// Mark a request as actually dispatched. The returned round is its
    /// session-global ordinal. A first or carried arm becomes active even
    /// if the dispatch later fails, so the failed dispatch cannot consume
    /// the arm or a pending re-ask.
    pub(crate) fn begin_dispatch(&mut self) -> u64 {
        let round = self.next_round;
        self.next_round = self.next_round.saturating_add(1);
        let armed = if let Some(phase) = self.arm {
            Some(phase)
        } else if self.segments_closed == 0 && self.activation_pending {
            self.arm = Some(ArmPhase::First);
            Some(ArmPhase::First)
        } else if self.cadence_round_armed(round) {
            self.arm = Some(ArmPhase::First);
            Some(ArmPhase::First)
        } else {
            None
        };
        self.in_flight = Some(InFlight { round, armed });
        round
    }

    /// A dispatch ended without any provider response: keep arm/re-ask.
    pub(crate) fn fail_dispatch(&mut self) {
        self.in_flight = None;
    }

    /// Observe a completed provider response's text and usage.
    pub(crate) fn on_response(
        &mut self,
        text: &str,
        prompt_tokens: Option<u64>,
        context_window: Option<u64>,
    ) -> Option<SegmentClose> {
        let Some(in_flight) = self.in_flight.take() else {
            return None;
        };
        // An arm stays set until begin_close so a close decision parked in
        // an uncommitted native batch leaves the arm intact if it is dropped.
        if let Some(phase) = in_flight.armed {
            return match extract_checkpoint(text) {
                Some(model) => Some(SegmentClose {
                    first_round: self.segment_start_round,
                    last_round: in_flight.round,
                    text: Some(model),
                }),
                None => match phase {
                    ArmPhase::First => {
                        self.arm = Some(ArmPhase::Reask);
                        None
                    }
                    ArmPhase::Reask => Some(SegmentClose {
                        first_round: self.segment_start_round,
                        last_round: in_flight.round,
                        text: None,
                    }),
                },
            };
        }
        if self.segments_closed == 0 {
            if let (Some(tokens), Some(window)) = (prompt_tokens, context_window) {
                if window > 0
                    && u128::from(tokens) * 100
                        >= u128::from(window) * u128::from(EARLY_TRIGGER_PERCENT)
                {
                    self.activation_pending = true;
                }
            }
        }
        None
    }

    pub(crate) fn record_command(&mut self, command: String) {
        self.commands.push(command);
    }

    pub(crate) fn record_file_changes(&mut self, files: Vec<FileChange>) {
        if !files.is_empty() {
            self.file_batches.push(files);
        }
    }

    pub(crate) fn begin_close(
        &mut self,
        close: SegmentClose,
        boundary_index: Option<usize>,
        history_len: usize,
    ) -> ClosedContent {
        let segment_number = self.segments_closed.saturating_add(1);
        self.segments_closed = segment_number;
        if close.text.is_some() {
            if let Some(index) = boundary_index {
                self.strip_boundaries.insert(index);
            }
        }
        let content = ClosedContent {
            segment_number,
            first_round: close.first_round,
            last_round: close.last_round,
            text: close.text,
            commands: std::mem::take(&mut self.commands),
            file_batches: std::mem::take(&mut self.file_batches),
        };
        self.segment_start_round = close.last_round.saturating_add(1);
        self.history_start = history_len;
        self.activation_pending = false;
        self.arm = None;
        self.in_flight = None;
        content
    }

    pub(crate) fn record_closed(&mut self, closed: ClosedSegment) {
        self.closed.push(closed);
    }

    #[cfg(test)]
    fn closed_segments(&self) -> &[ClosedSegment] {
        &self.closed
    }
}

/// Last line whose trimmed content equals the marker (case-insensitive).
/// Returns `(line_start_byte, line_end_including_newline_byte)`.
fn last_marker_line(text: &str) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    let mut found = None;
    for line in text.split_inclusive('\n') {
        let without_newline = line.strip_suffix('\n').unwrap_or(line);
        let content = without_newline.strip_suffix('\r').unwrap_or(without_newline);
        if content.trim().eq_ignore_ascii_case(MARKER) {
            found = Some((offset, offset + line.len()));
        }
        offset += line.len();
    }
    found
}

/// Extract the checkpoint text: everything after the last marker line,
/// trimmed. `None` when no marker line exists or nothing follows it.
pub fn extract_checkpoint(text: &str) -> Option<String> {
    let (_, end) = last_marker_line(text)?;
    let tail = text[end..].trim();
    (!tail.is_empty()).then(|| tail.to_string())
}

/// Remove the marker line and the checkpoint text that follows it from a
/// boundary assistant message when projecting later requests.
pub fn strip_checkpoint_block(text: &str) -> String {
    match last_marker_line(text) {
        Some((start, _)) => {
            let prefix = &text[..start];
            prefix
                .trim_end_matches(|c| c == '\n' || c == '\r')
                .to_string()
        }
        None => text.to_string(),
    }
}

/// The checkpoint's first sentence, used for the filename slug.
fn first_sentence(text: &str) -> &str {
    let trimmed = text.trim();
    let mut end = trimmed.len();
    for (index, ch) in trimmed.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let next = index + ch.len_utf8();
            let rest = &trimmed[next..];
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                end = next;
                break;
            }
        }
        if ch == '\n' || ch == '\r' {
            end = index;
            break;
        }
    }
    &trimmed[..end]
}

/// Slug of the checkpoint's first sentence: letters and digits (any
/// script), every other run collapsed to one '-', leading/trailing '-'
/// trimmed, capped at 60 characters (preferring a '-' boundary).
pub fn slug(text: &str) -> String {
    let sentence = first_sentence(text);
    let mut out = String::new();
    let mut separator = false;
    for ch in sentence.chars() {
        if ch.is_alphanumeric() {
            if separator && !out.is_empty() {
                out.push('-');
            }
            separator = false;
            out.push(ch);
        } else {
            separator = true;
        }
    }
    const CAP: usize = 60;
    if out.chars().count() > CAP {
        let prefix: String = out.chars().take(CAP).collect();
        let cut = prefix.rfind('-').filter(|&index| index > 0);
        let kept = cut.map_or(prefix.as_str(), |index| &prefix[..index]);
        out = kept.trim_end_matches('-').to_string();
    }
    out
}

fn fallback_stem(first_round: u64, last_round: u64) -> String {
    format!("rounds-{first_round}-{last_round}")
}

/// Base filename stem (without HHMM prefix or extension suffix).
pub(crate) fn segment_stem(content: &ClosedContent) -> String {
    match content.text.as_deref().map(slug) {
        Some(slug) if !slug.is_empty() => slug,
        _ => fallback_stem(content.first_round, content.last_round),
    }
}

fn candidate_name(hhmm: &str, stem: &str, attempt: u32) -> String {
    if attempt <= 1 {
        format!("{hhmm}_{stem}.md")
    } else {
        format!("{hhmm}_{stem}-{attempt}.md")
    }
}

fn aggregate_files(batches: &[Vec<FileChange>]) -> Vec<(String, u64, u64, bool)> {
    let mut totals: BTreeMap<String, (u64, u64, bool)> = BTreeMap::new();
    for batch in batches {
        for change in batch {
            let entry = totals.entry(change.path.clone()).or_insert((0, 0, false));
            if change.binary {
                entry.2 = true;
            } else {
                entry.0 = entry.0.saturating_add(change.added_lines);
                entry.1 = entry.1.saturating_add(change.removed_lines);
            }
        }
    }
    totals
        .into_iter()
        .map(|(path, (added, removed, binary))| (path, added, removed, binary))
        .collect()
}

/// The segment's index entry (also the header block of its file).
pub(crate) fn index_entry(path: &Path, content: &ClosedContent) -> String {
    let mut entry = format!(
        "[rounds {}–{} · saved at {}]",
        content.first_round,
        content.last_round,
        path.display()
    );
    if let Some(text) = content.text.as_deref() {
        entry.push('\n');
        entry.push_str(text);
    }
    if !content.commands.is_empty() {
        entry.push_str("\ncommands: ");
        const CAP: usize = 8;
        for (index, command) in content.commands.iter().take(CAP).enumerate() {
            if index > 0 {
                entry.push_str(" · ");
            }
            entry.push_str(command);
        }
        if content.commands.len() > CAP {
            entry.push_str(&format!(
                " · … and {} more",
                content.commands.len() - CAP
            ));
        }
    }
    let files = aggregate_files(&content.file_batches);
    if !files.is_empty() {
        entry.push_str("\nfiles: ");
        for (index, (path, added, removed, binary)) in files.iter().enumerate() {
            if index > 0 {
                entry.push_str(" · ");
            }
            if *binary {
                entry.push_str(&format!("{path} binary"));
            } else {
                entry.push_str(&format!("{path} +{added} −{removed}"));
            }
        }
    }
    entry
}

fn render_conversation(history: &[Message]) -> String {
    let mut out = String::new();
    for message in history {
        match message {
            Message::User(text) => {
                out.push_str("### user\n");
                out.push_str(text);
                out.push_str("\n\n");
            }
            Message::Assistant { text, .. } => {
                out.push_str("### assistant\n");
                if let Some(text) = text.as_deref() {
                    out.push_str(text);
                }
                out.push_str("\n\n");
            }
            Message::System(_) | Message::ToolResults(_) => {}
        }
    }
    out
}

fn render_executions(history: &[Message]) -> String {
    let mut pending: Vec<(String, String)> = Vec::new();
    let mut executions: Vec<(String, String)> = Vec::new();
    for message in history {
        match message {
            Message::Assistant { calls, .. } => {
                for call in calls {
                    let command = match &call.decoded_arguments {
                        Ok(args) => args.command.clone(),
                        Err(_) => call.arguments_json.clone(),
                    };
                    pending.push((call.provider_call_id.clone(), command));
                }
            }
            Message::ToolResults(results) => {
                for result in results {
                    let command = pending
                        .iter()
                        .position(|(id, _)| id == &result.provider_call_id)
                        .map(|index| pending.remove(index).1)
                        .unwrap_or_default();
                    executions.push((command, result.bounded_text.clone()));
                }
            }
            Message::System(_) | Message::User(_) => {}
        }
    }
    let mut out = String::new();
    for (command, result) in executions {
        if command.is_empty() {
            out.push_str("$ ?\n");
        } else {
            out.push_str(&format!("$ {command}\n"));
        }
        out.push_str(&result);
        out.push_str("\n\n");
    }
    out
}

pub(crate) fn segment_file_contents(index: &str, history: &[Message]) -> String {
    let mut out = String::new();
    out.push_str(index);
    out.push_str("\n\n## Conversation\n\n");
    out.push_str(&render_conversation(history));
    out.push_str("## Executions\n\n");
    out.push_str(&render_executions(history));
    out
}

/// Write the segment reading copy under `dir`, choosing a collision-free
/// name. The directory is created lazily here.
pub(crate) fn write_segment_file(
    dir: &Path,
    hhmm: &str,
    content: &ClosedContent,
    history: &[Message],
) -> Result<(PathBuf, usize), String> {
    crate::temp::create_dir_all_private(dir).map_err(|error| error.to_string())?;
    let stem = segment_stem(content);
    for attempt in 1u32.. {
        let name = candidate_name(hhmm, &stem, attempt);
        let path = dir.join(name);
        let index = index_entry(&path, content);
        let file_contents = segment_file_contents(&index, history);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        match crate::temp::private_file_mode(&mut options).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file
                    .write_all(file_contents.as_bytes())
                    .and_then(|_| file.flush())
                {
                    let _ = std::fs::remove_file(&path);
                    return Err(error.to_string());
                }
                return Ok((path, file_contents.len()));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    unreachable!("collision suffixing is unbounded")
}

/// Local time as HHMM at close.
pub(crate) fn local_hhmm(time: SystemTime) -> String {
    #[cfg(not(unix))]
    let _ = time;
    #[cfg(unix)]
    {
        let seconds = time
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs() as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: localtime_r writes into the provided tm and returns it.
        if !unsafe { libc::localtime_r(&seconds, &mut tm) }.is_null() {
            return format!("{:02}{:02}", tm.tm_hour, tm.tm_min);
        }
        return "0000".to_string();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        let mut system: SYSTEMTIME = unsafe { std::mem::zeroed() };
        // SAFETY: GetLocalTime writes the current local SYSTEMTIME.
        unsafe { GetLocalTime(&mut system) };
        return format!("{:02}{:02}", system.wHour, system.wMinute);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = time;
        "0000".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{decode_shell_arguments, NativeCall, ToolResult, ToolStatus};
    use crate::session::file_tracking::{FileChange, FileChangeClassification};
    use crate::temp::TestDir;

    #[test]
    fn extraction_hit_variants_and_last_marker_wins() {
        assert_eq!(
            extract_checkpoint("progress\ncheckpoint\nDid one. Next two."),
            Some("Did one. Next two.".to_string())
        );
        assert_eq!(
            extract_checkpoint("  CHECKPOINT  \r\n  Case variant. Next.  \r\n"),
            Some("Case variant. Next.".to_string())
        );
        assert_eq!(
            extract_checkpoint(
                "checkpoint\nan earlier prose line\nmore prose\n  CheckPoint\n last marker wins. Next.\n"
            ),
            Some("last marker wins. Next.".to_string())
        );
    }

    #[test]
    fn extraction_misses_without_marker_or_text_after_it() {
        assert_eq!(extract_checkpoint("no marker here"), None);
        assert_eq!(extract_checkpoint("reply\ncheckpoint\n   \n"), None);
        assert_eq!(extract_checkpoint("checkpoint"), None);
    }

    #[test]
    fn only_armed_responses_are_parsed_and_non_armed_prose_is_not_a_boundary() {
        let mut tracker = Tracker::new();
        tracker.begin_dispatch();
        let marked = "ordinary prose\ncheckpoint\nnot a real checkpoint";
        assert!(tracker.on_response(marked, Some(1), None).is_none());
        assert!(!tracker.is_strip_boundary(0));
        assert_eq!(tracker.closed_segments().len(), 0);
    }

    #[test]
    fn strip_removes_marker_and_checkpoint_text_keeping_prose() {
        assert_eq!(
            strip_checkpoint_block("Prose before.\ncheckpoint\nDone. Next."),
            "Prose before."
        );
        assert_eq!(
            strip_checkpoint_block("checkpoint\nDone. Next."),
            ""
        );
        assert_eq!(strip_checkpoint_block("plain prose"), "plain prose");
    }

    #[test]
    fn slug_collapses_punctuation_and_whitespace_and_trims_separators() {
        assert_eq!(slug("  --Hello,   world!!  Next sentence."), "Hello-world");
        assert_eq!(slug("a/b__c d"), "a-b-c-d");
        assert_eq!(slug("---...___"), "");
    }

    #[test]
    fn slug_caps_at_sixty_chars_preferring_a_separator_boundary() {
        let text = "word ".repeat(30);
        let slug = slug(&text);
        assert!(slug.chars().count() <= 60, "{slug}");
        assert!(!slug.ends_with('-'));
        assert!(!slug.contains("--"));
        assert_eq!(slug, "word-word-word-word-word-word-word-word-word-word-word-word");
    }

    #[test]
    fn slug_preserves_non_ascii_letters() {
        assert_eq!(slug("完成 context 检查. Next."), "完成-context-检查");
        assert_eq!(slug("Привет мир — дальше"), "Привет-мир-дальше");
    }

    #[test]
    fn slug_caps_hard_without_separator() {
        let long = "x".repeat(80);
        assert_eq!(slug(&long), "x".repeat(60));
    }

    fn content(text: Option<&str>, first: u64, last: u64) -> ClosedContent {
        ClosedContent {
            segment_number: 1,
            first_round: first,
            last_round: last,
            text: text.map(str::to_string),
            commands: Vec::new(),
            file_batches: Vec::new(),
        }
    }

    #[test]
    fn collision_suffixing_and_no_summary_fallback_name() {
        let dir = TestDir::new("segments-collision");
        let history = Vec::new();
        let item = content(Some("Same title. Next step."), 1, 5);
        let (first, _) = write_segment_file(dir.path(), "1234", &item, &history).unwrap();
        let (second, _) = write_segment_file(dir.path(), "1234", &item, &history).unwrap();
        let (third, _) = write_segment_file(dir.path(), "1234", &item, &history).unwrap();
        assert_eq!(first.file_name().unwrap(), "1234_Same-title.md");
        assert_eq!(second.file_name().unwrap(), "1234_Same-title-2.md");
        assert_eq!(third.file_name().unwrap(), "1234_Same-title-3.md");

        let none = content(None, 6, 10);
        let (fallback, _) = write_segment_file(dir.path(), "0042", &none, &history).unwrap();
        assert_eq!(fallback.file_name().unwrap(), "0042_rounds-6-10.md");
    }

    #[test]
    fn segment_file_has_name_header_sections_and_verbatim_history() {
        let dir = TestDir::new("segments-file");
        let args = decode_shell_arguments(r#"{"command":"echo hello"}"#).unwrap();
        let call = NativeCall {
            provider_call_id: "call_1".to_string(),
            name: "shell".to_string(),
            arguments_json: r#"{"command":"echo hello"}"#.to_string(),
            ordinal: 0,
            provider_index: 0,
            extras: Default::default(),
            function_extras: Default::default(),
            decoded_arguments: Ok(args),
        };
        let result = ToolResult {
            provider_call_id: "call_1".to_string(),
            invocation_id: InvocationId(1),
            status: ToolStatus::Succeeded,
            error: None,
            bounded_text: "hello\nfrom spool stub".to_string(),
            artifact: None,
        };
        let history = vec![
            Message::user("please run it"),
            Message::assistant(
                Some("run reply\ncheckpoint\nModel sentence one. Next two.".to_string()),
                None,
                vec![call],
            ),
            Message::tool_results(vec![result]),
            Message::assistant(Some("final answer".to_string()), None, Vec::new()),
        ];
        let mut closed = content(Some("Model sentence one. Next two."), 1, 5);
        closed.commands = (1..=10).map(|n| format!("cmd {n}")).collect();
        closed.file_batches = vec![vec![
            FileChange {
                path: "src/main.rs".to_string(),
                classification: FileChangeClassification::Modified,
                added_lines: 4,
                removed_lines: 2,
                binary: false,
            },
            FileChange {
                path: "image.png".to_string(),
                classification: FileChangeClassification::Created,
                added_lines: 0,
                removed_lines: 0,
                binary: true,
            },
        ]];
        let (path, bytes) =
            write_segment_file(dir.path(), "0930", &closed, &history).unwrap();
        assert_eq!(path.file_name().unwrap(), "0930_Model-sentence-one.md");
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(bytes, text.len());
        assert!(text.starts_with(&format!(
            "[rounds 1–5 · saved at {}]\nModel sentence one. Next two.\n",
            path.display()
        )));
        assert!(text.contains("commands: cmd 1 · cmd 2 · cmd 3 · cmd 4 · cmd 5 · cmd 6 · cmd 7 · cmd 8 · … and 2 more"));
        assert!(text.contains("files: image.png binary · src/main.rs +4 −2"));
        assert!(text.contains("## Conversation\n\n### user\nplease run it\n\n### assistant\nrun reply\ncheckpoint\nModel sentence one. Next two.\n\n### assistant\nfinal answer\n\n## Executions\n\n$ echo hello\nhello\nfrom spool stub\n"));
        assert_eq!(text.matches("## Conversation").count(), 1);
        assert_eq!(text.matches("## Executions").count(), 1);
    }

    #[test]
    fn cadence_light_usage_never_arms_or_activates() {
        let mut tracker = Tracker::new();
        for round in 1..=12 {
            assert!(!tracker.next_request_armed(), "round {round} unarmed");
            tracker.begin_dispatch();
            assert!(tracker
                .on_response("ordinary reply", Some(60), Some(1000))
                .is_none());
            assert!(!tracker.next_request_armed(), "after round {round} unarmed");
        }
        assert_eq!(tracker.segments_closed, 0);
        assert_eq!(tracker.segment_start_round, 1);
    }

    #[test]
    fn cadence_no_window_never_arms_or_activates() {
        let mut tracker = Tracker::new();
        for round in 1..=12 {
            assert!(!tracker.next_request_armed(), "round {round} unarmed");
            tracker.begin_dispatch();
            assert!(tracker
                .on_response("ordinary reply", Some(100_000), None)
                .is_none());
            assert!(!tracker.next_request_armed(), "after round {round} unarmed");
        }
        assert_eq!(tracker.segments_closed, 0);
        assert_eq!(tracker.segment_start_round, 1);
    }

    #[test]
    fn cadence_early_trigger_with_window_at_seven_percent_not_six() {
        let mut tracker = Tracker::new();
        tracker.begin_dispatch();
        assert!(tracker.on_response("r1", Some(60), Some(1000)).is_none());
        assert!(!tracker.next_request_armed(), "6% does not arm");
        tracker.begin_dispatch();
        assert!(tracker.on_response("r2", Some(70), Some(1000)).is_none());
        assert!(tracker.next_request_armed(), "7% arms the next request");
        tracker.begin_dispatch();
        let close = tracker
            .on_response("checkpoint\nEarly. Next.", Some(10), Some(1000))
            .expect("early armed response closes");
        assert_eq!(close.first_round, 1);
        assert_eq!(close.last_round, 3);
        assert_eq!(close.text.as_deref(), Some("Early. Next."));
    }

    #[test]
    fn cadence_late_crossing_at_round_twelve_closes_first_then_five_rounds_later() {
        let mut tracker = Tracker::new();
        for round in 1..=12 {
            assert!(!tracker.next_request_armed(), "round {round} unarmed");
            tracker.begin_dispatch();
            let tokens = if round == 12 { 70 } else { 60 };
            assert!(tracker
                .on_response("ordinary reply", Some(tokens), Some(1000))
                .is_none());
        }
        assert!(tracker.next_request_armed(), "round 12 crossing arms round 13");
        tracker.begin_dispatch();
        let first = tracker
            .on_response(
                "checkpoint\nLate first. Next.",
                Some(10),
                Some(1000),
            )
            .expect("armed round 13 closes the first segment");
        assert_eq!(first.first_round, 1);
        assert_eq!(first.last_round, 13);
        assert_eq!(first.text.as_deref(), Some("Late first. Next."));
        let _ = tracker.begin_close(first, Some(0), 0);

        for round in 14..=17 {
            assert!(!tracker.next_request_armed(), "round {round} unarmed");
            tracker.begin_dispatch();
            assert!(tracker
                .on_response("ordinary reply", Some(60), Some(1000))
                .is_none());
        }
        assert!(
            tracker.next_request_armed(),
            "round 18 is the fifth round after the first segment closed"
        );
        tracker.begin_dispatch();
        let second = tracker
            .on_response(
                "checkpoint\nLate second. Next.",
                Some(10),
                Some(1000),
            )
            .expect("armed round 18 closes the second segment");
        assert_eq!(second.first_round, 14);
        assert_eq!(second.last_round, 18);
        assert_eq!(second.text.as_deref(), Some("Late second. Next."));
    }

    #[test]
    fn cadence_reask_exactly_once_then_mechanical_close() {
        let mut tracker = Tracker::new();
        tracker.begin_dispatch();
        assert!(tracker
            .on_response("first ordinary reply", Some(70), Some(1000))
            .is_none());
        assert!(tracker.next_request_armed(), "activation arms the next request");
        tracker.begin_dispatch();
        assert!(tracker.on_response("no marker here", None, None).is_none());
        assert!(tracker.next_request_armed(), "re-ask armed");
        tracker.begin_dispatch();
        let close = tracker
            .on_response("still no marker", None, None)
            .expect("second miss closes mechanically");
        assert_eq!(close.first_round, 1);
        assert_eq!(close.last_round, 3);
        assert_eq!(close.text, None);
        let _ = tracker.begin_close(close, None, 0);
        assert!(!tracker.next_request_armed());
    }

    #[test]
    fn failed_armed_dispatch_consumes_neither_arm_nor_reask() {
        let mut tracker = Tracker::new();
        tracker.begin_dispatch();
        assert!(tracker
            .on_response("first ordinary reply", Some(70), Some(1000))
            .is_none());
        assert!(tracker.next_request_armed());
        tracker.begin_dispatch();
        tracker.fail_dispatch();
        assert!(tracker.next_request_armed(), "failed activation arm carries");
        tracker.begin_dispatch();
        assert!(tracker.on_response("no marker", None, None).is_none());
        assert!(tracker.next_request_armed(), "first armed response missed -> reask");
        tracker.begin_dispatch();
        tracker.fail_dispatch();
        assert!(tracker.next_request_armed(), "failed re-ask carries");
        tracker.begin_dispatch();
        let close = tracker
            .on_response("still no marker", None, None)
            .expect("re-ask response miss closes");
        assert_eq!(close.first_round, 1);
        assert_eq!(close.last_round, 5);
        assert_eq!(close.text, None);
    }

}
